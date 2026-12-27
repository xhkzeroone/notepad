//! Text search used by Find / Replace (byte ranges).

use std::ops::Range;

fn eq_ci(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

/// Length in bytes of a match of `needle` starting at `at`, if any.
fn match_at(hay: &str, at: usize, needle: &str, case: bool) -> Option<usize> {
    let rest = &hay[at..];
    if case {
        return rest.starts_with(needle).then_some(needle.len());
    }
    let mut h = rest.char_indices();
    for n in needle.chars() {
        let (_, c) = h.next()?;
        if !eq_ci(c, n) {
            return None;
        }
    }
    Some(h.next().map_or(rest.len(), |(i, _)| i))
}

/// First match at or after `from`.
pub fn next(hay: &str, needle: &str, from: usize, case: bool) -> Option<Range<usize>> {
    if needle.is_empty() || from > hay.len() {
        return None;
    }
    if case {
        return hay[from..]
            .find(needle)
            .map(|i| from + i..from + i + needle.len());
    }
    let first = needle.chars().next()?;
    for (i, c) in hay[from..].char_indices() {
        if eq_ci(c, first) {
            if let Some(l) = match_at(hay, from + i, needle, case) {
                return Some(from + i..from + i + l);
            }
        }
    }
    None
}

/// Last match that ends at or before `before`.
pub fn prev(hay: &str, needle: &str, before: usize, case: bool) -> Option<Range<usize>> {
    if needle.is_empty() {
        return None;
    }
    let before = before.min(hay.len());
    if case {
        return hay[..before].rfind(needle).map(|i| i..i + needle.len());
    }
    let first = needle.chars().next()?;
    for (i, c) in hay[..before].char_indices().rev() {
        if eq_ci(c, first) {
            if let Some(l) = match_at(hay, i, needle, case) {
                if i + l <= before {
                    return Some(i..i + l);
                }
            }
        }
    }
    None
}

/// Search forward or backward from the selection, optionally wrapping around.
pub fn find(
    hay: &str,
    needle: &str,
    sel: Range<usize>,
    forward: bool,
    case: bool,
    wrap: bool,
) -> Option<Range<usize>> {
    if forward {
        next(hay, needle, sel.end, case).or_else(|| {
            if wrap {
                next(hay, needle, 0, case)
            } else {
                None
            }
        })
    } else {
        prev(hay, needle, sel.start, case).or_else(|| {
            if wrap {
                prev(hay, needle, hay.len(), case)
            } else {
                None
            }
        })
    }
}

/// Replace every match. Returns the new text and the number of replacements.
pub fn replace_all(hay: &str, needle: &str, with: &str, case: bool) -> (String, usize) {
    let mut out = String::with_capacity(hay.len());
    let mut n = 0;
    let mut pos = 0;
    while let Some(r) = next(hay, needle, pos, case) {
        out.push_str(&hay[pos..r.start]);
        out.push_str(with);
        pos = r.end;
        n += 1;
    }
    out.push_str(&hay[pos..]);
    (out, n)
}

/// Does the selection hold exactly one match?
pub fn is_match(hay: &str, sel: Range<usize>, needle: &str, case: bool) -> bool {
    !needle.is_empty()
        && hay.get(sel.clone()).is_some()
        && match_at(hay, sel.start, needle, case) == Some(sel.end - sel.start)
}
