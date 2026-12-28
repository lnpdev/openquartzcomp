//! The bar at the top of the screen.

use crate::{
    apps::LOGO_SVG,
    canvas::{Align, Canvas, Fonts, Layer, Weight},
    geom::RectF,
    glass::Glass,
    glyphs,
    system::{Battery, Status},
    theme::{MENUBAR_H, Rgba, Theme, WHITE, with_alpha},
};

pub const TITLE_SHELL: usize = 0;
pub const TITLE_APP: usize = 1;
pub const TITLE_WINDOW: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BarHit {
    Title(usize),
    Spotlight,
    Wifi,
    Empty,
}

/// What the bar shows, repainted when any of it changes.
#[derive(Clone, PartialEq)]
struct Content {
    width: i32,
    app: Option<String>,
    clock: String,
    open: Option<usize>,
    battery: Option<Battery>,
    wifi: Option<bool>,
    ink: Rgba,
}

pub struct Menubar {
    pub layer: Layer,
    pub glass: Glass,
    /// Clickable area of each title.
    pub titles: Vec<RectF>,
    spotlight: RectF,
    wifi: RectF,
    content: Option<Content>,
}

impl Menubar {
    pub fn new(scale: i32) -> Self {
        Self {
            layer: Layer::new(scale),
            glass: Glass::default(),
            titles: Vec::new(),
            spotlight: RectF::default(),
            wifi: RectF::default(),
            content: None,
        }
    }

    pub fn hit(&self, pos: (f64, f64)) -> BarHit {
        if let Some(i) = self.titles.iter().position(|r| r.contains(pos)) {
            BarHit::Title(i)
        } else if self.spotlight.contains(pos) {
            BarHit::Spotlight
        } else if self.wifi.contains(pos) {
            BarHit::Wifi
        } else {
            BarHit::Empty
        }
    }

    /// The bar follows the wallpaper, not the light or dark mode.
    pub fn tint(theme: &Theme, bright: bool, opaque: bool) -> Rgba {
        match (opaque, theme.dark, bright) {
            (true, true, _) => [30, 30, 30, 255],
            (true, false, _) => [246, 246, 246, 255],
            (false, _, true) => [255, 255, 255, 64],
            (false, _, false) => [0, 0, 0, 48],
        }
    }

    /// `app` is the active one. On the bare desktop there is only the logo.
    pub fn update(
        &mut self,
        fonts: &Fonts,
        width: i32,
        app: Option<String>,
        open: Option<usize>,
        status: &Status,
        dark_ink: bool,
    ) {
        let content = Content {
            width,
            app,
            clock: chrono::Local::now().format("%a %-d %b  %H:%M").to_string(),
            open,
            battery: status.battery,
            wifi: status.wifi,
            ink: if dark_ink { [0, 0, 0, 217] } else { WHITE },
        };
        if self.content.as_ref() == Some(&content) {
            return;
        }

        let h = MENUBAR_H as f64;
        self.titles.clear();
        self.titles.push(RectF::new(10.0, 0.0, 36.0, h));
        let labels = match &content.app {
            Some(app) => vec![
                (TITLE_APP, app.as_str(), Weight::Bold),
                (TITLE_WINDOW, "Window", Weight::Regular),
            ],
            None => Vec::new(),
        };
        let mut x = 46.0;
        for &(_, label, weight) in &labels {
            let w = fonts.measure(label, 13.0, weight).min(260.0).ceil() + 22.0;
            self.titles.push(RectF::new(x, 0.0, w, h));
            x += w;
        }

        // From the right: clock, search, Wi-Fi, battery.
        let clock_w = fonts.measure(&content.clock, 13.0, Weight::Regular).ceil();
        let clock = RectF::new(width as f64 - 14.0 - clock_w, 0.0, clock_w, h);
        self.spotlight = RectF::new(clock.x - 40.0, 0.0, 30.0, h);
        self.wifi = if status.wifi.is_some() {
            RectF::new(self.spotlight.x - 32.0, 0.0, 32.0, h)
        } else {
            RectF::new(self.spotlight.x, 0.0, 0.0, h)
        };

        let (titles, spotlight, wifi) = (&self.titles, self.spotlight, self.wifi);
        self.layer.paint(fonts, width, MENUBAR_H, |c| {
            let ink = content.ink;
            if let Some(r) = open.and_then(|i| titles.get(i)) {
                c.fill(*r, 5.0, with_alpha(ink, 46));
            }
            c.svg(LOGO_SVG, titles[TITLE_SHELL].center(), 19.0);
            for &(i, label, weight) in &labels {
                let r = RectF::new(titles[i].x + 11.0, 0.0, titles[i].w - 22.0, h);
                c.text(label, r, Align::Left, 13.0, weight, ink);
            }

            c.text(&content.clock, clock, Align::Right, 13.0, Weight::Regular, ink);
            c.glyph(glyphs::SEARCH, spotlight.center(), 15.0, ink);
            if let Some(on) = content.wifi {
                let glyph = if on { glyphs::WIFI } else { glyphs::WIFI_OFF };
                c.glyph(glyph, wifi.center(), 17.0, ink);
            }
            if let Some(battery) = content.battery {
                draw_battery(c, wifi.x - 6.0, h, battery, ink);
            }
        });
        self.content = Some(content);
    }
}

/// Battery gauge and percentage, right-aligned on `right`.
fn draw_battery(c: &mut Canvas, right: f64, h: f64, battery: Battery, ink: Rgba) {
    let body = RectF::new(right - 26.0, h / 2.0 - 6.0, 23.0, 12.0);
    c.outline(body, 3.6, 1.0, with_alpha(ink, 115));
    c.fill(RectF::new(right - 2.0, h / 2.0 - 2.0, 1.5, 4.0), 0.75, with_alpha(ink, 128));
    let inner = body.inset(2.0);
    let level = battery.percent as f64 / 100.0;
    let fill = if battery.percent <= 10 && !battery.charging {
        [255, 59, 48, 255]
    } else {
        ink
    };
    c.fill(RectF::new(inner.x, inner.y, (inner.w * level).max(1.5), inner.h), 1.8, fill);
    if battery.charging {
        // Inverted against the filled part.
        let bolt = if ink == WHITE { [0, 0, 0, 230] } else { WHITE };
        c.glyph(glyphs::BOLT, body.center(), 11.0, bolt);
    }
    let label = format!("{}%", battery.percent);
    let r = RectF::new(body.x - 50.0, 0.0, 45.0, h);
    c.text(&label, r, Align::Right, 12.0, Weight::Regular, ink);
}
