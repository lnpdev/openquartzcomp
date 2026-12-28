//! Frame composition. Elements are collected front to back, then handed to
//! the damage tracker, which tells if anything changed since the last frame.

use std::{sync::Mutex, time::Duration};

use smithay::{
    backend::renderer::{
        damage::OutputDamageTracker,
        element::{
            AsRenderElements, Kind,
            memory::MemoryRenderBufferRenderElement,
            solid::SolidColorRenderElement,
            surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
            utils::RescaleRenderElement,
        },
        gles::{GlesRenderer, element::PixelShaderElement},
    },
    desktop::{LayerMap, PopupManager, layer_map_for_output},
    input::pointer::{CursorIcon, CursorImageAttributes, CursorImageStatus},
    utils::{Clock, IsAlive, Logical, Monotonic, Physical, Point, Rectangle, Scale, Size},
    wayland::{compositor::with_states, shell::wlr_layer::Layer as WlrLayer},
};

use crate::{
    apps::TRASH,
    backend::Backend,
    config::{DockHide, DockPosition},
    geom::{RectF, approach, ease_in_out},
    glass::{Frame, GlassElement},
    input::Drag,
    screencopy::Capture,
    shaders::{RoundedElement, Shaders},
    shell::{
        banners,
        dock::{Dock, DockItem},
        menu,
        menubar::Menubar,
        mission::{self, Mission},
        osd,
        settings::{self, Page},
        spotlight, switcher,
    },
    state::App,
    theme::{MENUBAR_H, WINDOW_RADIUS},
    window::Managed,
};

/// Black band between two desktops while they slide.
const DESK_GAP: f64 = 48.0;

smithay::render_elements! {
    pub OutputElement<=GlesRenderer>;
    Surface=WaylandSurfaceRenderElement<GlesRenderer>,
    Rounded=RoundedElement,
    Memory=MemoryRenderBufferRenderElement<GlesRenderer>,
    ScaledMemory=RescaleRenderElement<MemoryRenderBufferRenderElement<GlesRenderer>>,
    Shadow=PixelShaderElement,
    Glass=GlassElement,
    Solid=SolidColorRenderElement,
}

impl App {
    /// Advance animations and repaint the shell surfaces that changed.
    pub fn update_shell(&mut self, dt: f64) {
        let theme = self.theme();
        let screen = self.screen();
        let (w, h) = (screen.0 as i32, screen.1 as i32);
        // Long enough to finish every transition at once.
        let still = self.config.accessibility.reduce_motion;
        let dt = if still { 1.0 } else { dt };

        self.system.check_brightness();
        let status = self.system.status();
        let page = self.shell.settings.as_ref().map(|s| s.page);
        let quiet =
            matches!(self.drag, Some(Drag::Slider(_))) || matches!(page, Some(Page::Sound | Page::Displays));
        self.shell.osd.watch(&status, quiet);
        self.shell.osd.update(&self.fonts, &theme);

        self.shell.wallpaper.update(
            &self.fonts,
            w,
            h,
            &self.config.appearance.wallpaper,
            self.config.appearance.dark,
        );

        let open = if self.shell.mission.open { 1.0 } else { 0.0 };
        approach(&mut self.shell.mission.progress, open, dt, 0.26);
        if self.shell.mission.visible() {
            let (desks, current) = (self.config.spaces, self.desk);
            self.shell.mission.update(&self.fonts, &theme, desks, current);
        }

        for id in self.shell.banners.update(&self.fonts, &theme) {
            self.bus.closed(id, false);
        }
        for banner in &self.shell.banners.list {
            self.icons.prepare(banner.icon(), &self.apps, &self.fonts);
        }

        self.update_dock(dt, screen);
        let label = match (&self.drag, &self.shell.menu) {
            (None, None) => self.shell.dock.hovered.as_ref().and_then(|item| self.dock_item_label(item)),
            _ => None,
        };
        let position = self.config.dock.position;
        self.shell.dock.paint(&self.fonts, &theme, position, label);

        let app_name = self.focused().map(|m| self.apps.name(&m.key));
        let open_title = self.shell.menu.as_ref().and_then(|m| m.title);
        let dark_ink = if self.config.accessibility.reduce_transparency {
            !theme.dark
        } else {
            self.shell.wallpaper.bright_top
        };
        self.shell
            .menubar
            .update(&self.fonts, w, app_name, open_title, &status, dark_ink);

        if let Some(menu) = &mut self.shell.menu {
            menu.update(&self.fonts, &theme);
        }
        if let Some(spotlight) = &mut self.shell.spotlight {
            for key in &spotlight.results {
                self.icons.prepare(key, &self.apps, &self.fonts);
            }
            spotlight.update(&self.fonts, &theme, &self.apps, screen);
        }
        if let Some(switcher) = &mut self.shell.switcher {
            for key in &switcher.keys {
                self.icons.prepare(key, &self.apps, &self.fonts);
            }
            switcher.update(&self.fonts, &theme, &self.apps, screen);
        }
        if page == Some(Page::Wallpaper) {
            self.shell.gallery.load(&self.config.appearance);
        }
        self.with_settings(|settings, view| settings.update(&theme, view));

        if still || self.slide.as_ref().is_some_and(|slide| slide.done()) {
            self.slide = None;
        }
        for m in &mut self.windows {
            if still {
                m.anim = None;
            }
            m.expire_anim();
            if m.mapped {
                m.paint_titlebar(&self.fonts, &theme, self.focus == Some(m.id));
            }
        }
    }

    fn update_dock(&mut self, dt: f64, screen: (f64, f64)) {
        let position = self.config.dock.position;

        // Pinned apps, other running apps, then minimized windows and the trash.
        let mut keys = self.config.dock.pinned.clone();
        for m in self.windows.iter().filter(|m| m.mapped) {
            if !keys.contains(&m.key) {
                keys.push(m.key.clone());
            }
        }
        for key in &keys {
            self.icons.prepare(key, &self.apps, &self.fonts);
        }
        self.icons.prepare(TRASH, &self.apps, &self.fonts);

        let mut items: Vec<DockItem> = keys.into_iter().map(DockItem::App).collect();
        items.push(DockItem::Separator);
        items.extend(
            self.windows
                .iter()
                .filter(|m| m.mapped && m.minimized)
                .map(|m| DockItem::Window(m.id)),
        );
        items.push(DockItem::Trash);

        let blocked = self.fullscreen_active();
        let over = !blocked && self.shell.dock.contains(position, self.pointer);
        let idle = self.drag.is_none() && self.shell.menu.is_none();
        self.shell.dock.hovered = if over && idle {
            self.shell.dock.item_at(position, self.pointer)
        } else {
            None
        };

        let zoomed = over && idle && self.config.dock.magnification;
        approach(&mut self.shell.dock.zoom, if zoomed { 1.0 } else { 0.0 }, dt, 0.13);

        // Push the pointer against the edge to reveal a hidden dock.
        let at_edge = Dock::depth(position, self.pointer, screen) <= 2.0 && self.pointer.1 > MENUBAR_H as f64;
        let dock_drag = matches!(
            self.drag,
            Some(Drag::DockIcon { .. } | Drag::DockResize { .. } | Drag::DockMove)
        );
        let dock_menu = self.shell.menu.as_ref().is_some_and(|m| m.dock);
        let unwanted = match self.config.dock.hide {
            DockHide::Never => false,
            DockHide::Always => true,
            // Windows behind the active one do not count, the dock comes back
            // over them.
            DockHide::Avoid => {
                !self.shell.mission.open
                    && self
                        .focused()
                        .is_some_and(|m| m.visible() && m.frame().overlaps(&self.shell.dock.home))
            }
        };
        let hide = unwanted && !(over || at_edge || dock_drag || dock_menu);
        approach(&mut self.shell.dock.slide, if hide { 1.0 } else { 0.0 }, dt, 0.2);

        self.shell.dock.expire_bounces();
        self.shell.dock.layout(&self.config.dock, items, self.pointer, screen);
    }

    pub fn draw_frame(&mut self) {
        if !self.backend.ready() {
            return;
        }
        let screen = self.screen();
        let area = self.usable_area();
        let hide_shell = self.fullscreen_active();
        let spread = ease_in_out(self.shell.mission.progress);
        let theme = self.theme();
        let named_cursor = self.named_cursor();
        self.apply_cursor(named_cursor);

        // Desktops sit side by side, the screen slides over them.
        let position = self.desk_position();
        let carried = self.slide.as_ref().and_then(|slide| slide.carried);
        let pitch = screen.0 + DESK_GAP;
        let desk_shift = |desk: usize| (desk as f64 - position) * pitch;

        let App {
            backend,
            damage,
            full_redraw,
            shaders,
            output,
            space,
            windows,
            recent,
            shell,
            icons,
            config,
            focus,
            pointer,
            drag,
            cursors,
            cursor_status,
            shell_cursor,
            dnd_icon,
            lock,
            captures,
            start,
            ..
        } = self;

        let output_size = backend.size();
        let nested = backend.nested();
        let s = config.scale as f64;
        let scale = Scale::from(s);
        let mut out: Vec<OutputElement> = Vec::new();
        let renderer = backend.renderer();
        let shaders: &Shaders = shaders;
        let frame = Frame {
            blur: &shaders.blur,
            scale: s,
            output: output_size,
        };

        // Cursor and drag and drop icon
        let to_physical = |x: f64, y: f64| -> Point<i32, Physical> {
            Point::<f64, Logical>::from((x, y)).to_physical(scale).to_i32_round()
        };
        if let Some(icon) = named_cursor.filter(|_| !nested) {
            let at = to_physical(pointer.0, pointer.1);
            let cursor = cursors.element(renderer, icon, at, config.scale, start.elapsed());
            out.extend(cursor.map(OutputElement::from));
        }
        if let (None, CursorImageStatus::Surface(surface)) = (&shell_cursor, &cursor_status) {
            let hotspot = with_states(surface, |states| {
                states
                    .data_map
                    .get::<Mutex<CursorImageAttributes>>()
                    .map(|attributes| attributes.lock().unwrap().hotspot)
                    .unwrap_or_default()
            });
            let at = to_physical(pointer.0 - hotspot.x as f64, pointer.1 - hotspot.y as f64);
            out.extend(render_elements_from_surface_tree::<_, OutputElement>(
                renderer,
                surface,
                at,
                scale,
                1.0,
                Kind::Cursor,
            ));
        }
        // Screen captures may leave these out.
        let cursor_elements = out.len();

        // Nothing but the lock screen, or black until it shows up.
        if let Some(lock) = lock {
            if let Some(surface) = lock.wl_surface() {
                out.extend(render_elements_from_surface_tree::<_, OutputElement>(
                    renderer,
                    &surface,
                    (0, 0),
                    scale,
                    1.0,
                    Kind::Unspecified,
                ));
            }
            if present(backend, damage, full_redraw, captures, &out, cursor_elements, s) {
                lock.confirm();
            }
            return;
        }

        if let Some(surface) = dnd_icon.as_ref().filter(|s| s.alive()) {
            out.extend(render_elements_from_surface_tree::<_, OutputElement>(
                renderer,
                surface,
                to_physical(pointer.0, pointer.1),
                scale,
                0.85,
                Kind::Unspecified,
            ));
        }

        // Icon carried by the pointer
        if let Some(Drag::DockIcon { key, active: true, .. }) = drag {
            let size = config.dock.size;
            let at = (pointer.0 - size / 2.0, pointer.1 - size / 2.0);
            let icon = icons.get(key).and_then(|l| l.element(renderer, at, Some((size, size)), 0.9));
            out.extend(icon.map(OutputElement::from));
        }

        // Volume and brightness
        let osd = &mut shell.osd;
        let alpha = osd.alpha();
        if alpha > 0.0 {
            let r = osd.rect(screen);
            out.extend(osd.layer.element(renderer, (r.x, r.y), None, alpha).map(OutputElement::from));
            out.push(osd.glass.element(frame, r, osd::RADIUS, theme.panel_tint, alpha).into());
        }

        // Menus and panels
        if let Some(menu) = &mut shell.menu {
            let r = menu.rect;
            out.extend(menu.layer.element(renderer, (r.x, r.y), None, 1.0).map(OutputElement::from));
            out.push(menu.glass.element(frame, r, menu::RADIUS, theme.menu_tint, 1.0).into());
            out.push(menu.shadow.element(shaders, r, menu::RADIUS, 0.4, 1.0).into());
        }
        if let Some(switcher) = &mut shell.switcher {
            for (i, key) in switcher.keys.iter().enumerate() {
                let r = switcher.icon_rect(screen, i);
                let icon = icons.get(key).and_then(|l| l.element(renderer, (r.x, r.y), Some((r.w, r.h)), 1.0));
                out.extend(icon.map(OutputElement::from));
            }
            let r = switcher.rect(screen);
            out.extend(switcher.layer.element(renderer, (r.x, r.y), None, 1.0).map(OutputElement::from));
            out.push(switcher.glass.element(frame, r, switcher::RADIUS, theme.panel_tint, 1.0).into());
        }
        if let Some(spotlight) = &mut shell.spotlight {
            for (i, key) in spotlight.results.iter().enumerate() {
                let r = spotlight.icon_rect(screen, i);
                let icon = icons.get(key).and_then(|l| l.element(renderer, (r.x, r.y), Some((r.w, r.h)), 1.0));
                out.extend(icon.map(OutputElement::from));
            }
            let r = spotlight.rect(screen);
            out.extend(spotlight.layer.element(renderer, (r.x, r.y), None, 1.0).map(OutputElement::from));
            out.push(spotlight.glass.element(frame, r, spotlight::RADIUS, theme.panel_tint, 1.0).into());
            out.push(spotlight.shadow.element(shaders, r, spotlight::RADIUS, 0.5, 1.0).into());
        }

        // Notifications
        for (i, banner) in shell.banners.list.iter_mut().enumerate() {
            let r = banners::rect(banner, i, screen);
            let at = banners::icon_rect(r);
            let icon = icons
                .get(banner.icon())
                .and_then(|l| l.element(renderer, (at.x, at.y), Some((at.w, at.h)), 1.0));
            out.extend(icon.map(OutputElement::from));
            out.extend(banner.layer.element(renderer, (r.x, r.y), None, 1.0).map(OutputElement::from));
            out.push(banner.glass.element(frame, r, banners::RADIUS, theme.panel_tint, 1.0).into());
            out.push(banner.shadow.element(shaders, r, banners::RADIUS, 0.35, 1.0).into());
        }

        let layers = layer_map_for_output(output);
        push_layers(&mut out, renderer, &layers, WlrLayer::Overlay, scale);

        // Desktops, on top of Mission Control
        if spread > 0.0 && config.spaces > 1 {
            let strip = &mut shell.mission;
            let r = Mission::strip_rect(config.spaces, screen);
            out.extend(strip.strip.element(renderer, (r.x, r.y), None, spread).map(OutputElement::from));
            let glass = strip
                .strip_glass
                .element(frame, r, mission::STRIP_RADIUS, theme.panel_tint, spread);
            out.push(glass.into());
        }

        if !hide_shell {
            out.extend(shell.menubar.layer.element(renderer, (0.0, 0.0), None, 1.0).map(OutputElement::from));
            let opaque = config.accessibility.reduce_transparency;
            let tint = Menubar::tint(&theme, shell.wallpaper.bright_top, opaque);
            let bar = RectF::new(0.0, 0.0, output_size.w as f64 / s, MENUBAR_H as f64);
            out.push(shell.menubar.glass.element(frame, bar, 0.0, tint, 1.0).into());

            // Dock
            let dock = &mut shell.dock;
            let position = config.dock.position;
            if dock.slide < 1.0 {
                let label_slot = dock.hovered.as_ref().and_then(|item| dock.slot(item));
                if let Some(slot) = label_slot.filter(|_| dock.has_label()) {
                    let at = label_position(position, slot, dock.label.size(), screen);
                    out.extend(dock.label.element(renderer, at, None, 1.0).map(OutputElement::from));
                }
                for slot in &dock.slots {
                    let r = slot.rect;
                    let key = match &slot.item {
                        DockItem::App(key) => key.as_str(),
                        DockItem::Trash => TRASH,
                        DockItem::Window(id) => {
                            if let Some(m) = windows.iter_mut().find(|m| m.id == *id) {
                                let frame = m.frame();
                                let (rect, _) = m.animated(r.inset(2.0).fit(frame.w, frame.h));
                                let view = View {
                                    rect,
                                    alpha: 1.0,
                                    popups: false,
                                    shadow: None,
                                };
                                push_window(&mut out, renderer, shaders, m, view, s, output_size);
                            }
                            continue;
                        }
                        DockItem::Separator => continue,
                    };
                    let running = windows.iter().any(|m| m.mapped && m.key == key);
                    if running && config.dock.indicators {
                        let at = dot_position(position, r, dock.bar);
                        out.extend(dock.dot.element(renderer, at, None, 1.0).map(OutputElement::from));
                    }
                    if dock.dragged.as_deref() == Some(key) {
                        continue;
                    }
                    let up = dock.bounce(key);
                    let at = match position {
                        DockPosition::Bottom => (r.x, r.y - up),
                        DockPosition::Left => (r.x + up, r.y),
                        DockPosition::Right => (r.x - up, r.y),
                    };
                    let icon = icons.get(key).and_then(|l| l.element(renderer, at, Some((r.w, r.h)), 1.0));
                    out.extend(icon.map(OutputElement::from));
                }
                let bar = (dock.bar.x, dock.bar.y);
                out.extend(dock.background.element(renderer, bar, None, 1.0).map(OutputElement::from));
                let radius = dock.radius();
                out.push(dock.glass.element(frame, dock.bar, radius, theme.dock_tint, 1.0).into());
            }
        }

        // The settings window stays out of the way during Mission Control.
        if let Some(settings) = &mut shell.settings {
            if !hide_shell && spread < 1.0 {
                let r = settings.rect();
                let alpha = 1.0 - spread;
                out.extend(settings.layer.element(renderer, (r.x, r.y), None, alpha).map(OutputElement::from));
                // Reaches under the pane so its rounded right corners are hidden.
                let sidebar = RectF::new(r.x, r.y, settings::SIDEBAR + 20.0, r.h);
                out.push(settings.glass.element(frame, sidebar, WINDOW_RADIUS, theme.sidebar_tint, alpha).into());
                out.push(settings.shadow.element(shaders, r, WINDOW_RADIUS, 0.6, alpha).into());
            }
        }

        if !hide_shell {
            push_layers(&mut out, renderer, &layers, WlrLayer::Top, scale);
        }

        // Windows, topmost first
        let mut snap = match drag {
            Some(Drag::Move {
                id, snap: Some(place), ..
            }) => Some((*id, place.frame(area).inset(6.0))),
            _ => None,
        };
        let mut stack: Vec<u64> = space
            .elements()
            .rev()
            .filter_map(|window| windows.iter().find(|m| m.window == *window))
            .map(|m| m.id)
            .collect();
        // Then those of the desktops on their way out.
        stack.extend(recent.iter().copied().filter(|id| {
            windows
                .iter()
                .any(|m| m.id == *id && m.away && m.shown() && desk_shift(m.desk).abs() < pitch)
        }));
        for id in stack {
            let Some(m) = windows.iter_mut().find(|m| m.id == id) else {
                continue;
            };
            let home = m.frame();
            let (mut rect, alpha) = m.animated(home);
            if let Some(target) = shell.mission.targets.get(&m.id).filter(|_| spread > 0.0) {
                rect = rect.lerp(target, spread);
            }
            // A window taken along stays under the pointer.
            if carried != Some(m.id) {
                rect = rect.offset(desk_shift(m.desk), 0.0);
            }
            let focused = *focus == Some(m.id);
            let strength = if focused { 0.62 } else { 0.34 };
            let view = View {
                rect,
                alpha,
                popups: spread == 0.0,
                shadow: (!m.fullscreen).then_some(strength),
            };
            push_window(&mut out, renderer, shaders, m, view, s, output_size);

            // Where a dragged window would land, right under it.
            if let Some((_, r)) = snap.take_if(|(id, _)| *id == m.id) {
                out.push(shell.snap.element(frame, r, WINDOW_RADIUS, theme.panel_tint, 0.8).into());
            }
        }

        if spread > 0.0 {
            let size = (screen.0.ceil() as i32 + 1, screen.1.ceil() as i32 + 1);
            shell.mission.dim.update(size, [0.0, 0.0, 0.0, 0.34 * spread as f32]);
            out.push(
                SolidColorRenderElement::from_buffer(&shell.mission.dim, (0, 0), scale, 1.0, Kind::Unspecified).into(),
            );
        }

        push_layers(&mut out, renderer, &layers, WlrLayer::Bottom, scale);
        push_layers(&mut out, renderer, &layers, WlrLayer::Background, scale);
        drop(layers);
        for x in (0..config.spaces).map(desk_shift).filter(|x| x.abs() < pitch) {
            let at = ((x * s).round() / s, 0.0);
            out.extend(shell.wallpaper.layer.element(renderer, at, None, 1.0).map(OutputElement::from));
        }

        present(backend, damage, full_redraw, captures, &out, cursor_elements, s);
    }

    /// Cursor to show, unless a client draws its own or hides it.
    fn named_cursor(&mut self) -> Option<CursorIcon> {
        if let CursorImageStatus::Surface(surface) = &self.cursor_status {
            if !surface.alive() {
                self.cursor_status = CursorImageStatus::default_named();
            }
        }
        match (self.shell_cursor, &self.cursor_status) {
            (Some(icon), _) => Some(icon),
            (None, CursorImageStatus::Named(icon)) => Some(*icon),
            (None, _) => None,
        }
    }

    /// In a window, named cursors are drawn by the host.
    fn apply_cursor(&mut self, wanted: Option<CursorIcon>) {
        let Backend::Nested(backend) = &self.backend else {
            return;
        };
        if self.applied_cursor == Some(wanted) {
            return;
        }
        let window = backend.window();
        window.set_cursor_visible(wanted.is_some());
        if let Some(icon) = wanted {
            window.set_cursor(icon);
        }
        self.applied_cursor = Some(wanted);
    }
}

/// Answer the screen captures and show the frame. Blurred surfaces read what is
/// under them, so a frame is either skipped or drawn from scratch, never
/// patched. Returns false when it could not be shown.
fn present(
    backend: &mut Backend,
    damage: &mut OutputDamageTracker,
    full_redraw: &mut u8,
    captures: &mut Vec<Capture>,
    out: &[OutputElement],
    cursor_elements: usize,
    scale: f64,
) -> bool {
    let changed = !matches!(damage.damage_output(1, out), Ok((None, _)));

    let size = backend.size();
    let time = Duration::from(Clock::<Monotonic>::new().now());
    for capture in std::mem::take(captures) {
        if capture.on_damage && !changed {
            captures.push(capture);
            continue;
        }
        let elements = if capture.cursor { out } else { &out[cursor_elements..] };
        capture.finish(backend.renderer(), elements, size, scale, time);
    }

    if !changed && *full_redraw == 0 {
        return true;
    }
    *full_redraw = full_redraw.saturating_sub(1);
    if let Err(err) = backend.present(damage, out) {
        tracing::warn!("could not show frame: {err}");
        *full_redraw = 4;
        return false;
    }
    true
}

fn push_layers(
    out: &mut Vec<OutputElement>,
    renderer: &mut GlesRenderer,
    map: &LayerMap,
    kind: WlrLayer,
    scale: Scale<f64>,
) {
    for layer in map.layers_on(kind).rev() {
        let Some(geometry) = map.layer_geometry(layer) else {
            continue;
        };
        let at = geometry.loc.to_physical_precise_round(scale);
        out.extend(AsRenderElements::<GlesRenderer>::render_elements::<OutputElement>(
            layer, renderer, at, scale, 1.0,
        ));
    }
}

/// How a window is shown in one frame.
struct View {
    /// On screen rectangle, may differ from the real frame while animating.
    rect: RectF,
    alpha: f64,
    popups: bool,
    /// Shadow strength.
    shadow: Option<f64>,
}

fn push_window(
    out: &mut Vec<OutputElement>,
    renderer: &mut GlesRenderer,
    shaders: &Shaders,
    m: &mut Managed,
    view: View,
    s: f64,
    output_size: Size<i32, Physical>,
) {
    let View {
        rect,
        alpha,
        popups,
        shadow,
    } = view;
    let Some(surface) = m.toplevel().map(|t| t.wl_surface().clone()) else {
        return;
    };
    let frame = m.frame();
    let scale = Scale::from(s);
    let bar = m.titlebar_height();
    let stretch = Scale {
        x: rect.w / frame.w,
        y: rect.h / frame.h,
    };
    let origin: Point<i32, Physical> = Point::<f64, Logical>::from((rect.x, rect.y))
        .to_physical(scale)
        .to_i32_round();
    // Client geometry starts below the titlebar.
    let content: Point<i32, Physical> =
        origin + Point::<i32, Logical>::from((0, bar)).to_physical_precise_round::<f64, i32>(scale);

    if popups {
        for (popup, offset) in PopupManager::popups_for_surface(&surface) {
            let offset: Point<i32, Physical> = (offset - popup.geometry().loc).to_physical_precise_round(scale);
            out.extend(render_elements_from_surface_tree::<_, OutputElement>(
                renderer,
                popup.wl_surface(),
                content + offset,
                scale,
                alpha as f32,
                Kind::Unspecified,
            ));
        }
    }

    if bar > 0 {
        let at = (origin.x as f64 / s, origin.y as f64 / s);
        if let Some(element) = m.titlebar.element(renderer, at, None, alpha) {
            out.push(RescaleRenderElement::from_element(element, origin, stretch).into());
        }
    }

    let radius = m.radius();
    let clip = Rectangle::<f64, Physical>::new(
        (rect.x * s, rect.y * s).into(),
        (rect.w * s, rect.h * s).into(),
    );
    let geometry: Point<i32, Physical> = m.window.geometry().loc.to_physical_precise_round(scale);
    let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
        render_elements_from_surface_tree(renderer, &surface, content - geometry, scale, alpha as f32, Kind::Unspecified);
    for element in elements {
        let scaled = RescaleRenderElement::from_element(element, origin, stretch);
        let radius = radius * s * stretch.x.min(stretch.y);
        out.push(RoundedElement::new(scaled, shaders.rounded.clone(), clip, radius, output_size).into());
    }

    if let Some(strength) = shadow {
        let radius = radius * stretch.x.min(stretch.y);
        out.push(m.shadow.element(shaders, rect, radius, strength, alpha).into());
    }
}

fn label_position(position: DockPosition, slot: RectF, size: (i32, i32), screen: (f64, f64)) -> (f64, f64) {
    let (w, h) = (size.0 as f64, size.1 as f64);
    let (cx, cy) = slot.center();
    let (x, y) = match position {
        DockPosition::Bottom => (cx - w / 2.0, slot.y - h - 8.0),
        DockPosition::Left => (slot.x + slot.w + 8.0, cy - h / 2.0),
        DockPosition::Right => (slot.x - w - 8.0, cy - h / 2.0),
    };
    (x.min(screen.0 - w - 4.0).max(4.0).round(), y.round())
}

/// Running indicator, between the icon and the screen side of the bar.
fn dot_position(position: DockPosition, slot: RectF, bar: RectF) -> (f64, f64) {
    let (cx, cy) = slot.center();
    match position {
        DockPosition::Bottom => ((cx - 2.0).round(), bar.y + bar.h - 5.0),
        DockPosition::Left => (bar.x + 1.0, (cy - 2.0).round()),
        DockPosition::Right => (bar.x + bar.w - 5.0, (cy - 2.0).round()),
    }
}
