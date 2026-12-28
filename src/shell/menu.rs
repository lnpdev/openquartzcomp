//! Popup menus, used by the menu bar, the dock and the settings window.

use crate::{
    canvas::{Align, Fonts, Layer, Weight},
    geom::RectF,
    glass::Glass,
    glyphs,
    shaders::Shadow,
    shell::Action,
    theme::{Theme, WHITE},
};

const ROW: f64 = 22.0;
const SEPARATOR: f64 = 11.0;
const PAD: f64 = 5.0;
pub const RADIUS: f64 = 6.0;

pub enum Item {
    Separator,
    Entry {
        label: String,
        shortcut: &'static str,
        /// Disabled when `None`.
        action: Option<Action>,
        /// `None` for entries that never show a checkmark.
        checked: Option<bool>,
    },
}

impl Item {
    pub fn new(label: impl Into<String>, action: Action) -> Self {
        Self::with_shortcut(label, "", Some(action))
    }

    pub fn with_shortcut(label: impl Into<String>, shortcut: &'static str, action: Option<Action>) -> Self {
        Self::Entry {
            label: label.into(),
            shortcut,
            action,
            checked: None,
        }
    }

    pub fn check(label: impl Into<String>, action: Action, checked: bool) -> Self {
        Self::Entry {
            label: label.into(),
            shortcut: "",
            action: Some(action),
            checked: Some(checked),
        }
    }

    pub fn disabled(label: impl Into<String>) -> Self {
        Self::with_shortcut(label, "", None)
    }

    fn height(&self) -> f64 {
        match self {
            Item::Separator => SEPARATOR,
            Item::Entry { .. } => ROW,
        }
    }
}

/// Which point of the menu sticks to the anchor.
#[derive(Clone, Copy)]
pub enum Anchor {
    TopLeft,
    TopRight,
    BottomCenter,
    LeftCenter,
    RightCenter,
}

pub struct Menu {
    items: Vec<Item>,
    pub rect: RectF,
    pub layer: Layer,
    pub glass: Glass,
    pub shadow: Shadow,
    /// Index of the menu bar title this menu belongs to.
    pub title: Option<usize>,
    /// Opened from the dock, which has to stay visible meanwhile.
    pub dock: bool,
    /// Space before the labels, wider when there are checkmarks.
    lead: f64,
    hover: Option<usize>,
    painted: Option<(Option<usize>, Theme)>,
}

impl Menu {
    pub fn new(
        items: Vec<Item>,
        (ax, ay): (f64, f64),
        anchor: Anchor,
        title: Option<usize>,
        screen: (f64, f64),
        fonts: &Fonts,
        scale: i32,
    ) -> Self {
        let has_checks = items
            .iter()
            .any(|item| matches!(item, Item::Entry { checked: Some(_), .. }));
        let lead = if has_checks { 21.0 } else { 9.0 };
        let label_w = items
            .iter()
            .map(|item| match item {
                Item::Separator => 0.0,
                Item::Entry { label, shortcut, .. } => {
                    let extra = if shortcut.is_empty() {
                        0.0
                    } else {
                        32.0 + fonts.measure(shortcut, 13.0, Weight::Regular)
                    };
                    fonts.measure(label, 13.0, Weight::Regular).min(300.0) + extra
                }
            })
            .fold(0.0, f64::max);
        let w = (label_w + lead + 2.0 * PAD + 12.0).max(120.0).ceil();
        let h = items.iter().map(Item::height).sum::<f64>() + 2.0 * PAD;
        let (x, y) = match anchor {
            Anchor::TopLeft => (ax, ay),
            Anchor::TopRight => (ax - w, ay),
            Anchor::BottomCenter => (ax - w / 2.0, ay - h),
            Anchor::LeftCenter => (ax, ay - h / 2.0),
            Anchor::RightCenter => (ax - w, ay - h / 2.0),
        };
        let x = x.min(screen.0 - w - 4.0).max(4.0).round();
        let y = y.min(screen.1 - h - 4.0).max(0.0).round();
        Self {
            items,
            rect: RectF::new(x, y, w, h),
            layer: Layer::new(scale),
            glass: Glass::default(),
            shadow: Shadow::default(),
            title,
            dock: false,
            lead,
            hover: None,
            painted: None,
        }
    }

    pub fn motion(&mut self, pos: (f64, f64)) {
        self.hover = None;
        if !self.rect.contains(pos) {
            return;
        }
        let mut y = self.rect.y + PAD;
        for (i, item) in self.items.iter().enumerate() {
            let h = item.height();
            if pos.1 >= y && pos.1 < y + h {
                if matches!(item, Item::Entry { action: Some(_), .. }) {
                    self.hover = Some(i);
                }
                return;
            }
            y += h;
        }
    }

    pub fn hovered_action(&self) -> Option<Action> {
        match self.items.get(self.hover?)? {
            Item::Entry { action, .. } => action.clone(),
            Item::Separator => None,
        }
    }

    pub fn update(&mut self, fonts: &Fonts, theme: &Theme) {
        let key = Some((self.hover, *theme));
        if self.painted == key {
            return;
        }
        let (rect, items, hover, lead) = (self.rect, &self.items, self.hover, self.lead);
        self.layer.paint(fonts, rect.w as i32, rect.h as i32, |c| {
            c.outline(RectF::new(0.0, 0.0, rect.w, rect.h), RADIUS, 1.0, theme.edge);
            let mut y = PAD;
            for (i, item) in items.iter().enumerate() {
                match item {
                    Item::Separator => {
                        let line = RectF::new(PAD + 9.0, y + 5.0, rect.w - 2.0 * PAD - 18.0, 1.0);
                        c.fill(line, 0.0, theme.separator);
                    }
                    Item::Entry {
                        label,
                        shortcut,
                        action,
                        checked,
                    } => {
                        let row = RectF::new(PAD, y, rect.w - 2.0 * PAD, ROW);
                        let active = hover == Some(i);
                        if active {
                            c.fill(row, 4.0, theme.accent);
                        }
                        let (fg, dim) = match (active, action) {
                            (true, _) => (WHITE, WHITE),
                            (_, None) => (theme.tertiary, theme.tertiary),
                            _ => (theme.text, theme.tertiary),
                        };
                        if *checked == Some(true) {
                            c.glyph(glyphs::CHECK, (row.x + 11.0, y + ROW / 2.0), 12.0, fg);
                        }
                        let text = RectF::new(row.x + lead, y, row.w - lead - 9.0, ROW);
                        c.text(label, text, Align::Left, 13.0, Weight::Regular, fg);
                        c.text(shortcut, text, Align::Right, 13.0, Weight::Regular, dim);
                    }
                }
                y += item.height();
            }
        });
        self.painted = key;
    }
}
