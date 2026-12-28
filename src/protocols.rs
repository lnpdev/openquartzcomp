//! Protocols beyond windows and input: lock screen, idle, activation,
//! clipboard managers, pointer constraints.

use std::time::Duration;

use smithay::{
    delegate_data_control, delegate_ext_data_control, delegate_idle_inhibit, delegate_idle_notify,
    delegate_pointer_constraints, delegate_pointer_gestures, delegate_relative_pointer, delegate_session_lock,
    delegate_single_pixel_buffer, delegate_xdg_activation, delegate_xdg_foreign,
    input::pointer::PointerHandle,
    reexports::wayland_server::protocol::{wl_output::WlOutput, wl_surface::WlSurface},
    utils::{Logical, Point, SERIAL_COUNTER},
    wayland::{
        idle_inhibit::IdleInhibitHandler,
        idle_notify::{IdleNotifierHandler, IdleNotifierState},
        pointer_constraints::{PointerConstraintsHandler, with_pointer_constraint},
        selection::{ext_data_control, wlr_data_control},
        session_lock::{LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker},
        xdg_activation::{XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData},
        xdg_foreign::{XdgForeignHandler, XdgForeignState},
    },
};

use crate::{session::Lock, shell::Action, state::App};

/// An app has this long to show its window after a click asked for it.
const ACTIVATION: Duration = Duration::from_secs(10);

// Lock screen

impl SessionLockHandler for App {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.session_lock_state
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        // Dropping the confirmation refuses a second lock screen. One may
        // still replace a lock screen that crashed.
        if self.lock.as_ref().is_some_and(|lock| lock.wl_surface().is_some()) {
            return;
        }
        self.lock = Some(Lock {
            pending: Some(confirmation),
            surface: None,
        });
        self.shell.menu = None;
        self.shell.spotlight = None;
        self.shell.switcher = None;
        self.close_mission();
        self.drag = None;
        self.swipe = None;
        self.held_key = None;

        // Take input away from popups and from drag and drop.
        let time = self.start.elapsed().as_millis() as u32;
        if let Some(pointer) = self.seat.get_pointer() {
            pointer.unset_grab(self, SERIAL_COUNTER.next_serial(), time);
        }
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.unset_grab(self);
        }
        self.sync_keyboard_focus();
        self.on_motion(self.pointer, time);
        self.full_redraw = 4;
    }

    fn unlock(&mut self) {
        self.lock = None;
        self.sync_keyboard_focus();
        let time = self.start.elapsed().as_millis() as u32;
        self.on_motion(self.pointer, time);
        self.full_redraw = 4;
    }

    fn new_surface(&mut self, surface: LockSurface, _output: WlOutput) {
        let Some(lock) = &mut self.lock else {
            return;
        };
        lock.surface = Some(surface);
        self.configure_lock();
        self.sync_keyboard_focus();
    }
}

// Idle

impl IdleNotifierHandler for App {
    fn idle_notifier_state(&mut self) -> &mut IdleNotifierState<Self> {
        &mut self.idle_notifier_state
    }
}

impl IdleInhibitHandler for App {
    fn inhibit(&mut self, surface: WlSurface) {
        self.inhibitors.push(surface);
    }

    fn uninhibit(&mut self, surface: WlSurface) {
        self.inhibitors.retain(|s| *s != surface);
    }
}

// Activation

impl XdgActivationHandler for App {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.activation_state
    }

    fn request_activation(&mut self, _token: XdgActivationToken, data: XdgActivationTokenData, surface: WlSurface) {
        let Some(m) = self.window_index(&surface).map(|i| &self.windows[i]) else {
            return;
        };
        let (id, key) = (m.id, m.key.clone());
        // Only a request that comes from user input may take the focus. The
        // others get a bouncing icon.
        if data.serial.is_some() && data.timestamp.elapsed() < ACTIVATION {
            self.perform(Action::Focus(id));
        } else if self.focus != Some(id) {
            self.shell.dock.bouncing.insert(key, std::time::Instant::now());
        }
    }
}

// Clipboard managers

impl wlr_data_control::DataControlHandler for App {
    fn data_control_state(&self) -> &wlr_data_control::DataControlState {
        &self.data_control_state
    }
}

impl ext_data_control::DataControlHandler for App {
    fn data_control_state(&self) -> &ext_data_control::DataControlState {
        &self.ext_data_control_state
    }
}

// Games and drawing apps

impl PointerConstraintsHandler for App {
    fn new_constraint(&mut self, _surface: &WlSurface, _pointer: &PointerHandle<Self>) {
        self.apply_constraint();
    }

    fn cursor_position_hint(
        &mut self,
        surface: &WlSurface,
        pointer: &PointerHandle<Self>,
        location: Point<f64, Logical>,
    ) {
        let active = with_pointer_constraint(surface, pointer, |constraint| constraint.is_some_and(|c| c.is_active()));
        let origin = self.pointer_focus.as_ref().filter(|(focus, _)| focus == surface).map(|(_, at)| *at);
        if let Some(origin) = origin.filter(|_| active) {
            let at = origin + location;
            let (w, h) = self.screen();
            self.pointer = (at.x.clamp(0.0, w - 1.0), at.y.clamp(0.0, h - 1.0));
            pointer.set_location(self.pointer.into());
        }
    }
}

impl XdgForeignHandler for App {
    fn xdg_foreign_state(&mut self) -> &mut XdgForeignState {
        &mut self.xdg_foreign_state
    }
}

delegate_session_lock!(App);
delegate_idle_notify!(App);
delegate_idle_inhibit!(App);
delegate_xdg_activation!(App);
delegate_data_control!(App);
delegate_ext_data_control!(App);
delegate_pointer_constraints!(App);
delegate_relative_pointer!(App);
delegate_pointer_gestures!(App);
delegate_single_pixel_buffer!(App);
delegate_xdg_foreign!(App);
