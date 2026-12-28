//! Compositor state and window management operations.

use std::{
    ffi::OsString,
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

use smithay::{
    backend::{
        egl::EGLDevice,
        renderer::{ImportDma, ImportMemWl, damage::OutputDamageTracker},
    },
    desktop::{PopupManager, Space, Window, layer_map_for_output},
    input::{
        Seat, SeatState,
        keyboard::XkbConfig,
        pointer::{CursorIcon, CursorImageStatus},
    },
    output::{Mode as OutputMode, Output, Scale as OutputScale},
    reexports::{
        calloop::{EventLoop, Interest, LoopSignal, Mode, PostAction, generic::Generic},
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration_manager::Mode as KdeMode,
        wayland_server::{Display, DisplayHandle, protocol::wl_surface::WlSurface},
    },
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER, Size},
    wayland::{
        compositor::CompositorState,
        cursor_shape::CursorShapeManagerState,
        dmabuf::{DmabufFeedbackBuilder, DmabufState},
        idle_inhibit::IdleInhibitManagerState,
        idle_notify::IdleNotifierState,
        output::OutputManagerState,
        pointer_constraints::PointerConstraintsState,
        pointer_gestures::PointerGesturesState,
        relative_pointer::RelativePointerManagerState,
        selection::{
            data_device::DataDeviceState, ext_data_control, primary_selection::PrimarySelectionState, wlr_data_control,
        },
        session_lock::SessionLockManagerState,
        shell::{
            kde::decoration::KdeDecorationState,
            wlr_layer::WlrLayerShellState,
            xdg::{XdgShellState, decoration::XdgDecorationState},
        },
        shm::ShmState,
        single_pixel_buffer::SinglePixelBufferState,
        socket::ListeningSocketSource,
        viewporter::ViewporterState,
        xdg_activation::XdgActivationState,
        xdg_foreign::XdgForeignState,
    },
};

use crate::{
    apps::{Apps, Icons, SETTINGS},
    backend::Backend,
    bus::Bus,
    canvas::Fonts,
    config::{Config, DockHide, DockPosition, KeyboardConfig},
    cursor::Cursors,
    geom::RectF,
    handlers::ClientState,
    input::Drag,
    screencopy::{self, Capture},
    session::Lock,
    shaders::Shaders,
    shell::{
        Action, Power, Shell, Switch,
        dock::{Dock, DockItem},
        mission::Mission,
        osd::{Level, STEP},
        settings::{Page, Settings, View},
        spotlight::Spotlight,
    },
    spaces::Slide,
    system::{Machine, Request, System},
    theme::{MENUBAR_H, Theme},
    window::{Anim, Managed},
};

fn xkb_config(keyboard: &KeyboardConfig) -> XkbConfig<'_> {
    XkbConfig {
        layout: &keyboard.layout,
        variant: &keyboard.variant,
        options: keyboard.caps_lock.option(),
        ..XkbConfig::default()
    }
}

/// Next level on the sixteen step scale of the media keys.
fn step(level: f64, delta: f64) -> f64 {
    (((level + delta) / STEP).round() * STEP).clamp(0.0, 1.0)
}

pub struct App {
    pub start: Instant,
    pub last_tick: Instant,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,
    pub loop_signal: LoopSignal,

    pub backend: Backend,
    pub damage: OutputDamageTracker,
    pub full_redraw: u8,
    pub shaders: Shaders,
    pub output: Output,

    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub layer_shell_state: WlrLayerShellState,
    pub kde_decoration_state: KdeDecorationState,
    pub shm_state: ShmState,
    pub dmabuf_state: DmabufState,
    pub seat_state: SeatState<App>,
    pub data_device_state: DataDeviceState,
    pub primary_selection_state: PrimarySelectionState,
    pub data_control_state: wlr_data_control::DataControlState,
    pub ext_data_control_state: ext_data_control::DataControlState,
    pub session_lock_state: SessionLockManagerState,
    pub idle_notifier_state: IdleNotifierState<App>,
    pub activation_state: XdgActivationState,
    pub xdg_foreign_state: XdgForeignState,
    pub popups: PopupManager,

    pub seat: Seat<App>,
    /// Pointer position in logical coordinates.
    pub pointer: (f64, f64),
    /// Surface under the pointer and its position on screen.
    pub pointer_focus: Option<(WlSurface, Point<f64, Logical>)>,
    /// Distance covered by a three finger swipe.
    pub swipe: Option<(f64, f64)>,
    pub cursors: Cursors,
    pub cursor_status: CursorImageStatus,
    /// Cursor wanted by the shell, wins over the client one.
    pub shell_cursor: Option<CursorIcon>,
    pub applied_cursor: Option<Option<CursorIcon>>,
    pub dnd_icon: Option<WlSurface>,

    pub config: Config,
    pub fonts: Fonts,
    pub apps: Apps,
    pub icons: Icons,
    pub shell: Shell,
    pub system: System,
    pub machine: Machine,
    pub bus: Bus,
    /// X11 display of our own XWayland, when there is one.
    pub x_display: Option<String>,

    pub lock: Option<Lock>,
    /// Surfaces that keep the screen on, while they are visible.
    pub inhibitors: Vec<WlSurface>,
    pub last_input: Instant,
    /// The screen was already locked for the current idle period.
    pub idle_locked: bool,
    /// Screen captures waiting for the next frame.
    pub captures: Vec<Capture>,

    /// Current desktop.
    pub desk: usize,
    /// Set while the screen moves to it.
    pub slide: Option<Slide>,
    /// Visible windows and their stacking order.
    pub space: Space<Window>,
    /// Every window, oldest first.
    pub windows: Vec<Managed>,
    pub next_id: u64,
    pub focus: Option<u64>,
    /// Window ids, most recently focused first.
    pub recent: Vec<u64>,
    pub layer_focus: Option<WlSurface>,

    pub drag: Option<Drag>,
    /// Keys and buttons whose release must not reach clients.
    pub swallowed_keys: Vec<u32>,
    pub swallowed_buttons: Vec<u32>,
    /// Buttons currently down, as sent by the host and after swapping.
    pub pressed_buttons: Vec<(u32, u32)>,
    /// Media key being held: key code, action and time of the next repeat.
    pub held_key: Option<(u32, Action, Instant)>,
    pub last_title_click: Option<(u64, Instant)>,
}

impl App {
    pub fn new(
        event_loop: &mut EventLoop<'static, App>,
        display: Display<App>,
        mut backend: Backend,
        output: Output,
        mut config: Config,
        first_run: bool,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let dh = display.handle();

        let mut dmabuf_state = DmabufState::new();
        let formats = backend.renderer().dmabuf_formats();
        let node = EGLDevice::device_for_display(backend.renderer().egl_context().display())
            .ok()
            .and_then(|device| device.try_get_render_node().ok().flatten());
        let feedback = node.and_then(|node| DmabufFeedbackBuilder::new(node.dev_id(), formats.clone()).build().ok());
        match feedback {
            Some(feedback) => {
                dmabuf_state.create_global_with_default_feedback::<App>(&dh, &feedback);
            }
            None => {
                tracing::warn!("no render node found, clients may fall back to software rendering");
                dmabuf_state.create_global::<App>(&dh, formats);
            }
        }

        let mut shm_state = ShmState::new::<App>(&dh, vec![]);
        shm_state.update_formats(backend.renderer().shm_formats());

        // These globals live as long as the display, their state is not needed.
        XdgDecorationState::new::<App>(&dh);
        CursorShapeManagerState::new::<App>(&dh);
        ViewporterState::new::<App>(&dh);
        OutputManagerState::new_with_xdg_output::<App>(&dh);
        IdleInhibitManagerState::new::<App>(&dh);
        PointerConstraintsState::new::<App>(&dh);
        PointerGesturesState::new::<App>(&dh);
        RelativePointerManagerState::new::<App>(&dh);
        SinglePixelBufferState::new::<App>(&dh);
        screencopy::create_global(&dh);

        let primary_selection_state = PrimarySelectionState::new::<App>(&dh);
        let data_control_state =
            wlr_data_control::DataControlState::new::<App, _>(&dh, Some(&primary_selection_state), |_| true);
        let ext_data_control_state =
            ext_data_control::DataControlState::new::<App, _>(&dh, Some(&primary_selection_state), |_| true);

        let mut seat_state = SeatState::new();
        let mut seat = seat_state.new_wl_seat(&dh, "seat0");
        let (delay, rate) = (config.keyboard.repeat_delay, config.keyboard.repeat_rate);
        if seat.add_keyboard(xkb_config(&config.keyboard), delay, rate).is_err() {
            tracing::error!("invalid keyboard layout in the config, using the system default");
            seat.add_keyboard(XkbConfig::default(), delay, rate)?;
        }
        seat.add_pointer();

        let shaders = Shaders::compile(backend.renderer())?;
        let fonts = Fonts::load(&config.font);
        let apps = Apps::load();
        let icons = Icons::load(&config.icon_theme, config.scale);
        if first_run {
            config.dock.pinned = apps.default_pins();
            config.save();
        }

        let mut space = Space::default();
        space.map_output(&output, (0, 0));

        let socket_name = Self::listen(event_loop, display)?;
        let scale = config.scale;
        let session = !backend.nested();
        // Start in the middle, a real mouse only reports how far it moved.
        let size = backend.size().to_f64();
        let pointer = (size.w / scale as f64 / 2.0, size.h / scale as f64 / 2.0);
        Ok(Self {
            start: Instant::now(),
            last_tick: Instant::now(),
            socket_name,
            compositor_state: CompositorState::new::<App>(&dh),
            xdg_shell_state: XdgShellState::new::<App>(&dh),
            layer_shell_state: WlrLayerShellState::new::<App>(&dh),
            kde_decoration_state: KdeDecorationState::new::<App>(&dh, KdeMode::Server),
            data_device_state: DataDeviceState::new::<App>(&dh),
            primary_selection_state,
            data_control_state,
            ext_data_control_state,
            session_lock_state: SessionLockManagerState::new::<App, _>(&dh, |_| true),
            idle_notifier_state: IdleNotifierState::new(&dh, event_loop.handle()),
            activation_state: XdgActivationState::new::<App>(&dh),
            xdg_foreign_state: XdgForeignState::new::<App>(&dh),
            shm_state,
            dmabuf_state,
            seat_state,
            popups: PopupManager::default(),
            display_handle: dh,
            loop_signal: event_loop.get_signal(),
            backend,
            damage: OutputDamageTracker::from_output(&output),
            full_redraw: 4,
            shaders,
            output,
            seat,
            pointer,
            pointer_focus: None,
            swipe: None,
            cursors: Cursors::new(),
            cursor_status: CursorImageStatus::default_named(),
            shell_cursor: None,
            applied_cursor: None,
            dnd_icon: None,
            config,
            fonts,
            apps,
            icons,
            shell: Shell::new(scale),
            system: System::start(),
            machine: Machine::read(),
            bus: Bus::start(session),
            x_display: None,
            lock: None,
            inhibitors: Vec::new(),
            last_input: Instant::now(),
            idle_locked: false,
            captures: Vec::new(),
            desk: 0,
            slide: None,
            space,
            windows: Vec::new(),
            next_id: 0,
            focus: None,
            recent: Vec::new(),
            layer_focus: None,
            drag: None,
            swallowed_keys: Vec::new(),
            swallowed_buttons: Vec::new(),
            pressed_buttons: Vec::new(),
            held_key: None,
            last_title_click: None,
        })
    }

    fn listen(
        event_loop: &mut EventLoop<'static, App>,
        display: Display<App>,
    ) -> Result<OsString, Box<dyn std::error::Error>> {
        let socket = ListeningSocketSource::new_auto()?;
        let name = socket.socket_name().to_os_string();
        let handle = event_loop.handle();
        handle.insert_source(socket, |stream, _, app| {
            let state = Arc::new(ClientState::default());
            if let Err(err) = app.display_handle.insert_client(stream, state) {
                tracing::warn!("could not accept client: {err}");
            }
        })?;
        handle.insert_source(
            Generic::new(display, Interest::READ, Mode::Level),
            |_, display, app| {
                // Safety: the display is never dropped or replaced here.
                unsafe { display.get_mut().dispatch_clients(app)? };
                Ok(PostAction::Continue)
            },
        )?;
        Ok(name)
    }

    // Geometry

    pub fn theme(&self) -> Theme {
        Theme::new(&self.config)
    }

    /// Output size in logical pixels.
    pub fn screen(&self) -> (f64, f64) {
        let size = self.backend.size();
        let s = self.config.scale as f64;
        ((size.w as f64 / s).floor().max(1.0), (size.h as f64 / s).floor().max(1.0))
    }

    /// The host window was resized, or another screen took over.
    pub fn set_output_mode(&mut self, mode: OutputMode) {
        self.output.change_current_state(Some(mode), None, None, None);
        self.output.set_preferred(mode);
        layer_map_for_output(&self.output).arrange();
        self.full_redraw = 4;
        let (w, h) = self.screen();
        self.pointer = (self.pointer.0.min(w - 1.0), self.pointer.1.min(h - 1.0));
        self.refit_windows();
        self.configure_lock();
    }

    /// Area left to windows by the menu bar, the dock and external panels.
    pub fn usable_area(&self) -> RectF {
        self.area_beside_dock(self.config.dock.hide == DockHide::Never)
    }

    /// Like the usable area, but clear of a dock that only avoids windows, so
    /// that it can stay.
    fn clear_area(&self) -> RectF {
        self.area_beside_dock(self.config.dock.hide != DockHide::Always)
    }

    fn area_beside_dock(&self, reserve: bool) -> RectF {
        let (w, h) = self.screen();
        let dock = if reserve { Dock::strip(&self.config.dock) } else { 0.0 };
        let bar = MENUBAR_H as f64;
        let area = match self.config.dock.position {
            DockPosition::Bottom => RectF::new(0.0, bar, w, h - bar - dock),
            DockPosition::Left => RectF::new(dock, bar, w - dock, h - bar),
            DockPosition::Right => RectF::new(0.0, bar, w - dock, h - bar),
        };
        let zone = layer_map_for_output(&self.output).non_exclusive_zone();
        let x = area.x.max(zone.loc.x as f64);
        let y = area.y.max(zone.loc.y as f64);
        let right = (area.x + area.w).min((zone.loc.x + zone.size.w) as f64);
        let bottom = (area.y + area.h).min((zone.loc.y + zone.size.h) as f64);
        RectF::new(x, y, (right - x).max(1.0), (bottom - y).max(1.0))
    }

    // Lookup

    pub fn window_index(&self, surface: &WlSurface) -> Option<usize> {
        self.windows.iter().position(|m| m.is_surface(surface))
    }

    pub fn window(&self, id: u64) -> Option<&Managed> {
        self.windows.iter().find(|m| m.id == id)
    }

    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.windows.iter().position(|m| m.id == id)
    }

    pub fn focused(&self) -> Option<&Managed> {
        self.window(self.focus?)
    }

    /// Mapped windows of an app, most recently used first.
    pub fn app_windows(&self, key: &str) -> Vec<u64> {
        self.recent
            .iter()
            .copied()
            .filter(|id| self.window(*id).is_some_and(|m| m.mapped && m.key == key))
            .collect()
    }

    // Window lifecycle

    pub fn map_window(&mut self, i: usize) {
        let area = self.clear_area();
        let parent = self.windows[i]
            .toplevel()
            .and_then(|t| t.parent())
            .and_then(|p| self.window_index(&p))
            .map(|p| self.windows[p].frame());
        let cascade = (self.windows.iter().filter(|m| m.visible()).count() % 6) as f64 * 26.0;

        let m = &mut self.windows[i];
        m.mapped = true;
        m.desk = self.desk;
        m.away = false;
        let frame = m.frame();
        let bar = m.titlebar_height();
        let (x, y) = match parent {
            Some(p) => (p.center().0 - frame.w / 2.0, p.center().1 - frame.h / 2.0),
            None => (
                area.x + (area.w - frame.w) / 2.0 + cascade,
                area.y + (area.h - frame.h) / 3.0 + cascade,
            ),
        };
        let x = x.min(area.x + area.w - frame.w).max(area.x);
        let y = y.min(area.y + area.h - frame.h).max(area.y);
        m.loc = (x.round() as i32, y.round() as i32 + bar).into();

        let target = m.frame();
        m.anim = Some(Anim::new(target.inset(target.w.min(target.h) * 0.03), 0.0, 0.2));
        let (id, key) = (m.id, m.key.clone());
        self.shell.dock.bouncing.remove(&key);
        self.close_mission();
        self.sync_space(i);
        self.focus_window(Some(id));
    }

    pub fn unmap_window(&mut self, i: usize) {
        self.windows[i].mapped = false;
        self.sync_space(i);
        let id = self.windows[i].id;
        self.recent.retain(|r| *r != id);
        if self.focus == Some(id) {
            self.focus_next();
        }
    }

    /// Clean up after a window that is already gone from `windows`.
    pub fn forget_window(&mut self, id: u64) {
        self.recent.retain(|r| *r != id);
        self.shell.mission.targets.remove(&id);
        if self.drag.as_ref().is_some_and(|d| d.window() == Some(id)) {
            self.drag = None;
        }
        if self.focus == Some(id) {
            self.focus_next();
        }
    }

    /// Add, move or remove the window in the space to match its state.
    pub fn sync_space(&mut self, i: usize) {
        let m = &self.windows[i];
        let window = m.window.clone();
        if m.visible() {
            self.space.map_element(window, m.loc, false);
        } else {
            self.space.unmap_elem(&window);
        }
    }

    // Focus

    pub fn focus_window(&mut self, id: Option<u64>) {
        self.focus = id;
        if let Some(id) = id {
            self.recent.retain(|r| *r != id);
            self.recent.insert(0, id);
            if let Some(window) = self.window(id).map(|m| m.window.clone()) {
                self.space.raise_element(&window, false);
            }
        }
        for m in &self.windows {
            m.window.set_activated(Some(m.id) == id);
            if let Some(toplevel) = m.toplevel().filter(|t| t.is_initial_configure_sent()) {
                toplevel.send_pending_configure();
            }
        }
        self.sync_keyboard_focus();
    }

    /// Send the keyboard to the lock screen, the exclusive layer surface or the
    /// active window.
    pub fn sync_keyboard_focus(&mut self) {
        let surface = match &self.lock {
            Some(lock) => lock.wl_surface(),
            None => self.layer_focus.clone().or_else(|| {
                self.focused()
                    .and_then(|m| m.toplevel())
                    .map(|t| t.wl_surface().clone())
            }),
        };
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.set_focus(self, surface, SERIAL_COUNTER.next_serial());
        }
    }

    pub fn focus_next(&mut self) {
        let next = self
            .recent
            .iter()
            .copied()
            .find(|id| self.window(*id).is_some_and(|m| m.visible()));
        self.focus_window(next);
    }

    /// Bring a window back from the dock or from a hidden app, then focus it.
    fn reveal(&mut self, id: u64) {
        let Some(i) = self.index_of(id) else {
            return;
        };
        self.show_desk(self.windows[i].desk, None);
        let slot = self.shell.dock.slot(&DockItem::Window(id));
        let m = &mut self.windows[i];
        if !m.visible() {
            if m.minimized {
                let frame = m.frame();
                m.anim = slot.map(|slot| Anim::new(slot.fit(frame.w, frame.h), 1.0, 0.28));
            }
            m.minimized = false;
            m.hidden = false;
            self.sync_space(i);
        }
        self.focus_window(Some(id));
    }

    fn minimize(&mut self, id: u64) {
        let Some(i) = self.index_of(id).filter(|i| self.windows[*i].visible()) else {
            return;
        };
        let m = &mut self.windows[i];
        m.anim = Some(Anim::new(m.frame(), 1.0, 0.32));
        m.minimized = true;
        self.sync_space(i);
        if self.focus == Some(id) {
            self.focus_next();
        }
    }

    fn set_hidden(&mut self, test: impl Fn(&Managed) -> bool, hidden: bool) {
        for i in 0..self.windows.len() {
            if test(&self.windows[i]) {
                self.windows[i].hidden = hidden;
                self.sync_space(i);
            }
        }
        if self.focused().is_none_or(|m| !m.visible()) {
            self.focus_next();
        }
    }

    // Size changes

    /// Move the client area and ask for a new size.
    pub fn configure(&mut self, i: usize, loc: Point<i32, Logical>, size: Size<i32, Logical>) {
        let m = &mut self.windows[i];
        m.loc = loc;
        if let Some(toplevel) = m.toplevel() {
            let (maximized, fullscreen) = (m.maximized(), m.fullscreen);
            toplevel.with_pending_state(|state| {
                state.size = Some(size);
                for (flag, on) in [
                    (xdg_toplevel::State::Maximized, maximized),
                    (xdg_toplevel::State::Fullscreen, fullscreen),
                ] {
                    if on {
                        state.states.set(flag);
                    } else {
                        state.states.unset(flag);
                    }
                }
            });
            toplevel.send_pending_configure();
        }
        self.sync_space(i);
    }

    fn toggle_fullscreen(&mut self, id: u64) {
        let Some(i) = self.index_of(id).filter(|i| self.windows[*i].visible()) else {
            return;
        };
        let (w, h) = self.screen();
        let area = self.usable_area();
        let m = &mut self.windows[i];
        m.anim = Some(Anim::new(m.frame(), 1.0, 0.25));
        let target = if m.fullscreen {
            m.fullscreen = false;
            match m.placed_rect(area) {
                // `restore` still holds the size from before that.
                Some(rect) => rect,
                None => m.restore.take().unwrap_or(m.client_rect()),
            }
        } else {
            if m.place.is_none() {
                m.restore = Some(m.client_rect());
            }
            m.fullscreen = true;
            Rectangle::from_size((w as i32, h as i32).into())
        };
        self.configure(i, target.loc, target.size);
        self.focus_window(Some(id));
    }

    /// Keep the opposite corner in place while resizing from the left or top.
    pub fn finish_resize_step(&mut self, i: usize) {
        let m = &mut self.windows[i];
        let Some(resizing) = m.resizing else {
            return;
        };
        let size = m.size();
        if resizing.edges.left {
            m.loc.x = resizing.start.loc.x + resizing.start.size.w - size.w;
        }
        if resizing.edges.top {
            m.loc.y = resizing.start.loc.y + resizing.start.size.h - size.h;
        }
        if resizing.finished {
            m.resizing = None;
        }
        self.sync_space(i);
    }

    /// Fit placed and full screen windows to the current screen and dock.
    pub fn refit_windows(&mut self) {
        let (w, h) = self.screen();
        let area = self.usable_area();
        for i in 0..self.windows.len() {
            let m = &self.windows[i];
            let bar = m.titlebar_height();
            if m.fullscreen {
                self.configure(i, (0, 0).into(), (w as i32, h as i32).into());
            } else if let Some(rect) = m.placed_rect(area) {
                self.configure(i, rect.loc, rect.size);
            } else if m.loc.x as f64 > w - 60.0 || m.loc.y as f64 > h - 40.0 {
                // The screen shrank, keep the titlebar reachable.
                let x = m.loc.x.min(w as i32 - 200).max(0);
                let y = m.loc.y.min(h as i32 - 120).max(MENUBAR_H + bar);
                self.windows[i].loc = (x, y).into();
                if self.windows[i].visible() {
                    self.sync_space(i);
                }
            }
        }
    }

    // Processes

    pub fn spawn(&self, command: &str) {
        let mut shell = Command::new("sh");
        shell
            .arg("-c")
            .arg(command)
            .env("WAYLAND_DISPLAY", &self.socket_name)
            .env("XDG_SESSION_TYPE", "wayland")
            .env("XDG_CURRENT_DESKTOP", "openquartzcomp")
            .env("MOZ_ENABLE_WAYLAND", "1")
            .env("ELECTRON_OZONE_PLATFORM_HINT", "auto")
            .env("QT_QPA_PLATFORM", "wayland;xcb")
            // Sway-aware apps would talk to the host.
            .env_remove("SWAYSOCK");
        match &self.x_display {
            Some(display) => shell.env("DISPLAY", display),
            // X11 apps would open on the host.
            None => shell.env_remove("DISPLAY"),
        };
        match shell.spawn() {
            // Reap the process when it exits.
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            }
            Err(err) => tracing::error!("could not run `{command}`: {err}"),
        }
    }

    fn launch(&mut self, key: &str) {
        if key == SETTINGS {
            self.open_settings(Page::Appearance);
            return;
        }
        let Some(entry) = self.apps.get(key).cloned() else {
            tracing::warn!("no desktop entry for {key}");
            return;
        };
        let command = if entry.terminal {
            format!("{} {}", self.config.terminal, entry.exec)
        } else {
            entry.exec
        };
        self.shell.dock.bouncing.insert(key.to_string(), Instant::now());
        self.spawn(&command);
    }

    // Shell

    pub fn open_settings(&mut self, page: Page) {
        let screen = self.screen();
        let scale = self.config.scale;
        self.close_mission();
        self.shell
            .settings
            .get_or_insert_with(|| Settings::new(page, screen, scale))
            .page = page;
    }

    /// Run something on the open settings window, with what it needs to know.
    pub fn with_settings<R>(&mut self, run: impl FnOnce(&mut Settings, &View) -> R) -> Option<R> {
        let status = self.system.status();
        let size = self.backend.size();
        let session = !self.backend.nested();
        let refresh = self.output.current_mode().map_or(0, |mode| mode.refresh);
        let Shell { settings, gallery, .. } = &mut self.shell;
        let view = View {
            fonts: &self.fonts,
            config: &self.config,
            status: &status,
            machine: &self.machine,
            gallery,
            pixels: (size.w, size.h),
            refresh,
            session,
        };
        settings.as_mut().map(|settings| run(settings, &view))
    }

    fn apply_layout(&mut self) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let config = self.config.keyboard.clone();
        if let Err(err) = keyboard.set_xkb_config(self, xkb_config(&config)) {
            tracing::error!("could not use the keyboard layout {} {}: {err}", config.layout, config.variant);
        }
    }

    pub fn apply_repeat(&mut self) {
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.change_repeat_info(self.config.keyboard.repeat_rate, self.config.keyboard.repeat_delay);
        }
    }

    /// Everything painted by the shell depends on the scale, start it over.
    fn set_scale(&mut self, scale: i32) {
        if scale == self.config.scale {
            return;
        }
        let ratio = self.config.scale as f64 / scale as f64;
        self.config.scale = scale;
        self.pointer = (self.pointer.0 * ratio, self.pointer.1 * ratio);
        self.output
            .change_current_state(None, None, Some(OutputScale::Integer(scale)), None);
        layer_map_for_output(&self.output).arrange();

        let page = self.shell.settings.as_ref().map(|s| s.page);
        let gallery = std::mem::take(&mut self.shell.gallery);
        self.shell = Shell::new(scale);
        self.shell.gallery = gallery;
        self.icons.set_scale(scale);
        for m in &mut self.windows {
            m.rescale(scale);
        }
        self.drag = None;
        self.full_redraw = 4;
        self.settings_changed();
        self.configure_lock();
        if let Some(page) = page {
            self.open_settings(page);
        }
    }

    fn toggle(&mut self, switch: Switch) {
        let status = self.system.status();
        let config = &mut self.config;
        let flag = match switch {
            Switch::Magnification => &mut config.dock.magnification,
            Switch::Indicators => &mut config.dock.indicators,
            Switch::MouseNatural => &mut config.mouse.natural_scroll,
            Switch::MouseSwap => &mut config.mouse.swap_buttons,
            Switch::TrackpadNatural => &mut config.trackpad.natural_scroll,
            Switch::TapToClick => &mut config.trackpad.tap_to_click,
            Switch::TwoFingerClick => &mut config.trackpad.two_finger_click,
            Switch::ReduceTransparency => &mut config.accessibility.reduce_transparency,
            Switch::ReduceMotion => &mut config.accessibility.reduce_motion,
            Switch::Mute | Switch::Wifi | Switch::Bluetooth => {
                let request = match switch {
                    Switch::Mute => status.output.map(|v| Request::OutputMuted(!v.muted)),
                    Switch::Wifi => status.wifi.map(|on| Request::Wifi(!on)),
                    _ => status.bluetooth.map(|on| Request::Bluetooth(!on)),
                };
                if let Some(request) = request {
                    self.system.request(request);
                }
                return;
            }
        };
        *flag = !*flag;
        self.settings_changed();
    }

    /// Move a level by one media key press, and show it even at its limits.
    fn step_volume(&mut self, delta: f64) {
        if let Some(volume) = self.system.status().output {
            let level = step(volume.level, delta);
            self.system.request(Request::Output(level));
            self.shell.osd.show(Level::Volume(level, false));
        }
    }

    fn step_brightness(&mut self, delta: f64) {
        if let Some(brightness) = self.system.status().brightness {
            let level = step(brightness, delta).max(0.01);
            self.system.request(Request::Brightness(level));
            self.shell.osd.show(Level::Brightness(level));
        }
    }

    pub fn toggle_mission(&mut self) {
        if self.shell.mission.open {
            self.close_mission();
            return;
        }
        let mut area = self.clear_area().inset(24.0);
        let strip = Mission::strip_height(self.config.spaces);
        area.y += strip;
        area.h -= strip;
        let windows = self
            .windows
            .iter()
            .filter(|m| m.visible())
            .map(|m| (m.id, m.frame()))
            .collect();
        self.shell.mission.arrange(windows, area);
        self.shell.mission.open = true;
    }

    pub fn close_mission(&mut self) {
        self.shell.mission.open = false;
        self.shell.mission.hovered = None;
    }

    fn cycle_windows(&mut self) {
        let Some(key) = self.focused().map(|m| m.key.clone()) else {
            return;
        };
        // The least recent window comes next, so repeated presses visit them all.
        let next = self
            .app_windows(&key)
            .into_iter()
            .rfind(|id| self.window(*id).is_some_and(|m| m.visible()));
        if next.is_some() {
            self.focus_window(next);
        }
    }

    pub fn perform(&mut self, action: Action) {
        match action {
            Action::Open(key) => {
                let windows = self.app_windows(&key);
                let hidden = windows.iter().any(|id| self.window(*id).is_some_and(|m| m.hidden));
                if hidden {
                    self.set_hidden(|m| m.key == key, false);
                }
                let visible: Vec<u64> = windows
                    .iter()
                    .copied()
                    .filter(|id| self.window(*id).is_some_and(|m| m.visible()))
                    .collect();
                if !visible.is_empty() {
                    // Raise the whole app, the most recent window ends on top.
                    for id in visible.into_iter().rev() {
                        self.focus_window(Some(id));
                    }
                } else if let Some(id) = windows.first() {
                    self.reveal(*id);
                } else {
                    self.launch(&key);
                }
                self.close_mission();
            }
            Action::OpenNew(key) => self.launch(&key),
            Action::QuitApp(key) => {
                for m in self.windows.iter().filter(|m| m.key == key) {
                    if let Some(toplevel) = m.toplevel() {
                        toplevel.send_close();
                    }
                }
            }
            Action::HideApp(key) => self.set_hidden(|m| m.key == key, true),
            Action::HideOthers(key) => self.set_hidden(|m| m.key != key, true),
            Action::ShowAll => self.set_hidden(|m| m.hidden, false),
            Action::OpenTrash => self.spawn("gio open trash:/// || xdg-open trash:///"),

            Action::Focus(id) => self.reveal(id),
            Action::Close(id) => {
                if let Some(toplevel) = self.window(id).and_then(|m| m.toplevel()) {
                    toplevel.send_close();
                }
            }
            Action::Minimize(id) => self.minimize(id),
            Action::Zoom(id) => self.zoom(id),
            Action::Fullscreen(id) => self.toggle_fullscreen(id),
            Action::Place(id, place) => self.place_window(id, place),
            Action::Restore(id) => self.restore_window(id),
            Action::CycleWindows => self.cycle_windows(),

            Action::Desk(desk) => self.show_desk(desk, None),
            Action::StepDesk(step, carry) => self.step_desk(step, carry),
            Action::SendToDesk(id, desk) => self.show_desk(desk, Some(id)),

            Action::Pin(key) => {
                if !self.config.dock.pinned.contains(&key) {
                    self.config.dock.pinned.push(key);
                }
                self.config.save();
            }
            Action::Unpin(key) => {
                self.config.dock.pinned.retain(|k| *k != key);
                self.config.save();
            }
            Action::DockPosition(position) => {
                self.config.dock.position = position;
                self.settings_changed();
            }
            Action::DockHide(hide) => {
                self.config.dock.hide = hide;
                self.settings_changed();
            }
            Action::TitleAction(action) => {
                self.config.dock.title_double_click = action;
                self.config.save();
            }
            Action::Toggle(switch) => self.toggle(switch),
            Action::Layout(layout, variant) => {
                self.config.keyboard.layout = layout.into();
                self.config.keyboard.variant = variant.into();
                self.apply_layout();
                self.config.save();
            }
            Action::CapsLock(role) => {
                self.config.keyboard.caps_lock = role;
                self.apply_layout();
                self.config.save();
            }
            Action::CommandKey(key) => {
                self.config.command_key = key;
                self.config.command_override = None;
                self.config.save();
            }
            Action::Scale(scale) => self.set_scale(scale),
            Action::Volume(delta) => self.step_volume(delta),
            Action::Brightness(delta) => self.step_brightness(delta),

            Action::Dark(dark) => {
                self.config.appearance.dark = dark;
                self.config.save();
            }
            Action::Accent(i) => {
                self.config.appearance.accent = i;
                self.config.save();
            }
            Action::Wallpaper(name) => {
                self.config.appearance.wallpaper = name;
                self.config.save();
            }
            Action::AddPictures => {
                self.bus.pick_pictures();
                // Settings float above every window, make room for the picker.
                if !self.backend.nested() {
                    self.shell.settings_aside = self.shell.settings.take();
                }
            }

            Action::Settings(page) => self.open_settings(page),
            Action::Spotlight => {
                self.shell.spotlight = match self.shell.spotlight {
                    Some(_) => None,
                    None => Some(Spotlight::new(self.config.scale)),
                };
                self.close_mission();
            }
            Action::Mission => self.toggle_mission(),
            Action::Screenshot { area } => self.screenshot(area),

            Action::Lock => self.lock_screen(),
            Action::Sleep => self.sleep(),
            Action::AskPower(power) => self.open_power_menu(power),
            Action::Power(power) => self.end_session(power),
            Action::Cancel => {}
            // Work may be lost, except in a window where only the shell closes.
            Action::Exit if self.backend.nested() => self.loop_signal.stop(),
            Action::Exit => self.open_power_menu(Power::LogOut),
        }
    }

    /// Save, and follow the dock and the input devices in case they changed.
    pub fn settings_changed(&mut self) {
        self.config.save();
        if let Backend::Tty(tty) = &mut self.backend {
            tty.configure_devices(&self.config);
        }
        self.refit_windows();
    }

    /// One frame: advance the shell, draw, then let clients draw theirs.
    pub fn tick(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f64().min(0.1);
        self.last_tick = now;

        self.repeat_held_key();
        self.poll_bus();
        self.watch_idle();
        self.update_shell(dt);
        self.draw_frame();
        if !self.backend.dark() {
            self.send_frames();
        }

        self.space.refresh();
        self.popups.cleanup();
        if let Err(err) = self.display_handle.flush_clients() {
            tracing::warn!("could not flush clients: {err}");
        }
    }

    /// Tell clients it is a good time to draw.
    fn send_frames(&mut self) {
        let time = self.start.elapsed();
        let output = self.output.clone();
        let throttle = Some(Duration::ZERO);
        for m in self.windows.iter().filter(|m| m.visible()) {
            m.window.send_frame(&output, time, throttle, |_, _| Some(output.clone()));
        }
        {
            let mut map = layer_map_for_output(&output);
            for layer in map.layers() {
                layer.send_frame(&output, time, throttle, |_, _| Some(output.clone()));
            }
            map.cleanup();
        }
        let cursor = match &self.cursor_status {
            CursorImageStatus::Surface(surface) => Some(surface.clone()),
            _ => None,
        };
        let lock = self.lock.as_ref().and_then(|lock| lock.wl_surface());
        for surface in cursor.iter().chain(self.dnd_icon.iter()).chain(lock.iter()) {
            smithay::desktop::utils::send_frames_surface_tree(surface, &output, time, throttle, |_, _| {
                Some(output.clone())
            });
        }
    }
}
