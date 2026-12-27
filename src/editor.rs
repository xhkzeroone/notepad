//! Editing large files smoothly, and the line-number gutter.
//!
//! egui's `TextEdit` lays out and re-assembles the whole text on every edit, which takes
//! hundreds of milliseconds for a file of a few MB. For large files the editor therefore only
//! gets a *window* of a few thousand lines around what is on screen; empty space above and below
//! stands in for the rest (so the scroll bar keeps its size), edits are spliced back into the
//! document, and the window moves along when the view or the cursor gets close to its edge.

use egui::{Align2, FontId, pos2};

use crate::doc::Doc;

/// Above this many bytes, a tab is edited through a window of lines.
pub const LARGE: usize = 64 * 1024;
/// Lines in the window.
const WIN_LINES: usize = 800;

pub struct Win {
    pub doc_id: String,
    /// `Doc::generation` the window is in sync with.
    pub synced: u64,
    /// First line (0-based) and the line the window's end sits on (its trailing row).
    pub start_line: usize,
    pub end_line: usize,
    pub start_byte: usize,
    pub end_byte: usize,
    pub start_char: usize,
    /// Chars in `text`.
    pub chars: usize,
    /// Chars after the window (does not change while editing inside it).
    pub chars_after: usize,
    pub total_lines: usize,
    pub text: String,
    /// Estimated height of a line (measured from the window's layout).
    pub row_h: f32,
    /// The window holds the whole document (Select all).
    pub all: bool,
    /// Just built: the editor's undo history belongs to the old text and must go.
    pub fresh: bool,
    /// The view was scrolled away and the window no longer holds the cursor: the cursor stays
    /// where it is in the document; the next key press brings it (and the view) back.
    pub parked: bool,
    /// Frames to wait after a jump before following the view again (the scroll is settling).
    pub settle: u8,
}

/// Byte offset where line `line` (0-based) starts.
fn line_start(text: &str, line: usize) -> usize {
    if line == 0 {
        return 0;
    }
    text.bytes()
        .enumerate()
        .filter(|(_, b)| *b == b'\n')
        .nth(line - 1)
        .map_or(text.len(), |(i, _)| i + 1)
}

pub fn count_lines(text: &str) -> usize {
    text.bytes().filter(|b| *b == b'\n').count() + 1
}

/// 0-based line of char index `c`.
pub fn line_of_char(text: &str, c: usize) -> usize {
    text.chars().take(c).filter(|ch| *ch == '\n').count()
}

impl Win {
    /// Window centred on `center` (0-based line). `all` = the whole document.
    pub fn place(d: &Doc, center: usize, all: bool, row_h: f32) -> Win {
        let total = count_lines(&d.text);
        let last = total - 1;
        let (start_line, end_line) = if all {
            (0, last)
        } else {
            let mut start = center.saturating_sub(WIN_LINES / 2).min(last);
            let end = (start + WIN_LINES).min(last);
            if end - start < WIN_LINES {
                start = end.saturating_sub(WIN_LINES);
            }
            (start, end)
        };
        let start_byte = line_start(&d.text, start_line);
        let end_byte = if end_line >= last {
            d.text.len()
        } else {
            start_byte + line_start(&d.text[start_byte..], end_line - start_line)
        };
        let text = d.text[start_byte..end_byte].to_string();
        Win {
            doc_id: d.id.clone(),
            synced: d.generation,
            start_line,
            end_line,
            start_byte,
            end_byte,
            start_char: d.text[..start_byte].chars().count(),
            chars: text.chars().count(),
            chars_after: d.text[end_byte..].chars().count(),
            total_lines: total,
            text,
            row_h,
            all,
            fresh: true,
            parked: false,
            settle: 0,
        }
    }

    pub fn contains_char(&self, c: usize) -> bool {
        c >= self.start_char && c <= self.start_char + self.chars
    }

    /// The editor changed `text`: put it back into the document (and into its undo history).
    pub fn commit(&mut self, d: &mut Doc, time: f64) {
        record_edit(
            d,
            self.start_byte,
            &d.text[self.start_byte..self.end_byte].to_string(),
            &self.text,
            time,
        );
        d.text
            .replace_range(self.start_byte..self.end_byte, &self.text);
        let new_nl = self.text.bytes().filter(|b| *b == b'\n').count();
        let old_nl = self.end_line - self.start_line;
        self.total_lines = self.total_lines + new_nl - old_nl;
        self.end_line = self.start_line + new_nl;
        self.end_byte = self.start_byte + self.text.len();
        self.chars = self.text.chars().count();
        d.edited();
        self.synced = d.generation;
    }

    /// Status bar numbers without walking the whole document.
    pub fn stats(&self, d: &Doc) -> crate::doc::Stats {
        let (c, a) = d.cursor;
        let local = c.saturating_sub(self.start_char).min(self.chars);
        let mut line = self.start_line + 1;
        let mut col = 1;
        if !self.parked {
            for ch in self.text.chars().take(local) {
                if ch == '\n' {
                    line += 1;
                    col = 1;
                } else {
                    col += 1;
                }
            }
        } else {
            line = d.stats.line;
            col = d.stats.col;
        }
        crate::doc::Stats {
            key: (d.generation, c, a),
            chars: self.start_char + self.chars + self.chars_after,
            line,
            col,
            selected: c.abs_diff(a),
        }
    }

    /// Text around the cursor for the input method (from the window: cheap).
    pub fn surrounding(&self, cursor: (usize, usize)) -> w11ui::textinput::Surrounding {
        let l = |c: usize| c.saturating_sub(self.start_char).min(self.chars);
        w11ui::textinput::Surrounding::new(&self.text, l(cursor.0), l(cursor.1))
    }
}

/// Line numbers to the left of the text: one per real line (wrapped rows get none);
/// the cursor's line is brighter. `base_line` = 0-based line of the galley's first row.
pub fn paint_line_numbers(
    ui: &egui::Ui,
    out: &egui::text_edit::TextEditOutput,
    base_line: usize,
    gutter: f32,
    font: &FontId,
    cursor_line: usize,
) {
    let clip = ui.clip_rect();
    let painter = ui.painter();
    let x = out.galley_pos.x - 12.0;
    let weak = ui.visuals().weak_text_color();
    let strong = ui.visuals().text_color();
    let mut line = base_line;
    let mut starts_line = true;
    for row in &out.galley.rows {
        let y0 = out.galley_pos.y + row.pos.y;
        if y0 > clip.max.y {
            break;
        }
        if starts_line && y0 + row.row.size.y >= clip.min.y {
            let n = line + 1;
            painter.text(
                pos2(x, y0),
                Align2::RIGHT_TOP,
                n.to_string(),
                font.clone(),
                if n == cursor_line { strong } else { weak },
            );
        }
        if row.ends_with_newline {
            line += 1;
            starts_line = true;
        } else {
            starts_line = false;
        }
    }
    // thin separator between numbers and text
    let sx = out.galley_pos.x - 6.0;
    let _ = gutter;
    painter.vline(
        sx,
        clip.y_range(),
        egui::Stroke::new(
            1.0,
            ui.visuals()
                .widgets
                .noninteractive
                .bg_stroke
                .color
                .gamma_multiply(0.6),
        ),
    );
}

// ---------------------------------------------------------------------------------------------
// Undo / redo for large files (the editor's own history is lost whenever the window moves)

/// One change of the document: at byte `at`, `old` was replaced by `new`.
#[derive(Clone, Debug)]
pub struct Edit {
    pub at: usize,
    pub old: String,
    pub new: String,
    pub cursor_before: (usize, usize),
    pub time: f64,
}

const MAX_UNDO: usize = 1000;

/// Smallest change turning `old` into `new` (both are the window text, starting at byte `base`).
fn record_edit(d: &mut Doc, base: usize, old: &str, new: &str, time: f64) {
    let (ob, nb) = (old.as_bytes(), new.as_bytes());
    let mut p = ob.iter().zip(nb).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(p) || !new.is_char_boundary(p) {
        p -= 1;
    }
    let max_s = ob.len().min(nb.len()) - p;
    let mut s = ob
        .iter()
        .rev()
        .zip(nb.iter().rev())
        .take(max_s)
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(ob.len() - s) || !new.is_char_boundary(nb.len() - s) {
        s -= 1;
    }
    let e = Edit {
        at: base + p,
        old: old[p..ob.len() - s].to_string(),
        new: new[p..nb.len() - s].to_string(),
        cursor_before: d.cursor,
        time,
    };
    if e.old.is_empty() && e.new.is_empty() {
        return;
    }
    d.redo.clear();
    // typing: one undo step per word-ish burst, like other editors
    if let Some(last) = d.undo.last_mut() {
        let typing = e.old.is_empty()
            && last.old.is_empty()
            && last.at + last.new.len() == e.at
            && !e.new.contains('\n')
            && !last.new.ends_with(' ');
        if typing && time - last.time < 1.0 {
            last.new.push_str(&e.new);
            last.time = time;
            return;
        }
    }
    d.undo.push(e);
    if d.undo.len() > MAX_UNDO {
        d.undo.remove(0);
    }
}

/// Undo (or redo) one step. Returns the cursor to show.
pub fn undo(d: &mut Doc, redo: bool) -> Option<(usize, usize)> {
    let e = if redo { d.redo.pop()? } else { d.undo.pop()? };
    let cursor = if redo {
        d.text.replace_range(e.at..e.at + e.old.len(), &e.new);
        let c = crate::doc::char_of(&d.text, e.at + e.new.len());
        (c, c)
    } else {
        d.text.replace_range(e.at..e.at + e.new.len(), &e.old);
        e.cursor_before
    };
    d.edited();
    if redo {
        d.undo.push(e)
    } else {
        d.redo.push(e)
    }
    Some(cursor)
}
