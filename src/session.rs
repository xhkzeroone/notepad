//! The session: every tab of every window is kept on disk, so closing a tab or the app never
//! asks "Save changes?" and never loses anything.
//!
//! Layout: `$XDG_DATA_HOME/w11notepad/session/<window id>/`
//! - `lock`: held with `flock` while the window runs, so other windows leave it alone;
//! - `session.json`: tabs (path, cursor, modified flag…) and recently closed tabs;
//! - one backup file per tab whose text is not identical to a file on disk, named like
//!   Notepad++ does: `name.ext@yyyy-mm-dd_hhmmss` (time of that tab's first backup).
//!
//! Like Notepad++'s "session snapshot and periodic backup", the session also remembers the
//! modification time of each file, so a restored unsaved tab whose file was changed by another
//! program in the meantime is flagged (the user picks: reload from disk or keep the backup).
//!
//! Every file is written to a temp file and renamed. A starting instance adopts the folders
//! whose lock is free (windows that were closed or crashed): it writes their tabs into its own
//! session first and only then deletes the old folder.

use std::collections::HashSet;
use std::fs;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use serde::{Deserialize, Serialize};

use crate::doc::{Doc, Encoding, Eol, write_atomic};

/// How many closed tabs are kept for "Reopen closed tab".
pub const MAX_CLOSED: usize = 25;

pub fn base_dir() -> PathBuf {
    w11ui::xdg::data_home().join("w11notepad").join("session")
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct TabRec {
    pub id: String,
    pub path: Option<PathBuf>,
    /// The text is in `<id>.txt`.
    pub has_content: bool,
    pub modified: bool,
    pub cursor: [usize; 2],
    pub encoding: Encoding,
    pub eol: Eol,
    #[serde(default)]
    pub untitled: usize,
    /// Backup file name (older sessions used `<id>.txt`).
    #[serde(default)]
    pub backup: Option<String>,
    /// Modification time of the file on disk when it was last opened / saved.
    #[serde(default)]
    pub disk_mtime: Option<(u64, u32)>,
    #[serde(default)]
    pub scroll: [f32; 2],
}

#[derive(Serialize, Deserialize, Default, Debug)]
pub struct SessionFile {
    pub version: u32,
    pub active: usize,
    pub tabs: Vec<TabRec>,
    #[serde(default)]
    pub closed: Vec<TabRec>,
}

/// Does this tab need its own copy of the text in the session?
pub fn needs_content(d: &Doc) -> bool {
    d.modified || (d.path.is_none() && !d.text.is_empty())
}

pub fn record(d: &Doc) -> TabRec {
    TabRec {
        id: d.id.clone(),
        path: d.path.clone(),
        has_content: needs_content(d),
        modified: d.modified,
        cursor: [d.cursor.0, d.cursor.1],
        encoding: d.encoding,
        eol: d.eol,
        untitled: d.untitled,
        backup: if needs_content(d) {
            d.backup.clone()
        } else {
            None
        },
        disk_mtime: d.disk_mtime,
        scroll: d.scroll,
    }
}

/// Rebuild a tab from its record. `None` if there is nothing left to show.
pub fn restore(dir: &Path, r: &TabRec) -> Option<Doc> {
    let file = r.backup.clone().unwrap_or_else(|| format!("{}.txt", r.id));
    let content = if r.has_content {
        fs::read_to_string(dir.join(file)).ok()
    } else {
        None
    };
    let mut d = match (&content, &r.path) {
        (Some(text), _) => {
            let mut d = Doc::empty(r.untitled);
            d.text = text.clone();
            d.path = r.path.clone();
            d.encoding = r.encoding;
            d.eol = r.eol;
            d.modified = r.modified;
            d.backup = r.backup.clone();
            d.disk_mtime = r.disk_mtime;
            // changed on disk after our copy was kept?
            if let Some(p) = &r.path {
                let now = crate::doc::mtime(p);
                d.conflict = r.modified && now.is_some() && now != r.disk_mtime;
            }
            d
        }
        (None, Some(p)) => {
            let mut d = Doc::open(p).ok()?;
            d.untitled = r.untitled;
            d
        }
        (None, None) => {
            if r.untitled == 0 {
                return None;
            }
            Doc::empty(r.untitled)
        }
    };
    d.id = r.id.clone();
    let n = d.text.chars().count();
    d.cursor = (r.cursor[0].min(n), r.cursor[1].min(n));
    // force the first snapshot of this window to write the text into its own folder
    d.session_gen = 0;
    d.scroll = r.scroll;
    d.restore_scroll = true;
    Some(d)
}

// ---------------------------------------------------------------------------------------------
// Lock

pub struct Lock {
    file: fs::File,
}

impl Lock {
    fn try_take(path: &Path) -> Option<Lock> {
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)
            .ok()?;
        // SAFETY: plain flock on an fd we own.
        let r = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        (r == 0).then_some(Lock { file })
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: as above.
        unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) };
    }
}

// ---------------------------------------------------------------------------------------------
// Background writer

pub struct Snapshot {
    pub json: String,
    /// (backup file name, text) to (re)write.
    pub writes: Vec<(String, Arc<String>)>,
    /// Backup files that must stay; every other backup file is deleted.
    pub keep: HashSet<String>,
}

enum Msg {
    Save(Snapshot),
    Flush(Sender<()>),
    Remove(Sender<()>),
}

pub enum Adopt {
    None,
    All,
    Only(PathBuf),
}

pub struct Session {
    tx: Sender<Msg>,
    _lock: Lock,
    /// Folders adopted at startup, deleted after our first full snapshot.
    adopted: Vec<(PathBuf, Lock)>,
}

/// What was found when the window started.
pub struct Restored {
    pub tabs: Vec<Doc>,
    pub closed: Vec<Doc>,
    pub active: usize,
}

impl Session {
    /// New session for this window. `Adopt::All` takes over the tabs of every session folder
    /// that no running window holds; `Adopt::Only(dir)` just that folder (a torn-off tab).
    pub fn start(adopt: Adopt) -> std::io::Result<(Session, Restored)> {
        let base = base_dir();
        fs::create_dir_all(&base)?;
        let mut restored = Restored {
            tabs: vec![],
            closed: vec![],
            active: 0,
        };
        let mut adopted = vec![];
        let dirs: Vec<PathBuf> = match adopt {
            Adopt::None => vec![],
            // only a folder of ours, never some path given on the command line
            Adopt::Only(dir) => vec![dir]
                .into_iter()
                .filter(|d| d.parent() == Some(base.as_path()))
                .collect(),
            Adopt::All => {
                let mut dirs: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(&base)?
                    .flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                    .map(|e| {
                        (
                            e.metadata()
                                .and_then(|m| m.modified())
                                .unwrap_or(std::time::UNIX_EPOCH),
                            e.path(),
                        )
                    })
                    .collect();
                // oldest first, so the most recently closed window ends up last (and active)
                dirs.sort();
                dirs.into_iter().map(|(_, d)| d).collect()
            }
        };
        {
            for dir in dirs {
                let Some(lock) = Lock::try_take(&dir.join("lock")) else {
                    continue;
                };
                let file: SessionFile = match fs::read(dir.join("session.json"))
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                {
                    Some(f) => f,
                    None => {
                        // no session.json: keep the folder if it still has text in it
                        let has_text = fs::read_dir(&dir)
                            .map(|r| r.flatten().any(|e| e.file_name() != "lock"))
                            .unwrap_or(false);
                        if !has_text {
                            adopted.push((dir, lock));
                        }
                        continue;
                    }
                };
                let offset = restored.tabs.len();
                let mut kept = 0;
                for (i, r) in file.tabs.iter().enumerate() {
                    if let Some(d) = restore(&dir, r) {
                        if i == file.active {
                            restored.active = offset + kept;
                        }
                        restored.tabs.push(d);
                        kept += 1;
                    }
                }
                restored
                    .closed
                    .extend(file.closed.iter().filter_map(|r| restore(&dir, r)));
                adopted.push((dir, lock));
            }
        }
        // same file open in two windows: keep one tab
        let mut seen = HashSet::new();
        let active_id = restored.tabs.get(restored.active).map(|d| d.id.clone());
        restored
            .tabs
            .retain(|d| d.modified || d.path.as_ref().is_none_or(|p| seen.insert(p.clone())));
        restored.active = active_id
            .and_then(|id| restored.tabs.iter().position(|d| d.id == id))
            .unwrap_or(0);
        let n = restored.closed.len();
        if n > MAX_CLOSED {
            restored.closed.drain(..n - MAX_CLOSED);
        }

        let dir = base.join(crate::doc::new_id());
        fs::create_dir_all(&dir)?;
        let lock = Lock::try_take(&dir.join("lock"))
            .ok_or_else(|| std::io::Error::other("cannot lock session"))?;
        let (tx, rx) = channel();
        let wdir = dir;
        std::thread::Builder::new()
            .name("session-writer".into())
            .spawn(move || writer(wdir, rx))?;
        Ok((
            Session {
                tx,
                _lock: lock,
                adopted,
            },
            restored,
        ))
    }

    /// A tab torn off into a new window: write it as a session folder of its own (not locked,
    /// so if the new window never starts, the next Notepad adopts it like any leftover).
    pub fn hand_off(d: &mut Doc) -> std::io::Result<PathBuf> {
        let dir = base_dir().join(crate::doc::new_id());
        d.backup = None;
        d.session_gen = 0;
        let snap = snapshot(std::slice::from_mut(d), &mut [], 0);
        write_snapshot(&dir, &snap)?;
        Ok(dir)
    }

    /// Copy of a tab for dragging it to another window: written like [`Session::hand_off`],
    /// but the tab stays here, as it was, until the drop is done.
    pub fn export(d: &mut Doc) -> std::io::Result<PathBuf> {
        let (backup, done) = (d.backup.take(), d.session_gen);
        let r = Session::hand_off(d);
        d.backup = backup;
        d.session_gen = done;
        r
    }

    /// Tabs of a folder made by [`Session::export`] (a tab dropped on this window). The folder
    /// stays until [`discard`] is called, after the tabs are safe in this window's session.
    pub fn take(dir: &Path) -> Vec<Doc> {
        if dir.parent() != Some(base_dir().as_path()) {
            return vec![];
        }
        let file: Option<SessionFile> = fs::read(dir.join("session.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        file.map(|f| f.tabs.iter().filter_map(|r| restore(dir, r)).collect())
            .unwrap_or_default()
    }

    pub fn save(&mut self, snap: Snapshot) {
        let _ = self.tx.send(Msg::Save(snap));
    }

    /// Wait until everything sent so far is on disk; then drop the adopted folders.
    pub fn flush(&mut self) {
        let (tx, rx) = channel();
        if self.tx.send(Msg::Flush(tx)).is_ok() {
            let _ = rx.recv();
        }
        for (dir, lock) in self.adopted.drain(..) {
            let _ = fs::remove_dir_all(&dir);
            drop(lock);
        }
    }

    /// Nothing worth keeping: delete this window's folder.
    pub fn remove(&mut self) {
        let (tx, rx) = channel();
        if self.tx.send(Msg::Remove(tx)).is_ok() {
            let _ = rx.recv();
        }
    }
}

fn writer(dir: PathBuf, rx: Receiver<Msg>) {
    for msg in rx {
        match msg {
            Msg::Save(s) => {
                if let Err(e) = write_snapshot(&dir, &s) {
                    eprintln!("session: {e}");
                }
                // the Start screen tile shows the first lines of the tabs
                crate::tile::publish_soon();
            }
            Msg::Flush(done) => {
                let _ = done.send(());
            }
            Msg::Remove(done) => {
                // keep the lock file until the process exits; everything else goes
                if let Ok(rd) = fs::read_dir(&dir) {
                    for e in rd.flatten() {
                        if e.file_name() != "lock" {
                            let _ = fs::remove_file(e.path());
                        }
                    }
                }
                let _ = fs::remove_file(dir.join("lock"));
                let _ = fs::remove_dir(&dir);
                let _ = done.send(());
            }
        }
    }
}

fn write_snapshot(dir: &Path, s: &Snapshot) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    for (name, text) in &s.writes {
        write_atomic(&dir.join(name), text.as_bytes())?;
    }
    write_atomic(&dir.join("session.json"), s.json.as_bytes())?;
    for e in fs::read_dir(dir)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        // our own temp files start with '.'; they are renamed or removed by write_atomic
        if name == "session.json" || name == "lock" || name.starts_with('.') {
            continue;
        }
        if !s.keep.contains(&name) {
            let _ = fs::remove_file(e.path());
        }
    }
    Ok(())
}

/// Notepad++-style backup name: `name.ext@yyyy-mm-dd_hhmmss`, unique among `taken`.
fn backup_name(d: &Doc, taken: &HashSet<String>) -> String {
    let title: String = d
        .title()
        .chars()
        .map(|c| if c == '/' || c == '\0' { '_' } else { c })
        .collect();
    let base = format!("{title}@{}", chrono::Local::now().format("%Y-%m-%d_%H%M%S"));
    let mut name = base.clone();
    let mut n = 2;
    while taken.contains(&name) || name == "session.json" || name == "lock" {
        name = format!("{base}-{n}");
        n += 1;
    }
    name
}

/// Build a snapshot of the window; marks the docs as written.
pub fn snapshot(tabs: &mut [Doc], closed: &mut [Doc], active: usize) -> Snapshot {
    let mut writes = vec![];
    let mut keep = HashSet::new();
    for d in tabs.iter().chain(closed.iter()) {
        if needs_content(d) {
            if let Some(b) = &d.backup {
                keep.insert(b.clone());
            }
        }
    }
    for d in tabs.iter_mut().chain(closed.iter_mut()) {
        if needs_content(d) {
            if d.backup.is_none() {
                let name = backup_name(d, &keep);
                keep.insert(name.clone());
                d.backup = Some(name);
                d.session_gen = 0;
            }
            if d.session_gen != d.generation {
                writes.push((d.backup.clone().unwrap(), Arc::new(d.text.clone())));
            }
        } else {
            // saved (or emptied): its backup goes away, a later edit gets a new one
            d.backup = None;
        }
        d.session_gen = d.generation;
    }
    let file = SessionFile {
        version: 2,
        active,
        tabs: tabs.iter().map(record).collect(),
        closed: closed
            .iter()
            .filter(|d| needs_content(d) || d.path.is_some())
            .map(record)
            .collect(),
    };
    Snapshot {
        json: serde_json::to_string_pretty(&file).unwrap_or_default(),
        writes,
        keep,
    }
}

/// Remove a folder made by [`Session::export`] / [`Session::hand_off`].
pub fn discard(dir: &Path) {
    if dir.parent() == Some(base_dir().as_path()) {
        let _ = fs::remove_dir_all(dir);
    }
}
