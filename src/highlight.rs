//! Highlighting in the editor, Notepad++ style, on plain text only:
//! - smart highlight: the other places of the word (or text) selected, while it is selected;
//! - marks: every place of a word kept in one of five colors until it is cleared (per tab).
//!
//! Matching ignores case, and a word matches only as a whole word (`cat` is not found in
//! `concat`); the ends of a text that are not letters match anywhere.

use std::ops::Range;

use egui::text::LayoutJob;
use egui::{Color32, FontId, TextFormat};

/// At most this many places are colored (a very common word in a large text).
pub const LIMIT: usize = 20_000;
/// Longer selections are not highlighted.
const TOKEN_MAX: usize = 256;

/// Colors of the five marks (Notepad++: cyan, orange, yellow, purple, green).
const MARKS: [[u8; 3]; 5] = [
    [0, 188, 212],
    [255, 140, 0],
    [240, 200, 0],
    [170, 90, 230],
    [40, 180, 90],
];
pub const MARK_KEYS: [&str; 5] = [
    "hl.cyan",
    "hl.orange",
    "hl.yellow",
    "hl.purple",
    "hl.green",
];

/// Background of mark `k` (a tint the text stays readable on).
pub fn mark_color(k: usize, dark: bool) -> Color32 {
    let [r, g, b] = MARKS[k % MARKS.len()];
    Color32::from_rgba_unmultiplied(r, g, b, if dark { 90 } else { 110 })
}

/// The solid color of mark `k` (the map by the scroll bar).
pub fn mark_solid(k: usize) -> Color32 {
    let [r, g, b] = MARKS[k % MARKS.len()];
    Color32::from_rgb(r, g, b)
}

/// Background of the smart highlight: the accent, stronger than the selection's tint
/// (accent × 0.30 / 0.20) so the places stand out.
pub fn smart_color(v: &egui::Visuals) -> Color32 {
    w11ui::tokens::colors(v)
        .accent
        .gamma_multiply(if v.dark_mode { 0.45 } else { 0.32 })
}

pub fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The text selected in `text` (cursor as char indices), when it can be highlighted: on one
/// line, not only spaces, not too long.
pub fn selected(text: &str, cursor: (usize, usize)) -> Option<String> {
    let (a, b) = (cursor.0.min(cursor.1), cursor.0.max(cursor.1));
    if a == b || b - a > TOKEN_MAX {
        return None;
    }
    let s = crate::doc::byte_of(text, a);
    let e = s + text[s..].char_indices().nth(b - a).map_or(text.len() - s, |(i, _)| i);
    let t = &text[s..e];
    (!t.contains('\n') && !t.trim().is_empty()).then(|| t.to_string())
}

/// The selection, or else the word at the cursor.
pub fn token(text: &str, cursor: (usize, usize)) -> Option<String> {
    if let Some(t) = selected(text, cursor) {
        return Some(t);
    }
    let at = crate::doc::byte_of(text, cursor.0);
    let start = text[..at]
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word(*c))
        .last()
        .map_or(at, |(i, _)| i);
    let end = text[at..]
        .char_indices()
        .find(|(_, c)| !is_word(*c))
        .map_or(text.len(), |(i, _)| at + i);
    (end > start && end - start <= TOKEN_MAX).then(|| text[start..end].to_string())
}

/// Byte ranges of `token` in `text` (case ignored, whole words), in order, at most `limit`.
pub fn find_all(text: &str, token: &str, limit: usize) -> Vec<Range<usize>> {
    let mut out = vec![];
    let Some(first) = token.chars().next() else {
        return out;
    };
    let word_start = is_word(first);
    let word_end = token.chars().last().is_some_and(is_word);
    let ascii = token.is_ascii();
    let tb = token.as_bytes();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < text.len() && out.len() < limit {
        let end = if ascii {
            // byte compare: an ASCII token only matches ASCII bytes
            (i + tb.len() <= bytes.len()
                && bytes[i..i + tb.len()].eq_ignore_ascii_case(tb)
                && text.is_char_boundary(i))
            .then_some(i + tb.len())
        } else if text.is_char_boundary(i) {
            match_at(text, i, token)
        } else {
            None
        };
        if let Some(e) = end {
            let before_ok = !word_start || text[..i].chars().next_back().is_none_or(|c| !is_word(c));
            let after_ok = !word_end || text[e..].chars().next().is_none_or(|c| !is_word(c));
            if before_ok && after_ok {
                out.push(i..e);
                i = e;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// End of `token` found at byte `i` of `text`, case ignored.
fn match_at(text: &str, i: usize, token: &str) -> Option<usize> {
    let mut it = text[i..].char_indices();
    for t in token.chars() {
        let (_, c) = it.next()?;
        if c != t && !c.to_lowercase().eq(t.to_lowercase()) {
            return None;
        }
    }
    Some(it.next().map_or(text.len(), |(k, _)| i + k))
}

/// What is highlighted in one tab.
pub struct Look<'a> {
    /// Marks (token, color).
    pub marks: &'a [(String, usize)],
    pub smart: Option<&'a str>,
    pub dark: bool,
    pub smart_bg: Color32,
}

impl Look<'_> {
    pub fn is_empty(&self) -> bool {
        self.marks.is_empty() && self.smart.is_none()
    }

    /// Colored ranges of `text`, in order, not overlapping (marks win over the smart highlight,
    /// the mark made last over earlier ones).
    pub fn spans(&self, text: &str) -> Vec<(Range<usize>, Color32)> {
        let mut all: Vec<(Range<usize>, Color32, usize)> = vec![];
        for (k, (t, c)) in self.marks.iter().enumerate() {
            let col = mark_color(*c, self.dark);
            all.extend(find_all(text, t, LIMIT).into_iter().map(|r| (r, col, k + 1)));
        }
        if let Some(t) = self.smart {
            all.extend(find_all(text, t, LIMIT).into_iter().map(|r| (r, self.smart_bg, 0)));
        }
        // higher priority first at the same start, then drop what overlaps a range kept
        all.sort_by(|a, b| a.0.start.cmp(&b.0.start).then(b.2.cmp(&a.2)));
        let mut out: Vec<(Range<usize>, Color32, usize)> = vec![];
        for s in all {
            match out.last_mut() {
                Some(l) if s.0.start < l.0.end => {
                    if s.2 > l.2 {
                        *l = s;
                    }
                }
                _ => out.push(s),
            }
        }
        out.into_iter().map(|(r, c, _)| (r, c)).collect()
    }
}

/// The editor's text laid out: syntax colors (`fg`: color, italic) and the highlighted
/// ranges as backgrounds (`bg`). Both in order and not overlapping among themselves.
pub fn job(
    text: &str,
    fg: &[crate::syntax::Span],
    bg: &[(Range<usize>, Color32)],
    font: &FontId,
    color: Color32,
    wrap_width: f32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let plain = TextFormat::simple(font.clone(), color);
    // cut the text where either kind of run starts or ends
    let (mut fi, mut bi) = (0, 0);
    let mut at = 0;
    while at < text.len() {
        while fi < fg.len() && fg[fi].0.end <= at {
            fi += 1;
        }
        while bi < bg.len() && bg[bi].0.end <= at {
            bi += 1;
        }
        let f = fg.get(fi).filter(|f| f.0.start <= at);
        let b = bg.get(bi).filter(|b| b.0.start <= at);
        let mut end = text.len();
        for r in [
            f.map(|f| f.0.end),
            b.map(|b| b.0.end),
            fg.get(fi).map(|f| f.0.start).filter(|&s| s > at),
            bg.get(bi).map(|b| b.0.start).filter(|&s| s > at),
        ]
        .into_iter()
        .flatten()
        {
            end = end.min(r);
        }
        while !text.is_char_boundary(end) {
            end += 1;
        }
        let mut fmt = plain.clone();
        if let Some((_, c, italics)) = f {
            fmt.color = *c;
            fmt.italics = *italics;
        }
        if let Some((_, c)) = b {
            fmt.background = *c;
        }
        job.append(&text[at..end], 0.0, fmt);
        at = end;
    }
    if text.is_empty() {
        job.append("", 0.0, plain);
    }
    job.wrap.max_width = wrap_width;
    job
}

/// Lines (fraction of the text, 0..1) of the highlighted places, for the map by the scroll bar:
/// (fraction, color index: a mark's color, or `None` for the smart highlight).
pub fn map(text: &str, look: &Look) -> Vec<(f32, Option<usize>)> {
    let lines = text.bytes().filter(|&b| b == b'\n').count() + 1;
    let mut out = vec![];
    let mut add = |ranges: Vec<Range<usize>>, c: Option<usize>| {
        let (mut line, mut at) = (0, 0);
        let mut last = usize::MAX;
        for r in ranges {
            line += text.as_bytes()[at..r.start].iter().filter(|&&b| b == b'\n').count();
            at = r.start;
            if line != last {
                out.push((line as f32 / lines as f32, c));
                last = line;
            }
        }
    };
    for (t, c) in look.marks {
        add(find_all(text, t, LIMIT), Some(*c));
    }
    if let Some(t) = look.smart {
        add(find_all(text, t, LIMIT), None);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str, t: &str) -> Vec<&'static str> {
        find_all(text, t, LIMIT)
            .into_iter()
            .map(|r| &*text[r].to_string().leak())
            .collect()
    }

    #[test]
    fn whole_words_case_ignored() {
        assert_eq!(found("cat Cat concat cat_x CAT.", "cat"), ["cat", "Cat", "CAT"]);
        assert_eq!(found("a.b a.bc xa.b (a.b)", "a.b"), ["a.b", "a.b"]);
        // ends that are not letters match anywhere
        assert_eq!(found("f(x) g(x)(", "("), ["(", "(", "("]);
        assert_eq!(found("Đường đường ĐƯỜNG", "đường"), ["Đường", "đường", "ĐƯỜNG"]);
        assert_eq!(found("é cat é", "cat"), ["cat"]);
    }

    #[test]
    fn token_is_selection_or_word() {
        let t = "let total = 1;\nx";
        assert_eq!(token(t, (6, 6)).as_deref(), Some("total"));
        assert_eq!(token(t, (4, 9)).as_deref(), Some("total"));
        assert_eq!(selected(t, (4, 9)).as_deref(), Some("total"));
        assert_eq!(selected(t, (6, 6)), None);
        // over a line end: not highlighted
        assert_eq!(selected(t, (10, 16)), None);
        assert_eq!(token(t, (3, 3)).as_deref(), Some("let"));
    }

    #[test]
    fn marks_win_over_smart() {
        let marks = vec![("ab".to_string(), 1)];
        let look = Look {
            marks: &marks,
            smart: Some("ab"),
            dark: true,
            smart_bg: Color32::RED,
        };
        let s = look.spans("ab ab");
        assert_eq!(s.len(), 2);
        assert!(s.iter().all(|(_, c)| *c == mark_color(1, true)));
        let j = job("ab ab", &[], &s, &FontId::monospace(12.0), Color32::WHITE, f32::INFINITY);
        assert_eq!(j.text, "ab ab");
        // colors and backgrounds cut into each other
        let fg = vec![(1..4, Color32::RED, false)];
        let j = job("ab ab", &fg, &s, &FontId::monospace(12.0), Color32::WHITE, f32::INFINITY);
        assert_eq!(j.text, "ab ab");
        let parts: Vec<_> = j.sections.iter().map(|x| (x.byte_range.start.0..x.byte_range.end.0, x.format.color, x.format.background)).collect();
        let bg = mark_color(1, true);
        assert_eq!(parts, vec![
            (0..1, Color32::WHITE, bg),
            (1..2, Color32::RED, bg),
            (2..3, Color32::RED, Color32::TRANSPARENT),
            (3..4, Color32::RED, bg),
            (4..5, Color32::WHITE, bg),
        ]);
    }
}
