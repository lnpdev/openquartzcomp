//! Volume and brightness feedback: a square panel low on the screen.

use std::time::Instant;

use crate::{
    canvas::{Fonts, Layer},
    geom::RectF,
    glass::Glass,
    glyphs,
    system::Status,
    theme::{Theme, with_alpha},
};

const SIZE: f64 = 200.0;
pub const RADIUS: f64 = 18.0;
/// Distance to the bottom of the screen.
const BOTTOM: f64 = 140.0;
const SEGMENTS: usize = 16;
/// One press of a media key.
pub const STEP: f64 = 1.0 / SEGMENTS as f64;

const HOLD: f64 = 1.1;
const FADE: f64 = 0.35;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    Volume(f64, bool),
    Brightness(f64),
}

pub struct Osd {
    pub layer: Layer,
    pub glass: Glass,
    level: Level,
    shown: Option<Instant>,
    /// Last known volume and brightness, `None` until the first reading.
    volume: Option<Level>,
    brightness: Option<Level>,
    painted: Option<(Level, Theme)>,
}

impl Osd {
    pub fn new(scale: i32) -> Self {
        Self {
            layer: Layer::new(scale),
            glass: Glass::default(),
            level: Level::Brightness(0.0),
            shown: None,
            volume: None,
            brightness: None,
            painted: None,
        }
    }

    pub fn show(&mut self, level: Level) {
        self.level = level;
        self.shown = Some(Instant::now());
    }

    /// Compare with the last status and show what changed. `quiet` is for
    /// changes that already have a visible control under the pointer.
    pub fn watch(&mut self, status: &Status, quiet: bool) {
        let volume = status.output.map(|v| Level::Volume(v.level, v.muted));
        let brightness = status.brightness.map(Level::Brightness);
        for (last, now) in [(self.volume, volume), (self.brightness, brightness)] {
            if let (Some(last), Some(now)) = (last, now) {
                if last != now && !quiet {
                    self.show(now);
                }
            }
        }
        self.volume = volume.or(self.volume);
        self.brightness = brightness.or(self.brightness);
    }

    /// Opacity right now, 0 when there is nothing to draw.
    pub fn alpha(&self) -> f64 {
        let Some(shown) = self.shown else {
            return 0.0;
        };
        (1.0 - (shown.elapsed().as_secs_f64() - HOLD) / FADE).clamp(0.0, 1.0)
    }

    pub fn rect(&self, screen: (f64, f64)) -> RectF {
        let x = ((screen.0 - SIZE) / 2.0).round();
        let y = (screen.1 - BOTTOM - SIZE).max((screen.1 - SIZE) / 2.0).round();
        RectF::new(x, y, SIZE, SIZE)
    }

    pub fn update(&mut self, fonts: &Fonts, theme: &Theme) {
        let key = Some((self.level, *theme));
        if self.alpha() == 0.0 || self.painted == key {
            return;
        }
        let (glyph, value) = match self.level {
            Level::Volume(_, true) => (glyphs::SPEAKER_OFF, 0.0),
            Level::Volume(v, _) if v <= 0.0 => (glyphs::SPEAKER_OFF, 0.0),
            Level::Volume(v, _) if v < 0.5 => (glyphs::SPEAKER_LOW, v),
            Level::Volume(v, _) => (glyphs::SPEAKER, v),
            Level::Brightness(v) => (glyphs::SUN, v),
        };
        self.layer.paint(fonts, SIZE as i32, SIZE as i32, |c| {
            c.glyph(glyph, (SIZE / 2.0, 84.0), 96.0, theme.secondary);

            let bar = RectF::new(20.0, 168.0, 160.0, 8.0);
            c.fill(bar, 0.0, with_alpha([0, 0, 0, 255], if theme.dark { 110 } else { 40 }));
            let step = (bar.w - 1.0) / SEGMENTS as f64;
            let lit = value.clamp(0.0, 1.0) * SEGMENTS as f64;
            for i in 0..SEGMENTS {
                // The last segment may be partly filled.
                let part = (lit - i as f64).clamp(0.0, 1.0);
                if part > 0.05 {
                    let x = bar.x + 1.0 + i as f64 * step;
                    c.fill(RectF::new(x, bar.y + 1.0, (step - 1.0) * part, 6.0), 0.0, theme.text);
                }
            }
        });
        self.painted = key;
    }
}
