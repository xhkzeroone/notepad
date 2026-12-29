//! A document (one tab): text, file, encoding, line endings.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Eol {
    #[default]
    Lf,
    Crlf,
}

impl Eol {
    pub fn label(self) -> &'static str {
        match self {
            Eol::Lf => "Unix (LF)",
            Eol::Crlf => "Windows (CRLF)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

impl Encoding {
    pub const ALL: [Encoding; 4] = [
        Encoding::Utf8,
        Encoding::Utf8Bom,
        Encoding::Utf16Le,
        Encoding::Utf16Be,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 with BOM",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
        }
    }
}

/// Decoded file: text with `\n` line endings, plus how it was stored.
pub struct Decoded {
    pub text: String,
    pub encoding: Encoding,
    pub eol: Eol,
}

pub fn decode(bytes: &[u8]) -> Decoded {
    let (text, encoding) = if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        (
            String::from_utf8_lossy(rest).into_owned(),
            Encoding::Utf8Bom,
        )
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        (utf16(rest, u16::from_le_bytes), Encoding::Utf16Le)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        (utf16(rest, u16::from_be_bytes), Encoding::Utf16Be)
    } else {
        (String::from_utf8_lossy(bytes).into_owned(), Encoding::Utf8)
    };
    let eol = match text.find('\n') {
        Some(i) if i > 0 && text.as_bytes()[i - 1] == b'\r' => Eol::Crlf,
        _ => Eol::Lf,
    };
    let text = if text.contains('\r') {
        text.replace("\r\n", "\n")
    } else {
        text
    };
    Decoded {
        text,
        encoding,
        eol,
    }
}

fn utf16(b: &[u8], f: fn([u8; 2]) -> u16) -> String {
    let units: Vec<u16> = b.chunks_exact(2).map(|c| f([c[0], c[1]])).collect();
    String::from_utf16_lossy(&units)
}

pub fn encode(text: &str, encoding: Encoding, eol: Eol) -> Vec<u8> {
    let text: std::borrow::Cow<'_, str> = match eol {
        Eol::Lf => text.into(),
        Eol::Crlf => text.replace('\n', "\r\n").into(),
    };
    match encoding {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf8Bom => [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat(),
        Encoding::Utf16Le => [0xFF, 0xFE]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect(),
        Encoding::Utf16Be => [0xFE, 0xFF]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_be_bytes))
            .collect(),
    }
}

/// Write `data` to `path` without ever leaving a half-written file: temp file + fsync + rename.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let res = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        // keep the permissions of the file we replace
        if let Ok(m) = std::fs::metadata(path) {
            let _ = std::fs::set_permissions(&tmp, m.permissions());
        }
        std::fs::rename(&tmp, path)?;
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Cached numbers derived from the text (recomputed only when text/cursor change).
#[derive(Default, Clone)]
pub struct Stats {
    pub key: (u64, usize, usize),
    pub chars: usize,
    pub line: usize,
    pub col: usize,
    pub selected: usize,
}

pub struct Doc {
    /// Stable id of the tab (name of its file in the session folder).
    pub id: String,
    /// What the View menu sets, for this tab only (a new tab starts as it was last set).
    pub word_wrap: bool,
    pub line_numbers: bool,
    pub status_bar: bool,
    /// Zoom in percent.
    pub zoom: u32,
    pub path: Option<PathBuf>,
    pub text: String,
    pub encoding: Encoding,
    pub eol: Eol,
    pub modified: bool,
    /// Cursor (primary, secondary) as char indices.
    pub cursor: (usize, usize),
    /// Bumped on every edit.
    pub generation: u64,
    /// `generation` last written to the session folder.
    pub session_gen: u64,
    pub untitled: usize,
    pub stats: Stats,
    /// Cached char count for `stats.chars` (depends only on the text).
    chars_gen: Option<u64>,
    /// Name of this tab's backup file in the session folder, Notepad++ style:
    /// `name.ext@yyyy-mm-dd_hhmmss` (time of the first backup).
    pub backup: Option<String>,
    /// Modification time of the file on disk when it was opened / saved.
    pub disk_mtime: Option<(u64, u32)>,
    /// The file on disk was changed by someone else after our unsaved copy was kept.
    pub conflict: bool,
    /// Scroll offset of the editor (restored with the session).
    pub scroll: [f32; 2],
    pub restore_scroll: bool,
    /// Undo history used for large files (see `editor`).
    pub undo: Vec<crate::editor::Edit>,
    pub redo: Vec<crate::editor::Edit>,
    /// Surrounding text for the input method, cached by (generation, cursor).
    pub surrounding: Option<((u64, usize, usize), w11ui::textinput::Surrounding)>,
}

pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!(
        "{:x}{:05x}{:x}{:x}",
        t.as_secs(),
        t.subsec_micros(),
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

impl Doc {
    pub fn empty(untitled: usize) -> Self {
        let s = crate::settings::Settings::load();
        Doc {
            id: new_id(),
            word_wrap: s.word_wrap,
            line_numbers: s.line_numbers,
            status_bar: s.status_bar,
            zoom: s.zoom,
            path: None,
            text: String::new(),
            encoding: Encoding::Utf8,
            eol: Eol::Lf,
            modified: false,
            cursor: (0, 0),
            generation: 1,
            session_gen: 0,
            untitled,
            stats: Stats::default(),
            chars_gen: None,
            backup: None,
            disk_mtime: None,
            conflict: false,
            scroll: [0.0, 0.0],
            restore_scroll: false,
            undo: vec![],
            redo: vec![],
            surrounding: None,
        }
    }

    pub fn open(path: &Path) -> std::io::Result<Self> {
        let bytes = std::fs::read(path)?;
        let d = decode(&bytes);
        let mut doc = Doc::empty(0);
        doc.path = Some(path.to_path_buf());
        doc.text = d.text;
        doc.encoding = d.encoding;
        doc.eol = d.eol;
        doc.disk_mtime = mtime(path);
        Ok(doc)
    }

    pub fn title(&self) -> String {
        match &self.path {
            Some(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.display().to_string()),
            None if self.untitled > 1 => format!("{} {}", tr!("doc.untitled"), self.untitled),
            None => tr!("doc.untitled"),
        }
    }

    /// Empty untitled tab that nobody touched (gets replaced when a file is opened).
    pub fn is_pristine(&self) -> bool {
        self.path.is_none() && self.text.is_empty() && !self.modified
    }

    pub fn save_to(&mut self, path: &Path) -> std::io::Result<()> {
        write_atomic(path, &encode(&self.text, self.encoding, self.eol))?;
        self.path = Some(path.to_path_buf());
        self.modified = false;
        self.conflict = false;
        self.disk_mtime = mtime(path);
        // session must learn that this tab no longer needs its own copy
        self.generation += 1;
        Ok(())
    }

    pub fn edited(&mut self) {
        self.modified = true;
        self.generation += 1;
    }

    pub fn update_stats(&mut self) {
        let key = (self.generation, self.cursor.0, self.cursor.1);
        if self.stats.key == key {
            return;
        }
        if self.chars_gen != Some(self.generation) {
            self.stats.chars = self.text.chars().count();
            self.chars_gen = Some(self.generation);
        }
        let (c, a) = self.cursor;
        let (lo, hi) = (c.min(a), c.max(a));
        // walk only up to the cursor
        let mut line = 1;
        let mut col = 1;
        for ch in self.text.chars().take(c) {
            if ch == '\n' {
                line += 1;
                col = 1;
            } else {
                col += 1;
            }
        }
        self.stats = Stats {
            key,
            chars: self.stats.chars,
            line,
            col,
            selected: hi - lo,
        };
    }

    pub fn stats_chars(&self) -> usize {
        if self.chars_gen == Some(self.generation) {
            self.stats.chars
        } else {
            self.text.chars().count()
        }
    }

    pub fn line_count(&self) -> usize {
        crate::editor::count_lines(&self.text)
    }

    pub fn surrounding(&mut self) -> w11ui::textinput::Surrounding {
        let key = (self.generation, self.cursor.0, self.cursor.1);
        if let Some((k, s)) = &self.surrounding {
            if *k == key {
                return s.clone();
            }
        }
        let s = w11ui::textinput::Surrounding::new(&self.text, self.cursor.0, self.cursor.1);
        self.surrounding = Some((key, s.clone()));
        s
    }
}

/// Byte offset of char index `c` in `s`.
pub fn byte_of(s: &str, c: usize) -> usize {
    s.char_indices().nth(c).map_or(s.len(), |(b, _)| b)
}

/// Char index of byte offset `b` in `s`.
pub fn char_of(s: &str, b: usize) -> usize {
    s[..b.min(s.len())].chars().count()
}

/// Modification time of a file as (seconds, nanoseconds) since the epoch.
pub fn mtime(p: &Path) -> Option<(u64, u32)> {
    let t = std::fs::metadata(p).and_then(|m| m.modified()).ok()?;
    let d = t.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some((d.as_secs(), d.subsec_nanos()))
}
