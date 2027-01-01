//! The live tile on the dock's Start screen (`w11ui::tile`, rules:
//! `w11ui/docs/design/6-tiles.md`): the first lines of the tabs written in lately (the active
//! tab of the window used last first, up to three), unsaved text included: it comes from the
//! session folders (`session.rs`), read without taking their locks. The badge counts the tabs
//! with changes not saved to a file. Written after each session save (at most every 30 s) and by
//! `w11notepad --tile`, which the dock runs every half hour (`X-W11-Tile`).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use w11ui::tile::{Frame, Template, Tile};

use crate::session::{SessionFile, TabRec, base_dir};

pub const DESKTOP_ID: &str = "w11notepad";
/// Tabs in the tile, lines of text per tab, characters kept of a line.
const TABS: usize = 3;
const LINES: usize = 4;
const LINE_CHARS: usize = 80;
/// Bytes read of a file (the first lines are near its start).
const READ_MAX: usize = 64 << 10;

/// The first `LINES` lines that are not blank, trimmed and cut.
pub fn first_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(LINES)
        .map(|l| {
            let mut s: String = l.chars().take(LINE_CHARS).collect();
            if l.chars().count() > LINE_CHARS {
                s.push('…');
            }
            s
        })
        .collect()
}

fn read_start(p: &Path) -> Option<String> {
    use std::io::Read;
    let mut buf = vec![0; READ_MAX];
    let mut f = std::fs::File::open(p).ok()?;
    let n = f.read(&mut buf).ok()?;
    buf.truncate(n);
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn title(t: &TabRec) -> String {
    match &t.path {
        Some(p) => p
            .file_name()
            .map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned()),
        None if t.untitled > 1 => format!("{} {}", tr!("doc.untitled"), t.untitled),
        None => tr!("doc.untitled"),
    }
}

/// Every window's tabs, the window used last first, each window's active tab first.
fn tabs() -> Vec<(PathBuf, TabRec)> {
    let mut dirs: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(base_dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter_map(|d| {
            let m = std::fs::metadata(d.join("session.json")).and_then(|m| m.modified()).ok()?;
            Some((m, d))
        })
        .collect();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.0));
    let mut out = vec![];
    for (_, d) in dirs {
        let Some(f) = std::fs::read(d.join("session.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<SessionFile>(&b).ok())
        else {
            continue;
        };
        let active = f.active.min(f.tabs.len().saturating_sub(1));
        let mut tabs = f.tabs;
        if active < tabs.len() {
            let a = tabs.remove(active);
            tabs.insert(0, a);
        }
        out.extend(tabs.into_iter().map(|t| (d.clone(), t)));
    }
    out
}

fn build() -> Option<Tile> {
    let all = tabs();
    let unsaved = all.iter().filter(|(_, t)| t.modified || (t.path.is_none() && t.has_content)).count();
    let mut frames = vec![];
    for (dir, t) in &all {
        if frames.len() == TABS {
            break;
        }
        // the text in the session (not saved), or the file
        let text = match (&t.backup, &t.path) {
            (Some(b), _) => read_start(&dir.join(b)),
            (None, Some(p)) => read_start(p),
            (None, None) => None,
        };
        let lines = text.as_deref().map(first_lines).unwrap_or_default();
        if lines.is_empty() {
            continue;
        }
        let mut name = title(t);
        if t.modified {
            name = tr!("tile.unsaved", name = name);
        }
        frames.push(Frame {
            template: Template::Text,
            title: name,
            lines,
            ..Default::default()
        });
    }
    if frames.is_empty() {
        return None;
    }
    Some(Tile {
        frames,
        badge: (unsaved > 0).then_some(unsaved as u32),
        ..Default::default()
    })
}

/// Writes the tile (or clears it when no tab has text).
pub fn publish() {
    let r = match build() {
        Some(t) => w11ui::tile::publish(DESKTOP_ID, &t),
        None => w11ui::tile::clear(DESKTOP_ID),
    };
    if let Err(e) = r {
        eprintln!("w11notepad: tile: {e}");
    }
}

static BUSY: AtomicBool = AtomicBool::new(false);
static LAST: Mutex<Option<Instant>> = Mutex::new(None);

/// [`publish`] on a worker thread after a session save; at most one at a time and once every
/// 30 s (the session is saved often while typing).
pub fn publish_soon() {
    {
        let Ok(mut last) = LAST.lock() else { return };
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(30)) {
            return;
        }
        *last = Some(Instant::now());
    }
    if BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(|| {
        publish();
        BUSY.store(false, Ordering::Release);
    });
}

/// `w11notepad --tile`: write the tile, exit.
pub fn run() -> i32 {
    let s = crate::settings::Settings::load();
    crate::settings::init_language(&s);
    publish();
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_lines_skip_blank_and_cut() {
        let long = "x".repeat(100);
        let t = format!("\n  one  \n\ntwo\n{long}\nfour\nfive\n");
        let l = first_lines(&t);
        assert_eq!(l.len(), 4);
        assert_eq!(l[0], "one");
        assert_eq!(l[2].chars().count(), LINE_CHARS + 1);
    }
}
