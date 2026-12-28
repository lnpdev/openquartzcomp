//! Notifications, stacked under the right end of the menu bar.

use std::time::Instant;

use crate::{
    bus::Note,
    canvas::{Align, Fonts, Layer, Weight},
    geom::{RectF, ease_out},
    glass::Glass,
    shaders::Shadow,
    theme::{MENUBAR_H, Theme},
};

const WIDTH: f64 = 344.0;
const HEIGHT: f64 = 78.0;
const MARGIN: f64 = 12.0;
const GAP: f64 = 10.0;
const ICON: f64 = 40.0;
const TEXT_X: f64 = 64.0;
pub const RADIUS: f64 = 16.0;

const MOST: usize = 4;
const ENTER: f64 = 0.35;
const LEAVE: f64 = 0.3;

pub struct Banner {
    pub note: Note,
    born: Instant,
    pub layer: Layer,
    pub glass: Glass,
    pub shadow: Shadow,
    painted: Option<Theme>,
}

impl Banner {
    /// Key for `Icons`.
    pub fn icon(&self) -> &str {
        if self.note.icon.is_empty() {
            &self.note.app
        } else {
            &self.note.icon
        }
    }

    fn age(&self) -> f64 {
        self.born.elapsed().as_secs_f64()
    }

    fn expired(&self) -> bool {
        !self.note.urgent && self.age() >= self.note.hold
    }

    /// 0 when off screen, 1 when in place.
    fn shown(&self) -> f64 {
        let left = if self.note.urgent {
            f64::INFINITY
        } else {
            self.note.hold - self.age()
        };
        ease_out((self.age() / ENTER).min(left / LEAVE))
    }

    fn paint(&mut self, fonts: &Fonts, theme: &Theme) {
        if self.painted == Some(*theme) {
            return;
        }
        let note = &self.note;
        self.layer.paint(fonts, WIDTH as i32, HEIGHT as i32, |c| {
            c.outline(RectF::new(0.0, 0.0, WIDTH, HEIGHT), RADIUS, 1.0, theme.edge);
            let w = WIDTH - TEXT_X - 14.0;
            let title = if note.title.is_empty() { &note.app } else { &note.title };
            let lines = wrap(fonts, &note.body, w);
            // Centered as a block, whatever the number of lines.
            let mut y = (HEIGHT - 17.0 * (lines.len() + 1) as f64) / 2.0;
            c.text(title, RectF::new(TEXT_X, y, w, 17.0), Align::Left, 13.0, Weight::Semibold, theme.text);
            for line in &lines {
                y += 17.0;
                c.text(line, RectF::new(TEXT_X, y, w, 17.0), Align::Left, 13.0, Weight::Regular, theme.text);
            }
        });
        self.painted = Some(*theme);
    }
}

/// Up to two lines. The last one is shortened when it is drawn.
fn wrap(fonts: &Fonts, text: &str, width: f64) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) => {
                let longer = format!("{line} {word}");
                let last = lines.len() == 2;
                if last || fonts.measure(&longer, 13.0, Weight::Regular) <= width {
                    *lines.last_mut().unwrap() = longer;
                } else {
                    lines.push(word.to_string());
                }
            }
            None => lines.push(word.to_string()),
        }
        // Nothing past this point would be visible.
        if lines.len() == 2 && lines[1].len() > 200 {
            break;
        }
    }
    lines
}

#[derive(Default)]
pub struct Banners {
    pub list: Vec<Banner>,
}

impl Banners {
    pub fn push(&mut self, note: Note, scale: i32) {
        self.list.retain(|b| b.note.id != note.id);
        self.list.insert(
            0,
            Banner {
                note,
                born: Instant::now(),
                layer: Layer::new(scale),
                glass: Glass::default(),
                shadow: Shadow::default(),
                painted: None,
            },
        );
    }

    /// Paint what is new and return the ids of the ones that left.
    pub fn update(&mut self, fonts: &Fonts, theme: &Theme) -> Vec<u32> {
        let mut gone = Vec::new();
        let mut place = 0;
        self.list.retain(|b| {
            place += 1;
            let keep = place <= MOST && !b.expired();
            if !keep {
                gone.push(b.note.id);
            }
            keep
        });
        for banner in &mut self.list {
            banner.paint(fonts, theme);
        }
        gone
    }

    pub fn remove(&mut self, id: u32) -> Option<Note> {
        let i = self.list.iter().position(|b| b.note.id == id)?;
        Some(self.list.remove(i).note)
    }

    pub fn at(&self, screen: (f64, f64), pos: (f64, f64)) -> Option<u32> {
        self.list
            .iter()
            .enumerate()
            .find(|(i, b)| rect(b, *i, screen).contains(pos))
            .map(|(_, b)| b.note.id)
    }
}

pub fn rect(banner: &Banner, i: usize, screen: (f64, f64)) -> RectF {
    let hidden = (1.0 - banner.shown()) * (WIDTH + 2.0 * MARGIN);
    RectF::new(
        screen.0 - WIDTH - MARGIN + hidden,
        MENUBAR_H as f64 + MARGIN + i as f64 * (HEIGHT + GAP),
        WIDTH,
        HEIGHT,
    )
}

pub fn icon_rect(r: RectF) -> RectF {
    RectF::new(r.x + 12.0, r.y + (r.h - ICON) / 2.0, ICON, ICON)
}
