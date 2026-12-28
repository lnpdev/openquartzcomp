//! Dock layout, magnification and painting. All positions are computed along
//! an axis first, then mapped to the screen edge the dock is attached to.

use std::{collections::HashMap, time::Instant};

use crate::{
    canvas::{Align, Fonts, Layer, Weight},
    config::{DockConfig, DockPosition},
    geom::RectF,
    glass::Glass,
    theme::{MENUBAR_H, Theme, with_alpha},
};

/// Gap between the dock and the screen edge.
const MARGIN: f64 = 4.0;
/// Size of the arrow under the name of an app.
const ARROW: f64 = 6.0;
/// How long an icon bounces when its app never shows a window.
const BOUNCE_LIMIT: f64 = 6.0;

#[derive(Clone, Debug, PartialEq)]
pub enum DockItem {
    App(String),
    Separator,
    /// A minimized window.
    Window(u64),
    Trash,
}

#[derive(Clone, Debug)]
pub struct Slot {
    pub item: DockItem,
    pub rect: RectF,
}

pub struct Dock {
    pub background: Layer,
    pub glass: Glass,
    pub label: Layer,
    pub dot: Layer,
    pub slots: Vec<Slot>,
    pub bar: RectF,
    /// Where the bar rests, whether it is hidden or magnified right now.
    pub home: RectF,
    /// 0 when the pointer is away, 1 when magnification is fully on.
    pub zoom: f64,
    /// 0 when shown, 1 when hidden past the screen edge.
    pub slide: f64,
    pub hovered: Option<DockItem>,
    /// App being dragged by the user. Its slot stays empty.
    pub dragged: Option<String>,
    pub bouncing: HashMap<String, Instant>,
    background_key: Option<(f64, f64, Vec<RectF>, Theme)>,
    label_key: Option<(String, DockPosition, Theme)>,
    dot_key: Option<bool>,
}

impl Dock {
    pub fn new(scale: i32) -> Self {
        Self {
            background: Layer::new(scale),
            glass: Glass::default(),
            label: Layer::new(scale),
            dot: Layer::new(scale),
            slots: Vec::new(),
            bar: RectF::default(),
            home: RectF::default(),
            zoom: 0.0,
            slide: 0.0,
            hovered: None,
            dragged: None,
            bouncing: HashMap::new(),
            background_key: None,
            label_key: None,
            dot_key: None,
        }
    }

    /// Padding between the bar border and the icons.
    fn padding(size: f64) -> f64 {
        (size * 0.12).round() + 2.0
    }

    /// Depth of the strip along the screen edge that belongs to the dock.
    pub fn strip(config: &DockConfig) -> f64 {
        config.size + 2.0 * Self::padding(config.size) + 2.0 * MARGIN
    }

    /// Position of the pointer along the dock axis.
    pub fn along(position: DockPosition, (x, y): (f64, f64)) -> f64 {
        match position {
            DockPosition::Bottom => x,
            DockPosition::Left | DockPosition::Right => y,
        }
    }

    /// Distance between the pointer and the screen edge of the dock.
    pub fn depth(position: DockPosition, (x, y): (f64, f64), screen: (f64, f64)) -> f64 {
        match position {
            DockPosition::Bottom => screen.1 - y,
            DockPosition::Left => x,
            DockPosition::Right => screen.0 - x,
        }
    }

    pub fn layout(&mut self, config: &DockConfig, items: Vec<DockItem>, pointer: (f64, f64), screen: (f64, f64)) {
        let position = config.position;
        let (origin, length) = match position {
            DockPosition::Bottom => (0.0, screen.0),
            _ => (MENUBAR_H as f64, screen.1 - MENUBAR_H as f64),
        };

        // Shrink when there are too many items for the screen edge.
        let units: f64 = items.iter().map(|i| if *i == DockItem::Separator { 0.3 } else { 1.08 }).sum();
        let size = config.size.min((length - 40.0) / units.max(1.0)).max(16.0);
        let pad = Self::padding(size);
        let gap = (size * 0.08).round();
        let base = |item: &DockItem| if *item == DockItem::Separator { (size * 0.22).round() } else { size };

        let total = |sizes: &[f64]| sizes.iter().sum::<f64>() + gap * sizes.len().saturating_sub(1) as f64 + 2.0 * pad;
        let rest: Vec<f64> = items.iter().map(base).collect();
        let rest_total = total(&rest);
        let rest_start = origin + (length - rest_total) / 2.0;

        let mut sizes = rest.clone();
        let mut start = rest_start;
        if self.zoom > 0.0 && config.magnification {
            let p = Self::along(position, pointer).clamp(rest_start, rest_start + rest_total);
            let reach = size * 2.6;
            let extra = (config.magnified_size - size).max(0.0) * self.zoom;
            let mut edge = rest_start + pad;
            for (i, item) in items.iter().enumerate() {
                let distance = (p - (edge + rest[i] / 2.0)).abs();
                if *item != DockItem::Separator && distance < reach {
                    let wave = (std::f64::consts::FRAC_PI_2 * distance / reach).cos().powi(2);
                    sizes[i] += extra * wave;
                }
                edge += rest[i] + gap;
            }
            // Shift the bar so the point under the cursor does not move.
            let mut old = rest_start + pad;
            let mut new = pad;
            let mut mapped = p - rest_start;
            for i in 0..items.len() {
                if p >= old {
                    let t = (p - old) / (rest[i] + gap);
                    mapped = new + t.min(1.0) * (sizes[i] + gap);
                }
                old += rest[i] + gap;
                new += sizes[i] + gap;
            }
            if p > old - gap {
                mapped = total(&sizes) - (rest_start + rest_total - p);
            }
            start = p - mapped;
        }

        let thickness = size + 2.0 * pad;
        let away = self.slide * (thickness + MARGIN + 12.0);
        let place = |at: f64, len: f64, inset: f64, depth: f64| match position {
            DockPosition::Bottom => RectF::new(at, screen.1 - inset - depth + away, len, depth),
            DockPosition::Left => RectF::new(inset - away, at, depth, len),
            DockPosition::Right => RectF::new(screen.0 - inset - depth + away, at, depth, len),
        };

        self.bar = place(start.round(), total(&sizes).round(), MARGIN, thickness);
        let resting = place(rest_start.round(), rest_total.round(), MARGIN, thickness);
        self.home = match position {
            DockPosition::Bottom => resting.offset(0.0, -away),
            DockPosition::Left => resting.offset(away, 0.0),
            DockPosition::Right => resting.offset(-away, 0.0),
        };
        let mut at = start + pad;
        self.slots = items
            .into_iter()
            .zip(&sizes)
            .map(|(item, len)| {
                let depth = if item == DockItem::Separator { size } else { *len };
                let rect = place(at, *len, MARGIN + pad, depth);
                at += len + gap;
                Slot { item, rect }
            })
            .collect();
    }

    pub fn slot(&self, item: &DockItem) -> Option<RectF> {
        self.slots.iter().find(|s| s.item == *item).map(|s| s.rect)
    }

    /// True when the pointer is over the bar, a magnified icon, or the strip
    /// between the bar and the screen edge.
    pub fn contains(&self, position: DockPosition, pos: (f64, f64)) -> bool {
        let b = self.bar;
        let zone = match position {
            DockPosition::Bottom => RectF::new(b.x, b.y, b.w, b.h + MARGIN),
            DockPosition::Left => RectF::new(b.x - MARGIN, b.y, b.w + MARGIN, b.h),
            DockPosition::Right => RectF::new(b.x, b.y, b.w + MARGIN, b.h),
        };
        zone.contains(pos) || self.slots.iter().any(|s| s.rect.contains(pos))
    }

    /// Item under the pointer, ignoring small gaps between icons.
    pub fn item_at(&self, position: DockPosition, pos: (f64, f64)) -> Option<DockItem> {
        let p = Self::along(position, pos);
        self.slots
            .iter()
            .find(|s| {
                let (a, len) = match position {
                    DockPosition::Bottom => (s.rect.x, s.rect.w),
                    _ => (s.rect.y, s.rect.h),
                };
                // The separator is thin, give it a wider target.
                let slack = if s.item == DockItem::Separator { 4.0 } else { 1.0 };
                p >= a - slack && p < a + len + slack
            })
            .map(|s| s.item.clone())
    }

    /// Offset of a bouncing icon, away from the screen edge.
    pub fn bounce(&self, key: &str) -> f64 {
        let Some(start) = self.bouncing.get(key) else {
            return 0.0;
        };
        let t = start.elapsed().as_secs_f64();
        let height = self.bar.w.min(self.bar.h) * 0.42;
        (t * std::f64::consts::PI / 0.62).sin().abs() * height
    }

    pub fn expire_bounces(&mut self) {
        self.bouncing.retain(|_, start| start.elapsed().as_secs_f64() < BOUNCE_LIMIT);
    }

    pub fn radius(&self) -> f64 {
        self.bar.w.min(self.bar.h) * 0.28
    }

    pub fn paint(&mut self, fonts: &Fonts, theme: &Theme, position: DockPosition, label: Option<String>) {
        let bar = self.bar;
        let separators: Vec<RectF> = self
            .slots
            .iter()
            .filter(|s| s.item == DockItem::Separator)
            .map(|s| s.rect.offset(-bar.x, -bar.y))
            .collect();
        let radius = self.radius();
        // Only the shape matters, not where the bar is while it slides.
        let key = Some((bar.w, bar.h, separators.clone(), *theme));
        if self.background_key != key {
            self.background.paint(fonts, bar.w as i32, bar.h as i32, |c| {
                c.outline(RectF::new(0.0, 0.0, bar.w, bar.h), radius, 1.0, theme.edge);
                for s in &separators {
                    let (cx, cy) = s.center();
                    let line = match position {
                        DockPosition::Bottom => RectF::new(cx.round(), s.y + s.h * 0.1, 1.0, s.h * 0.8),
                        _ => RectF::new(s.x + s.w * 0.1, cy.round(), s.w * 0.8, 1.0),
                    };
                    c.fill(line, 0.0, with_alpha(theme.text, 64));
                }
            });
            self.background_key = key;
        }

        if self.dot_key != Some(theme.dark) {
            self.dot.paint(fonts, 4, 4, |c| c.circle(2.0, 2.0, 2.0, with_alpha(theme.text, 204)));
            self.dot_key = Some(theme.dark);
        }

        let label_key = label.map(|text| (text, position, *theme));
        if label_key != self.label_key {
            if let Some((text, ..)) = &label_key {
                let w = fonts.measure(text, 13.0, Weight::Regular).min(320.0).ceil() + 24.0;
                let h = 26.0;
                // Room for the arrow on the side that faces the dock.
                let a = ARROW;
                let (body, tip) = match position {
                    DockPosition::Bottom => (RectF::new(0.0, 0.0, w, h), (w / 2.0, h + a)),
                    DockPosition::Left => (RectF::new(a, 0.0, w, h), (0.0, h / 2.0)),
                    DockPosition::Right => (RectF::new(0.0, 0.0, w, h), (w + a, h / 2.0)),
                };
                let (full_w, full_h) = match position {
                    DockPosition::Bottom => (w, h + a),
                    _ => (w + a, h),
                };
                self.label.paint(fonts, full_w as i32, full_h as i32, |c| {
                    c.fill(body, 6.0, theme.tooltip);
                    let base = match position {
                        DockPosition::Bottom => [(tip.0 - a, h), (tip.0 + a, h)],
                        DockPosition::Left => [(a, tip.1 - a), (a, tip.1 + a)],
                        DockPosition::Right => [(w, tip.1 - a), (w, tip.1 + a)],
                    };
                    c.polygon(&[base[0], tip, base[1]], theme.tooltip);
                    let inner = RectF::new(body.x + 11.0, 0.0, w - 22.0, h);
                    c.text(text, inner, Align::Center, 13.0, Weight::Regular, theme.text);
                });
            }
            self.label_key = label_key;
        }
    }

    pub fn has_label(&self) -> bool {
        self.label_key.is_some()
    }
}
