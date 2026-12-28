//! Per-window state kept next to the smithay `Window`: decoration, animation,
//! and what is needed to restore a window.

use std::time::Instant;

use smithay::{
    desktop::Window,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point, Rectangle, Size},
    wayland::shell::xdg::ToplevelSurface,
};

use crate::{
    canvas::{Align, Canvas, Fonts, Layer, Weight},
    geom::{RectF, ease_out},
    shaders::Shadow,
    theme::{self, LIGHT_D, LIGHT_STEP, LIGHT_X, TITLEBAR_H, Theme, WINDOW_RADIUS},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    Close,
    Minimize,
    Zoom,
}

const LIGHTS: [Light; 3] = [Light::Close, Light::Minimize, Light::Zoom];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edges {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

/// Spot a window can fill on its own, menu bar and dock excluded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Fill,
    Left,
    Right,
}

impl Place {
    /// Whole frame, titlebar included.
    pub fn frame(self, area: RectF) -> RectF {
        let half = (area.w / 2.0).floor();
        match self {
            Place::Fill => area,
            Place::Left => RectF::new(area.x, area.y, half, area.h),
            Place::Right => RectF::new(area.x + half, area.y, area.w - half, area.h),
        }
    }
}

/// Transition from a past frame to wherever the window is now.
pub struct Anim {
    pub from: RectF,
    pub alpha: f64,
    pub start: Instant,
    pub secs: f64,
}

impl Anim {
    pub fn new(from: RectF, alpha: f64, secs: f64) -> Self {
        Self {
            from,
            alpha,
            start: Instant::now(),
            secs,
        }
    }

    fn progress(&self) -> f64 {
        self.start.elapsed().as_secs_f64() / self.secs
    }
}

/// Interactive resize in flight. Left and top edges move the window once the
/// client commits its new size.
#[derive(Clone, Copy)]
pub struct Resizing {
    pub edges: Edges,
    pub start: Rectangle<i32, Logical>,
    pub finished: bool,
}

pub struct Managed {
    pub id: u64,
    pub window: Window,
    pub title: String,
    /// Dock key: a desktop entry id, or the raw app_id.
    pub key: String,
    /// Top left corner of the client geometry, titlebar excluded.
    pub loc: Point<i32, Logical>,
    pub mapped: bool,
    pub minimized: bool,
    pub hidden: bool,
    /// Desktop the window belongs to.
    pub desk: usize,
    /// That desktop is not the current one.
    pub away: bool,
    pub place: Option<Place>,
    pub fullscreen: bool,
    /// Client rectangle to return to, without place or full screen.
    pub restore: Option<Rectangle<i32, Logical>>,
    pub resizing: Option<Resizing>,
    pub anim: Option<Anim>,
    pub lights_hovered: bool,
    pub titlebar: Layer,
    pub shadow: Shadow,
    titlebar_key: Option<(i32, String, bool, bool, Theme)>,
}

impl Managed {
    pub fn new(id: u64, window: Window, scale: i32) -> Self {
        Self {
            id,
            window,
            title: String::new(),
            key: String::new(),
            loc: (0, 0).into(),
            mapped: false,
            minimized: false,
            hidden: false,
            desk: 0,
            away: false,
            place: None,
            fullscreen: false,
            restore: None,
            resizing: None,
            anim: None,
            lights_hovered: false,
            titlebar: Layer::new(scale),
            shadow: Shadow::default(),
            titlebar_key: None,
        }
    }

    /// Start over with a new output scale.
    pub fn rescale(&mut self, scale: i32) {
        self.titlebar = Layer::new(scale);
        self.titlebar_key = None;
    }

    /// Visible on its own desktop, whichever is on screen.
    pub fn shown(&self) -> bool {
        self.mapped && !self.minimized && !self.hidden
    }

    pub fn visible(&self) -> bool {
        self.shown() && !self.away
    }

    pub fn maximized(&self) -> bool {
        self.place == Some(Place::Fill)
    }

    /// Client rectangle for the place of the window, if it has one.
    pub fn placed_rect(&self, area: RectF) -> Option<Rectangle<i32, Logical>> {
        let r = self.place?.frame(area);
        Some(Rectangle::new(
            (r.x as i32, r.y as i32 + TITLEBAR_H).into(),
            (r.w as i32, (r.h as i32 - TITLEBAR_H).max(1)).into(),
        ))
    }

    pub fn toplevel(&self) -> Option<&ToplevelSurface> {
        self.window.toplevel()
    }

    pub fn is_surface(&self, surface: &WlSurface) -> bool {
        self.toplevel().is_some_and(|t| t.wl_surface() == surface)
    }

    /// Every window gets our titlebar, whatever the client would prefer.
    pub fn titlebar_height(&self) -> i32 {
        if self.fullscreen { 0 } else { TITLEBAR_H }
    }

    pub fn size(&self) -> Size<i32, Logical> {
        self.window.geometry().size
    }

    pub fn client_rect(&self) -> Rectangle<i32, Logical> {
        Rectangle::new(self.loc, self.size())
    }

    /// Whole window, titlebar included.
    pub fn frame(&self) -> RectF {
        let size = self.size();
        let bar = self.titlebar_height();
        RectF::new(
            self.loc.x as f64,
            (self.loc.y - bar) as f64,
            size.w.max(1) as f64,
            (size.h + bar).max(1) as f64,
        )
    }

    /// Rectangle and opacity to draw right now, on the way to `target`.
    pub fn animated(&self, target: RectF) -> (RectF, f64) {
        match &self.anim {
            Some(anim) if anim.progress() < 1.0 => {
                let t = ease_out(anim.progress());
                (anim.from.lerp(&target, t), anim.alpha + (1.0 - anim.alpha) * t)
            }
            _ => (target, 1.0),
        }
    }

    pub fn expire_anim(&mut self) {
        if self.anim.as_ref().is_some_and(|a| a.progress() >= 1.0) {
            self.anim = None;
        }
    }

    pub fn radius(&self) -> f64 {
        if self.fullscreen { 0.0 } else { WINDOW_RADIUS }
    }

    /// Area around the three buttons that reveals their symbols.
    pub fn lights_area(&self) -> RectF {
        let f = self.frame();
        RectF::new(f.x + LIGHT_X - 4.0, f.y + 5.0, LIGHT_STEP * 3.0 + 4.0, TITLEBAR_H as f64 - 10.0)
    }

    pub fn light_at(&self, pos: (f64, f64)) -> Option<Light> {
        let f = self.frame();
        LIGHTS.into_iter().enumerate().find_map(|(i, light)| {
            let x = f.x + LIGHT_X + LIGHT_D / 2.0 + i as f64 * LIGHT_STEP;
            let y = f.y + TITLEBAR_H as f64 / 2.0;
            ((pos.0 - x).hypot(pos.1 - y) <= LIGHT_D / 2.0 + 2.0).then_some(light)
        })
    }

    /// Resize edges under the pointer, just outside of the frame.
    pub fn edges_at(&self, pos: (f64, f64)) -> Option<Edges> {
        const REACH: f64 = 7.0;
        const CORNER: f64 = 16.0;
        let f = self.frame();
        if self.maximized() || self.fullscreen || f.contains(pos) || !f.inset(-REACH).contains(pos) {
            return None;
        }
        let (r, b) = (f.x + f.w, f.y + f.h);
        let near_x = (pos.0 < f.x + CORNER, pos.0 > r - CORNER);
        let near_y = (pos.1 < f.y + CORNER, pos.1 > b - CORNER);
        let side = pos.0 < f.x || pos.0 >= r;
        let cap = pos.1 < f.y || pos.1 >= b;
        Some(Edges {
            left: pos.0 < f.x || (cap && near_x.0),
            right: pos.0 >= r || (cap && near_x.1),
            top: pos.1 < f.y || (side && near_y.0),
            bottom: pos.1 >= b || (side && near_y.1),
        })
    }

    pub fn paint_titlebar(&mut self, fonts: &Fonts, theme: &Theme, focused: bool) {
        if self.titlebar_height() == 0 {
            return;
        }
        let width = self.size().w;
        let key = Some((width, self.title.clone(), focused, self.lights_hovered, *theme));
        if self.titlebar_key == key {
            return;
        }
        let (title, hovered) = (&self.title, self.lights_hovered);
        self.titlebar.paint(fonts, width, TITLEBAR_H, |c| {
            let (w, h) = (width as f64, TITLEBAR_H as f64);
            let bg = if focused { theme.titlebar } else { theme.titlebar_idle };
            // Taller than the bar so only the top corners are rounded.
            c.fill(RectF::new(0.0, 0.0, w, h + 2.0 * WINDOW_RADIUS), WINDOW_RADIUS, bg);
            c.fill(RectF::new(0.0, h - 1.0, w, 1.0), 0.0, theme.separator);

            for (i, light) in LIGHTS.into_iter().enumerate() {
                let x = LIGHT_X + LIGHT_D / 2.0 + i as f64 * LIGHT_STEP;
                draw_light(c, (x, h / 2.0), light, focused || hovered, hovered, theme);
            }

            // Centered in the bar, but never under the buttons.
            let side = LIGHT_X + LIGHT_STEP * 3.0 + 8.0;
            let room = RectF::new(side, 0.0, (w - 2.0 * side).max(0.0), h);
            let fg = if focused { theme.text } else { theme.tertiary };
            c.text(title, room, Align::Center, 13.0, Weight::Bold, fg);
        });
        self.titlebar_key = key;
    }
}

/// One traffic light. `lit` gives it its color, `symbol` shows what it does.
pub fn draw_light(c: &mut Canvas, (x, y): (f64, f64), light: Light, lit: bool, symbol: bool, theme: &Theme) {
    let color = match light {
        _ if !lit => theme.light_idle,
        Light::Close => theme::RED,
        Light::Minimize => theme::YELLOW,
        Light::Zoom => theme::GREEN,
    };
    c.circle(x, y, LIGHT_D / 2.0, color);
    c.ring(x, y, LIGHT_D / 2.0 - 0.25, 0.5, [0, 0, 0, 40]);
    if !symbol {
        return;
    }
    // Symbols are a darker shade of the button.
    match light {
        Light::Close => {
            let ink = [120, 20, 16, 230];
            c.line(&[(x - 2.1, y - 2.1), (x + 2.1, y + 2.1)], 1.3, ink);
            c.line(&[(x + 2.1, y - 2.1), (x - 2.1, y + 2.1)], 1.3, ink);
        }
        Light::Minimize => c.line(&[(x - 2.7, y), (x + 2.7, y)], 1.5, [134, 86, 4, 230]),
        Light::Zoom => {
            let ink = [12, 94, 20, 230];
            c.polygon(&[(x - 2.8, y - 2.8), (x + 1.4, y - 2.8), (x - 2.8, y + 1.4)], ink);
            c.polygon(&[(x + 2.8, y + 2.8), (x - 1.4, y + 2.8), (x + 2.8, y - 1.4)], ink);
        }
    }
}
