//! Command+Tab application switcher.

use crate::{
    apps::Apps,
    canvas::{Align, Fonts, Layer, Weight},
    geom::RectF,
    glass::Glass,
    theme::{Theme, with_alpha},
};

const PAD: f64 = 20.0;
const LABEL: f64 = 24.0;
pub const RADIUS: f64 = 20.0;

pub struct Switcher {
    /// App keys, most recently used first.
    pub keys: Vec<String>,
    pub selected: usize,
    pub layer: Layer,
    pub glass: Glass,
    painted: Option<(usize, Theme)>,
}

impl Switcher {
    pub fn new(keys: Vec<String>, scale: i32) -> Self {
        Self {
            keys,
            selected: 0,
            layer: Layer::new(scale),
            glass: Glass::default(),
            painted: None,
        }
    }

    pub fn step(&mut self, back: bool) {
        let n = self.keys.len();
        if n > 0 {
            self.selected = (self.selected + if back { n - 1 } else { 1 }) % n;
        }
    }

    fn cell(&self, screen: (f64, f64)) -> f64 {
        ((screen.0 - 120.0) / self.keys.len().max(1) as f64).min(128.0)
    }

    pub fn rect(&self, screen: (f64, f64)) -> RectF {
        let cell = self.cell(screen);
        let w = (cell * self.keys.len() as f64 + 2.0 * PAD).max(200.0);
        let h = cell + PAD + LABEL + 8.0;
        RectF::new(((screen.0 - w) / 2.0).round(), ((screen.1 - h) / 2.0).round(), w, h)
    }

    fn local_cell(&self, screen: (f64, f64), i: usize) -> RectF {
        let cell = self.cell(screen);
        let w = self.rect(screen).w;
        let left = (w - cell * self.keys.len() as f64) / 2.0;
        RectF::new(left + i as f64 * cell, PAD, cell, cell)
    }

    pub fn icon_rect(&self, screen: (f64, f64), i: usize) -> RectF {
        let r = self.rect(screen);
        self.local_cell(screen, i).offset(r.x, r.y).inset(8.0)
    }

    pub fn update(&mut self, fonts: &Fonts, theme: &Theme, apps: &Apps, screen: (f64, f64)) {
        let key = Some((self.selected, *theme));
        if self.painted == key {
            return;
        }
        let r = self.rect(screen);
        let highlight = self.local_cell(screen, self.selected);
        let name = self.keys.get(self.selected).map(|k| apps.name(k)).unwrap_or_default();
        self.layer.paint(fonts, r.w as i32, r.h as i32, |c| {
            c.outline(RectF::new(0.0, 0.0, r.w, r.h), RADIUS, 1.0, theme.edge);
            c.fill(highlight, 12.0, with_alpha(theme.text, 40));
            let w = fonts.measure(&name, 13.0, Weight::Regular) + 2.0;
            let x = (highlight.center().0 - w / 2.0).min(r.w - w - 12.0).max(12.0);
            let label = RectF::new(x, highlight.y + highlight.h + 2.0, w, LABEL);
            c.text(&name, label, Align::Left, 13.0, Weight::Regular, theme.text);
        });
        self.painted = key;
    }
}
