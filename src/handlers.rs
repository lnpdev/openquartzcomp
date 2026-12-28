//! Wayland protocol handlers. They translate requests into `App` operations.

use smithay::{
    backend::{
        allocator::dmabuf::Dmabuf,
        renderer::{
            ImportDma,
            utils::{on_commit_buffer_handler, with_renderer_surface_state},
        },
    },
    delegate_compositor, delegate_cursor_shape, delegate_data_device, delegate_dmabuf, delegate_kde_decoration,
    delegate_layer_shell, delegate_output, delegate_primary_selection, delegate_seat, delegate_shm, delegate_viewporter,
    delegate_xdg_decoration, delegate_xdg_shell,
    desktop::{
        LayerSurface, PopupKeyboardGrab, PopupKind, PopupPointerGrab, PopupUngrabStrategy, Window, WindowSurfaceType,
        find_popup_root_surface, get_popup_toplevel_coords, layer_map_for_output,
    },
    input::{
        Seat, SeatHandler, SeatState,
        keyboard::LedState,
        pointer::{CursorImageStatus, Focus},
    },
    reexports::{
        wayland_protocols::xdg::{
            decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
            shell::server::xdg_toplevel::{self, ResizeEdge},
        },
        wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration::{
            Mode as KdeMode, OrgKdeKwinServerDecoration,
        },
        wayland_server::{
            Client, Resource, WEnum,
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::{wl_buffer, wl_data_source::WlDataSource, wl_output, wl_seat, wl_surface::WlSurface},
        },
    },
    utils::{Rectangle, SERIAL_COUNTER, Serial},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            CompositorClientState, CompositorHandler, CompositorState, get_parent, is_sync_subsurface, with_states,
        },
        dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        output::OutputHandler,
        selection::{
            SelectionHandler,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler, set_data_device_focus,
            },
            primary_selection::{PrimarySelectionHandler, PrimarySelectionState, set_primary_focus},
        },
        shell::{
            kde::decoration::{KdeDecorationHandler, KdeDecorationState},
            wlr_layer::{
                KeyboardInteractivity, Layer as WlrLayer, LayerSurface as WlrLayerSurface, WlrLayerShellHandler,
                WlrLayerShellState,
            },
            xdg::{
                PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState, XdgToplevelSurfaceData,
                decoration::XdgDecorationHandler,
            },
        },
        shm::{ShmHandler, ShmState},
        tablet_manager::TabletSeatHandler,
    },
};

use crate::{
    backend::Backend,
    shell::Action,
    state::App,
    window::{Edges, Managed},
};

#[derive(Default)]
pub struct ClientState {
    pub compositor: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

// Surfaces and buffers

impl CompositorHandler for App {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client
            .get_data::<ClientState>()
            .expect("every client is inserted with a ClientState")
            .compositor
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            if let Some(m) = self.windows.iter().find(|m| m.is_surface(&root)) {
                m.window.on_commit();
            }
        }

        if let Some(i) = self.windows.iter().position(|m| m.is_surface(surface)) {
            self.commit_window(i, surface);
        }

        self.popups.commit(surface);
        if let Some(PopupKind::Xdg(popup)) = self.popups.find_popup(surface) {
            if !popup.is_initial_configure_sent() {
                let _ = popup.send_configure();
            }
        }

        self.commit_layer(surface);
    }
}

impl App {
    fn commit_window(&mut self, i: usize, surface: &WlSurface) {
        let Some(toplevel) = self.windows[i].toplevel().cloned() else {
            return;
        };
        if !toplevel.is_initial_configure_sent() {
            let area = self.usable_area();
            toplevel.with_pending_state(|state| {
                state.bounds = Some((area.w as i32, area.h as i32).into());
            });
            toplevel.send_configure();
            return;
        }

        let has_buffer = with_renderer_surface_state(surface, |state| state.buffer().is_some()).unwrap_or(false);
        let mapped = self.windows[i].mapped;
        if has_buffer && !mapped {
            self.map_window(i);
        } else if !has_buffer && mapped {
            self.unmap_window(i);
        } else if has_buffer {
            self.finish_resize_step(i);
        }
    }

    fn commit_layer(&mut self, surface: &WlSurface) {
        let output = self.output.clone();
        let mut map = layer_map_for_output(&output);
        let Some(layer) = map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL).cloned() else {
            return;
        };
        map.arrange();
        let configured = with_states(surface, |states| {
            states
                .data_map
                .get::<smithay::wayland::shell::wlr_layer::LayerSurfaceData>()
                .is_some_and(|data| data.lock().unwrap().initial_configure_sent)
        });
        if !configured {
            layer.layer_surface().send_configure();
        }
        drop(map);

        // Launchers and lock screens ask for the keyboard as soon as they show up.
        let state = layer.cached_state();
        let above = matches!(state.layer, WlrLayer::Top | WlrLayer::Overlay);
        let exclusive = state.keyboard_interactivity == KeyboardInteractivity::Exclusive;
        if above && exclusive && self.layer_focus.as_ref() != Some(surface) {
            self.layer_focus = Some(surface.clone());
            self.sync_keyboard_focus();
        }
    }
}

impl BufferHandler for App {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

impl ShmHandler for App {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl DmabufHandler for App {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    fn dmabuf_imported(&mut self, _global: &DmabufGlobal, dmabuf: Dmabuf, notifier: ImportNotifier) {
        if self.backend.renderer().import_dmabuf(&dmabuf, None).is_ok() {
            let _ = notifier.successful::<App>();
        } else {
            notifier.failed();
        }
    }
}

// Windows and popups

impl XdgShellHandler for App {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        self.next_id += 1;
        // Tiled windows drop their own shadow, rounded corners and resize
        // borders. This reaches clients that ignore the decoration protocols.
        surface.with_pending_state(|state| {
            for edge in [
                xdg_toplevel::State::TiledTop,
                xdg_toplevel::State::TiledBottom,
                xdg_toplevel::State::TiledLeft,
                xdg_toplevel::State::TiledRight,
            ] {
                state.states.set(edge);
            }
        });
        let window = Window::new_wayland_window(surface);
        self.windows.push(Managed::new(self.next_id, window, self.config.scale));
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        if let Some(i) = self.window_index(surface.wl_surface()) {
            let gone = self.windows.remove(i);
            self.space.unmap_elem(&gone.window);
            self.forget_window(gone.id);
        }
    }

    fn title_changed(&mut self, surface: ToplevelSurface) {
        self.read_identity(surface.wl_surface());
    }

    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        self.read_identity(surface.wl_surface());
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.unconstrain_popup(&surface);
        if let Err(err) = self.popups.track_popup(PopupKind::Xdg(surface)) {
            tracing::warn!("could not track popup: {err}");
        }
    }

    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        surface.with_pending_state(|state| {
            state.geometry = positioner.get_geometry();
            state.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    fn grab(&mut self, surface: PopupSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let Some(seat) = Seat::<App>::from_resource(&seat) else {
            return;
        };
        // The lock screen does not share input.
        if self.lock.is_some() {
            return;
        }
        let kind = PopupKind::Xdg(surface);
        let Ok(root) = find_popup_root_surface(&kind) else {
            return;
        };
        let Ok(mut grab) = self.popups.grab_popup(root, kind, &seat, serial) else {
            return;
        };
        if let Some(keyboard) = seat.get_keyboard() {
            let previous = grab.previous_serial().unwrap_or(serial);
            if keyboard.is_grabbed() && !(keyboard.has_grab(serial) || keyboard.has_grab(previous)) {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            keyboard.set_focus(self, grab.current_grab(), serial);
            keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }
        if let Some(pointer) = seat.get_pointer() {
            let previous = grab.previous_serial().unwrap_or_else(|| grab.serial());
            if pointer.is_grabbed() && !(pointer.has_grab(serial) || pointer.has_grab(previous)) {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }
    }

    fn move_request(&mut self, surface: ToplevelSurface, _seat: wl_seat::WlSeat, serial: Serial) {
        if let Some(id) = self.begin_client_drag(&surface, serial) {
            self.start_move(id);
        }
    }

    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        _seat: wl_seat::WlSeat,
        serial: Serial,
        edges: ResizeEdge,
    ) {
        let edges = match edges {
            ResizeEdge::Top => (false, false, true, false),
            ResizeEdge::Bottom => (false, false, false, true),
            ResizeEdge::Left => (true, false, false, false),
            ResizeEdge::Right => (false, true, false, false),
            ResizeEdge::TopLeft => (true, false, true, false),
            ResizeEdge::TopRight => (false, true, true, false),
            ResizeEdge::BottomLeft => (true, false, false, true),
            ResizeEdge::BottomRight => (false, true, false, true),
            _ => return,
        };
        let edges = Edges {
            left: edges.0,
            right: edges.1,
            top: edges.2,
            bottom: edges.3,
        };
        if let Some(id) = self.begin_client_drag(&surface, serial) {
            self.start_resize(id, edges);
        }
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        self.client_state_request(&surface, |m| (!m.maximized()).then_some(Action::Zoom(m.id)));
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        self.client_state_request(&surface, |m| m.maximized().then_some(Action::Zoom(m.id)));
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, _output: Option<wl_output::WlOutput>) {
        self.client_state_request(&surface, |m| (!m.fullscreen).then_some(Action::Fullscreen(m.id)));
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        self.client_state_request(&surface, |m| m.fullscreen.then_some(Action::Fullscreen(m.id)));
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        if let Some(i) = self.window_index(surface.wl_surface()) {
            self.perform(Action::Minimize(self.windows[i].id));
        }
    }
}

impl App {
    /// Run the action picked by `choose`. The protocol wants a configure in
    /// any case, even when nothing changes.
    fn client_state_request(&mut self, surface: &ToplevelSurface, choose: impl FnOnce(&Managed) -> Option<Action>) {
        let action = self
            .window_index(surface.wl_surface())
            .map(|i| &self.windows[i])
            .filter(|m| m.mapped)
            .and_then(choose);
        match action {
            Some(action) => self.perform(action),
            None if surface.is_initial_configure_sent() => {
                surface.send_configure();
            }
            None => {}
        }
    }

    /// Check that a move or resize request follows a real click on the client,
    /// then take the pointer away from it.
    fn begin_client_drag(&mut self, surface: &ToplevelSurface, serial: Serial) -> Option<u64> {
        let pointer = self.seat.get_pointer()?;
        if !pointer.has_grab(serial) {
            return None;
        }
        let (focus, _) = pointer.grab_start_data()?.focus?;
        if !focus.id().same_client_as(&surface.wl_surface().id()) {
            return None;
        }
        let id = self.windows[self.window_index(surface.wl_surface())?].id;
        let time = self.start.elapsed().as_millis() as u32;
        pointer.unset_grab(self, SERIAL_COUNTER.next_serial(), time);
        Some(id)
    }

    fn read_identity(&mut self, surface: &WlSurface) {
        let Some(i) = self.window_index(surface) else {
            return;
        };
        let (title, app_id) = with_states(surface, |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .map(|data| {
                    let data = data.lock().unwrap();
                    (data.title.clone(), data.app_id.clone())
                })
                .unwrap_or_default()
        });
        let key = self.apps.key_for(app_id.as_deref().unwrap_or(""));
        let m = &mut self.windows[i];
        m.title = title.unwrap_or_default();
        m.key = key;
    }

    /// Slide popups back on screen when they would overflow.
    fn unconstrain_popup(&self, popup: &PopupSurface) {
        let kind = PopupKind::Xdg(popup.clone());
        let Ok(root) = find_popup_root_surface(&kind) else {
            return;
        };
        let parent = if let Some(i) = self.window_index(&root) {
            self.windows[i].loc
        } else {
            let map = layer_map_for_output(&self.output);
            map.layer_for_surface(&root, WindowSurfaceType::TOPLEVEL)
                .and_then(|layer| map.layer_geometry(layer))
                .map(|geometry| geometry.loc)
                .unwrap_or_default()
        };
        let (w, h) = self.screen();
        let mut target = Rectangle::from_size((w as i32, h as i32).into());
        target.loc -= get_popup_toplevel_coords(&kind);
        target.loc -= parent;
        popup.with_pending_state(|state| {
            state.geometry = state.positioner.get_unconstrained_geometry(target);
        });
    }
}

/// The shell always draws the frame. Clients wait for an answer to each
/// request, so one is sent even when nothing changes.
fn impose_decoration(toplevel: &ToplevelSurface) {
    toplevel.with_pending_state(|state| state.decoration_mode = Some(Mode::ServerSide));
    if toplevel.is_initial_configure_sent() {
        toplevel.send_configure();
    }
}

impl XdgDecorationHandler for App {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        impose_decoration(&toplevel);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: Mode) {
        impose_decoration(&toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        impose_decoration(&toplevel);
    }
}

/// Older protocol, the only one GTK apps such as Ghostty understand.
impl KdeDecorationHandler for App {
    fn kde_decoration_state(&self) -> &KdeDecorationState {
        &self.kde_decoration_state
    }

    fn new_decoration(&mut self, _surface: &WlSurface, decoration: &OrgKdeKwinServerDecoration) {
        decoration.mode(KdeMode::Server);
    }

    fn request_mode(
        &mut self,
        _surface: &WlSurface,
        decoration: &OrgKdeKwinServerDecoration,
        _mode: WEnum<KdeMode>,
    ) {
        decoration.mode(KdeMode::Server);
    }
}

// Layer shell, for external bars, launchers and notification daemons

impl WlrLayerShellHandler for App {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(
        &mut self,
        surface: WlrLayerSurface,
        _output: Option<wl_output::WlOutput>,
        _layer: WlrLayer,
        namespace: String,
    ) {
        let layer = LayerSurface::new(surface, namespace);
        if let Err(err) = layer_map_for_output(&self.output).map_layer(&layer) {
            tracing::warn!("could not map layer surface: {err}");
        }
    }

    fn new_popup(&mut self, _parent: WlrLayerSurface, popup: PopupSurface) {
        self.unconstrain_popup(&popup);
    }

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        {
            let mut map = layer_map_for_output(&self.output);
            let layer = map.layers().find(|l| *l.layer_surface() == surface).cloned();
            if let Some(layer) = layer {
                map.unmap_layer(&layer);
            }
        }
        if self.layer_focus.as_ref() == Some(surface.wl_surface()) {
            self.layer_focus = None;
            self.sync_keyboard_focus();
        }
    }
}

// Seat and selections

impl SeatHandler for App {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<App> {
        &mut self.seat_state
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        self.cursor_status = image;
    }

    fn led_state_changed(&mut self, _seat: &Seat<Self>, leds: LedState) {
        if let Backend::Tty(tty) = &mut self.backend {
            tty.set_leds(leds);
        }
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let client = focused.and_then(|s| self.display_handle.get_client(s.id()).ok());
        set_data_device_focus(&self.display_handle, seat, client.clone());
        set_primary_focus(&self.display_handle, seat, client);
    }
}

impl TabletSeatHandler for App {}

impl SelectionHandler for App {
    type SelectionUserData = ();
}

impl DataDeviceHandler for App {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl PrimarySelectionHandler for App {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_selection_state
    }
}

impl ClientDndGrabHandler for App {
    fn started(&mut self, _source: Option<WlDataSource>, icon: Option<WlSurface>, _seat: Seat<Self>) {
        self.dnd_icon = icon;
    }

    fn dropped(&mut self, _target: Option<WlSurface>, _validated: bool, _seat: Seat<Self>) {
        self.dnd_icon = None;
    }
}

impl ServerDndGrabHandler for App {}

impl OutputHandler for App {}

delegate_compositor!(App);
delegate_shm!(App);
delegate_dmabuf!(App);
delegate_xdg_shell!(App);
delegate_xdg_decoration!(App);
delegate_kde_decoration!(App);
delegate_layer_shell!(App);
delegate_seat!(App);
delegate_cursor_shape!(App);
delegate_data_device!(App);
delegate_primary_selection!(App);
delegate_viewporter!(App);
delegate_output!(App);
