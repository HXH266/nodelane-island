//! A rolling column owns at most two glyphs. A new value retargets the live
//! column immediately, even when the previous roll is still moving.
use crate::{
    SpringPreset,
    layout::TextRun,
    spring::{Limits, Spring},
};
use std::cmp::Ordering;

#[derive(Clone, Copy)]
pub(crate) struct Glyph {
    pub ch: char,
    pub offset: Spring,
}
#[derive(Clone, Copy)]
pub(crate) struct Column {
    pub x: f32,
    pub width: f32,
    pub front: Option<Glyph>,
    pub back: Option<Glyph>,
}

#[derive(Clone, Default)]
pub(crate) struct Digits {
    pub columns: Vec<Column>,
}

fn direction(old: &str, new: &str) -> f32 {
    let number = |s: &str| {
        s.trim_matches(|c: char| !(c.is_ascii_digit() || c == '-' || c == '+' || c == '.'))
            .parse::<f64>()
            .ok()
    };
    let order = if let (Some(a), Some(b)) = (number(old), number(new)) {
        b.total_cmp(&a)
    } else {
        let digits = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>();
        let a = digits(old);
        let b = digits(new);
        let (a, b) = (a.trim_start_matches('0'), b.trim_start_matches('0'));
        b.len().cmp(&a.len()).then_with(|| b.cmp(a))
    };
    if order == Ordering::Less { -1. } else { 1. }
}

impl Digits {
    pub fn new(run: &TextRun) -> Self {
        // Store units first so carries across 99 ↔ 100 retain their columns.
        let columns = run
            .text
            .content
            .chars()
            .zip(run.cells.iter())
            .map(|(ch, &(x, width))| Column {
                x,
                width,
                front: Some(Glyph {
                    ch,
                    offset: Spring::new(0.),
                }),
                back: None,
            })
            .collect::<Vec<_>>();
        Self {
            columns: columns.into_iter().rev().collect(),
        }
    }
    pub fn update(&mut self, old: &TextRun, new: &TextRun) {
        // 相邻字形始终相隔一行，避免大字号的笔画在滚动中交叠。
        let line = new.metrics.line_height;
        let travel = line * direction(&old.text.content, &new.text.content);
        let mut incoming = new.text.content.chars().rev().zip(new.cells.iter().rev());
        let mut left_edge = new.cells.first().map_or(0., |cell| cell.0);
        let count = self.columns.len().max(new.cells.len());
        self.columns.resize(
            count,
            Column {
                x: 0.,
                width: 0.,
                front: None,
                back: None,
            },
        );
        for col in &mut self.columns {
            let next = incoming.next();
            if let Some((ch, &(x, width))) = next {
                col.x = x;
                col.width = width;
                if col.front.is_some_and(|g| g.ch == ch) {
                    continue;
                }
            } else {
                left_edge -= col.width;
                col.x = left_edge;
                if col.front.is_none() {
                    continue;
                }
            }
            let returning = col.back.filter(|g| next.is_some_and(|(ch, _)| ch == g.ch));
            let mut outgoing = col.front.take().filter(|g| g.ch.is_ascii_digit());
            // 反向时沿原路返回；第三个值打断时只保留最靠近中心的数字，从它的当前位置续接。
            if returning.is_none()
                && let Some(back) = col.back
                && outgoing.is_none_or(|g| back.offset.value.abs() < g.offset.value.abs())
            {
                outgoing = Some(back);
            }
            let travel = returning.map_or(travel, |g| g.offset.target);
            let mut incoming_glyph = next.map(|(ch, _)| {
                if let Some(mut previous) = returning {
                    previous.offset.target = 0.;
                    previous
                } else {
                    let offset = outgoing.map_or_default(|g| g.offset);
                    Glyph {
                        ch,
                        offset: Spring::with_velocity(offset.value + travel, 0., offset.velocity()),
                    }
                }
            });
            if next.is_some_and(|(ch, _)| !ch.is_ascii_digit()) {
                if let Some(g) = &mut incoming_glyph {
                    g.offset.snap(0.);
                }
                col.back = None;
            } else {
                col.back = outgoing.map(|mut g| {
                    g.offset.target = -travel;
                    g
                });
            }
            col.front = incoming_glyph;
        }
    }
    pub fn advance(&mut self, dt: f32, preset: SpringPreset, dip: Limits) {
        for c in &mut self.columns {
            for g in [&mut c.front, &mut c.back].into_iter().flatten() {
                g.offset.advance_scaled(dt, preset, dip);
            }
            if c.back.is_some_and(|g| g.offset.is_settled()) {
                c.back = None;
            }
        }
        while self
            .columns
            .last()
            .is_some_and(|c| c.front.is_none() && c.back.is_none())
        {
            self.columns.pop();
        }
    }
    pub fn settled(&self) -> bool {
        self.columns
            .iter()
            .all(|c| c.back.is_none() && c.front.is_none_or(|g| g.offset.is_settled()))
    }
}
