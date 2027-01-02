//! The Notepad window.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::text::{CCursor, CCursorRange, LayoutJob};
use egui::{
    Align, Color32, Event, FontFamily, FontId, Id, Key, KeyboardShortcut, Modifiers, Rect,
    RichText, TextEdit, Ui, vec2,
};
use w11ui::dnd::{Dnd, DndEvent};
use w11ui::icons::{self, Icon};
use w11ui::instance::Instance;
use w11ui::tabdrag::{Outcome, TabDrag};
use w11ui::tabs::{TabEvent, TabIcon};
use w11ui::textinput::TextInput;
use w11ui::{GlobalMenu, ctxmenu};

use crate::compare::{self, Request, Side, Source};
use crate::dialogs;
use crate::doc::{Doc, Encoding, Eol, byte_of, char_of};
use crate::find;
use crate::menu::{self, Action, Entry, MenuState};
use crate::session::{self, MAX_CLOSED, Session};
use crate::settings::{self, Settings};

#[derive(Default)]
struct FindBox {
    open: bool,
    replace: bool,
    query: String,
    with: String,
    case: bool,
    wrap: bool,
    focus_query: bool,
    not_found: bool,
    message: Option<String>,
}

struct GoTo {
    text: String,
    error: bool,
    focus: bool,
}

struct FontDlg {
    families: Vec<String>,
    filter: String,
    family: String,
    size: f32,
    bg: Option<[u8; 3]>,
    fg: Option<[u8; 3]>,
}

pub struct App {
    settings: Settings,
    docs: Vec<Doc>,
    active: usize,
    closed: Vec<Doc>,
    session: Option<Session>,
    last_autosave: Instant,
    structure_dirty: bool,
    menu: Option<GlobalMenu<Action>>,
    dnd: Option<Dnd>,
    /// Drag a tab out into a new window, or into another Notepad window.
    tabdrag: TabDrag,
    /// Folder holding the copy of the tab being dragged: (tab id, folder).
    export: Option<(String, PathBuf)>,
    ti: Option<TextInput>,
    first_frame: bool,
    /// Events for the next frame (menu Undo/Cut… become the keys the editor understands).
    inject: Vec<Event>,
    pending: Vec<Action>,
    find: FindBox,
    goto: Option<GoTo>,
    font_dlg: Option<FontDlg>,
    /// Font families added to egui; usable from the frame after they were added.
    fonts_loaded: HashSet<String>,
    fonts_ready: HashSet<String>,
    file_dlg: Option<dialogs::Pending>,
    /// Main window, for opening file dialogs as its child.
    window: Option<w11ui::filechooser::WindowRef>,
    /// Window of lines shown when the active tab is a large file.
    win: Option<crate::editor::Win>,
    /// Compare view of a tab (by id), shown instead of its editor.
    compares: HashMap<String, compare::View>,
    /// "Compare with clipboard" for tab id: waiting for the paste asked for, since.
    clip_wait: Option<(String, Instant)>,
    clip_text: Option<String>,
    /// Marks of a tab (by id): (token, color), in the order made.
    marks: HashMap<String, Vec<(String, usize)>>,
    /// Places highlighted, for the map by the scroll bar: cached for (tab, generation, what).
    hl_map: Option<(HlKey, Vec<(f32, Option<usize>)>)>,
    about: bool,
    /// Syntax colors chosen for a tab (by id; not there = from the file name).
    syn_choice: HashMap<String, crate::syntax::Choice>,
    syn_cache: HashMap<String, crate::syntax::Cache>,
    /// Line starts of a tab for the minimap: (tab, generation, when, starts).
    mm_lines: Option<(String, u64, Instant, Vec<usize>)>,
    mm_drag: w11ui::minimap::Drag,
    /// Scroll offset asked for by the minimap (next frame).
    mm_scroll: Option<f32>,
    select_all_pending: bool,
    save_all_running: bool,
    error: Option<String>,
    set_cursor: Option<(usize, usize)>,
    scroll_to_cursor: bool,
    focus_editor: bool,
    editor_focused: bool,
    editor_rect: Rect,
    zoom_acc: f32,
    last_title: String,
    closing: bool,
    /// receives the files of a later `notepad FILE…`
    instance: Option<Instance>,
}

type HlKey = (String, u64, Vec<(String, usize)>, Option<String>);

const TAB_MIME: &str = "application/x-w11notepad-tab";

fn cmd() -> Modifiers {
    Modifiers::COMMAND
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        settings: Settings,
        files: Vec<PathBuf>,
        adopt: session::Adopt,
    ) -> Self {
        let ctx = &cc.egui_ctx;
        w11ui::style::install(ctx, &w11ui::style::Options::default());
        // Ctrl+= / Ctrl+- / Ctrl+0 zoom the text, not the whole window
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let menu = match GlobalMenu::start(ctx) {
            Ok(m) => Some(m),
            Err(e) => {
                eprintln!("DBusMenu: {e}");
                None
            }
        };
        let (session, restored) = match Session::start(adopt) {
            Ok((s, r)) => (Some(s), r),
            Err(e) => {
                eprintln!("session: {e}");
                (
                    None,
                    session::Restored {
                        tabs: vec![],
                        closed: vec![],
                        active: 0,
                    },
                )
            }
        };
        let instance = match Instance::listen(crate::APP_ID, ctx) {
            Ok(i) => Some(i),
            Err(e) => {
                eprintln!("instance: {e}");
                None
            }
        };
        crate::syntax::warm_up(&cc.egui_ctx);
        let mut app = App {
            instance,
            settings,
            docs: restored.tabs,
            active: restored.active,
            closed: restored.closed,
            session,
            last_autosave: Instant::now(),
            structure_dirty: true,
            menu,
            dnd: None,
            tabdrag: TabDrag::new(TAB_MIME),
            export: None,
            ti: None,
            first_frame: true,
            inject: vec![],
            pending: vec![],
            find: FindBox {
                wrap: true,
                ..Default::default()
            },
            goto: None,
            font_dlg: None,
            fonts_loaded: HashSet::new(),
            fonts_ready: HashSet::new(),
            file_dlg: None,
            window: None,
            win: None,
            compares: HashMap::new(),
            clip_wait: None,
            clip_text: None,
            marks: HashMap::new(),
            hl_map: None,
            about: false,
            syn_choice: HashMap::new(),
            syn_cache: HashMap::new(),
            mm_lines: None,
            mm_drag: Default::default(),
            mm_scroll: None,
            select_all_pending: false,
            save_all_running: false,
            error: None,
            set_cursor: None,
            scroll_to_cursor: true,
            focus_editor: true,
            editor_focused: false,
            editor_rect: Rect::NOTHING,
            zoom_acc: 1.0,
            last_title: String::new(),
            closing: false,
        };
        for f in &files {
            app.open_path(f);
        }
        if app.docs.is_empty() {
            app.docs.push(Doc::empty(1));
            app.active = 0;
        }
        app.active = app.active.min(app.docs.len() - 1);
        let c = app.docs[app.active].cursor;
        app.set_cursor = Some(c);
        // Write the adopted tabs into our own folder before the old folders are deleted
        app.save_session();
        if let Some(s) = &mut app.session {
            s.flush();
        }
        app
    }

    fn doc(&mut self) -> &mut Doc {
        &mut self.docs[self.active]
    }

    // -----------------------------------------------------------------------------------------
    // Session

    fn needs_session_write(&self) -> bool {
        self.structure_dirty
            || self
                .docs
                .iter()
                .chain(&self.closed)
                .any(|d| d.session_gen != d.generation)
    }

    /// What was typed into the window of a very large document goes into it, unless the user
    /// is just typing on: anything else (a shortcut, the mouse, a menu, another tab, closing,
    /// a pause of a second) might read the document.
    fn flush_typed(&mut self, ctx: &egui::Context) {
        let Some(w) = self.win.as_mut().filter(|w| w.dirty) else {
            return;
        };
        let typing = ctx.input(|i| {
            i.events.iter().all(|e| match e {
                Event::Text(_) | Event::Ime(_) | Event::PointerMoved(_) | Event::MouseMoved(_) => true,
                Event::Key { key, modifiers, .. } => {
                    !(modifiers.command || modifiers.alt || modifiers.ctrl)
                        && !matches!(key, Key::Escape)
                        && !key.name().starts_with('F')
                }
                _ => false,
            }) && !i.viewport().close_requested()
                && i.time - w.typed_at < 1.0
        });
        let d = &self.docs[self.active];
        let keep = typing && self.editor_focused && self.pending.is_empty() && d.id == w.doc_id;
        if keep {
            ctx.request_repaint_after(Duration::from_millis(1050));
            return;
        }
        if let Some(d) = self.docs.iter_mut().find(|d| d.id == w.doc_id) {
            w.flush(d);
        } else {
            w.dirty = false;
        }
    }

    fn save_session(&mut self) {
        let Some(s) = &mut self.session else { return };
        let snap = session::snapshot(&mut self.docs, &mut self.closed, self.active);
        s.save(snap);
        self.structure_dirty = false;
        self.last_autosave = Instant::now();
    }

    /// Window is closing: everything to disk, synchronously. Never asks anything.
    fn shutdown(&mut self) {
        if self.closing {
            return;
        }
        self.closing = true;
        let nothing = self.docs.iter().all(|d| d.is_pristine()) && self.closed.is_empty();
        if nothing {
            if let Some(s) = &mut self.session {
                s.remove();
            }
        } else {
            self.save_session();
            if let Some(s) = &mut self.session {
                s.flush();
            }
        }
    }

    // -----------------------------------------------------------------------------------------
    // Tabs and files

    fn activate(&mut self, i: usize) {
        if i < self.docs.len() {
            self.active = i;
            let c = self.docs[i].cursor;
            self.set_cursor = Some(c);
            self.scroll_to_cursor = true;
            self.focus_editor = true;
            self.structure_dirty = true;
        }
    }

    fn new_tab(&mut self) {
        self.docs.push(Doc::empty(1));
        let n = self.docs.len() - 1;
        self.activate(n);
    }

    fn open_path(&mut self, path: &Path) {
        if let Some(i) = self
            .docs
            .iter()
            .position(|d| d.path.as_deref() == Some(path))
        {
            self.activate(i);
            return;
        }
        match Doc::open(path) {
            Ok(d) => {
                if self.docs.get(self.active).is_some_and(|d| d.is_pristine())
                    && !self.docs.is_empty()
                {
                    self.docs[self.active] = d;
                    let a = self.active;
                    self.activate(a);
                } else {
                    self.docs.push(d);
                    let n = self.docs.len() - 1;
                    self.activate(n);
                }
            }
            Err(e) => self.error = Some(tr!("err.open", p = path.display(), e = e)),
        }
    }

    fn close_tab(&mut self, ctx: &egui::Context, i: usize) {
        if i >= self.docs.len() {
            return;
        }
        let d = self.docs.remove(i);
        self.compares.remove(&d.id);
        self.marks.remove(&d.id);
        self.syn_cache.remove(&d.id);
        if !d.is_pristine() {
            self.closed.push(d);
            let n = self.closed.len();
            if n > MAX_CLOSED {
                self.closed.drain(..n - MAX_CLOSED);
            }
        }
        if self.docs.is_empty() {
            // last tab: the window goes, like Windows Notepad
            self.docs.push(Doc::empty(1));
            self.active = 0;
            self.structure_dirty = true;
            self.save_session();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let a = if self.active > i || (self.active == i && self.active >= self.docs.len()) {
            self.active.saturating_sub(1)
        } else {
            self.active
        };
        self.activate(a.min(self.docs.len() - 1));
        // the closed tab's text must be on disk right away
        self.save_session();
    }

    /// Tab dragged out of the tab strip: it moves to a new window of its own, unsaved text,
    /// cursor and all. The text is on disk (in a session folder) before the tab leaves here.
    fn tear_off(&mut self, i: usize) {
        if i >= self.docs.len() || self.docs.len() < 2 {
            return;
        }
        let mut d = self.docs.remove(i);
        self.compares.remove(&d.id);
        self.marks.remove(&d.id);
        let backup = d.backup.clone();
        let started = session::Session::hand_off(&mut d).and_then(|dir| {
            let exe = std::env::current_exe()?;
            use std::os::unix::process::CommandExt;
            std::process::Command::new(exe)
                .arg(crate::TAKE_ARG)
                .arg(&dir)
                .process_group(0)
                .spawn()
                .map(|_| ())
        });
        if let Err(e) = started {
            eprintln!("tear off: {e}");
            d.backup = backup;
            self.docs.insert(i, d);
            return;
        }
        let a = if self.active > i || (self.active == i && self.active >= self.docs.len()) {
            self.active.saturating_sub(1)
        } else {
            self.active
        };
        self.activate(a.min(self.docs.len() - 1));
        self.save_session();
    }

    /// What to do after a step of dragging a tab (see `w11ui::tabdrag`).
    fn tab_outcome(&mut self, ctx: &egui::Context, o: Outcome) {
        let find = |docs: &[Doc], id: &str| docs.iter().position(|d| d.id == id);
        match o {
            // a tab from another window: its text is in the folder it was exported to
            Outcome::Received { at, payload } => {
                let dir = PathBuf::from(payload);
                let got = session::Session::take(&dir);
                if got.is_empty() {
                    return;
                }
                // a dropped tab is always added as a tab of its own (an empty tab here stays)
                let mut at = at.min(self.docs.len());
                let first = at;
                for d in got {
                    // the same file already open here, unchanged: keep the incoming copy only
                    if let Some(p) = &d.path {
                        if let Some(j) = self
                            .docs
                            .iter()
                            .position(|x| x.path.as_ref() == Some(p) && !x.modified)
                        {
                            self.docs.remove(j);
                            if j < at {
                                at -= 1;
                            }
                        }
                    }
                    self.docs.insert(at, d);
                    at += 1;
                }
                self.activate(first.min(self.docs.len() - 1));
                self.structure_dirty = true;
                // the text must be in our own session before the other folder goes
                self.save_session();
                if let Some(s) = &mut self.session {
                    s.flush();
                }
                session::discard(&dir);
            }
            Outcome::Reorder { id, to } => {
                if let Some(from) = find(&self.docs, &id) {
                    let to = w11ui::tabdrag::reorder_target(from, to, self.docs.len());
                    let d = self.docs.remove(from);
                    self.docs.insert(to, d);
                    self.activate(to);
                }
                if let Some((x, dir)) = self.export.take() {
                    if x == id {
                        session::discard(&dir);
                    }
                }
            }
            // another window has the tab now
            Outcome::Gone { id } => {
                let Some(i) = find(&self.docs, &id) else {
                    return;
                };
                self.docs.remove(i);
                // the folder is the other window's now
                self.export = None;
                if self.docs.is_empty() {
                    self.docs.push(Doc::empty(1));
                    self.active = 0;
                    self.save_session();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
                let a = if self.active > i || (self.active == i && self.active >= self.docs.len()) {
                    self.active.saturating_sub(1)
                } else {
                    self.active
                };
                self.activate(a.min(self.docs.len() - 1));
                self.save_session();
            }
            // dropped nowhere: a window of its own
            Outcome::Detach { id, payload } => {
                self.export = None;
                let Some(i) = find(&self.docs, &id) else {
                    return;
                };
                let Some(dir) = payload else {
                    self.tear_off(i);
                    return;
                };
                if self.docs.len() < 2 {
                    session::discard(Path::new(&dir));
                    return;
                }
                let started = std::env::current_exe().and_then(|exe| {
                    use std::os::unix::process::CommandExt;
                    std::process::Command::new(exe)
                        .arg(crate::TAKE_ARG)
                        .arg(&dir)
                        .process_group(0)
                        .spawn()
                        .map(|_| ())
                });
                if let Err(e) = started {
                    eprintln!("tear off: {e}");
                    session::discard(Path::new(&dir));
                    return;
                }
                self.docs.remove(i);
                let a = if self.active > i || (self.active == i && self.active >= self.docs.len()) {
                    self.active.saturating_sub(1)
                } else {
                    self.active
                };
                self.activate(a.min(self.docs.len() - 1));
                self.save_session();
            }
        }
    }

    fn reopen_closed(&mut self) {
        let Some(d) = self.closed.pop() else { return };
        if let Some(p) = &d.path {
            if let Some(i) = self.docs.iter().position(|x| x.path.as_ref() == Some(p)) {
                if !d.modified {
                    self.activate(i);
                    self.structure_dirty = true;
                    return;
                }
            }
        }
        let c = d.cursor;
        if self.docs.len() == 1 && self.docs[0].is_pristine() {
            self.docs[0] = d;
            self.activate(0);
        } else {
            let at = (self.active + 1).min(self.docs.len());
            self.docs.insert(at, d);
            self.activate(at);
        }
        self.set_cursor = Some(c);
        self.structure_dirty = true;
    }

    fn save(&mut self, ctx: &egui::Context, i: usize) -> bool {
        let Some(p) = self.docs[i].path.clone() else {
            self.save_as(ctx, i);
            return false;
        };
        match self.docs[i].save_to(&p) {
            Ok(()) => {
                self.structure_dirty = true;
                true
            }
            Err(e) => {
                self.error = Some(tr!("err.save", p = p.display(), e = e));
                false
            }
        }
    }

    fn save_as(&mut self, ctx: &egui::Context, i: usize) {
        if self.file_dlg.is_some() {
            return;
        }
        let d = &self.docs[i];
        let start = match &d.path {
            Some(p) => p.clone(),
            None => home().join("Documents").join(format!("{}.txt", d.title())),
        };
        let start = if start.parent().is_some_and(|p| p.is_dir()) {
            start
        } else {
            home().join(format!("{}.txt", d.title()))
        };
        self.file_dlg = Some(dialogs::spawn(
            ctx,
            dialogs::Kind::SaveAs(d.id.clone()),
            &start,
            &tr!("act.save_as"),
            self.window,
        ));
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        if self.file_dlg.is_some() {
            return;
        }
        let start = self.docs[self.active]
            .path
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(home);
        self.file_dlg = Some(dialogs::spawn(
            ctx,
            dialogs::Kind::Open,
            &start,
            &tr!("act.open"),
            self.window,
        ));
    }

    fn poll_file_dialog(&mut self, ctx: &egui::Context) {
        let Some(p) = &mut self.file_dlg else { return };
        let Some(paths) = p.poll(ctx) else { return };
        let p = self.file_dlg.take().unwrap();
        match p.kind {
            dialogs::Kind::Open => {
                for f in paths {
                    self.open_path(&f);
                }
            }
            dialogs::Kind::CompareWith(id) => {
                if let Some(f) = paths.first() {
                    self.compare_with_file(ctx, &id, f, false);
                }
                return;
            }
            dialogs::Kind::SaveAs(id) => {
                if let (Some(f), Some(i)) =
                    (paths.first(), self.docs.iter().position(|d| d.id == id))
                {
                    if let Err(e) = self.docs[i].save_to(f) {
                        self.error = Some(tr!("err.save", p = f.display(), e = e));
                    }
                    self.structure_dirty = true;
                    // Save all: continue with the next untitled tab that has text
                    if self.save_all_running {
                        self.save_all(ctx);
                    }
                }
            }
        }
        self.focus_editor = true;
    }

    fn save_all(&mut self, ctx: &egui::Context) {
        self.save_all_running = false;
        for i in 0..self.docs.len() {
            if self.docs[i].modified && self.docs[i].path.is_some() {
                self.save(ctx, i);
            }
        }
        if let Some(i) = self
            .docs
            .iter()
            .position(|d| d.path.is_none() && !d.text.is_empty())
        {
            self.save_all_running = true;
            self.save_as(ctx, i);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Editing helpers

fn key_event(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn ctrl() -> Modifiers {
    Modifiers::COMMAND | Modifiers::CTRL
}

impl App {
    /// Selection of the active tab as a byte range.
    fn selection_bytes(&self) -> std::ops::Range<usize> {
        let d = &self.docs[self.active];
        let (a, b) = (d.cursor.0.min(d.cursor.1), d.cursor.0.max(d.cursor.1));
        let lo = byte_of(&d.text, a);
        lo..lo
            + d.text[lo..]
                .char_indices()
                .nth(b - a)
                .map_or(d.text.len() - lo, |(i, _)| i)
    }

    /// Select a byte range in the active tab and bring it into view.
    fn select_bytes(&mut self, r: std::ops::Range<usize>) {
        let d = &mut self.docs[self.active];
        let a = char_of(&d.text, r.start);
        let b = a + d.text[r.start..r.end].chars().count();
        d.cursor = (b, a);
        self.set_cursor = Some((b, a));
        self.scroll_to_cursor = true;
    }

    /// Replace a byte range of the active tab's text, cursor after the new text.
    fn replace_bytes(&mut self, r: std::ops::Range<usize>, with: &str) {
        let d = &mut self.docs[self.active];
        d.text.replace_range(r.clone(), with);
        d.edited();
        let c = char_of(&d.text, r.start + with.len());
        d.cursor = (c, c);
        self.set_cursor = Some((c, c));
        self.scroll_to_cursor = true;
    }

    fn find_step(&mut self, forward: bool) {
        if self.find.query.is_empty() {
            self.open_find(false);
            return;
        }
        let sel = self.selection_bytes();
        let d = &self.docs[self.active];
        match find::find(
            &d.text,
            &self.find.query,
            sel,
            forward,
            self.find.case,
            self.find.wrap,
        ) {
            Some(r) => {
                self.find.not_found = false;
                self.select_bytes(r);
            }
            None => self.find.not_found = true,
        }
        self.find.message = None;
    }

    fn replace_one(&mut self) {
        let sel = self.selection_bytes();
        let hit = find::is_match(
            &self.docs[self.active].text,
            sel.clone(),
            &self.find.query,
            self.find.case,
        );
        if hit {
            let with = self.find.with.clone();
            self.replace_bytes(sel, &with);
        }
        self.find_step(true);
    }

    fn replace_all(&mut self) {
        let (q, w, case) = (
            self.find.query.clone(),
            self.find.with.clone(),
            self.find.case,
        );
        let d = &mut self.docs[self.active];
        let (text, n) = find::replace_all(&d.text, &q, &w, case);
        if n > 0 {
            d.text = text;
            d.edited();
            let len = d.text.chars().count();
            d.cursor = (d.cursor.0.min(len), d.cursor.1.min(len));
            self.set_cursor = Some(d.cursor);
        }
        self.find.not_found = n == 0;
        self.find.message = Some(tr!("find.replaced", n = n));
    }

    fn open_find(&mut self, replace: bool) {
        self.find.open = true;
        self.find.replace = replace || (self.find.open && self.find.replace && !replace && false);
        if replace {
            self.find.replace = true;
        }
        self.find.focus_query = true;
        // a short single-line selection becomes the search text, like Windows
        let sel = self.selection_bytes();
        let t = &self.docs[self.active].text[sel];
        if !t.is_empty() && t.len() < 200 && !t.contains('\n') {
            self.find.query = t.to_string();
        }
    }

    fn insert_time_date(&mut self) {
        let now = chrono::Local::now();
        let s = if w11ui::i18n::current() == "vi" {
            now.format("%H:%M %d/%m/%Y").to_string()
        } else {
            now.format("%-I:%M %p %-m/%-d/%Y").to_string()
        };
        let sel = self.selection_bytes();
        self.replace_bytes(sel, &s);
        self.focus_editor = true;
    }

    /// Zoom of this tab; kept as the zoom of the tabs opened next.
    fn set_zoom(&mut self, z: u32) {
        let z = z.clamp(10, 500);
        self.docs[self.active].zoom = z;
        self.settings.zoom = z;
        self.settings.save();
    }

    // -----------------------------------------------------------------------------------------
    // Fonts

    /// Background and text of the editor: the chosen colors, or the theme's.
    fn editor_colors(&self, v: &egui::Visuals) -> (Color32, Color32) {
        w11ui::colortheme::resolve(
            self.settings.bg,
            self.settings.fg,
            v.panel_fill,
            v.text_color(),
        )
    }

    fn editor_font(&self) -> FontId {
        let f = &self.settings.font_family;
        let family = if !f.is_empty() && self.fonts_ready.contains(f) {
            FontFamily::Name(f.as_str().into())
        } else {
            FontFamily::Monospace
        };
        FontId::new(self.settings.font_px(self.docs[self.active].zoom), family)
    }

    /// Add a fontconfig family to egui (usable from the next frame), with the monospace
    /// fonts as fallbacks for missing glyphs.
    fn load_font(&mut self, ctx: &egui::Context, family: &str) {
        if family.is_empty() || !self.fonts_loaded.insert(family.to_string()) {
            return;
        }
        let Some((file, index)) = settings::font_file(family) else {
            return;
        };
        let Ok(bytes) = std::fs::read(&file) else {
            return;
        };
        let mut defs = ctx.fonts(|f| f.definitions().clone());
        let mut data = egui::FontData::from_owned(bytes);
        data.index = index;
        let key = format!("user:{family}");
        defs.font_data.insert(key.clone(), Arc::new(data));
        let mut list = vec![key];
        list.extend(
            defs.families
                .get(&FontFamily::Monospace)
                .cloned()
                .unwrap_or_default(),
        );
        defs.families.insert(FontFamily::Name(family.into()), list);
        ctx.set_fonts(defs);
    }

    // -----------------------------------------------------------------------------------------
    // Actions

    fn run(&mut self, ctx: &egui::Context, a: Action) {
        use Action::*;
        match a {
            NewTab => self.new_tab(),
            NewWindow => spawn_window(),
            Open => self.open_dialog(ctx),
            Save => {
                let i = self.active;
                self.save(ctx, i);
            }
            SaveAs => {
                let i = self.active;
                self.save_as(ctx, i);
            }
            SaveAll => self.save_all(ctx),
            CloseTab => {
                let i = self.active;
                self.close_tab(ctx, i);
            }
            CloseWindow => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            ReopenClosed => self.reopen_closed(),
            Undo => {
                self.focus_editor = true;
                self.inject.push(key_event(Key::Z, ctrl()));
            }
            Redo => {
                self.focus_editor = true;
                self.inject.push(key_event(Key::Y, ctrl()));
            }
            Cut => {
                self.focus_editor = true;
                self.inject.push(Event::Cut);
            }
            Copy => {
                self.focus_editor = true;
                self.inject.push(Event::Copy);
            }
            Paste => {
                self.focus_editor = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
            Delete => {
                self.focus_editor = true;
                self.inject.push(key_event(Key::Delete, Modifiers::NONE));
            }
            Find => self.open_find(false),
            Replace => self.open_find(true),
            FindNext => self.find_step(true),
            FindPrev => self.find_step(false),
            GoTo => {
                let line = self.docs[self.active].stats.line.max(1);
                self.goto = Some(self::GoTo {
                    text: line.to_string(),
                    error: false,
                    focus: true,
                });
            }
            SelectAll => {
                self.select_all_pending = true;
                let n = self.doc().text.chars().count();
                self.doc().cursor = (n, 0);
                self.set_cursor = Some((n, 0));
                self.focus_editor = true;
            }
            TimeDate => self.insert_time_date(),
            Font => {
                self.font_dlg = Some(FontDlg {
                    families: settings::font_families(),
                    filter: String::new(),
                    family: self.settings.font_family.clone(),
                    size: self.settings.font_size,
                    bg: self.settings.bg,
                    fg: self.settings.fg,
                });
            }
            ZoomIn => self.set_zoom(settings::zoom_step(self.docs[self.active].zoom, true)),
            ZoomOut => self.set_zoom(settings::zoom_step(self.docs[self.active].zoom, false)),
            ZoomReset => self.set_zoom(100),
            // this tab only; the choice is kept for the tabs opened next
            ToggleStatusBar => {
                let d = &mut self.docs[self.active];
                d.status_bar = !d.status_bar;
                self.settings.status_bar = d.status_bar;
                self.settings.save();
            }
            ToggleLineNumbers => {
                let d = &mut self.docs[self.active];
                d.line_numbers = !d.line_numbers;
                self.settings.line_numbers = d.line_numbers;
                self.settings.save();
            }
            ToggleWordWrap => {
                let d = &mut self.docs[self.active];
                d.word_wrap = !d.word_wrap;
                self.settings.word_wrap = d.word_wrap;
                self.settings.save();
                self.scroll_to_cursor = true;
            }
            SetEol(e) => {
                let d = self.doc();
                if d.eol != e {
                    d.eol = e;
                    d.edited();
                }
            }
            SetEncoding(e) => {
                let d = self.doc();
                if d.encoding != e {
                    d.encoding = e;
                    d.edited();
                }
            }
            SetLanguage(i) => {
                if let Some((code, _)) = w11ui::i18n::LANGUAGES.get(i) {
                    w11ui::i18n::set(code);
                    self.settings.language = code.to_string();
                    self.settings.save();
                }
            }
            NextTab => {
                let n = self.docs.len();
                let a = (self.active + 1) % n;
                self.activate(a);
            }
            PrevTab => {
                let n = self.docs.len();
                let a = (self.active + n - 1) % n;
                self.activate(a);
            }
            CompareTab(i) => {
                if let Some(d) = self.docs.get(i).filter(|_| i != self.active) {
                    let s = Side::new(Source::Tab(d.id.clone()), d.title(), d.text.clone(), d.generation);
                    self.start_compare(ctx, s, false);
                }
            }
            CompareSaved => {
                if let Some(p) = self.docs[self.active].path.clone() {
                    let id = self.docs[self.active].id.clone();
                    self.compare_with_file(ctx, &id, &p, true);
                }
            }
            CompareClipboard => {
                self.clip_wait = Some((self.docs[self.active].id.clone(), Instant::now()));
                self.clip_text = None;
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
            CompareFile => {
                if self.file_dlg.is_none() {
                    let start = self.docs[self.active]
                        .path
                        .as_ref()
                        .and_then(|p| p.parent().map(Path::to_path_buf))
                        .unwrap_or_else(home);
                    let id = self.docs[self.active].id.clone();
                    self.file_dlg = Some(dialogs::spawn(
                        ctx,
                        dialogs::Kind::CompareWith(id),
                        &start,
                        &tr!("act.compare_file"),
                        self.window,
                    ));
                }
            }
            NextDiff | PrevDiff => {
                let id = &self.docs[self.active].id;
                if let Some(v) = self.compares.get_mut(id) {
                    v.step(a == NextDiff);
                }
            }
            Mark(k) => {
                if let Some(t) = self.shown_text().and_then(|(t, c)| crate::highlight::token(t, c)) {
                    let m = self.marks.entry(self.docs[self.active].id.clone()).or_default();
                    m.retain(|(x, _)| x.to_lowercase() != t.to_lowercase());
                    m.push((t, k));
                }
            }
            ClearMark(k) => {
                if let Some(m) = self.marks.get_mut(&self.docs[self.active].id) {
                    m.retain(|(_, c)| *c != k);
                }
            }
            ClearMarks => {
                self.marks.remove(&self.docs[self.active].id);
            }
            ToggleSmartHighlight => {
                self.settings.smart_highlight = !self.settings.smart_highlight;
                self.settings.save();
            }
            About => self.about = true,
            ToggleMinimap => {
                self.settings.minimap = !self.settings.minimap;
                self.settings.save();
            }
            SetSyntax(k) => {
                use crate::syntax::Choice;
                let c = match k {
                    0 => Choice::Auto,
                    1 => Choice::Plain,
                    k => match crate::syntax::names().get(k - 2) {
                        Some(n) => Choice::Named(n.clone()),
                        None => Choice::Auto,
                    },
                };
                let id = self.docs[self.active].id.clone();
                if c == Choice::Auto {
                    self.syn_choice.remove(&id);
                } else {
                    self.syn_choice.insert(id, c);
                }
            }
            CloseCompare => {
                let id = self.docs[self.active].id.clone();
                if self.compares.remove(&id).is_some() {
                    self.focus_editor = true;
                    self.scroll_to_cursor = true;
                }
            }
        }
        ctx.request_repaint();
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        use Action::*;
        let c = cmd();
        let cs = Modifiers::COMMAND | Modifiers::SHIFT;
        let ca = Modifiers::COMMAND | Modifiers::ALT;
        // the more specific ones first: Ctrl+N would also match Ctrl+Shift+N
        let list: &[(Modifiers, Key, Action)] = &[
            (cs, Key::N, NewWindow),
            (cs, Key::S, SaveAs),
            (ca, Key::S, SaveAll),
            (cs, Key::W, CloseWindow),
            (cs, Key::T, ReopenClosed),
            (cs, Key::Tab, PrevTab),
            (Modifiers::SHIFT, Key::F3, FindPrev),
            (c, Key::N, NewTab),
            (c, Key::T, NewTab),
            (c, Key::O, Open),
            (c, Key::S, Save),
            (c, Key::W, CloseTab),
            (c, Key::F, Find),
            (c, Key::H, Replace),
            (c, Key::G, GoTo),
            (c, Key::Plus, ZoomIn),
            (c, Key::Equals, ZoomIn),
            (c, Key::Minus, ZoomOut),
            (c, Key::Num0, ZoomReset),
            (c, Key::Tab, NextTab),
            (c, Key::PageDown, NextTab),
            (c, Key::PageUp, PrevTab),
            (Modifiers::NONE, Key::F3, FindNext),
            (Modifiers::NONE, Key::F5, TimeDate),
            (Modifiers::SHIFT, Key::F7, PrevDiff),
            (Modifiers::NONE, Key::F7, NextDiff),
            (Modifiers::ALT, Key::D, CompareSaved),
        ];
        let mut out = vec![];
        // Esc leaves the comparison (the find box takes it first while it is open)
        if !self.find.open && self.compares.contains_key(&self.docs[self.active].id) {
            list_escape(ctx, &mut out);
        }
        ctx.input_mut(|i| {
            for (m, k, a) in list {
                if i.consume_shortcut(&KeyboardShortcut::new(*m, *k)) {
                    out.push(*a);
                }
            }
        });
        // Ctrl + mouse wheel
        let z = ctx.input(|i| {
            if i.modifiers.command {
                i.zoom_delta()
            } else {
                1.0
            }
        });
        if z != 1.0 {
            self.zoom_acc *= z;
            if self.zoom_acc > 1.08 {
                out.push(ZoomIn);
                self.zoom_acc = 1.0;
            } else if self.zoom_acc < 1.0 / 1.08 {
                out.push(ZoomOut);
                self.zoom_acc = 1.0;
            }
        }
        self.pending.extend(out);
    }

    fn menu_state(&self) -> MenuState {
        let d = &self.docs[self.active];
        MenuState {
            has_selection: d.cursor.0 != d.cursor.1,
            can_reopen: !self.closed.is_empty(),
            word_wrap: d.word_wrap,
            line_numbers: d.line_numbers,
            status_bar: d.status_bar,
            eol: d.eol,
            encoding: d.encoding,
            lang: w11ui::i18n::current(),
            other_tabs: self
                .docs
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != self.active)
                .map(|(i, d)| (i, d.title()))
                .collect(),
            has_file: d.path.is_some(),
            comparing: self.compares.contains_key(&d.id),
            can_mark: self
                .shown_text()
                .is_some_and(|(t, c)| crate::highlight::token(t, c).is_some()),
            marked: {
                let mut m = [false; 5];
                for (_, k) in self.marks.get(&d.id).into_iter().flatten() {
                    m[*k % 5] = true;
                }
                m
            },
            smart_highlight: self.settings.smart_highlight,
            minimap: self.settings.minimap,
            syntax: match self.syn_choice.get(&d.id) {
                None | Some(crate::syntax::Choice::Auto) => 0,
                Some(crate::syntax::Choice::Plain) => 1,
                Some(crate::syntax::Choice::Named(n)) => crate::syntax::names()
                    .iter()
                    .position(|x| x == n)
                    .map_or(0, |i| i + 2),
            },
        }
    }

    /// The language the active tab is colored as (`None`: plain text).
    fn syntax(&self) -> Option<&'static syntect::parsing::SyntaxReference> {
        let d = &self.docs[self.active];
        let choice = self.syn_choice.get(&d.id).cloned().unwrap_or_default();
        // the first line decides only for files without a known name (cheap to look at)
        // 400 bytes, cut back to a char boundary first: slicing at 400 panics inside 'ủ'
        let end = (0..=d.text.len().min(400)).rev().find(|&i| d.text.is_char_boundary(i)).unwrap_or(0);
        let head = &d.text[..end];
        crate::syntax::resolve(&choice, d.path.as_deref(), head)
    }

    /// The text in the editor and the cursor in it (chars): the whole tab, or for a large file
    /// the window of it in the editor (`None` when the cursor is outside it).
    fn shown_text(&self) -> Option<(&str, (usize, usize))> {
        let d = &self.docs[self.active];
        match &self.win {
            Some(w) if w.doc_id == d.id => (w.contains_char(d.cursor.0) && w.contains_char(d.cursor.1))
                .then(|| (w.text.as_str(), (d.cursor.0 - w.start_char, d.cursor.1 - w.start_char))),
            _ if d.text.len() > crate::editor::LARGE => None,
            _ => Some((d.text.as_str(), d.cursor)),
        }
    }

    /// Compare the active tab with `other`: on the right, or on the left when it is the older
    /// text (the saved file).
    fn start_compare(&mut self, ctx: &egui::Context, other: Side, other_left: bool) {
        let d = &self.docs[self.active];
        let me = Side::new(Source::Tab(d.id.clone()), d.title(), d.text.clone(), d.generation);
        let (l, r) = if other_left { (other, me) } else { (me, other) };
        let v = compare::View::new(l, r, self.settings.compare, self.settings.compare_fold, ctx);
        self.compares.insert(d.id.clone(), v);
    }

    /// Compare tab `id` with a file (`saved`: its own file on disk, shown on the left).
    fn compare_with_file(&mut self, ctx: &egui::Context, id: &str, f: &Path, saved: bool) {
        let Some(i) = self.docs.iter().position(|d| d.id == id) else { return };
        match std::fs::read(f) {
            Ok(b) => {
                let text = crate::doc::decode(&b).text;
                let name = f
                    .file_name()
                    .map_or_else(|| f.display().to_string(), |n| n.to_string_lossy().into_owned());
                let src = if saved {
                    Source::Saved(f.to_path_buf())
                } else {
                    Source::File(f.to_path_buf())
                };
                self.activate(i);
                self.start_compare(ctx, Side::new(src, name, text, 0), saved);
            }
            Err(e) => self.error = Some(tr!("err.open", p = f.display(), e = e)),
        }
    }

    /// The clipboard text asked for by "Compare with clipboard" came (or did not).
    fn poll_clipboard(&mut self, ctx: &egui::Context) {
        let Some((id, since)) = &self.clip_wait else { return };
        if let Some(t) = self.clip_text.take() {
            let id = id.clone();
            self.clip_wait = None;
            if let Some(i) = self.docs.iter().position(|d| d.id == id) {
                self.activate(i);
                self.start_compare(ctx, Side::new(Source::Clipboard, String::new(), t, 0), false);
            }
        } else if since.elapsed() > Duration::from_millis(1500) {
            self.clip_wait = None;
            self.error = Some(tr!("err.clipboard"));
        } else {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    /// What the compare view asked for.
    fn compare_requests(&mut self, ctx: &egui::Context, reqs: Vec<Request>) {
        let id = self.docs[self.active].id.clone();
        for r in reqs {
            match r {
                Request::Close => {
                    self.compares.remove(&id);
                    self.focus_editor = true;
                    self.scroll_to_cursor = true;
                }
                Request::Again => {
                    if let Some(v) = self.compares.get_mut(&id) {
                        v.again(&self.docs, ctx);
                    }
                }
                Request::Remember(o, f) => {
                    if (self.settings.compare, self.settings.compare_fold) != (o, f) {
                        self.settings.compare = o;
                        self.settings.compare_fold = f;
                        self.settings.save();
                    }
                }
                // that line in its tab: the comparison of that tab closes to show its editor
                Request::GoTo { tab, line } => {
                    let Some(i) = self.docs.iter().position(|d| d.id == tab) else { continue };
                    self.compares.remove(&tab);
                    self.activate(i);
                    let t = &self.docs[i].text;
                    let b = if line == 0 {
                        0
                    } else {
                        t.match_indices('\n').nth(line - 1).map_or(t.len(), |(k, _)| k + 1)
                    };
                    let c = char_of(t, b);
                    self.set_cursor = Some((c, c));
                    self.docs[i].cursor = (c, c);
                    self.scroll_to_cursor = true;
                    self.focus_editor = true;
                    return;
                }
            }
        }
    }
}

fn list_escape(ctx: &egui::Context, out: &mut Vec<Action>) {
    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        out.push(Action::CloseCompare);
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// New window = new process, starting with an empty tab.
fn spawn_window() {
    if let Ok(exe) = std::env::current_exe() {
        use std::os::unix::process::CommandExt;
        let _ = std::process::Command::new(exe)
            .arg(crate::NEW_WINDOW_ARG)
            .process_group(0)
            .spawn();
    }
}

/// 1234567 -> "1,234,567" (or "1.234.567" in Vietnamese).
fn group(n: usize) -> String {
    let sep = if w11ui::i18n::current() == "vi" {
        '.'
    } else {
        ','
    };
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(sep);
        }
        out.push(ch);
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Frame

impl eframe::App for App {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(d) = &mut self.dnd {
            d.fix_input(raw);
        }
        if let Some(t) = &mut self.ti {
            t.inject(raw);
        }
        raw.events.append(&mut self.inject);
        if self.clip_wait.is_some() {
            raw.events.retain(|e| match e {
                Event::Paste(t) => {
                    self.clip_text = Some(t.clone());
                    false
                }
                _ => true,
            });
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.first_frame {
            self.first_frame = false;
            match Dnd::new(frame, &ctx) {
                Ok(d) => self.dnd = Some(d),
                Err(e) => eprintln!("{e}"),
            }
            match TextInput::new(frame, &ctx) {
                Ok(t) => self.ti = Some(t),
                Err(e) => eprintln!("{e} (using winit's input method support)"),
            }
            let f = self.settings.font_family.clone();
            self.load_font(&ctx, &f);
        } else {
            // fonts added last frame are usable now
            self.fonts_ready.extend(self.fonts_loaded.iter().cloned());
        }
        if let Some(m) = &mut self.menu {
            m.attach(frame);
            self.pending.extend(m.poll());
        }
        w11ui::sysconf::poll(&ctx);
        self.flush_typed(&ctx);

        // files from a later `notepad FILE…`: tabs here, window raised
        let mut raise = false;
        if let Some(inst) = &mut self.instance {
            inst.set_focused(ctx.input(|i| i.focused));
            // open one of these again: it comes to this window
            inst.set_open(self.docs.iter().filter_map(|d| d.path.as_deref()));
            for args in inst.poll_raise(&ctx, frame) {
                raise = true;
                for a in args {
                    self.open_path(Path::new(&a));
                }
            }
        }
        if raise {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
        }

        // Closing (title bar button, Alt+F4, Ctrl+Shift+W, logout): save, never ask
        if ctx.input(|i| i.viewport().close_requested()) {
            self.shutdown();
        }

        let modal = self.goto.is_some() || self.font_dlg.is_some() || self.error.is_some() || self.about;
        if !modal {
            self.shortcuts(&ctx);
        }
        self.handle_drops(&ctx);
        self.window = w11ui::filechooser::WindowRef::from_frame(frame);
        self.poll_file_dialog(&ctx);
        self.poll_clipboard(&ctx);
        for a in std::mem::take(&mut self.pending) {
            self.run(&ctx, a);
        }
        self.active = self.active.min(self.docs.len() - 1);

        let mut out: Vec<Action> = vec![];
        self.title_bar(ui);
        let menus = menu::build(&self.menu_state());
        // menu shown by the Plasma Global Menu: no menu bar in the window
        if !self.menu.as_ref().is_some_and(|m| m.is_shown()) {
            self.menu_bar(ui, &menus, &mut out);
        }
        if self.docs[self.active].status_bar {
            self.status_bar(ui, &mut out);
        }
        let (bg, fg) = self.editor_colors(ui.visuals());
        let cmp_id = self.docs[self.active].id.clone();
        let mut reqs = vec![];
        if let Some(v) = self.compares.get_mut(&cmp_id) {
            v.sync(&self.docs, &ctx);
            compare::bar(ui, v, &mut reqs);
        }
        let comparing = self.compares.contains_key(&cmp_id);
        let font = self.editor_font();
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(bg)
                    // pane inset 12 (the scrollbar keeps the right edge)
                    .inner_margin(if comparing {
                        egui::Margin::ZERO
                    } else {
                        egui::Margin {
                            left: w11ui::tokens::INSET_PANE,
                            right: 2,
                            top: w11ui::tokens::INSET_PANE,
                            bottom: 0,
                        }
                    }),
            )
            .show(ui, |ui| {
                if let Some(v) = self.compares.get_mut(&cmp_id) {
                    compare::body(ui, v, &font, bg, fg, &mut reqs);
                    return;
                }
                // chosen colors: the text, line numbers and cursor follow the text color
                if self.settings.bg.is_some() || self.settings.fg.is_some() {
                    let v = ui.visuals_mut();
                    v.override_text_color = Some(fg);
                    v.weak_text_color = Some(fg.gamma_multiply(0.55));
                    v.text_cursor.stroke.color = fg;
                    v.extreme_bg_color = bg;
                }
                self.editor(ui)
            });
        self.compare_requests(&ctx, reqs);
        self.find_box(&ctx);
        self.modals(&ctx);
        self.pending.extend(out);

        if let Some(m) = &mut self.menu {
            m.set(menu::global(&menus));
        }

        // Periodic session save (on a background thread) when something changed
        let mut every = self.settings.backup_every();
        // a backup copies the text of each tab changed since the last one: for a very large
        // text not more often than every 30 s (the copy stalls the window for a moment)
        if self
            .docs
            .iter()
            .any(|d| d.session_gen != d.generation && d.text.len() > 8 << 20)
        {
            every = every.max(Duration::from_secs(30));
        }
        if self.needs_session_write() && self.last_autosave.elapsed() >= every && !self.closing {
            self.save_session();
        }
        if self.needs_session_write() {
            ctx.request_repaint_after(
                every
                    .saturating_sub(self.last_autosave.elapsed())
                    .max(Duration::from_millis(200)),
            );
        }

        // Input method: tell it what is around the cursor (must run after every TextEdit)
        if let Some(t) = &mut self.ti {
            let s = if !self.editor_focused {
                None
            } else if let Some(w) = &self.win {
                // large file: the window holds the text around the cursor
                let d = &self.docs[self.active];
                Some(w.surrounding(d.cursor))
            } else {
                Some(self.docs[self.active].surrounding())
            };
            t.update(&ctx, s, self.editor_focused);
        }

        w11ui::chrome::window_frame(ui);
        let title = tr!("app.title", name = self.docs[self.active].title());
        if title != self.last_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }
        if !self.pending.is_empty() || !self.inject.is_empty() {
            ctx.request_repaint();
        }
    }
}

impl App {
    fn handle_drops(&mut self, ctx: &egui::Context) {
        let mut paths: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        });
        let events = match &mut self.dnd {
            Some(d) => {
                self.tabdrag.accept(ctx, d);
                d.poll()
            }
            None => vec![],
        };
        for ev in events {
            match self.tabdrag.event(ctx, ev) {
                Ok(Some(o)) => self.tab_outcome(ctx, o),
                Ok(None) => {}
                Err(DndEvent::Drop { paths: p, .. }) => paths.extend(p),
                Err(_) => {}
            }
        }
        let docs = &mut self.docs;
        let mut made = None;
        let out = self.tabdrag.tick(ctx, self.dnd.as_mut(), |id| {
            let d = docs.iter_mut().find(|d| d.id == id)?;
            match session::Session::export(d) {
                Ok(dir) => {
                    let s = dir.to_string_lossy().into_owned();
                    made = Some((id.to_owned(), dir));
                    Some(s)
                }
                Err(e) => {
                    eprintln!("tab drag: {e}");
                    None
                }
            }
        });
        if made.is_some() {
            self.export = made;
        }
        if let Some(o) = out {
            self.tab_outcome(ctx, o);
        }
        for p in paths {
            if p.is_file() {
                self.open_path(&p);
            }
        }
    }

    fn title_bar(&mut self, ui: &mut Ui) {
        let titles: Vec<(String, Option<String>, bool, String)> = self
            .docs
            .iter()
            .map(|d| {
                // icon of the file type (untitled: plain text)
                let ext = d
                    .path
                    .as_ref()
                    .and_then(|p| p.extension())
                    .map_or("txt".into(), |e| e.to_string_lossy().to_lowercase());
                (
                    d.title(),
                    d.path.as_ref().map(|p| p.display().to_string()),
                    d.modified,
                    ext,
                )
            })
            .collect();
        let strip = w11ui::chrome::title_bar(ui, "titlebar", |ui| {
            let tabs: Vec<w11ui::tabs::Tab<'_>> = titles
                .iter()
                .map(|(t, tip, m, ext)| w11ui::tabs::Tab {
                    title: t,
                    tooltip: tip.as_deref(),
                    icon: TabIcon::File(icons::FileKind::Text, ext.clone()),
                    modified: *m,
                })
                .collect();
            w11ui::tabs::tab_strip_ex(ui, &tabs, self.active, 80.0, self.tabdrag.drop_x())
        });
        let ctx = ui.ctx().clone();
        self.tabdrag.after_strip(&ctx, &strip, self.dnd.is_some());
        for ev in strip.events {
            match ev {
                TabEvent::Select(i) => {
                    if i != self.active {
                        self.activate(i);
                    }
                }
                TabEvent::Close(i) => self.close_tab(&ctx, i),
                TabEvent::New => self.new_tab(),
                TabEvent::Move(from, to) => {
                    if from < self.docs.len() && to < self.docs.len() {
                        let d = self.docs.remove(from);
                        self.docs.insert(to, d);
                        self.active = to;
                        self.structure_dirty = true;
                    }
                }
                TabEvent::DragOut(i) => {
                    if let Some(id) = self.docs.get(i).map(|d| d.id.clone()) {
                        if let Some(o) = self.tabdrag.begin(&ctx, self.dnd.as_ref(), id) {
                            self.tab_outcome(&ctx, o);
                        }
                    }
                }
            }
        }
    }

    fn menu_bar(&mut self, ui: &mut Ui, menus: &[(String, Vec<Entry>)], out: &mut Vec<Action>) {
        egui::Panel::top("menubar")
            .frame(
                egui::Frame::new()
                    .fill(ui.visuals().panel_fill)
                    // no sidebar: 12 at both ends, like the pane below
                    .inner_margin(w11ui::tokens::margin_bar_single()),
            )
            .show_separator_line(true)
            .show(ui, |ui| {
                egui::MenuBar::new().ui(ui, |ui| {
                    for (label, entries) in menus {
                        ui.menu_button(label.replace('_', ""), |ui| {
                            ctxmenu::begin(ui);
                            entries_ui(ui, entries, out);
                        });
                    }
                });
            });
    }

    fn status_bar(&mut self, ui: &mut Ui, out: &mut Vec<Action>) {
        let d = &mut self.docs[self.active];
        match self
            .win
            .as_ref()
            .filter(|w| w.doc_id == d.id && w.synced == d.generation)
        {
            Some(w) => {
                if d.stats.key != (d.generation, d.cursor.0, d.cursor.1) {
                    d.stats = w.stats(d);
                }
            }
            None => d.update_stats(),
        }
        let st = d.stats.clone();
        let (eol, enc) = (d.eol, d.encoding);
        let zoom = d.zoom;
        let syn_label = crate::syntax::label(self.syntax());
        let syn_entries = menu::syntax_entries(&self.menu_state());
        w11ui::chrome::status_bar(ui, "status", |ui| {
            // groups 12 apart with a 1 × 16 line between them
            ui.spacing_mut().item_spacing.x = w11ui::tokens::SPACE_12;
            // plain text items, like Windows Notepad (hover still highlights)
            let w = &mut ui.visuals_mut().widgets;
            w.inactive.weak_bg_fill = Color32::TRANSPARENT;
            w.inactive.bg_stroke = egui::Stroke::NONE;
            let small = |s: String| RichText::new(s).size(w11ui::tokens::TEXT_SMALL);
            ui.label(small(tr!(
                "status.ln_col",
                l = group(st.line),
                c = group(st.col)
            )));
            w11ui::tokens::vsep(ui);
            let chars = if st.selected > 0 {
                tr!(
                    "status.selected",
                    s = group(st.selected),
                    n = group(st.chars)
                )
            } else {
                tr!("status.chars", n = group(st.chars))
            };
            ui.label(small(chars));
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.menu_button(small(enc.label().to_string()), |ui| {
                    ctxmenu::begin(ui);
                    for e in Encoding::ALL {
                        if ctxmenu::check(ui, e == enc, e.label()).clicked() {
                            out.push(Action::SetEncoding(e));
                            ui.close();
                        }
                    }
                });
                w11ui::tokens::vsep(ui);
                ui.menu_button(small(eol.label().to_string()), |ui| {
                    ctxmenu::begin(ui);
                    for e in [Eol::Lf, Eol::Crlf] {
                        if ctxmenu::check(ui, e == eol, e.label()).clicked() {
                            out.push(Action::SetEol(e));
                            ui.close();
                        }
                    }
                });
                w11ui::tokens::vsep(ui);
                ui.menu_button(small(syn_label), |ui| {
                    ctxmenu::begin(ui);
                    egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                        entries_ui(ui, &syn_entries, out);
                    });
                });
                w11ui::tokens::vsep(ui);
                if ui
                    .add(egui::Label::new(small(format!("{zoom}%"))).sense(egui::Sense::click()))
                    .on_hover_text(tr!("act.zoom_reset"))
                    .clicked()
                {
                    out.push(Action::ZoomReset);
                }
            });
        });
    }

    fn conflict_banner(&mut self, ui: &mut Ui) {
        let d = &mut self.docs[self.active];
        if !d.conflict {
            return;
        }
        let mut choice = None;
        // InfoBar (warning) inside the content: rounded
        let warn = w11ui::tokens::colors(ui.visuals()).warning;
        w11ui::tokens::infobar_frame(ui.visuals(), warn, true).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr!("conflict.text", name = d.title()));
                if ui
                    .add(w11ui::button::standard(tr!("conflict.reload")))
                    .clicked()
                {
                    choice = Some(true);
                }
                if ui
                    .add(w11ui::button::standard(tr!("conflict.keep")))
                    .clicked()
                {
                    choice = Some(false);
                }
            });
        });
        ui.add_space(6.0);
        match choice {
            Some(true) => {
                if let Some(p) = d.path.clone() {
                    if let Ok(mut n) = Doc::open(&p) {
                        n.id = d.id.clone();
                        *d = n;
                        self.structure_dirty = true;
                    }
                }
            }
            Some(false) => {
                d.conflict = false;
                d.disk_mtime = d.path.as_deref().and_then(crate::doc::mtime);
                self.structure_dirty = true;
            }
            None => {}
        }
    }

    fn editor(&mut self, ui: &mut Ui) {
        self.conflict_banner(ui);
        let ctx = ui.ctx().clone();
        let ctx_menu = menu::context(&self.menu_state());
        let mut ctx_acts: Vec<Action> = vec![];
        let smart = if self.settings.smart_highlight {
            self.shown_text().and_then(|(t, c)| crate::highlight::selected(t, c))
        } else {
            None
        };
        let marks = self
            .marks
            .get(&self.docs[self.active].id)
            .cloned()
            .unwrap_or_default();
        let syn = self.syntax();
        let dark = ui.visuals().dark_mode;
        let minimap = self.settings.minimap;
        let ed_bg = self.editor_colors(ui.visuals()).0;
        // room for the minimap (and the scroll bar right of it)
        let reserve = if minimap {
            w11ui::minimap::RESERVE
        } else {
            0.0
        };
        let mut syn_cache = self
            .syn_cache
            .remove(&self.docs[self.active].id)
            .unwrap_or_default();
        let look = crate::highlight::Look {
            marks: &marks,
            smart: smart.as_deref(),
            dark: ui.visuals().dark_mode,
            smart_bg: crate::highlight::smart_color(ui.visuals()),
        };
        let font = self.editor_font();
        let wrap = self.docs[self.active].word_wrap;
        let show_numbers = self.docs[self.active].line_numbers;
        let color = ui.visuals().text_color();
        let row_h = ctx.fonts_mut(|f| f.row_height(&font));
        let d = &mut self.docs[self.active];
        let id = Id::unique(("editor", d.id.as_str()));
        let large = d.text.len() > crate::editor::LARGE;

        // ----- large file: only a window of lines goes into the TextEdit
        let mut set_local: Option<(usize, usize)> = None;
        if large {
            // our own undo/redo (Ctrl+Z, Ctrl+Y, Ctrl+Shift+Z, and the menu's Undo/Redo)
            let (u, r) = ctx.input_mut(|i| {
                let r = i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                    || i.consume_key(Modifiers::COMMAND, Key::Y);
                (i.consume_key(Modifiers::COMMAND, Key::Z), r)
            });
            if u || r {
                if let Some(c) = crate::editor::undo(d, r) {
                    d.cursor = c;
                    self.set_cursor = Some(c);
                    self.scroll_to_cursor = true;
                }
            }
            let w_ok = self
                .win
                .as_ref()
                .is_some_and(|w| w.doc_id == d.id && w.synced == d.generation);
            if !w_ok {
                // new tab, or the text was changed outside the editor (replace, reload…)
                let line = crate::editor::line_of_char(&d.text, d.cursor.0);
                let line = if d.restore_scroll {
                    (d.scroll[1] / row_h) as usize + 20
                } else {
                    line
                };
                self.win = Some(crate::editor::Win::place(d, line, false, row_h));
                self.set_cursor = self.set_cursor.or(Some(d.cursor));
                if !d.restore_scroll {
                    self.scroll_to_cursor = true;
                }
            }
            let w = self.win.as_mut().unwrap();
            // Ctrl+Home / Ctrl+End go to the real start / end of the document
            let (home, end) = ctx.input_mut(|i| {
                (
                    i.consume_key(Modifiers::COMMAND, Key::Home),
                    i.consume_key(Modifiers::COMMAND, Key::End),
                )
            });
            if home {
                self.set_cursor = Some((0, 0));
                self.scroll_to_cursor = true;
            } else if end {
                let n = d.stats_chars();
                self.set_cursor = Some((n, n));
                self.scroll_to_cursor = true;
            }
            // typing while the cursor is outside the window: back to the cursor first
            if w.parked && ctx.memory(|m| m.has_focus(id)) {
                let typing = ctx.input(|i| {
                    i.events.iter().any(|e| {
                        matches!(
                            e,
                            Event::Text(_)
                                | Event::Paste(_)
                                | Event::Cut
                                | Event::Copy
                                | Event::Key { pressed: true, .. }
                        ) || matches!(
                            // the input method also sends an empty preedit when the
                            // window's text is replaced: that is not typing
                            e,
                            Event::Ime(egui::ImeEvent::Commit(t) | egui::ImeEvent::Preedit { text: t, .. })
                                if !t.is_empty()
                        )
                    })
                });
                if typing {
                    self.set_cursor = self.set_cursor.or(Some(d.cursor));
                    self.scroll_to_cursor = true;
                }
            }
            if let Some((p, s)) = self.set_cursor.take() {
                w.flush(d);
                d.cursor = (p, s);
                w.parked = false;
                if self.select_all_pending {
                    *w = w.moved(d, 0, true, w.row_h);
                } else if !w.contains_char(p) || (w.all && p == s) {
                    let line = crate::editor::line_of_char(&d.text, p);
                    *w = w.moved(d, line, false, w.row_h);
                }
                set_local = Some((
                    p.saturating_sub(w.start_char).min(w.chars),
                    s.saturating_sub(w.start_char).min(w.chars),
                ));
                let mut st = TextEdit::load_state(&ctx, id).unwrap_or_default();
                if w.fresh {
                    st.clear_undoer();
                    w.fresh = false;
                }
                st.store(&ctx, id);
            }
            self.select_all_pending = false;
        } else {
            self.win = None;
            if let Some(c) = self.set_cursor.take() {
                set_local = Some(c);
                d.cursor = c;
            }
            self.select_all_pending = false;
        }
        if let Some((p, s)) = set_local {
            let mut state = TextEdit::load_state(&ctx, id).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange {
                primary: CCursor::new(p),
                secondary: CCursor::new(s),
                h_pos: None,
            }));
            state.store(&ctx, id);
        }
        if self.focus_editor
            && self.goto.is_none()
            && self.font_dlg.is_none()
            && !(self.find.open && self.find.focus_query)
        {
            ctx.memory_mut(|m| m.request_focus(id));
            self.focus_editor = false;
        }
        let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
            let width = if wrap { wrap_width } else { f32::INFINITY };
            let t = buf.as_str();
            let fg = syn.map(|s| syn_cache.spans(s, t, dark, color));
            let job = if look.is_empty() && fg.is_none() {
                LayoutJob::simple(t.to_owned(), font.clone(), color, width)
            } else {
                let bg = if look.is_empty() { vec![] } else { look.spans(t) };
                crate::highlight::job(t, fg.as_deref().map_or(&[], |v| v), &bg, &font, color, width)
            };
            ui.fonts_mut(|f| f.layout_job(job))
        };
        let mut scroll = if wrap {
            egui::ScrollArea::vertical()
        } else {
            egui::ScrollArea::both()
        };
        let mut scroll_to = std::mem::take(&mut self.scroll_to_cursor);
        if std::mem::take(&mut d.restore_scroll) {
            // reopened tab: back where it was, not just "cursor somewhere in view"
            scroll = scroll.scroll_offset(vec2(d.scroll[0], d.scroll[1]));
            scroll_to = false;
        }
        if let Some(y) = self.mm_scroll.take() {
            scroll = scroll.vertical_scroll_offset(y.max(0.0));
            scroll_to = false;
        }
        let mut geo = crate::minimap::Geometry {
            rows: vec![],
            row_h,
        };
        let total_lines = match &self.win {
            Some(w) => w.total_lines,
            None => d.line_count(),
        };
        let gutter = if show_numbers {
            let digits = total_lines.max(1).to_string().len().max(3) as f32;
            let cw = ctx.fonts_mut(|f| f.glyph_width(&font, '0'));
            digits * cw + 18.0
        } else {
            0.0
        };
        let ti = &self.ti;
        let win = &mut self.win;
        let mut focused = false;
        let mut rect = Rect::NOTHING;
        let mut rewindow: Option<usize> = None;
        let cur_line = d.stats.line;
        let sout = scroll
            .id_salt(("scroll", d.id.as_str()))
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let content_top = ui.cursor().min.y;
                let est_h = win
                    .as_ref()
                    .map_or(row_h, |w| if w.row_h > 0.0 { w.row_h } else { row_h });
                if let Some(w) = win.as_ref() {
                    ui.add_space(w.start_line as f32 * est_h);
                }
                let base_line = win.as_ref().map_or(0, |w| w.start_line);
                let size = ui.available_size();
                let min = if win.is_some() {
                    vec2(size.x - gutter - reserve, 0.0)
                } else {
                    size - vec2(gutter + reserve, 0.0)
                };
                let inner = ui.horizontal_top(|ui| {
                    ui.add_space(gutter);
                    let buf: &mut String = match win.as_mut() {
                        Some(w) => &mut w.text,
                        None => &mut d.text,
                    };
                    let out = TextEdit::multiline(buf)
                        .id(id)
                        .frame(egui::Frame::NONE)
                        .margin(egui::Margin::ZERO)
                        .font(font.clone())
                        .desired_width(if reserve > 0.0 { min.x.max(40.0) } else { f32::INFINITY })
                        .min_size(min)
                        .lock_focus(true)
                        .layouter(&mut layouter)
                        .show(ui);
                    out
                });
                let out = inner.inner;
                out.response.context_menu(|ui| {
                    ctxmenu::begin(ui);
                    entries_ui(ui, &ctx_menu, &mut ctx_acts);
                });
                if out.response.changed() {
                    match win.as_mut() {
                        Some(w) => w.commit(d, ui.input(|i| i.time)),
                        None => d.edited(),
                    }
                }
                // a parked cursor only moves when the user clicks into the text
                let parked = match win.as_mut() {
                    Some(w) if w.parked => {
                        if out.response.clicked()
                            || out.response.drag_started()
                            || out.response.changed()
                        {
                            w.parked = false;
                        }
                        w.parked
                    }
                    _ => false,
                };
                if let Some(r) = out.cursor_range.filter(|_| !parked) {
                    let off = win.as_ref().map_or(0, |w| w.start_char);
                    d.cursor = (off + r.primary.index.0, off + r.secondary.index.0);
                    if scroll_to {
                        let c = out
                            .galley
                            .pos_from_cursor(r.primary)
                            .translate(out.galley_pos.to_vec2());
                        if let Some(w) = win.as_mut() {
                            // large file: jump, do not glide through the whole document
                            ui.scroll_to_rect_animation(
                                c.expand2(vec2(40.0, 30.0)),
                                Some(Align::Center),
                                egui::style::ScrollAnimation::none(),
                            );
                            w.settle = 2;
                        } else {
                            ui.scroll_to_rect(c.expand2(vec2(40.0, 30.0)), Some(Align::Center));
                        }
                    }
                }
                if show_numbers {
                    crate::editor::paint_line_numbers(ui, &out, base_line, gutter, &font, cur_line);
                }
                if minimap {
                    // where each line sits, for the minimap
                    let (mut line, mut starts) = (base_line, true);
                    let top = out.galley_pos.y - content_top;
                    for row in &out.galley.rows {
                        if starts {
                            geo.rows.push((top + row.pos.y, line));
                        }
                        starts = row.ends_with_newline;
                        if starts {
                            line += 1;
                        }
                    }
                    if let Some(w) = win.as_ref() {
                        geo.row_h = if w.row_h > 0.0 { w.row_h } else { row_h };
                    }
                }
                focused = out.response.has_focus();
                if focused {
                    if let Some(t) = ti {
                        t.paint_preedit(ui, &out);
                    }
                }
                if let Some(w) = win.as_mut() {
                    w.row_h = if wrap {
                        out.galley.size().y / (w.end_line - w.start_line + 1) as f32
                    } else {
                        row_h
                    };
                    let below = w.total_lines.saturating_sub(w.end_line + 1);
                    ui.add_space(below as f32 * w.row_h.max(1.0));
                    // keep the window around what is on screen, and around the cursor
                    let top = w.start_line as f32 * w.row_h;
                    let bottom = top + out.galley.size().y;
                    let view = ui.clip_rect();
                    let (vt, vb) = (
                        view.min.y - out.galley_pos.y + top,
                        view.max.y - out.galley_pos.y + top,
                    );
                    let margin = 40.0 * w.row_h;
                    // (not while a jump of the cursor is still scrolling there)
                    if scroll_to || w.settle > 0 {
                        w.settle = w.settle.saturating_sub(1);
                    } else if (vt < top + margin && w.start_line > 0)
                        || (vb > bottom - margin && w.end_line + 1 < w.total_lines)
                    {
                        let center = (vt + vb) / 2.0;
                        let line = if center < top {
                            center / w.row_h
                        } else if center > bottom {
                            w.end_line as f32 + (center - bottom) / w.row_h
                        } else {
                            w.start_line as f32 + (center - top) / w.row_h
                        };
                        rewindow = Some(line.max(0.0) as usize);
                    } else if focused && !w.all && !w.parked {
                        let local = out.cursor_range.map_or(0, |r| r.primary.index.0);
                        let lline = crate::editor::line_of_char(&w.text, local);
                        let near = 60;
                        if (lline < near && w.start_line > 0)
                            || (w.end_line - w.start_line).saturating_sub(lline) < near
                                && w.end_line + 1 < w.total_lines
                        {
                            rewindow = Some(w.start_line + lline);
                        }
                    }
                    if w.all && d.cursor.0 == d.cursor.1 {
                        rewindow = Some(
                            w.start_line
                                + crate::editor::line_of_char(&w.text, d.cursor.0 - w.start_char),
                        );
                    }
                }
                rect = ui.clip_rect();
            });
        if let (Some(line), Some(w)) = (rewindow, self.win.as_mut()) {
            w.flush(d);
            *w = w.moved(d, line, false, w.row_h);
            // keep the cursor where it was in the document
            if w.contains_char(d.cursor.0) && w.contains_char(d.cursor.1) {
                self.set_cursor = Some(d.cursor);
            } else {
                w.parked = true;
                let mut st = TextEdit::load_state(&ctx, id).unwrap_or_default();
                st.cursor.set_char_range(None);
                st.clear_undoer();
                w.fresh = false;
                st.store(&ctx, id);
            }
            ctx.request_repaint();
        }
        let o = sout.state.clamped_offset();
        d.scroll = [o.x, o.y];
        self.editor_focused = focused;
        self.editor_rect = rect;
        self.pending.extend(ctx_acts);
        drop(layouter);
        if minimap {
            let d = &self.docs[self.active];
            let inner = sout.inner_rect;
            let first = geo.y_to_line(o.y);
            let view = w11ui::minimap::View {
                first,
                count: geo.y_to_line(o.y + inner.height()) - first,
            };
            // line starts: of the whole text (again after an edit), or for a large file of the
            // lines around the view only, found from the window
            let win = self.win.as_ref().filter(|w| w.doc_id == d.id && w.synced == d.generation);
            let (starts, first_line, total_lines) = match win {
                Some(w) => {
                    let want = w11ui::minimap::lines_needed(inner.height(), &view, w.total_lines);
                    let s = w11ui::minimap::line_starts_near(&d.text, w.start_line, w.start_byte, want.clone());
                    (s, want.start, w.total_lines)
                }
                None => {
                    if self.mm_lines.as_ref().is_none_or(|(id, g, _, _)| *id != d.id || *g != d.generation) {
                        self.mm_lines = Some((
                            d.id.clone(),
                            d.generation,
                            Instant::now(),
                            w11ui::minimap::line_starts(&d.text),
                        ));
                    }
                    let s = self.mm_lines.as_ref().unwrap().3.clone();
                    let n = s.len();
                    (s, 0, n)
                }
            };
            let fg = if syn.is_some() { syn_cache.last() } else { Default::default() };
            let fg_base = self.win.as_ref().filter(|w| w.doc_id == d.id).map_or(0, |w| w.start_byte);
            // syntax colors of a line: the runs of the text laid out that fall in it
            let colors = |i: usize, t: &str, out: &mut Vec<(std::ops::Range<usize>, Color32)>| {
                let Some(&ls) = i.checked_sub(first_line).and_then(|k| starts.get(k)) else {
                    return;
                };
                let le = ls + t.len();
                let mut k = fg.partition_point(|sp| sp.0.end + fg_base <= ls);
                while let Some(sp) = fg.get(k) {
                    let (a, b) = (sp.0.start + fg_base, sp.0.end + fg_base);
                    if a >= le {
                        break;
                    }
                    out.push((a.max(ls) - ls..b.min(le) - ls, sp.1));
                    k += 1;
                }
            };
            // marks and the smart highlight: blocks of their color
            let blocks = |_: usize, t: &str, out: &mut Vec<(std::ops::Range<usize>, Color32)>| {
                if !look.is_empty() {
                    out.extend(look.spans(t).into_iter().map(|(r, c)| (r, c.gamma_multiply(2.0))));
                }
            };
            let src = w11ui::minimap::TextLines {
                text: &d.text,
                starts: &starts,
                first: first_line,
                total: total_lines,
                colors: Some(&colors),
                blocks: Some(&blocks),
            };
            let map_r = w11ui::minimap::rect_in(inner);
            if let Some(line) =
                w11ui::minimap::show(ui, map_r, &src, &view, &mut self.mm_drag, color, ed_bg)
            {
                self.mm_scroll = Some(geo.line_to_y(line));
                ctx.request_repaint();
            }
        }
        if syn.is_some() {
            self.syn_cache.insert(self.docs[self.active].id.clone(), syn_cache);
        }
        // the selection changed while the text was laid out: tint its word from the next frame
        if self.settings.smart_highlight {
            let now = self.shown_text().and_then(|(t, c)| crate::highlight::selected(t, c));
            if now != smart {
                ctx.request_repaint();
            }
        }
        let d = &self.docs[self.active];

        // map by the scroll bar: a tick at the line of each highlighted place
        if look.is_empty() || d.text.len() > 8 << 20 {
            self.hl_map = None;
            return;
        }
        let key: HlKey = (d.id.clone(), d.generation, marks.clone(), smart.clone());
        if self.hl_map.as_ref().is_none_or(|(k, _)| *k != key) {
            self.hl_map = Some((key, crate::highlight::map(&d.text, &look)));
        }
        let (_, ticks) = self.hl_map.as_ref().unwrap();
        let r = sout.inner_rect;
        let p = ui.painter().with_clip_rect(r);
        for (f, c) in ticks {
            let y = r.min.y + f * r.height();
            let col = match c {
                Some(k) => crate::highlight::mark_solid(*k),
                None => w11ui::tokens::colors(ui.visuals()).accent,
            };
            p.rect_filled(
                Rect::from_min_size(egui::pos2(r.max.x - 5.0, y), vec2(4.0, 2.0)),
                0.0,
                col,
            );
        }
    }

    /// Find and replace: w11ui's FindBox (the floating box at the top right of the text), with
    /// match case and wrap around as toggles on the box.
    fn find_box(&mut self, ctx: &egui::Context) {
        if !self.find.open {
            return;
        }
        let fb = &mut self.find;
        let mut case = fb.case;
        let mut wrap = fb.wrap;
        let message = if fb.not_found {
            Some((tr!("find.not_found"), true))
        } else {
            fb.message.clone().map(|m| (m, false))
        };
        let mut b = w11ui::findbox::FindBox::new(
            Id::unique("find_box"),
            &mut fb.query,
            &mut fb.focus_query,
        )
        .hint(tr!("find.find"))
        .toggle("Aa", tr!("find.match_case"), &mut case)
        .toggle(tr!("find.wrap_short"), tr!("find.wrap"), &mut wrap)
        .replace(&mut fb.replace, &mut fb.with);
        if let Some((m, err)) = message {
            b = b.message(m, err);
        }
        let r = b.show(ctx, self.editor_rect);
        fb.case = case;
        fb.wrap = wrap;
        if r.changed {
            fb.not_found = false;
        }
        let mut act: Vec<Action> = vec![];
        if r.next {
            act.push(Action::FindNext);
        }
        if r.prev {
            act.push(Action::FindPrev);
        }
        let mut close = r.close;
        let (replace_one, replace_all) = (r.replace_one, r.replace_all);
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            close = true;
        }
        if close {
            self.find.open = false;
            self.find.message = None;
            self.find.not_found = false;
            self.focus_editor = true;
        }
        if replace_one {
            self.replace_one();
        }
        if replace_all {
            self.replace_all();
        }
        self.pending.extend(act);
    }

    fn modals(&mut self, ctx: &egui::Context) {
        if self.about {
            use w11ui::tokens as tk;
            let open = w11ui::chrome::dialog_window(
                ctx,
                "about",
                &tr!("about.title"),
                [420.0, 300.0],
                |ui| {
                    // About: logo 72, name (display), version text_secondary, description, link; centred
                    let c = tk::colors(ui.visuals());
                    ui.vertical_centered(|ui| {
                        ui.add(
                            egui::Image::new(egui::include_image!("../assets/w11notepad.svg"))
                                .fit_to_exact_size(vec2(tk::ICON_HERO, tk::ICON_HERO)),
                        );
                        ui.add_space(tk::SPACE_8);
                        ui.label(RichText::new(tr!("app.name")).size(tk::TEXT_DISPLAY).strong());
                        ui.label(
                            RichText::new(tr!("about.version", v = env!("CARGO_PKG_VERSION")))
                                .color(c.text_secondary),
                        );
                        ui.add_space(tk::SPACE_8);
                        ui.label(tr!("about.desc"));
                        ui.add_space(tk::SPACE_4);
                        ui.hyperlink_to("github.com/xhkzeroone/notepad", env!("CARGO_PKG_REPOSITORY"));
                        ui.label(
                            RichText::new(tr!("about.license"))
                                .size(tk::TEXT_SMALL)
                                .color(c.text_secondary),
                        );
                    });
                },
            );
            if !open {
                self.about = false;
            }
        }
        // Go to line
        if let Some(g) = &mut self.goto {
            let mut go = false;
            let mut cancel = false;
            let open = w11ui::chrome::dialog_window(
                ctx,
                "goto",
                &tr!("goto.title"),
                [w11ui::tokens::DIALOG_W, 190.0],
                |ui| {
                    ui.label(tr!("goto.line"));
                    let r = ui.add(TextEdit::singleline(&mut g.text).desired_width(f32::INFINITY));
                    if g.focus {
                        r.request_focus();
                        g.focus = false;
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        go = true;
                    }
                    if g.error {
                        ui.add_space(w11ui::tokens::SPACE_4);
                        ui.label(
                            RichText::new(tr!("goto.beyond"))
                                .color(w11ui::tokens::colors(ui.visuals()).danger)
                                .size(w11ui::tokens::TEXT_SMALL),
                        );
                    }
                    w11ui::chrome::dialog_buttons(ui, |ui| {
                        if ui
                            .add(w11ui::button::standard(tr!("dlg.cancel")).dialog())
                            .clicked()
                        {
                            cancel = true;
                        }
                        if ui
                            .add(w11ui::button::accent(tr!("goto.go")).dialog())
                            .clicked()
                        {
                            go = true;
                        }
                    });
                },
            );
            if go {
                let d = &self.docs[self.active];
                let lines = d.text.matches('\n').count() + 1;
                match g.text.trim().parse::<usize>() {
                    Ok(n) if n >= 1 && n <= lines => {
                        let b = if n == 1 {
                            0
                        } else {
                            d.text
                                .match_indices('\n')
                                .nth(n - 2)
                                .map_or(0, |(i, _)| i + 1)
                        };
                        let c = char_of(&d.text, b);
                        self.goto = None;
                        self.set_cursor = Some((c, c));
                        self.scroll_to_cursor = true;
                        self.focus_editor = true;
                    }
                    _ => {
                        g.error = true;
                        g.focus = true;
                    }
                }
            } else if cancel || !open {
                self.goto = None;
                self.focus_editor = true;
            }
        }

        // Font and colors
        if self.font_dlg.is_some() {
            let mut apply = false;
            let mut cancel = false;
            let preview_font = self.editor_font();
            let v = ctx.global_style().visuals.clone();
            let (dbg, dfg) = (v.panel_fill, v.text_color());
            let dlg = self.font_dlg.as_mut().unwrap();
            let open = w11ui::chrome::dialog_window(
                ctx,
                "font",
                &tr!("font.title"),
                [600.0, 600.0],
                |ui| {
                    use w11ui::tokens as tk;
                    // two lists side by side, each of a fixed width (columns + scroll areas
                    // grew wider than the window and cut off the buttons)
                    let full = ui.available_width();
                    let size_w = 140.0;
                    let fam_w = full - size_w - tk::SPACE_16;
                    let list_h = 220.0;
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = tk::SPACE_16;
                        ui.allocate_ui(egui::vec2(fam_w, list_h + 70.0), |ui| {
                            ui.set_width(fam_w);
                            ui.vertical(|ui| {
                                ui.label(tr!("font.family"));
                                ui.add(
                                    TextEdit::singleline(&mut dlg.filter)
                                        .hint_text(tr!("font.filter"))
                                        .desired_width(fam_w),
                                );
                                egui::ScrollArea::vertical()
                                    .id_salt("families")
                                    .auto_shrink([false, false])
                                    .max_height(list_h)
                                    .show(ui, |ui| {
                                        if w11ui::check::option(
                                            ui,
                                            dlg.family.is_empty(),
                                            tr!("font.default"),
                                        )
                                        .clicked()
                                        {
                                            dlg.family.clear();
                                        }
                                        let f = dlg.filter.to_lowercase();
                                        for fam in dlg.families.iter().filter(|x| {
                                            f.is_empty() || x.to_lowercase().contains(&f)
                                        }) {
                                            if w11ui::check::option(ui, dlg.family == *fam, fam)
                                                .clicked()
                                            {
                                                dlg.family = fam.clone();
                                            }
                                        }
                                    });
                            });
                        });
                        ui.allocate_ui(egui::vec2(size_w, list_h + 70.0), |ui| {
                            ui.set_width(size_w);
                            ui.vertical(|ui| {
                                ui.label(tr!("font.size"));
                                egui::ScrollArea::vertical()
                                    .id_salt("sizes")
                                    .auto_shrink([false, false])
                                    .max_height(list_h + 34.0)
                                    .show(ui, |ui| {
                                        for s in [
                                            8.0, 9.0, 10.0, 11.0, 12.0, 13.0, 14.0, 16.0, 18.0,
                                            20.0, 22.0, 24.0, 26.0, 28.0, 36.0, 48.0, 72.0,
                                        ] {
                                            if w11ui::check::option(
                                                ui,
                                                dlg.size == s,
                                                format!("{s}"),
                                            )
                                            .clicked()
                                            {
                                                dlg.size = s;
                                            }
                                        }
                                    });
                            });
                        });
                    });
                    ui.add_space(tk::SPACE_16);
                    ui.label(tr!("colors.title"));
                    ui.add_space(tk::SPACE_4);
                    w11ui::colortheme::picker(ui, &mut dlg.bg, &mut dlg.fg, dbg, dfg);
                    ui.add_space(tk::SPACE_12);
                    // preview: the chosen font, size and colors
                    let (bg, fg) = w11ui::colortheme::resolve(dlg.bg, dlg.fg, dbg, dfg);
                    egui::Frame::new()
                        .fill(bg)
                        .stroke(egui::Stroke::new(
                            1.0,
                            tk::colors(ui.visuals()).stroke_hairline,
                        ))
                        .corner_radius(tk::RADIUS_MD)
                        .inner_margin(egui::Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.set_height(48.0);
                            ui.label(
                                RichText::new(tr!("font.preview"))
                                    .font(FontId::new(dlg.size, preview_font.family.clone()))
                                    .color(fg),
                            );
                        });
                    w11ui::chrome::dialog_buttons(ui, |ui| {
                        if ui
                            .add(w11ui::button::standard(tr!("dlg.cancel")).dialog())
                            .clicked()
                        {
                            cancel = true;
                        }
                        if ui
                            .add(w11ui::button::accent(tr!("dlg.ok")).dialog())
                            .clicked()
                        {
                            apply = true;
                        }
                    });
                },
            );
            if apply {
                let d = self.font_dlg.take().unwrap();
                self.load_font(ctx, &d.family);
                self.settings.font_family = d.family;
                self.settings.font_size = d.size;
                self.settings.bg = d.bg;
                self.settings.fg = d.fg;
                self.settings.save();
                self.focus_editor = true;
            } else if cancel || !open {
                self.font_dlg = None;
                self.focus_editor = true;
            }
        }

        // Errors
        if let Some(e) = self.error.clone() {
            let mut ok = false;
            let open = w11ui::chrome::dialog_window(
                ctx,
                "error",
                &tr!("app.name"),
                [w11ui::tokens::DIALOG_W, 170.0],
                |ui| {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = w11ui::tokens::SPACE_12;
                        let (r, _) = ui.allocate_exact_size(
                            egui::vec2(w11ui::tokens::ICON_XL, w11ui::tokens::ICON_XL),
                            egui::Sense::hover(),
                        );
                        icons::paint(
                            ui.painter(),
                            r,
                            Icon::Info,
                            w11ui::tokens::colors(ui.visuals()).danger,
                        );
                        ui.add(egui::Label::new(e.as_str()).wrap());
                    });
                    w11ui::chrome::dialog_buttons(ui, |ui| {
                        let b = ui.add(w11ui::button::accent(tr!("dlg.ok")).dialog());
                        if b.clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                            ok = true;
                        }
                    });
                },
            );
            if ok || !open {
                self.error = None;
                self.focus_editor = true;
            }
        }
    }
}

fn entry_icon(a: Action) -> Option<Icon> {
    Some(match a {
        Action::NewTab => Icon::NewTab,
        Action::Open => Icon::Open,
        Action::Cut => Icon::Cut,
        Action::Copy => Icon::Copy,
        Action::Paste => Icon::Paste,
        Action::Delete => Icon::Delete,
        Action::Find => Icon::Search,
        Action::CloseTab => Icon::Close,
        _ => return None,
    })
}

fn entries_ui(ui: &mut Ui, entries: &[Entry], out: &mut Vec<Action>) {
    for e in entries {
        match e {
            Entry::Sep => ctxmenu::separator(ui),
            Entry::Sub { label, children } => {
                ctxmenu::submenu(ui, None, label, |ui| entries_ui(ui, children, out));
            }
            Entry::Item {
                label,
                action,
                keys,
                enabled,
                check,
                ..
            } => {
                let icon = match check {
                    Some(true) => Some(Icon::Check),
                    Some(false) => None,
                    None => entry_icon(*action),
                };
                if ctxmenu::item(ui, icon, label, &menu::keys_text(keys), *enabled).clicked() {
                    out.push(*action);
                    ui.close();
                }
            }
        }
    }
}

