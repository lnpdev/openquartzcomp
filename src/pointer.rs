//! Input that only exists on the machine itself: relative motion, pointer
//! constraints, trackpad gestures and devices coming and going.

use smithay::{
    backend::{input::InputEvent, libinput::LibinputInputBackend},
    input::pointer::{
        GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent, GesturePinchEndEvent,
        GesturePinchUpdateEvent, GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent, PointerHandle,
        RelativeMotionEvent,
    },
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::{Logical, Point, SERIAL_COUNTER},
    wayland::pointer_constraints::{PointerConstraint, with_pointer_constraint},
};

use crate::{backend::Backend, input::Hit, state::App};

/// Fingers for the gestures of the shell, the others go to apps.
const FINGERS: u32 = 3;
/// Distance to travel before a swipe counts.
const SWIPE: f64 = 90.0;

/// How a client restrains the pointer.
#[derive(Clone, Copy, PartialEq)]
enum Hold {
    Free,
    Confined,
    Locked,
}

impl App {
    pub fn on_device_event(&mut self, event: InputEvent<LibinputInputBackend>) {
        match event {
            InputEvent::DeviceAdded { device } => {
                let leds = self.seat.get_keyboard().map(|keyboard| keyboard.led_state());
                if let Backend::Tty(tty) = &mut self.backend {
                    tty.add_device(device, &self.config, leds);
                }
            }
            InputEvent::DeviceRemoved { device } => {
                if let Backend::Tty(tty) = &mut self.backend {
                    tty.remove_device(&device);
                }
            }
            event => self.process_input(event),
        }
    }

    // Motion

    pub fn on_relative_motion(
        &mut self,
        delta: Point<f64, Logical>,
        delta_unaccel: Point<f64, Logical>,
        utime: u64,
        time: u32,
    ) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let focus = self.pointer_focus.clone();
        let hold = focus
            .as_ref()
            .map_or(Hold::Free, |(surface, _)| self.hold_on(surface, &pointer));

        let (w, h) = self.screen();
        let target = (
            (self.pointer.0 + delta.x).clamp(0.0, w - 1.0),
            (self.pointer.1 + delta.y).clamp(0.0, h - 1.0),
        );
        let moves = match hold {
            Hold::Free => true,
            Hold::Locked => false,
            Hold::Confined => match (self.hit(target), &focus) {
                (Hit::Window(_, under, _) | Hit::Layer(under, ..), Some((surface, _))) => under == *surface,
                _ => false,
            },
        };

        if focus.is_some() {
            let event = RelativeMotionEvent {
                delta,
                delta_unaccel,
                utime,
            };
            pointer.relative_motion(self, focus, &event);
        }
        if moves {
            self.on_motion(target, time);
        } else {
            pointer.frame(self);
        }
    }

    fn hold_on(&self, surface: &WlSurface, pointer: &PointerHandle<App>) -> Hold {
        // The shell always gets the pointer back.
        let shell = &self.shell;
        let busy = shell.menu.is_some() || shell.spotlight.is_some() || shell.switcher.is_some() || shell.mission.open;
        if busy || self.drag.is_some() || !self.has_keyboard(surface) {
            return Hold::Free;
        }
        with_pointer_constraint(surface, pointer, |constraint| match constraint {
            Some(constraint) if constraint.is_active() => match &*constraint {
                PointerConstraint::Locked(_) => Hold::Locked,
                PointerConstraint::Confined(_) => Hold::Confined,
            },
            _ => Hold::Free,
        })
    }

    fn has_keyboard(&self, surface: &WlSurface) -> bool {
        self.seat
            .get_keyboard()
            .and_then(|keyboard| keyboard.current_focus())
            .is_some_and(|focus| focus.id().same_client_as(&surface.id()))
    }

    /// Grant the constraint asked by the surface under the pointer, if any.
    pub fn apply_constraint(&self) {
        let (Some(pointer), Some((surface, origin))) = (self.seat.get_pointer(), &self.pointer_focus) else {
            return;
        };
        if !self.has_keyboard(surface) {
            return;
        }
        let position: Point<f64, Logical> = self.pointer.into();
        let local: Point<i32, Logical> = (position - *origin).to_i32_floor();
        with_pointer_constraint(surface, &pointer, |constraint| {
            if let Some(constraint) = constraint {
                let inside = constraint.region().is_none_or(|region| region.contains(local));
                if inside && !constraint.is_active() {
                    constraint.activate();
                }
            }
        });
    }

    // Gestures

    pub fn on_swipe_begin(&mut self, fingers: u32, time: u32) {
        if self.lock.is_none() && fingers == FINGERS {
            self.swipe = Some((0.0, 0.0));
            return;
        }
        if let Some(pointer) = self.seat.get_pointer() {
            let serial = SERIAL_COUNTER.next_serial();
            pointer.gesture_swipe_begin(self, &GestureSwipeBeginEvent { serial, time, fingers });
        }
    }

    pub fn on_swipe_update(&mut self, delta: Point<f64, Logical>, time: u32) {
        if let Some(swipe) = &mut self.swipe {
            swipe.0 += delta.x;
            swipe.1 += delta.y;
        } else if let Some(pointer) = self.seat.get_pointer() {
            pointer.gesture_swipe_update(self, &GestureSwipeUpdateEvent { time, delta });
        }
    }

    pub fn on_swipe_end(&mut self, cancelled: bool, time: u32) {
        let Some((dx, dy)) = self.swipe.take() else {
            if let Some(pointer) = self.seat.get_pointer() {
                let serial = SERIAL_COUNTER.next_serial();
                let event = GestureSwipeEndEvent {
                    serial,
                    time,
                    cancelled,
                };
                pointer.gesture_swipe_end(self, &event);
            }
            return;
        };
        if cancelled || dx.abs().max(dy.abs()) < SWIPE {
            return;
        }
        if dx.abs() > dy.abs() {
            // Desktops follow the fingers.
            self.step_desk(if dx < 0.0 { 1 } else { -1 }, false);
        } else if (dy < 0.0) != self.shell.mission.open {
            self.toggle_mission();
        }
    }

    pub fn on_pinch_begin(&mut self, fingers: u32, time: u32) {
        if let Some(pointer) = self.seat.get_pointer() {
            let serial = SERIAL_COUNTER.next_serial();
            pointer.gesture_pinch_begin(self, &GesturePinchBeginEvent { serial, time, fingers });
        }
    }

    pub fn on_pinch_update(&mut self, delta: Point<f64, Logical>, scale: f64, rotation: f64, time: u32) {
        if let Some(pointer) = self.seat.get_pointer() {
            let event = GesturePinchUpdateEvent {
                time,
                delta,
                scale,
                rotation,
            };
            pointer.gesture_pinch_update(self, &event);
        }
    }

    pub fn on_pinch_end(&mut self, cancelled: bool, time: u32) {
        if let Some(pointer) = self.seat.get_pointer() {
            let serial = SERIAL_COUNTER.next_serial();
            let event = GesturePinchEndEvent {
                serial,
                time,
                cancelled,
            };
            pointer.gesture_pinch_end(self, &event);
        }
    }

    pub fn on_hold_begin(&mut self, fingers: u32, time: u32) {
        if let Some(pointer) = self.seat.get_pointer() {
            let serial = SERIAL_COUNTER.next_serial();
            pointer.gesture_hold_begin(self, &GestureHoldBeginEvent { serial, time, fingers });
        }
    }

    pub fn on_hold_end(&mut self, cancelled: bool, time: u32) {
        if let Some(pointer) = self.seat.get_pointer() {
            let serial = SERIAL_COUNTER.next_serial();
            let event = GestureHoldEndEvent {
                serial,
                time,
                cancelled,
            };
            pointer.gesture_hold_end(self, &event);
        }
    }
}
