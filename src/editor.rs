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
    /// `text` as last put into the undo history.
    committed: String,
    /// Typed into `text` but not yet put into the document (a very large one: moving the rest
    /// of it in memory for each key would slow typing). [`Win::flush`] does it, once typing
    /// pauses or before anything else reads the document.
    pub dirty: bool,
    /// When a key was last typed into the window (egui time).
    pub typed_at: f64,
}

/// Documents larger than this keep typed text in the window until typing pauses.
pub const LAZY: usize = 8 << 20;

/// Byte offset where line `line` (0-based) starts.
fn line_start(text: &str, line: usize) -> usize {
    if line == 0 {
        return 0;
    }
    memchr::memchr_iter(b'\n', text.as_bytes())
        .nth(line - 1)
        .map_or(text.len(), |i| i + 1)
}

pub fn count_lines(text: &str) -> usize {
    memchr::memchr_iter(b'\n', text.as_bytes()).count() + 1
}

/// 0-based line of char index `c`.
pub fn line_of_char(text: &str, c: usize) -> usize {
    let b = crate::doc::byte_of(text, c);
    memchr::memchr_iter(b'\n', &text.as_bytes()[..b]).count()
}

/// First and last line of a window centred on `center` in a text of `total` lines.
fn lines_of(total: usize, center: usize, all: bool) -> (usize, usize) {
    let last = total - 1;
    if all {
        return (0, last);
    }
    let mut start = center.saturating_sub(WIN_LINES / 2).min(last);
    let end = (start + WIN_LINES).min(last);
    if end - start < WIN_LINES {
        start = end.saturating_sub(WIN_LINES);
    }
    (start, end)
}

impl Win {
    /// Window centred on `center` (0-based line). `all` = the whole document.
    pub fn place(d: &Doc, center: usize, all: bool, row_h: f32) -> Win {
        let total = count_lines(&d.text);
        let (start_line, end_line) = lines_of(total, center, all);
        let start_byte = line_start(&d.text, start_line);
        let start_char = crate::doc::char_of(&d.text, start_byte);
        let total_chars = d.stats_chars();
        Self::build(d, total, total_chars, start_line, end_line, start_byte, start_char, row_h, all)
    }

    /// Like [`Win::place`], but found from this window (same document, not edited since):
    /// only the text between the two windows is walked, not the whole document.
    pub fn moved(&self, d: &Doc, center: usize, all: bool, row_h: f32) -> Win {
        debug_assert!(!self.dirty, "flush before moving the window");
        if self.doc_id != d.id || self.synced != d.generation {
            return Self::place(d, center, all, row_h);
        }
        let total = self.total_lines;
        let total_chars = self.start_char + self.chars + self.chars_after;
        let (start_line, end_line) = lines_of(total, center, all);
        let b = d.text.as_bytes();
        let (start_byte, start_char) = if start_line >= self.start_line {
            let sb = self.start_byte
                + line_start(&d.text[self.start_byte..], start_line - self.start_line);
            (sb, self.start_char + crate::doc::count_chars_bytes(&b[self.start_byte..sb]))
        } else {
            // back k lines: after the (k + 1)-th line end before this window
            let k = self.start_line - start_line;
            let sb = memchr::memrchr_iter(b'\n', &b[..self.start_byte])
                .nth(k)
                .map_or(0, |i| i + 1);
            (sb, self.start_char - crate::doc::count_chars_bytes(&b[sb..self.start_byte]))
        };
        Self::build(d, total, total_chars, start_line, end_line, start_byte, start_char, row_h, all)
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        d: &Doc,
        total: usize,
        total_chars: usize,
        start_line: usize,
        end_line: usize,
        start_byte: usize,
        start_char: usize,
        row_h: f32,
        all: bool,
    ) -> Win {
        let last = total - 1;
        let end_byte = if end_line >= last {
            d.text.len()
        } else {
            start_byte + line_start(&d.text[start_byte..], end_line - start_line)
        };
        let text = d.text[start_byte..end_byte].to_string();
        let chars = crate::doc::count_chars(&text);
        debug_assert!(!d.text.is_empty() || text.is_empty());
        Win {
            doc_id: d.id.clone(),
            synced: d.generation,
            start_line,
            end_line,
            start_byte,
            end_byte,
            start_char,
            chars,
            chars_after: total_chars - start_char - chars,
            total_lines: total,
            row_h,
            all,
            fresh: true,
            parked: false,
            settle: 0,
            committed: text.clone(),
            dirty: false,
            typed_at: 0.0,
            text,
        }
    }

    pub fn contains_char(&self, c: usize) -> bool {
        c >= self.start_char && c <= self.start_char + self.chars
    }

    /// The editor changed `text`: into the undo history, and into the document (a very large
    /// one: later, see [`Win::dirty`]).
    pub fn commit(&mut self, d: &mut Doc, time: f64) {
        record_edit(d, self.start_byte, &self.committed, &self.text, time);
        self.committed.clone_from(&self.text);
        let new_nl = memchr::memchr_iter(b'\n', self.text.as_bytes()).count();
        let old_nl = self.end_line - self.start_line;
        self.total_lines = self.total_lines + new_nl - old_nl;
        self.end_line = self.start_line + new_nl;
        self.chars = crate::doc::count_chars(&self.text);
        self.typed_at = time;
        if d.text.len() > LAZY {
            self.dirty = true;
            d.modified = true;
        } else {
            self.dirty = true;
            self.flush(d);
        }
    }

    /// Put what was typed into the window into the document.
    pub fn flush(&mut self, d: &mut Doc) {
        if !self.dirty || d.id != self.doc_id {
            return;
        }
        d.text.replace_range(self.start_byte..self.end_byte, &self.text);
        self.end_byte = self.start_byte + self.text.len();
        self.dirty = false;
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

#[cfg(test)]
mod win_tests {
    use super::*;

    fn key(w: &Win) -> (usize, usize, usize, usize, usize, usize, usize, usize, String) {
        (w.start_line, w.end_line, w.start_byte, w.end_byte, w.start_char, w.chars, w.chars_after, w.total_lines, w.text.clone())
    }

    /// A window moved from another is the same as one placed from scratch.
    #[test]
    fn moved_is_placed() {
        let mut d = Doc::empty(1);
        d.text = (0..5000).map(|i| format!("dòng {i} {}\n", "é😀".repeat(i % 7))).collect();
        for (from, to) in [(0, 3000), (3000, 100), (2500, 2600), (2600, 2500), (100, 4999), (4999, 0)] {
            let a = Win::place(&d, from, false, 16.0);
            let m = a.moved(&d, to, false, 16.0);
            assert_eq!(key(&m), key(&Win::place(&d, to, false, 16.0)), "{from} -> {to}");
        }
        let a = Win::place(&d, 2000, false, 16.0);
        assert_eq!(key(&a.moved(&d, 0, true, 16.0)), key(&Win::place(&d, 0, true, 16.0)));
    }
}
