//! Application search panel.

use crate::{
    apps::Apps,
    canvas::{Align, Fonts, Layer, Weight},
    geom::RectF,
    glass::Glass,
    glyphs,
    shaders::Shadow,
    theme::{Theme, WHITE},
};

const WIDTH: f64 = 680.0;
const FIELD: f64 = 54.0;
const HEADER: f64 = 26.0;
const ROW: f64 = 40.0;
const LIMIT: usize = 7;
const TEXT: f64 = 24.0;
pub const RADIUS: f64 = 12.0;

pub struct Spotlight {
    pub query: String,
    pub results: Vec<String>,
    pub selected: usize,
    pub layer: Layer,
    pub glass: Glass,
    pub shadow: Shadow,
    key: Option<(String, Vec<String>, usize, Theme)>,
}

impl Spotlight {
    pub fn new(scale: i32) -> Self {
        Self {
            query: String::new(),
            results: Vec::new(),
            selected: 0,
            layer: Layer::new(scale),
            glass: Glass::default(),
            shadow: Shadow::default(),
            key: None,
        }
    }

    pub fn edit(&mut self, apps: &Apps, change: impl FnOnce(&mut String)) {
        change(&mut self.query);
        self.results = apps.search(&self.query, LIMIT);
        self.selected = 0;
    }

    pub fn step(&mut self, down: bool) {
        if self.results.is_empty() {
            return;
        }
        let last = self.results.len() - 1;
        self.selected = if down {
            (self.selected + 1).min(last)
        } else {
            self.selected.saturating_sub(1)
        };
    }

    pub fn rect(&self, screen: (f64, f64)) -> RectF {
        let rows = self.results.len() as f64;
        let h = FIELD + if rows > 0.0 { HEADER + rows * ROW + 8.0 } else { 0.0 };
        RectF::new(((screen.0 - WIDTH) / 2.0).round(), (screen.1 * 0.22).round(), WIDTH, h)
    }

    pub fn row_at(&self, screen: (f64, f64), pos: (f64, f64)) -> Option<usize> {
        let r = self.rect(screen);
        if !r.contains(pos) {
            return None;
        }
        let row = (pos.1 - r.y - FIELD - HEADER) / ROW;
        (row >= 0.0 && (row as usize) < self.results.len()).then_some(row as usize)
    }

    pub fn icon_rect(&self, screen: (f64, f64), row: usize) -> RectF {
        let r = self.rect(screen);
        RectF::new(r.x + 16.0, r.y + FIELD + HEADER + row as f64 * ROW + 5.0, 30.0, 30.0)
    }

    pub fn update(&mut self, fonts: &Fonts, theme: &Theme, apps: &Apps, screen: (f64, f64)) {
        let key = Some((self.query.clone(), self.results.clone(), self.selected, *theme));
        if self.key == key {
            return;
        }
        let r = self.rect(screen);
        let (query, results, selected) = (&self.query, &self.results, self.selected);
        self.layer.paint(fonts, r.w as i32, r.h as i32, |c| {
            c.outline(RectF::new(0.0, 0.0, r.w, r.h), RADIUS, 1.0, theme.edge);

            c.glyph(glyphs::SEARCH, (30.0, FIELD / 2.0), 24.0, theme.secondary);
            let field = RectF::new(54.0, 0.0, r.w - 74.0, FIELD);
            if query.is_empty() {
                c.text("Spotlight Search", field, Align::Left, TEXT, Weight::Regular, theme.tertiary);
            } else {
                c.text(query, field, Align::Left, TEXT, Weight::Regular, theme.text);
            }
            let caret = field.x + fonts.measure(query, TEXT, Weight::Regular).min(field.w) + 1.0;
            c.fill(RectF::new(caret, 14.0, 2.0, 26.0), 1.0, theme.accent);

            if results.is_empty() {
                return;
            }
            c.fill(RectF::new(0.0, FIELD - 1.0, r.w, 1.0), 0.0, theme.separator);
            let header = RectF::new(18.0, FIELD + 2.0, 300.0, HEADER - 2.0);
            c.text("Applications", header, Align::Left, 11.0, Weight::Semibold, theme.secondary);
            for (i, id) in results.iter().enumerate() {
                let row = RectF::new(8.0, FIELD + HEADER + i as f64 * ROW, r.w - 16.0, ROW);
                let active = i == selected;
                if active {
                    c.fill(row, 6.0, theme.accent);
                }
                let fg = if active { WHITE } else { theme.text };
                let label = RectF::new(56.0, row.y, r.w - 80.0, ROW);
                c.text(&apps.name(id), label, Align::Left, 14.0, Weight::Regular, fg);
            }
        });
        self.key = key;
    }
}
