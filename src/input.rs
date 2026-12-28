//! Keyboard and pointer routing between the shell and clients.

use std::time::{Duration, Instant};

use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, GestureBeginEvent, GestureEndEvent,
        GesturePinchUpdateEvent, GestureSwipeUpdateEvent, InputBackend, InputEvent, KeyState, KeyboardKeyEvent,
        PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
    },
    desktop::{WindowSurfaceType, layer_map_for_output},
    input::{
        keyboard::{FilterResult, Keycode, Keysym, KeysymHandle, ModifiersState},
        pointer::{AxisFrame, ButtonEvent, CursorIcon, MotionEvent},
    },
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel, wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER},
    wayland::{
        compositor::with_states,
        shell::{wlr_layer::Layer as WlrLayer, xdg::SurfaceCachedState},
    },
};

use crate::{
    backend::Backend,
    config::{CommandKey, DockHide, DockPosition, TitleAction},
    shell::{
        Action, Switch,
        dock::{Dock, DockItem},
        menubar::BarHit,
        mission::Mission,
        osd,
        settings::{Page, SettingsHit, Slider},
        switcher::Switcher,
    },
    state::App,
    theme::MENUBAR_H,
    window::{Edges, Light, Place, Resizing},
};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

/// Pointer interaction owned by the shell, from press to release.
pub enum Drag {
    Move {
        id: u64,
        start: (f64, f64),
        origin: Point<i32, Logical>,
        /// Where the window goes if it is released now.
        snap: Option<Place>,
    },
    Resize {
        id: u64,
        start: (f64, f64),
        edges: Edges,
    },
    DockIcon {
        key: String,
        start: (f64, f64),
        active: bool,
    },
    DockResize {
        start: (f64, f64),
        size: f64,
    },
    /// Shift and drag the separator to move the dock to another edge.
    DockMove,
    Slider(Slider),
    Settings {
        start: (f64, f64),
        origin: (f64, f64),
    },
    /// Button held after opening a menu, releasing on an item triggers it.
    Menu,
}

impl Drag {
    pub fn window(&self) -> Option<u64> {
        match self {
            Drag::Move { id, .. } | Drag::Resize { id, .. } => Some(*id),
            _ => None,
        }
    }
}

/// What is under the pointer.
pub enum Hit {
    Menu,
    Spotlight,
    /// A notification.
    Banner(u32),
    MenuBar(BarHit),
    Dock(Option<DockItem>),
    Settings,
    Mission(Option<u64>),
    /// A desktop at the top of Mission Control.
    Desk(usize),
    Titlebar(u64, Option<Light>),
    Edge(u64, Edges),
    Window(u64, WlSurface, Point<f64, Logical>),
    Layer(WlSurface, Point<f64, Logical>, bool),
    Desktop,
    /// The screen is locked and the lock screen has not shown up yet.
    Locked,
}

/// Outcome of a key press handled by the shell.
enum KeyAction {
    Run(Action),
    Type(char),
    Erase,
    Step(bool),
    Accept,
    Dismiss,
    Switch(bool),
    /// Another virtual terminal.
    Terminal(i32),
    Nothing,
}

impl App {
    pub fn process_input<I: InputBackend>(&mut self, event: InputEvent<I>) {
        self.note_input();
        match event {
            InputEvent::Keyboard { event } => {
                let time = Event::time_msec(&event);
                self.on_key(event.key_code(), event.state(), time);
            }
            InputEvent::PointerMotionAbsolute { event } => {
                let (w, h) = self.screen();
                let pos = event.position_transformed((w as i32, h as i32).into());
                self.on_motion((pos.x, pos.y), event.time_msec());
            }
            InputEvent::PointerButton { event } => {
                self.on_button(event.button_code(), event.state(), event.time_msec());
            }
            InputEvent::PointerAxis { event } => self.on_axis::<I>(event),
            InputEvent::PointerMotion { event } => {
                let (time, utime) = (event.time_msec(), event.time());
                self.on_relative_motion(event.delta(), event.delta_unaccel(), utime, time);
            }
            InputEvent::GestureSwipeBegin { event } => self.on_swipe_begin(event.fingers(), event.time_msec()),
            InputEvent::GestureSwipeUpdate { event } => {
                let delta = GestureSwipeUpdateEvent::delta(&event);
                self.on_swipe_update(delta, event.time_msec());
            }
            InputEvent::GestureSwipeEnd { event } => self.on_swipe_end(event.cancelled(), event.time_msec()),
            InputEvent::GesturePinchBegin { event } => self.on_pinch_begin(event.fingers(), event.time_msec()),
            InputEvent::GesturePinchUpdate { event } => {
                let delta = GesturePinchUpdateEvent::delta(&event);
                self.on_pinch_update(delta, event.scale(), event.rotation(), event.time_msec());
            }
            InputEvent::GesturePinchEnd { event } => self.on_pinch_end(event.cancelled(), event.time_msec()),
            InputEvent::GestureHoldBegin { event } => self.on_hold_begin(event.fingers(), event.time_msec()),
            InputEvent::GestureHoldEnd { event } => self.on_hold_end(event.cancelled(), event.time_msec()),
            _ => {}
        }
    }

    // Keyboard

    fn is_command(&self, mods: &ModifiersState) -> bool {
        match self.config.command() {
            CommandKey::Super => mods.logo,
            CommandKey::Alt => mods.alt,
        }
    }

    fn on_key(&mut self, code: Keycode, state: KeyState, time: u32) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let serial = SERIAL_COUNTER.next_serial();
        let action = keyboard.input::<KeyAction, _>(self, code, state, serial, time, |app, mods, handle| {
            app.filter_key(mods, handle, code.raw(), state)
        });
        if let Some(action) = action {
            self.run_key(action);
        }

        // Letting go of Command picks the app highlighted in the switcher.
        if self.shell.switcher.is_some() && !self.is_command(&keyboard.modifier_state()) {
            if let Some(key) = self.shell.switcher.take().and_then(|s| s.keys.get(s.selected).cloned()) {
                self.perform(Action::Open(key));
            }
        }
    }

    /// Key events stop once the host window loses focus, or once another
    /// terminal takes over. Release everything so no modifier stays stuck.
    pub fn release_keys(&mut self) {
        self.shell.switcher = None;
        self.held_key = None;
        self.swallowed_keys.clear();
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let time = self.start.elapsed().as_millis() as u32;
        for code in keyboard.pressed_keys() {
            let serial = SERIAL_COUNTER.next_serial();
            keyboard.input::<(), _>(self, code, KeyState::Released, serial, time, |_, _, _| {
                FilterResult::Forward
            });
        }
    }

    /// Volume and brightness keys keep going while they are held.
    pub fn repeat_held_key(&mut self) {
        let rate = self.config.keyboard.repeat_rate;
        let now = Instant::now();
        let Some((_, action, next)) = &mut self.held_key else {
            return;
        };
        if rate == 0 || now < *next {
            return;
        }
        // Sixteen steps only, the full keyboard rate would be too fast.
        *next = now + Duration::from_secs_f64(1.0 / rate.min(15) as f64);
        let action = action.clone();
        self.perform(action);
    }

    fn filter_key(
        &mut self,
        mods: &ModifiersState,
        handle: KeysymHandle<'_>,
        code: u32,
        state: KeyState,
    ) -> FilterResult<KeyAction> {
        if state == KeyState::Released {
            if self.held_key.as_ref().is_some_and(|(held, ..)| *held == code) {
                self.held_key = None;
            }
            return match self.swallowed_keys.iter().position(|k| *k == code) {
                Some(i) => {
                    self.swallowed_keys.swap_remove(i);
                    FilterResult::Intercept(KeyAction::Nothing)
                }
                None => FilterResult::Forward,
            };
        }
        let typed = handle.modified_sym();
        let sym = handle.raw_latin_sym_or_raw_current_sym().unwrap_or(typed);
        if typed.is_modifier_key() {
            return FilterResult::Forward;
        }
        match self.key_action(mods, sym, typed) {
            Some(action) => {
                if let KeyAction::Run(action @ (Action::Volume(_) | Action::Brightness(_))) = &action {
                    let delay = Duration::from_millis(self.config.keyboard.repeat_delay as u64);
                    self.held_key = Some((code, action.clone(), Instant::now() + delay));
                }
                self.swallowed_keys.push(code);
                FilterResult::Intercept(action)
            }
            None => FilterResult::Forward,
        }
    }

    fn key_action(&self, mods: &ModifiersState, sym: Keysym, typed: Keysym) -> Option<KeyAction> {
        let run = |action| Some(KeyAction::Run(action));
        let command = self.is_command(mods);
        let letter = sym.key_char().map(|c| c.to_ascii_lowercase());

        // XF86_Switch_VT_1 to 12, which is what Ctrl Alt F1 to F12 produce.
        const TERMINALS: std::ops::RangeInclusive<u32> = 0x1008_fe01..=0x1008_fe0c;
        if TERMINALS.contains(&typed.raw()) {
            return Some(KeyAction::Terminal((typed.raw() - TERMINALS.start() + 1) as i32));
        }
        match sym {
            Keysym::XF86_AudioRaiseVolume => return run(Action::Volume(osd::STEP)),
            Keysym::XF86_AudioLowerVolume => return run(Action::Volume(-osd::STEP)),
            Keysym::XF86_AudioMute => return run(Action::Toggle(Switch::Mute)),
            Keysym::XF86_MonBrightnessUp => return run(Action::Brightness(osd::STEP)),
            Keysym::XF86_MonBrightnessDown => return run(Action::Brightness(-osd::STEP)),
            _ => {}
        }
        if self.lock.is_some() {
            return None;
        }
        if mods.ctrl && mods.shift && sym == Keysym::BackSpace {
            return run(Action::Exit);
        }
        if sym == Keysym::Print {
            return run(Action::Screenshot { area: mods.shift });
        }
        if command && letter == Some(' ') {
            return run(Action::Spotlight);
        }
        if command && sym == Keysym::Tab {
            return Some(KeyAction::Switch(mods.shift));
        }
        if sym == Keysym::F3 || (mods.ctrl && !command && sym == Keysym::Up) {
            return run(Action::Mission);
        }

        // Panels take the whole keyboard while they are open.
        if self.shell.spotlight.is_some() {
            return Some(match sym {
                Keysym::Escape => KeyAction::Dismiss,
                Keysym::Return | Keysym::KP_Enter => KeyAction::Accept,
                Keysym::BackSpace => KeyAction::Erase,
                Keysym::Up => KeyAction::Step(false),
                Keysym::Down => KeyAction::Step(true),
                _ => match typed.key_char() {
                    Some(c) if !c.is_control() && !command && !mods.ctrl => KeyAction::Type(c),
                    _ => KeyAction::Nothing,
                },
            });
        }
        if sym == Keysym::Escape
            && (self.shell.menu.is_some() || self.shell.mission.open || self.shell.switcher.is_some())
        {
            return Some(KeyAction::Dismiss);
        }

        if !command {
            return None;
        }
        // Digits are typed with or without Shift depending on the layout.
        let digit = |c| letter == Some(c) || typed.key_char() == Some(c);
        if mods.shift && !mods.ctrl && (digit('3') || digit('4')) {
            return run(Action::Screenshot { area: digit('4') });
        }
        if mods.shift && letter == Some('d') {
            return run(Action::DockHide(match self.config.dock.hide {
                DockHide::Never => DockHide::Always,
                DockHide::Always | DockHide::Avoid => DockHide::Never,
            }));
        }
        if mods.ctrl && letter == Some('q') {
            return run(Action::Lock);
        }
        match sym {
            Keysym::Left if mods.ctrl => return run(Action::StepDesk(-1, mods.shift)),
            Keysym::Right if mods.ctrl => return run(Action::StepDesk(1, mods.shift)),
            _ => {}
        }

        let (id, key) = self.focused().map(|m| (m.id, m.key.clone()))?;
        if mods.shift && !mods.ctrl {
            match sym {
                Keysym::Left => return run(Action::Place(id, Place::Left)),
                Keysym::Right => return run(Action::Place(id, Place::Right)),
                Keysym::Up => return run(Action::Place(id, Place::Fill)),
                Keysym::Down => return run(Action::Restore(id)),
                _ => {}
            }
        }
        match letter? {
            'f' if mods.ctrl => run(Action::Fullscreen(id)),
            _ if mods.ctrl => None,
            'h' if mods.shift => run(Action::HideOthers(key)),
            _ if mods.shift => None,
            'q' => run(Action::QuitApp(key)),
            'w' => run(Action::Close(id)),
            'm' => run(Action::Minimize(id)),
            'h' => run(Action::HideApp(key)),
            // The key above Tab, on QWERTY and AZERTY layouts.
            '`' | '²' => run(Action::CycleWindows),
            _ => None,
        }
    }

    fn run_key(&mut self, action: KeyAction) {
        match action {
            KeyAction::Run(action) => self.perform(action),
            KeyAction::Type(c) => {
                if let Some(spotlight) = &mut self.shell.spotlight {
                    spotlight.edit(&self.apps, |q| q.push(c));
                }
            }
            KeyAction::Erase => {
                if let Some(spotlight) = &mut self.shell.spotlight {
                    spotlight.edit(&self.apps, |q| {
                        q.pop();
                    });
                }
            }
            KeyAction::Step(down) => {
                if let Some(spotlight) = &mut self.shell.spotlight {
                    spotlight.step(down);
                }
            }
            KeyAction::Accept => {
                if let Some(spotlight) = self.shell.spotlight.take() {
                    if let Some(key) = spotlight.results.get(spotlight.selected) {
                        self.perform(Action::Open(key.clone()));
                    }
                }
            }
            KeyAction::Dismiss => {
                self.shell.spotlight = None;
                self.shell.switcher = None;
                self.shell.menu = None;
                self.close_mission();
            }
            KeyAction::Switch(back) => self.step_switcher(back),
            KeyAction::Terminal(n) => {
                if let Backend::Tty(tty) = &mut self.backend {
                    tty.switch_terminal(n);
                }
            }
            KeyAction::Nothing => {}
        }
    }

    fn step_switcher(&mut self, back: bool) {
        if self.shell.switcher.is_none() {
            let mut keys: Vec<String> = Vec::new();
            for id in &self.recent {
                if let Some(m) = self.window(*id).filter(|m| m.mapped) {
                    if !keys.contains(&m.key) {
                        keys.push(m.key.clone());
                    }
                }
            }
            if keys.is_empty() {
                return;
            }
            self.shell.switcher = Some(Switcher::new(keys, self.config.scale));
        }
        if let Some(switcher) = &mut self.shell.switcher {
            switcher.step(back);
        }
    }

    // Hit testing

    pub fn hit(&self, pos: (f64, f64)) -> Hit {
        if let Some(lock) = &self.lock {
            return match lock.wl_surface() {
                Some(surface) => Hit::Layer(surface, (0.0, 0.0).into(), true),
                None => Hit::Locked,
            };
        }
        let screen = self.screen();
        if self.shell.menu.as_ref().is_some_and(|m| m.rect.contains(pos)) {
            return Hit::Menu;
        }
        if self.shell.spotlight.as_ref().is_some_and(|s| s.rect(screen).contains(pos)) {
            return Hit::Spotlight;
        }
        if let Some(id) = self.shell.banners.at(screen, pos) {
            return Hit::Banner(id);
        }
        if let Some(hit) = self.layer_hit(WlrLayer::Overlay, pos) {
            return hit;
        }
        if !self.fullscreen_active() {
            if pos.1 < MENUBAR_H as f64 {
                return Hit::MenuBar(self.shell.menubar.hit(pos));
            }
            let position = self.config.dock.position;
            if self.shell.dock.contains(position, pos) {
                return Hit::Dock(self.shell.dock.item_at(position, pos));
            }
        }
        if self.shell.mission.open {
            if let Some(desk) = Mission::desk_at(self.config.spaces, screen, pos) {
                return Hit::Desk(desk);
            }
            return Hit::Mission(self.shell.mission.window_at(pos));
        }
        if self.shell.settings.as_ref().is_some_and(|s| s.rect().contains(pos)) {
            return Hit::Settings;
        }
        if let Some(hit) = self.layer_hit(WlrLayer::Top, pos) {
            return hit;
        }
        if let Some(hit) = self.window_hit(pos) {
            return hit;
        }
        self.layer_hit(WlrLayer::Bottom, pos)
            .or_else(|| self.layer_hit(WlrLayer::Background, pos))
            .unwrap_or(Hit::Desktop)
    }

    /// True when the active window covers the whole screen.
    pub fn fullscreen_active(&self) -> bool {
        !self.shell.mission.visible() && self.focused().is_some_and(|m| m.fullscreen && m.visible())
    }

    fn window_hit(&self, pos: (f64, f64)) -> Option<Hit> {
        let point: Point<f64, Logical> = pos.into();
        for window in self.space.elements().rev() {
            let Some(m) = self.windows.iter().find(|m| m.window == *window) else {
                continue;
            };
            // Client surfaces are positioned from the top left of their shadow.
            let origin = (m.loc - window.geometry().loc).to_f64();
            let under = |kind| {
                window
                    .surface_under(point - origin, kind)
                    .map(|(surface, loc)| Hit::Window(m.id, surface, loc.to_f64() + origin))
            };
            // Popups come first, they may stick out of the frame. Without
            // TOPLEVEL the window itself is not searched.
            if let Some(hit) = under(WindowSurfaceType::POPUP | WindowSurfaceType::SUBSURFACE) {
                return Some(hit);
            }
            let frame = m.frame();
            if frame.contains(pos) {
                if pos.1 < frame.y + m.titlebar_height() as f64 {
                    return Some(Hit::Titlebar(m.id, m.light_at(pos)));
                }
                return under(WindowSurfaceType::TOPLEVEL | WindowSurfaceType::SUBSURFACE);
            }
            if let Some(edges) = m.edges_at(pos) {
                return Some(Hit::Edge(m.id, edges));
            }
        }
        None
    }

    fn layer_hit(&self, kind: WlrLayer, pos: (f64, f64)) -> Option<Hit> {
        let map = layer_map_for_output(&self.output);
        let point: Point<f64, Logical> = pos.into();
        let layer = map.layer_under(kind, point)?;
        let origin = map.layer_geometry(layer)?.loc.to_f64();
        let (surface, loc) = layer.surface_under(point - origin, WindowSurfaceType::ALL)?;
        Some(Hit::Layer(surface, loc.to_f64() + origin, layer.can_receive_keyboard_focus()))
    }

    // Pointer

    pub fn on_motion(&mut self, pos: (f64, f64), time: u32) {
        self.pointer = pos;
        self.drag_motion(pos);

        if let Some(menu) = &mut self.shell.menu {
            menu.motion(pos);
        }
        let hit = self.hit(pos);

        // Slide from one menu bar title to the next while a menu is open.
        let open_title = self.shell.menu.as_ref().and_then(|m| m.title);
        if let (Some(open), Hit::MenuBar(BarHit::Title(title))) = (open_title, &hit) {
            if open != *title {
                self.open_title_menu(*title);
            }
        }
        let screen = self.screen();
        if let Some(spotlight) = &mut self.shell.spotlight {
            if let Some(row) = spotlight.row_at(screen, pos) {
                spotlight.selected = row;
            }
        }
        self.shell.mission.hovered = match &hit {
            Hit::Mission(id) => *id,
            _ => None,
        };
        let titlebar = match &hit {
            Hit::Titlebar(id, _) => Some(*id),
            _ => None,
        };
        for m in &mut self.windows {
            m.lights_hovered = titlebar == Some(m.id) && m.lights_area().contains(pos);
        }

        let (focus, cursor) = if let Some(drag) = &self.drag {
            (None, Some(drag_cursor(drag, self.config.dock.position)))
        } else {
            match hit {
                Hit::Window(_, surface, loc) | Hit::Layer(surface, loc, _) => (Some((surface, loc)), None),
                Hit::Edge(_, edges) => (None, Some(edge_cursor(edges))),
                Hit::Dock(Some(DockItem::Separator)) => (None, Some(separator_cursor(self.config.dock.position))),
                _ => (None, Some(CursorIcon::Default)),
            }
        };
        self.shell_cursor = cursor;
        self.pointer_focus = focus.clone();

        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        pointer.motion(
            self,
            focus,
            &MotionEvent {
                location: pos.into(),
                serial: SERIAL_COUNTER.next_serial(),
                time,
            },
        );
        pointer.frame(self);
        self.apply_constraint();
    }

    /// Swap left and right when asked. A release always matches its press, even
    /// if the setting changed in between.
    fn map_button(&mut self, button: u32, state: ButtonState) -> u32 {
        if state == ButtonState::Released {
            let pressed = self.pressed_buttons.iter().position(|(raw, _)| *raw == button);
            return pressed.map_or(button, |i| self.pressed_buttons.swap_remove(i).1);
        }
        let mapped = match button {
            BTN_LEFT if self.config.mouse.swap_buttons => BTN_RIGHT,
            BTN_RIGHT if self.config.mouse.swap_buttons => BTN_LEFT,
            other => other,
        };
        self.pressed_buttons.push((button, mapped));
        mapped
    }

    fn on_button(&mut self, button: u32, state: ButtonState, time: u32) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let button = self.map_button(button, state);
        let forward = match state {
            // A client popup or drag and drop owns the pointer.
            ButtonState::Pressed if pointer.is_grabbed() => true,
            ButtonState::Pressed => {
                let forward = self.press(button);
                if !forward {
                    self.swallowed_buttons.push(button);
                }
                forward
            }
            ButtonState::Released => {
                if button == BTN_LEFT {
                    self.release();
                }
                match self.swallowed_buttons.iter().position(|b| *b == button) {
                    Some(i) => {
                        self.swallowed_buttons.swap_remove(i);
                        false
                    }
                    None => true,
                }
            }
        };
        if forward {
            pointer.button(
                self,
                &ButtonEvent {
                    button,
                    state,
                    serial: SERIAL_COUNTER.next_serial(),
                    time,
                },
            );
            pointer.frame(self);
        }
        // Refresh hover state and pointer focus after windows moved around.
        if !pointer.is_grabbed() {
            self.on_motion(self.pointer, time);
        }
    }

    /// Handle a press. Returns true when the client under the pointer gets it.
    fn press(&mut self, button: u32) -> bool {
        let pos = self.pointer;
        let hit = self.hit(pos);
        let left = button == BTN_LEFT;

        if let Some(menu) = &self.shell.menu {
            let was_open = menu.title;
            if matches!(hit, Hit::Menu) {
                self.trigger_menu();
                return false;
            }
            self.shell.menu = None;
            // Clicking the title of the open menu just closes it.
            let same_title = matches!(&hit, Hit::MenuBar(BarHit::Title(t)) if was_open == Some(*t));
            if same_title || !matches!(hit, Hit::MenuBar(_) | Hit::Dock(_)) {
                return false;
            }
        }
        if self.shell.spotlight.is_some() && !matches!(hit, Hit::Spotlight) {
            self.shell.spotlight = None;
        }

        match hit {
            Hit::Menu | Hit::Locked => {}
            Hit::Banner(id) => self.click_banner(id),
            Hit::Desk(desk) => self.show_desk(desk, None),
            Hit::Spotlight => {
                let screen = self.screen();
                let row = self.shell.spotlight.as_ref().and_then(|s| s.row_at(screen, pos));
                if row.is_some() {
                    self.run_key(KeyAction::Accept);
                }
            }
            Hit::MenuBar(BarHit::Title(title)) => {
                self.open_title_menu(title);
                self.drag = Some(Drag::Menu);
            }
            Hit::MenuBar(BarHit::Spotlight) => self.perform(Action::Spotlight),
            Hit::MenuBar(BarHit::Wifi) => self.open_settings(Page::Wifi),
            Hit::MenuBar(BarHit::Empty) => {}
            Hit::Dock(item) => self.press_dock(item, button),
            Hit::Settings if left => self.press_settings(pos),
            Hit::Settings => {}
            Hit::Mission(id) => {
                self.close_mission();
                if let Some(id) = id {
                    self.focus_window(Some(id));
                }
            }
            Hit::Titlebar(id, light) if left => self.press_titlebar(id, light),
            Hit::Titlebar(..) => {}
            Hit::Edge(id, edges) => {
                self.focus_window(Some(id));
                if left {
                    self.start_resize(id, edges);
                }
            }
            Hit::Window(id, ..) => {
                if self.focus != Some(id) {
                    self.focus_window(Some(id));
                }
                // Ctrl and Command drag a window from anywhere.
                let mods = self.seat.get_keyboard().map(|k| k.modifier_state()).unwrap_or_default();
                if left && mods.ctrl && self.is_command(&mods) {
                    self.start_move(id);
                    return false;
                }
                return true;
            }
            Hit::Layer(surface, _, wants_keyboard) => {
                if wants_keyboard {
                    if let Some(keyboard) = self.seat.get_keyboard() {
                        keyboard.set_focus(self, Some(surface), SERIAL_COUNTER.next_serial());
                    }
                }
                return true;
            }
            Hit::Desktop => self.focus_window(None),
        }
        false
    }

    fn press_titlebar(&mut self, id: u64, light: Option<Light>) {
        if let Some(light) = light {
            self.perform(match light {
                Light::Close => Action::Close(id),
                Light::Minimize => Action::Minimize(id),
                Light::Zoom => Action::Zoom(id),
            });
            return;
        }
        self.focus_window(Some(id));
        let longest = Duration::from_millis(self.config.mouse.double_click as u64);
        let double = self
            .last_title_click
            .take()
            .is_some_and(|(last, at)| last == id && at.elapsed() < longest);
        if double {
            match self.config.dock.title_double_click {
                TitleAction::Zoom => self.perform(Action::Zoom(id)),
                TitleAction::Minimize => self.perform(Action::Minimize(id)),
                TitleAction::Nothing => {}
            }
        } else {
            self.last_title_click = Some((id, Instant::now()));
            self.start_move(id);
        }
    }

    fn press_dock(&mut self, item: Option<DockItem>, button: u32) {
        if button == BTN_RIGHT {
            self.open_dock_menu(item);
            self.drag = None;
            return;
        }
        if button != BTN_LEFT {
            return;
        }
        let start = self.pointer;
        match item {
            Some(DockItem::App(key)) => {
                self.drag = Some(Drag::DockIcon {
                    key,
                    start,
                    active: false,
                });
            }
            Some(DockItem::Window(id)) => self.perform(Action::Focus(id)),
            Some(DockItem::Trash) => self.perform(Action::OpenTrash),
            Some(DockItem::Separator) => {
                let shift = self.seat.get_keyboard().is_some_and(|k| k.modifier_state().shift);
                self.drag = Some(if shift {
                    Drag::DockMove
                } else {
                    Drag::DockResize {
                        start,
                        size: self.config.dock.size,
                    }
                });
            }
            None => {}
        }
    }

    fn press_settings(&mut self, pos: (f64, f64)) {
        let hit = self.with_settings(|settings, view| (settings.hit(view, pos), settings.pos));
        let Some((hit, origin)) = hit else {
            return;
        };
        match hit {
            SettingsHit::Close => self.shell.settings = None,
            SettingsHit::Page(page) => self.open_settings(page),
            SettingsHit::Action(action) => self.perform(action),
            SettingsHit::Popup(popup, corner) => self.open_settings_popup(popup, corner),
            SettingsHit::Slider(slider) => {
                self.drag = Some(Drag::Slider(slider));
                self.drag_motion(pos);
            }
            SettingsHit::Drag => {
                self.drag = Some(Drag::Settings { start: pos, origin });
            }
        }
    }

    fn trigger_menu(&mut self) {
        let action = self.shell.menu.as_ref().and_then(|m| m.hovered_action());
        if let Some(action) = action {
            self.shell.menu = None;
            self.perform(action);
        }
    }

    pub fn start_move(&mut self, id: u64) {
        if let Some(m) = self.window(id).filter(|m| !m.fullscreen) {
            let origin = m.loc;
            self.drag = Some(Drag::Move {
                id,
                start: self.pointer,
                origin,
                snap: None,
            });
        }
    }

    pub fn start_resize(&mut self, id: u64, edges: Edges) {
        let start = self.pointer;
        let Some(m) = self.windows.iter_mut().find(|m| m.id == id) else {
            return;
        };
        if m.maximized() || m.fullscreen {
            return;
        }
        // Half a screen no more.
        m.place = None;
        m.restore = None;
        m.resizing = Some(Resizing {
            edges,
            start: m.client_rect(),
            finished: false,
        });
        self.drag = Some(Drag::Resize { id, start, edges });
    }

    fn drag_motion(&mut self, pos: (f64, f64)) {
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        match &mut drag {
            Drag::Move {
                id,
                start,
                origin,
                snap,
            } => {
                let moved = (pos.0 - start.0).hypot(pos.1 - start.1) >= 5.0;
                *snap = self.snap_at(pos).filter(|_| moved);
                self.drag_window(*id, start, origin, pos);
            }
            Drag::Resize { id, start, edges } => {
                self.resize_window(*id, *edges, (pos.0 - start.0, pos.1 - start.1));
            }
            Drag::DockIcon { key, start, active } => {
                if !*active && (pos.0 - start.0).hypot(pos.1 - start.1) > 6.0 {
                    *active = true;
                }
                if *active {
                    self.drag_dock_icon(key, pos);
                }
            }
            Drag::DockResize { start, size } => {
                let delta = match self.config.dock.position {
                    DockPosition::Bottom => start.1 - pos.1,
                    DockPosition::Left => pos.0 - start.0,
                    DockPosition::Right => start.0 - pos.0,
                };
                self.config.dock.size = (*size + delta).clamp(32.0, 96.0).round();
            }
            Drag::DockMove => {
                let (w, h) = self.screen();
                let edges = [
                    (h - pos.1, DockPosition::Bottom),
                    (pos.0, DockPosition::Left),
                    (w - pos.0, DockPosition::Right),
                ];
                if let Some((_, nearest)) = edges.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)) {
                    self.config.dock.position = nearest;
                }
            }
            Drag::Slider(slider) => {
                let value = self
                    .with_settings(|settings, view| settings.slider_value(view, *slider, pos.0))
                    .flatten();
                if let Some(request) = value.and_then(|value| slider.set(&mut self.config, value)) {
                    self.system.request(request);
                }
            }
            Drag::Settings { start, origin } => {
                let (w, h) = self.screen();
                if let Some(settings) = &mut self.shell.settings {
                    let x = (origin.0 + pos.0 - start.0).clamp(-400.0, w - 100.0);
                    let y = (origin.1 + pos.1 - start.1).clamp(MENUBAR_H as f64, h - 60.0);
                    settings.pos = (x.round(), y.round());
                }
            }
            Drag::Menu => {}
        }
        self.drag = Some(drag);
    }

    fn drag_window(&mut self, id: u64, start: &mut (f64, f64), origin: &mut Point<i32, Logical>, pos: (f64, f64)) {
        let Some(i) = self.index_of(id) else {
            return;
        };
        if self.windows[i].place.is_some() {
            // Pull the window out of its place, under the cursor.
            if (pos.0 - start.0).hypot(pos.1 - start.1) < 5.0 {
                return;
            }
            let m = &mut self.windows[i];
            let old = m.client_rect();
            let size = m.restore.take().map_or(old.size, |r| r.size);
            let ratio = (pos.0 - old.loc.x as f64) / old.size.w.max(1) as f64;
            m.place = None;
            let loc: Point<i32, Logical> = ((pos.0 - size.w as f64 * ratio).round() as i32, old.loc.y).into();
            self.configure(i, loc, size);
            *start = pos;
            *origin = loc;
        }
        let (w, h) = self.screen();
        let m = &mut self.windows[i];
        let min_y = MENUBAR_H + m.titlebar_height();
        let x = origin.x + (pos.0 - start.0).round() as i32;
        let y = origin.y + (pos.1 - start.1).round() as i32;
        m.loc = (x.clamp(60 - m.size().w, (w as i32 - 60).max(61 - m.size().w)), y.clamp(min_y, (h as i32 - 20).max(min_y))).into();
        m.anim = None;
        self.sync_space(i);
    }

    fn resize_window(&mut self, id: u64, edges: Edges, (dx, dy): (f64, f64)) {
        let Some(m) = self.window(id) else {
            return;
        };
        let (Some(resizing), Some(toplevel)) = (m.resizing, m.toplevel()) else {
            return;
        };
        let (min, max) = with_states(toplevel.wl_surface(), |states| {
            let mut guard = states.cached_state.get::<SurfaceCachedState>();
            let data = guard.current();
            (data.min_size, data.max_size)
        });
        let resize = |size: i32, low: bool, high: bool, delta: f64, min: i32, max: i32| {
            let delta = delta.round() as i32;
            let wanted = size + if low { -delta } else if high { delta } else { 0 };
            let max = if max == 0 { i32::MAX } else { max };
            wanted.min(max).max(min.max(80))
        };
        let start = resizing.start.size;
        let size = (
            resize(start.w, edges.left, edges.right, dx, min.w, max.w),
            resize(start.h, edges.top, edges.bottom, dy, min.h, max.h),
        );
        toplevel.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Resizing);
            state.size = Some(size.into());
        });
        toplevel.send_pending_configure();
    }

    /// Reorder the pinned apps live, or take the icon out when far away.
    fn drag_dock_icon(&mut self, key: &str, pos: (f64, f64)) {
        let position = self.config.dock.position;
        let bar = self.shell.dock.bar;
        let depth = Dock::depth(position, pos, self.screen());
        let near = depth < bar.w.min(bar.h) + 60.0;

        let along = Dock::along(position, pos);
        let index = self
            .config
            .dock
            .pinned
            .iter()
            .filter(|k| *k != key)
            .filter_map(|k| self.shell.dock.slot(&DockItem::App(k.clone())))
            .filter(|slot| Dock::along(position, slot.center()) < along)
            .count();

        let pinned = &mut self.config.dock.pinned;
        pinned.retain(|k| k != key);
        if near {
            pinned.insert(index.min(pinned.len()), key.to_string());
        }
        self.shell.dock.dragged = Some(key.to_string());
    }

    fn release(&mut self) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        match drag {
            Drag::Resize { id, .. } => {
                let Some(m) = self.windows.iter_mut().find(|m| m.id == id) else {
                    return;
                };
                if let Some(resizing) = &mut m.resizing {
                    resizing.finished = true;
                }
                if let Some(toplevel) = m.toplevel() {
                    toplevel.with_pending_state(|state| {
                        state.states.unset(xdg_toplevel::State::Resizing);
                    });
                    toplevel.send_pending_configure();
                }
            }
            Drag::DockIcon { key, active, .. } => {
                self.shell.dock.dragged = None;
                if active {
                    self.config.save();
                } else {
                    self.perform(Action::Open(key));
                }
            }
            Drag::DockResize { .. } | Drag::DockMove => self.settings_changed(),
            Drag::Slider(slider) => {
                if matches!(slider, Slider::RepeatRate | Slider::RepeatDelay) {
                    self.apply_repeat();
                }
                self.settings_changed();
            }
            Drag::Menu => {
                if matches!(self.hit(self.pointer), Hit::Menu) {
                    self.trigger_menu();
                }
            }
            Drag::Move {
                id,
                origin,
                snap: Some(place),
                ..
            } => {
                self.place_window(id, place);
                // Go back to where the drag started, not to the screen edge.
                if let Some(m) = self.windows.iter_mut().find(|m| m.id == id) {
                    m.restore = m.restore.map(|r| Rectangle::new(origin, r.size));
                }
            }
            Drag::Move { .. } | Drag::Settings { .. } => {}
        }
    }

    fn on_axis<I: InputBackend>(&mut self, event: I::PointerAxisEvent) {
        let source = event.source();
        let (natural, speed) = if source == AxisSource::Finger {
            (self.config.trackpad.natural_scroll, self.config.trackpad.scroll_speed)
        } else {
            (self.config.mouse.natural_scroll, self.config.mouse.scroll_speed)
        };
        let factor = if natural { -speed } else { speed };
        let mut frame = AxisFrame::new(event.time_msec()).source(source);
        for axis in [Axis::Horizontal, Axis::Vertical] {
            let steps = event.amount_v120(axis).map(|v| v * factor);
            let amount = event
                .amount(axis)
                .map(|v| v * factor)
                .unwrap_or_else(|| steps.unwrap_or(0.0) * 15.0 / 120.0);
            if amount != 0.0 {
                frame = frame.value(axis, amount);
                if let Some(steps) = steps {
                    frame = frame.v120(axis, steps as i32);
                }
            }
            if source == AxisSource::Finger && event.amount(axis) == Some(0.0) {
                frame = frame.stop(axis);
            }
        }
        if let Some(pointer) = self.seat.get_pointer() {
            pointer.axis(self, frame);
            pointer.frame(self);
        }
    }
}

fn separator_cursor(position: DockPosition) -> CursorIcon {
    match position {
        DockPosition::Bottom => CursorIcon::NsResize,
        _ => CursorIcon::EwResize,
    }
}

fn edge_cursor(e: Edges) -> CursorIcon {
    match (e.left, e.right, e.top, e.bottom) {
        (true, _, true, _) | (_, true, _, true) => CursorIcon::NwseResize,
        (true, _, _, true) | (_, true, true, _) => CursorIcon::NeswResize,
        (true, ..) | (_, true, ..) => CursorIcon::EwResize,
        _ => CursorIcon::NsResize,
    }
}

fn drag_cursor(drag: &Drag, position: DockPosition) -> CursorIcon {
    match drag {
        Drag::Resize { edges, .. } => edge_cursor(*edges),
        Drag::DockResize { .. } => separator_cursor(position),
        Drag::DockMove => CursorIcon::Grabbing,
        Drag::DockIcon { active: true, .. } => CursorIcon::Grabbing,
        _ => CursorIcon::Default,
    }
}
