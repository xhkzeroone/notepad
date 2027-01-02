//! Open / Save As dialogs through `w11ui::filechooser`: the desktop's own dialog over
//! xdg-desktop-portal (any desktop), or w11ui's dialog inside the app when there is no portal.

use std::path::{Path, PathBuf};

use w11ui::filechooser::{self, FileChooser, Outcome, WindowRef};
use w11ui::filedialog::Filter;

pub enum Kind {
    Open,
    /// Save As for tab `id`.
    SaveAs(String),
    /// A file to compare tab `id` with.
    CompareWith(String),
}

pub struct Pending {
    pub kind: Kind,
    inner: filechooser::Pending,
}

impl Pending {
    /// Call every frame. `Some(paths)` when the dialog closed (empty = cancelled).
    pub fn poll(&mut self, ctx: &egui::Context) -> Option<Vec<PathBuf>> {
        Some(match self.inner.poll(ctx)? {
            Outcome::Accepted(s) => s.paths,
            Outcome::Cancelled => vec![],
        })
    }
}

fn filters() -> Vec<Filter> {
    vec![
        Filter::globs("Text documents", &["*.txt"]),
        Filter::globs("All files", &["*"]),
    ]
}

/// `start`: folder for Open, full path for Save As. `window`: the app's window, so the
/// dialog opens as its child.
pub fn spawn(
    ctx: &egui::Context,
    kind: Kind,
    start: &Path,
    title: &str,
    window: Option<WindowRef>,
) -> Pending {
    let fc = match kind {
        Kind::SaveAs(_) => FileChooser::save().path(start),
        Kind::Open => FileChooser::open().multiple(true).directory(start),
        Kind::CompareWith(_) => FileChooser::open().directory(start),
    };
    let fc = fc.title(title).filters(filters()).remember("notepad");
    Pending {
        kind,
        inner: fc.spawn(ctx, window),
    }
}
