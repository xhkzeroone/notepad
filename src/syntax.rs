//! Syntax colors (syntect, the same grammars and themes as wmarkdown): the language of a tab
//! comes from its file name (or first line, `#!/bin/sh`), or is chosen in View › Syntax
//! colors / the status bar. Plain text and unknown files are not colored.
//!
//! Highlighting is kept per line with the parser state before it: after an edit only the lines
//! from the change on are done again, until the state matches the one kept (lines inserted or
//! removed are lined up from the end).

use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use egui::Color32;
use syntect::highlighting::{
    FontStyle, HighlightState, Highlighter, RangedHighlightIterator, Theme, ThemeSet,
};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;

/// Longer lines are left plain (a regex grammar can be very slow on them).
const LINE_MAX: usize = 20_000;

struct Sets {
    syntaxes: SyntaxSet,
    light: Theme,
    dark: Theme,
    /// Names of the languages, sorted (plain text left out): the menu.
    names: Vec<String>,
}

static SETS: OnceLock<Sets> = OnceLock::new();

fn load() -> Sets {
    let syntaxes = SyntaxSet::load_defaults_newlines();
    let mut themes = ThemeSet::load_defaults().themes;
    let light = themes.remove("InspiredGitHub").unwrap_or_default();
    let dark = themes.remove("base16-ocean.dark").unwrap_or_default();
    let mut names: Vec<String> = syntaxes
        .syntaxes()
        .iter()
        .filter(|s| !s.hidden && s.name != "Plain Text")
        .map(|s| s.name.clone())
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    Sets {
        syntaxes,
        light,
        dark,
        names,
    }
}

/// Load the grammars in the background; repaint when they are ready.
pub fn warm_up(ctx: &egui::Context) {
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        SETS.get_or_init(load);
        ctx.request_repaint();
    });
}

/// Languages for the menu (empty until the grammars are loaded).
pub fn names() -> &'static [String] {
    SETS.get().map_or(&[], |s| &s.names)
}

/// What a tab is colored as.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Choice {
    /// From the file name / first line.
    #[default]
    Auto,
    Plain,
    Named(String),
}

/// The language of a tab, `None` = plain text.
pub fn resolve(choice: &Choice, path: Option<&Path>, text: &str) -> Option<&'static SyntaxReference> {
    let s = SETS.get()?;
    let ss = &s.syntaxes;
    let found = match choice {
        Choice::Plain => None,
        Choice::Named(n) => ss.find_syntax_by_name(n),
        Choice::Auto => {
            let by_name = path.and_then(|p| {
                let ext = p.extension().and_then(|e| e.to_str());
                let file = p.file_name().and_then(|e| e.to_str());
                ext.and_then(|e| ss.find_syntax_by_extension(e))
                    .or_else(|| ext.and_then(|e| ss.find_syntax_by_extension(&e.to_lowercase())))
                    .or_else(|| file.and_then(|f| ss.find_syntax_by_extension(f)))
            });
            by_name.or_else(|| {
                let first = text.lines().next().unwrap_or("");
                // a line long enough to decide on, not the whole text of a one-line file
                (first.len() < 300)
                    .then(|| ss.find_syntax_by_first_line(first))
                    .flatten()
            })
        }
    };
    found.filter(|s| s.name != "Plain Text")
}

/// Name shown in the status bar.
pub fn label(syn: Option<&SyntaxReference>) -> String {
    syn.map_or_else(|| tr!("syn.plain"), |s| s.name.clone())
}

/// A colored run of text: byte range, color, italic.
pub type Span = (Range<usize>, Color32, bool);

type State = (ParseState, HighlightState);

struct Line {
    hash: u64,
    before: State,
    after: State,
    /// Spans inside the line (offsets from its start).
    spans: Vec<Span>,
}

/// Highlighting of one tab's text, kept between frames.
#[derive(Default)]
pub struct Cache {
    key: Option<(String, bool)>,
    lines: Vec<Line>,
    text_hash: u64,
    spans: Arc<Vec<Span>>,
}

fn hash<T: Hash + ?Sized>(t: &T) -> u64 {
    let mut h = DefaultHasher::new();
    t.hash(&mut h);
    h.finish()
}

impl Cache {
    /// The colors given last (of the text laid out last).
    pub fn last(&self) -> std::sync::Arc<Vec<Span>> {
        self.spans.clone()
    }

    /// Colored runs of `text` (the editor's text, or the window of a large file in the editor:
    /// when the window moves, lines kept are found again by their text). `plain`: the editor's
    /// text color, for the theme's own.
    pub fn spans(
        &mut self,
        syn: &SyntaxReference,
        text: &str,
        dark: bool,
        plain: Color32,
    ) -> Arc<Vec<Span>> {
        let Some(s) = SETS.get() else {
            return Arc::default();
        };
        let key = (syn.name.clone(), dark);
        if self.key.as_ref() != Some(&key) {
            *self = Cache {
                key: Some(key),
                ..Default::default()
            };
        }
        let th = hash(&(text, plain.to_array()));
        if th == self.text_hash && !self.lines.is_empty() {
            return self.spans.clone();
        }
        let theme = if dark { &s.dark } else { &s.light };
        let hl = Highlighter::new(theme);
        let default_fg = theme.settings.foreground;
        let mut state: State = (
            ParseState::new(syn),
            HighlightState::new(&hl, ScopeStack::new()),
        );
        let new_lines: Vec<&str> = LinesWithEndings::from(text).collect();
        let old = std::mem::take(&mut self.lines);
        // old lines line up with new ones from the end once past the change
        let shift = new_lines.len() as isize - old.len() as isize;
        let mut out: Vec<Line> = Vec::with_capacity(new_lines.len());
        let mut by_hash: std::collections::HashMap<u64, Vec<usize>> = Default::default();
        for (k, o) in old.iter().enumerate() {
            by_hash.entry(o.hash).or_default().push(k);
        }
        let mut old_iter: Vec<Option<Line>> = old.into_iter().map(Some).collect();
        let mut next: Option<usize> = None;
        for (i, line) in new_lines.iter().enumerate() {
            let lh = hash(*line);
            // the line after the one kept last, the same place, its place counted from the
            // end, or anywhere with that text
            let fits = |k: usize, old_iter: &[Option<Line>]| {
                old_iter
                    .get(k)
                    .and_then(|o| o.as_ref())
                    .is_some_and(|o| o.hash == lh && o.before == state)
            };
            let near = [next.map(|n| n as isize), Some(i as isize), Some(i as isize - shift)]
                .into_iter()
                .flatten()
                .filter(|&k| k >= 0)
                .map(|k| k as usize)
                .find(|&k| fits(k, &old_iter));
            let reuse = near.or_else(|| {
                by_hash
                    .get(&lh)
                    .and_then(|ks| ks.iter().copied().find(|&k| fits(k, &old_iter)))
            });
            next = reuse.map(|k| k + 1);
            if let Some(k) = reuse {
                let o = old_iter[k].take().unwrap();
                state = o.after.clone();
                out.push(o);
                continue;
            }
            let before = state.clone();
            let mut spans = vec![];
            if line.len() <= LINE_MAX {
                if let Ok(ops) = state.0.parse_line(line, &s.syntaxes) {
                    for (style, _, r) in RangedHighlightIterator::new(&mut state.1, &ops, line, &hl) {
                        let fg = style.foreground;
                        let italic = style.font_style.contains(FontStyle::ITALIC);
                        if Some(fg) == default_fg && !italic {
                            continue;
                        }
                        let c = if Some(fg) == default_fg {
                            plain
                        } else {
                            Color32::from_rgba_unmultiplied(fg.r, fg.g, fg.b, fg.a)
                        };
                        spans.push((r, c, italic));
                    }
                }
            }
            out.push(Line {
                hash: lh,
                before,
                after: state.clone(),
                spans,
            });
        }
        let mut all = vec![];
        let mut at = 0;
        for (l, line) in out.iter().zip(&new_lines) {
            all.extend(l.spans.iter().map(|(r, c, i)| (r.start + at..r.end + at, *c, *i)));
            at += line.len();
        }
        self.lines = out;
        self.text_hash = th;
        self.spans = Arc::new(all);
        self.spans.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rust() -> &'static SyntaxReference {
        SETS.get_or_init(load);
        resolve(&Choice::Auto, Some(Path::new("a.rs")), "").unwrap()
    }

    #[test]
    fn finds_the_language() {
        assert_eq!(rust().name, "Rust");
        assert!(resolve(&Choice::Auto, Some(Path::new("a.txt")), "").is_none());
        assert!(resolve(&Choice::Auto, None, "hello").is_none());
        assert_eq!(resolve(&Choice::Auto, None, "#!/bin/bash\necho").unwrap().name, "Bourne Again Shell (bash)");
        assert!(resolve(&Choice::Plain, Some(Path::new("a.rs")), "").is_none());
        assert_eq!(resolve(&Choice::Named("Python".into()), None, "").unwrap().name, "Python");
        assert!(names().iter().any(|n| n == "Rust"));
    }

    /// Kept lines give the same colors as doing the whole text again.
    #[test]
    fn incremental_is_the_same() {
        let syn = rust();
        let a = "fn main() {\n    let s = \"hi\"; // note\n}\n/* long\ncomment */\nfn f() {}\n";
        let edits = [
            a.replace("let s", "let mut s"),
            a.replace("/* long", "/* long\nmore"),
            format!("// top\n{a}"),
            a.replacen("fn main() {\n", "", 1),
            a.replace("/*", "\"/*"),
        ];
        for b in edits {
            let mut c = Cache::default();
            c.spans(syn, a, true, Color32::WHITE);
            let inc = c.spans(syn, &b, true, Color32::WHITE);
            let fresh = Cache::default().spans(syn, &b, true, Color32::WHITE);
            assert_eq!(*inc, *fresh, "{b}");
            assert!(!fresh.is_empty());
        }
    }
}

#[cfg(test)]
mod bench {
    use super::*;

    #[test]
    #[ignore]
    fn speed() {
        SETS.get_or_init(load);
        let syn = resolve(&Choice::Auto, Some(Path::new("a.rs")), "").unwrap();
        let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/app.rs")).unwrap();
        let mut end = 63 * 1024;
        while !src.is_char_boundary(end) { end -= 1; }
        let a = &src[..end];
        let mut c = Cache::default();
        let t = std::time::Instant::now();
        c.spans(syn, a, true, Color32::WHITE);
        eprintln!("first {:?}", t.elapsed());
        let mid = a.len() / 2;
        let mut mid2 = mid; while !a.is_char_boundary(mid2) { mid2 += 1; }
        let b = format!("{}x{}", &a[..mid2], &a[mid2..]);
        let t = std::time::Instant::now();
        c.spans(syn, &b, true, Color32::WHITE);
        eprintln!("typed a char {:?}", t.elapsed());
        let b2 = format!("\n{b}");
        let t = std::time::Instant::now();
        c.spans(syn, &b2, true, Color32::WHITE);
        eprintln!("new line at top {:?}", t.elapsed());
        let t = std::time::Instant::now();
        c.spans(syn, &b2, true, Color32::WHITE);
        eprintln!("same text {:?}", t.elapsed());
        let b3 = format!("/*{b2}");
        let t = std::time::Instant::now();
        c.spans(syn, &b3, true, Color32::WHITE);
        eprintln!("comment opened at top {:?}", t.elapsed());
        // a window of 800 lines moved down by 100
        let lines: Vec<&str> = src.split_inclusive('\n').collect();
        let w1: String = lines[0..800].concat();
        let w2: String = lines[100..900].concat();
        let mut c = Cache::default();
        c.spans(syn, &w1, true, Color32::WHITE);
        let t = std::time::Instant::now();
        let inc = c.spans(syn, &w2, true, Color32::WHITE);
        eprintln!("window moved {:?}", t.elapsed());
        assert_eq!(*inc, *Cache::default().spans(syn, &w2, true, Color32::WHITE));
    }
}
