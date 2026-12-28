//! Mission Control: every window side by side, and the desktops on top.

use std::collections::HashMap;

use smithay::backend::renderer::element::solid::SolidColorBuffer;

use crate::{
    canvas::{Align, Fonts, Layer, Weight},
    geom::RectF,
    glass::Glass,
    theme::{MENUBAR_H, Theme},
};

const DESK_W: f64 = 96.0;
const STRIP_H: f64 = 34.0;
const STRIP_PAD: f64 = 4.0;
pub const STRIP_RADIUS: f64 = 9.0;

pub struct Mission {
    pub open: bool,
    /// Animation progress, 0 is the normal desktop.
    pub progress: f64,
    pub targets: HashMap<u64, RectF>,
    pub hovered: Option<u64>,
    pub dim: SolidColorBuffer,
    pub strip: Layer,
    pub strip_glass: Glass,
    /// Number of desktops and the current one.
    painted: Option<(usize, usize, Theme)>,
}

impl Mission {
    pub fn new(scale: i32) -> Self {
        Self {
            open: false,
            progress: 0.0,
            targets: HashMap::new(),
            hovered: None,
            dim: SolidColorBuffer::default(),
            strip: Layer::new(scale),
            strip_glass: Glass::default(),
            painted: None,
        }
    }

    pub fn visible(&self) -> bool {
        self.progress > 0.0
    }

    /// Row of desktops under the menu bar.
    pub fn strip_rect(desks: usize, screen: (f64, f64)) -> RectF {
        let w = desks as f64 * DESK_W + 2.0 * STRIP_PAD;
        RectF::new(((screen.0 - w) / 2.0).round(), MENUBAR_H as f64 + 8.0, w, STRIP_H)
    }

    pub fn desk_at(desks: usize, screen: (f64, f64), pos: (f64, f64)) -> Option<usize> {
        let r = Self::strip_rect(desks, screen);
        if desks < 2 || !r.contains(pos) {
            return None;
        }
        let i = ((pos.0 - r.x - STRIP_PAD) / DESK_W).floor().max(0.0) as usize;
        Some(i.min(desks - 1))
    }

    /// Space the windows have to leave to the strip.
    pub fn strip_height(desks: usize) -> f64 {
        if desks < 2 { 0.0 } else { STRIP_H + 8.0 }
    }

    pub fn update(&mut self, fonts: &Fonts, theme: &Theme, desks: usize, current: usize) {
        let key = Some((desks, current, *theme));
        if desks < 2 || self.painted == key {
            return;
        }
        let r = Self::strip_rect(desks, (0.0, 0.0));
        self.strip.paint(fonts, r.w as i32, r.h as i32, |c| {
            c.outline(RectF::new(0.0, 0.0, r.w, r.h), STRIP_RADIUS, 1.0, theme.edge);
            for i in 0..desks {
                let cell = RectF::new(STRIP_PAD + i as f64 * DESK_W, STRIP_PAD, DESK_W, STRIP_H - 2.0 * STRIP_PAD);
                let (fg, weight) = if i == current {
                    c.fill(cell, 6.0, theme.control);
                    (theme.text, Weight::Semibold)
                } else {
                    (theme.secondary, Weight::Regular)
                };
                c.text(&format!("Desktop {}", i + 1), cell, Align::Center, 12.0, weight, fg);
            }
        });
        self.painted = key;
    }

    /// Spread windows on a grid, keeping them roughly where they were.
    pub fn arrange(&mut self, mut windows: Vec<(u64, RectF)>, area: RectF) {
        self.targets.clear();
        let n = windows.len();
        if n == 0 {
            return;
        }
        let columns = (1..=n)
            .max_by(|a, b| Self::coverage(&windows, area, *a).total_cmp(&Self::coverage(&windows, area, *b)))
            .unwrap_or(1);
        let rows = n.div_ceil(columns);

        windows.sort_by(|a, b| a.1.center().1.total_cmp(&b.1.center().1));
        let mut index = 0;
        for row in 0..rows {
            let count = columns.min(n - index);
            let line = &mut windows[index..index + count];
            line.sort_by(|a, b| a.1.center().0.total_cmp(&b.1.center().0));
            let (cw, ch) = (area.w / count as f64, area.h / rows as f64);
            for (col, (id, rect)) in line.iter().enumerate() {
                let cell = RectF::new(area.x + col as f64 * cw, area.y + row as f64 * ch, cw, ch).inset(18.0);
                let mut target = cell.fit(rect.w, rect.h);
                // Never enlarge a small window.
                if target.w > rect.w {
                    let (cx, cy) = cell.center();
                    target = RectF::new(cx - rect.w / 2.0, cy - rect.h / 2.0, rect.w, rect.h);
                }
                self.targets.insert(*id, target);
            }
            index += count;
        }
    }

    /// Screen area used by the windows for a given number of columns.
    fn coverage(windows: &[(u64, RectF)], area: RectF, columns: usize) -> f64 {
        let rows = windows.len().div_ceil(columns);
        let cell = RectF::new(0.0, 0.0, area.w / columns as f64, area.h / rows as f64).inset(18.0);
        windows
            .iter()
            .map(|(_, r)| {
                let f = cell.fit(r.w, r.h);
                f.w.min(r.w) * f.h.min(r.h)
            })
            .sum()
    }

    pub fn window_at(&self, pos: (f64, f64)) -> Option<u64> {
        self.targets.iter().find(|(_, r)| r.contains(pos)).map(|(id, _)| *id)
    }
}
