//! Minimap (VS Code style): the whole text drawn small beside the scroll bar, a line 2 px
//! high and a character 1 px wide, in the syntax colors, with the marks and the smart
//! highlight as blocks of their color. The part in view is a shaded slider: click elsewhere to
//! bring that part into the middle of the view, drag the slider to scroll. When the text is
//! taller than the minimap, the minimap scrolls along with the view.

use std::ops::Range;

use egui::{Color32, Rect, Sense, Ui, pos2, vec2};

use crate::highlight::Look;
use crate::syntax::Span;

/// Width of the minimap (and so the columns drawn).
pub const WIDTH: f32 = 110.0;
/// Room kept right of it for the scroll bar.
pub const RIGHT: f32 = 14.0;
/// Height of a line.
const LH: f32 = 2.0;
const TAB: usize = 4;

/// Where each line of the text sits in the editor's content (to go from lines to scroll
/// offsets and back): the first row of each line laid out, and the estimate for the others
/// (a large file lays out only a window of lines).
pub struct Geometry {
    /// (y in the content, line) of the first row of each line laid out, in order.
    pub rows: Vec<(f32, usize)>,
    /// Height of a line outside `rows`.
    pub row_h: f32,
}

impl Geometry {
    pub fn line_to_y(&self, line: f32) -> f32 {
        let (Some(&(_, l0)), Some(&(y1, l1))) = (self.rows.first(), self.rows.last()) else {
            return line * self.row_h;
        };
        if line <= l0 as f32 {
            return line * self.row_h;
        }
        if line >= l1 as f32 {
            return y1 + (line - l1 as f32) * self.row_h;
        }
        let i = self.rows.partition_point(|&(_, l)| (l as f32) <= line) - 1;
        let (ya, la) = self.rows[i];
        let yb = self.rows.get(i + 1).map_or(ya + self.row_h, |r| r.0);
        ya + (line - la as f32) * (yb - ya)
    }

    pub fn y_to_line(&self, y: f32) -> f32 {
        let (Some(&(y0, l0)), Some(&(y1, l1))) = (self.rows.first(), self.rows.last()) else {
            return y / self.row_h.max(1.0);
        };
        if y <= y0 {
            return (y / self.row_h.max(1.0)).min(l0 as f32);
        }
        if y >= y1 {
            return l1 as f32 + (y - y1) / self.row_h.max(1.0);
        }
        let i = self.rows.partition_point(|&(ry, _)| ry <= y) - 1;
        let (ya, la) = self.rows[i];
        let yb = self.rows.get(i + 1).map_or(ya + self.row_h, |r| r.0);
        la as f32 + (y - ya) / (yb - ya).max(1.0)
    }
}

/// What is drawn.
pub struct Src<'a> {
    pub text: &'a str,
    /// Byte offset of each line of `text`.
    pub starts: &'a [usize],
    /// Syntax colors, for the bytes from `fg_base` on (the text laid out in the editor).
    pub fg: &'a [Span],
    pub fg_base: usize,
    pub look: &'a Look<'a>,
    pub text_color: Color32,
    pub bg: Color32,
}

/// Lines in view: first (fractional) and how many.
pub struct View {
    pub first: f32,
    pub count: f32,
}

/// Drag of the slider: where in it the pointer took it.
#[derive(Clone, Copy, Default)]
pub struct Drag {
    grab: Option<f32>,
}

/// Draw the minimap in `rect`. Returns the first line to scroll to, when clicked or dragged.
pub fn show(ui: &mut Ui, rect: Rect, src: &Src, view: &View, drag: &mut Drag) -> Option<f32> {
    let total = src.starts.len().max(1) as f32;
    let h = rect.height();
    let fits = total * LH <= h;
    let vis = view.count.max(1.0);
    let scroll_range = (total - vis).max(1.0);
    let frac = (view.first / scroll_range).clamp(0.0, 1.0);
    let map_top = if fits { 0.0 } else { frac * (total - h / LH) };
    let slider_h = (vis * LH).max(6.0).min(h);
    let slider_y = if fits {
        rect.min.y + view.first * LH
    } else {
        rect.min.y + frac * (h - slider_h)
    };

    let resp = ui.interact(rect, ui.scope_id().with("minimap"), Sense::click_and_drag());
    let p = ui.painter().with_clip_rect(rect);
    p.rect_filled(rect, 0.0, src.bg);

    // the lines
    let first = map_top.floor() as usize;
    let n = (h / LH).ceil() as usize + 1;
    let cols = WIDTH as usize;
    for line in first..(first + n).min(src.starts.len()) {
        let y = rect.min.y + (line as f32 - map_top) * LH;
        let s = src.starts[line];
        let e = src.starts.get(line + 1).map_or(src.text.len(), |&e| e.saturating_sub(1));
        let Some(t) = src.text.get(s..e.max(s)) else { continue };
        draw_line(&p, rect.min.x, y, t, s, src, cols);
    }

    // the part in view
    let hovered = resp.hovered() || resp.dragged();
    let shade = if ui.visuals().dark_mode {
        Color32::from_white_alpha(if hovered { 34 } else { 18 })
    } else {
        Color32::from_black_alpha(if hovered { 30 } else { 16 })
    };
    let slider = Rect::from_min_size(pos2(rect.min.x, slider_y), vec2(rect.width(), slider_h));
    p.rect_filled(slider, 0.0, shade);

    let mut go = None;
    if let Some(pp) = resp.interact_pointer_pos() {
        if resp.drag_started() || resp.clicked() || (resp.is_pointer_button_down_on() && drag.grab.is_none()) {
            drag.grab = Some(if slider.contains(pp) {
                pp.y - slider.min.y
            } else {
                // elsewhere: that line to the middle of the view, then drag from there
                slider_h / 2.0
            });
        }
        if let Some(g) = drag.grab {
            let top = pp.y - g - rect.min.y;
            let line = if fits {
                top / LH
            } else {
                (top / (h - slider_h).max(1.0)).clamp(0.0, 1.0) * scroll_range
            };
            go = Some(line.clamp(0.0, scroll_range));
        }
    }
    if !resp.is_pointer_button_down_on() && !resp.dragged() {
        drag.grab = None;
    }
    go
}

fn draw_line(p: &egui::Painter, x0: f32, y: f32, t: &str, start: usize, src: &Src, cols: usize) {
    // marks and the smart highlight: blocks behind the characters
    if !src.look.is_empty() {
        for (r, c) in src.look.spans(t) {
            let (a, b) = (col_of(t, r.start), col_of(t, r.end));
            if a < cols {
                p.rect_filled(
                    Rect::from_min_max(pos2(x0 + a as f32, y), pos2(x0 + b.min(cols) as f32, y + LH)),
                    0.0,
                    c.gamma_multiply(2.0),
                );
            }
        }
    }
    // runs of characters of one color
    let mut fi = src
        .fg
        .partition_point(|s| s.0.end + src.fg_base <= start);
    let mut col = 0;
    let mut run: Option<(usize, usize, Color32)> = None;
    let flush = |run: &mut Option<(usize, usize, Color32)>| {
        if let Some((a, b, c)) = run.take() {
            p.rect_filled(
                Rect::from_min_max(pos2(x0 + a as f32, y + 0.25), pos2(x0 + b as f32, y + LH - 0.25)),
                0.0,
                c,
            );
        }
    };
    for (i, ch) in t.char_indices() {
        if col >= cols {
            break;
        }
        let w = if ch == '\t' { TAB - col % TAB } else { 1 };
        if ch.is_whitespace() {
            flush(&mut run);
            col += w;
            continue;
        }
        let at = start + i;
        while fi < src.fg.len() && src.fg[fi].0.end + src.fg_base <= at {
            fi += 1;
        }
        let c = src
            .fg
            .get(fi)
            .filter(|s| in_range(&s.0, src.fg_base, at))
            .map_or(src.text_color, |s| s.1)
            .gamma_multiply(0.7);
        match &mut run {
            Some((_, b, rc)) if *b == col && *rc == c => *b += w,
            _ => {
                flush(&mut run);
                run = Some((col, col + w, c));
            }
        }
        col += w;
    }
    flush(&mut run);
}

fn in_range(r: &Range<usize>, base: usize, at: usize) -> bool {
    r.start + base <= at && at < r.end + base
}

/// Column of byte `b` of a line (tabs to the next multiple of 4).
fn col_of(t: &str, b: usize) -> usize {
    let mut col = 0;
    for (i, ch) in t.char_indices() {
        if i >= b {
            break;
        }
        col += if ch == '\t' { TAB - col % TAB } else { 1 };
    }
    col
}

/// Byte offset of each line.
pub fn line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i + 1))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_round_trip() {
        let g = Geometry {
            rows: vec![(100.0, 5), (120.0, 6), (160.0, 7), (180.0, 8)],
            row_h: 20.0,
        };
        // before the rows laid out: the estimate
        assert_eq!(g.line_to_y(2.0), 40.0);
        // a wrapped line (6 is two rows)
        assert_eq!(g.line_to_y(6.5), 140.0);
        assert_eq!(g.y_to_line(140.0), 6.5);
        assert_eq!(g.line_to_y(10.0), 220.0);
        assert_eq!(g.y_to_line(220.0), 10.0);
        assert_eq!(col_of("\tab", 2), 5);
        assert_eq!(line_starts("a\nbc\n"), vec![0, 2, 5]);
    }
}
