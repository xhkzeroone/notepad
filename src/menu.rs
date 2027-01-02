//! Actions and the menus (in-window menu bar and Plasma global menu share the same list).

use w11ui::MenuItem as M;

use crate::doc::{Encoding, Eol};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    NewTab,
    NewWindow,
    Open,
    Save,
    SaveAs,
    SaveAll,
    CloseTab,
    CloseWindow,
    ReopenClosed,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Delete,
    Find,
    FindNext,
    FindPrev,
    Replace,
    GoTo,
    SelectAll,
    TimeDate,
    Font,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ToggleStatusBar,
    ToggleWordWrap,
    ToggleLineNumbers,
    SetEol(Eol),
    SetEncoding(Encoding),
    SetLanguage(usize),
    NextTab,
    PrevTab,
    /// Compare the tab with tab `i`.
    CompareTab(usize),
    CompareSaved,
    CompareClipboard,
    CompareFile,
    NextDiff,
    PrevDiff,
    CloseCompare,
    /// Mark every place of the selection (or the word at the cursor) in color `k`.
    Mark(usize),
    ClearMark(usize),
    ClearMarks,
    ToggleSmartHighlight,
    About,
    /// Syntax colors of the tab: 0 from the file, 1 none, 2 + i language `i` of the list.
    SetSyntax(usize),
    ToggleMinimap,
}

pub struct MenuState {
    pub has_selection: bool,
    pub can_reopen: bool,
    pub word_wrap: bool,
    pub line_numbers: bool,
    pub status_bar: bool,
    pub eol: Eol,
    pub encoding: Encoding,
    pub lang: String,
    /// Other tabs (index, title), for "Compare with tab".
    pub other_tabs: Vec<(usize, String)>,
    pub has_file: bool,
    pub comparing: bool,
    /// There is a selection or a word at the cursor to mark.
    pub can_mark: bool,
    /// Colors in use in this tab.
    pub marked: [bool; 5],
    pub smart_highlight: bool,
    /// What the tab is colored as (see `Action::SetSyntax`).
    pub syntax: usize,
    pub minimap: bool,
}

/// View › Syntax colors (also the status bar's menu).
pub fn syntax_entries(st: &MenuState) -> Vec<Entry> {
    use Action::*;
    let mut v = vec![
        item(tr!("syn.auto"), SetSyntax(0), &[], "").checked(st.syntax == 0),
        item(tr!("syn.plain"), SetSyntax(1), &[], "").checked(st.syntax == 1),
        Entry::Sep,
    ];
    v.extend(
        crate::syntax::names()
            .iter()
            .enumerate()
            .map(|(i, n)| item(n.clone(), SetSyntax(i + 2), &[], "").checked(st.syntax == i + 2)),
    );
    v
}

/// "Mark all" and "Clear marks" submenus (Edit menu, and the editor's right-click menu).
fn marks(st: &MenuState) -> Vec<Entry> {
    use Action::*;
    let mark: Vec<Entry> = (0..5)
        .map(|k| item(tr!(crate::highlight::MARK_KEYS[k]), Mark(k), &[], "").enabled(st.can_mark))
        .collect();
    let mut clear: Vec<Entry> = (0..5)
        .map(|k| item(tr!(crate::highlight::MARK_KEYS[k]), ClearMark(k), &[], "").enabled(st.marked[k]))
        .collect();
    clear.push(Entry::Sep);
    clear.push(item(tr!("hl.clear_all"), ClearMarks, &[], "edit-clear-all").enabled(st.marked.contains(&true)));
    vec![
        Entry::Sub {
            label: tr!("hl.mark"),
            children: mark,
        },
        Entry::Sub {
            label: tr!("hl.clear"),
            children: clear,
        },
    ]
}

/// The editor's right-click menu.
pub fn context(st: &MenuState) -> Vec<Entry> {
    use Action::*;
    let sel = st.has_selection;
    let mut v = vec![
        item(tr!("act.cut"), Cut, &["Control", "x"], "edit-cut").enabled(sel),
        item(tr!("act.copy"), Copy, &["Control", "c"], "edit-copy").enabled(sel),
        item(tr!("act.paste"), Paste, &["Control", "v"], "edit-paste"),
        item(tr!("act.delete"), Delete, &["Delete"], "edit-delete").enabled(sel),
        Entry::Sep,
        item(tr!("act.select_all"), SelectAll, &["Control", "a"], "edit-select-all"),
        Entry::Sep,
    ];
    v.extend(marks(st));
    v
}

/// One entry of the File / Edit / View menus.
pub enum Entry {
    Item {
        label: String,
        action: Action,
        keys: &'static [&'static str],
        enabled: bool,
        icon: &'static str,
        check: Option<bool>,
    },
    Sub {
        label: String,
        children: Vec<Entry>,
    },
    Sep,
}

fn item(label: String, action: Action, keys: &'static [&'static str], icon: &'static str) -> Entry {
    Entry::Item {
        label,
        action,
        keys,
        enabled: true,
        icon,
        check: None,
    }
}

impl Entry {
    fn enabled(mut self, e: bool) -> Self {
        if let Entry::Item { enabled, .. } = &mut self {
            *enabled = e;
        }
        self
    }
    fn checked(mut self, c: bool) -> Self {
        if let Entry::Item { check, .. } = &mut self {
            *check = Some(c);
        }
        self
    }
}

/// Shortcut text as shown in the in-window menu ("Ctrl+Shift+S").
pub fn keys_text(keys: &[&str]) -> String {
    keys.iter()
        .map(|k| match *k {
            "Control" => "Ctrl".to_string(),
            "Escape" => "Esc".to_string(),
            k if k.len() == 1 => k.to_uppercase(),
            k => k.to_string(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

pub fn build(st: &MenuState) -> Vec<(String, Vec<Entry>)> {
    use Action::*;
    let sel = st.has_selection;
    let file = vec![
        item(tr!("act.new_tab"), NewTab, &["Control", "n"], "tab-new"),
        item(
            tr!("act.new_window"),
            NewWindow,
            &["Control", "Shift", "n"],
            "window-new",
        ),
        item(tr!("act.open"), Open, &["Control", "o"], "document-open"),
        item(
            tr!("act.reopen_closed"),
            ReopenClosed,
            &["Control", "Shift", "t"],
            "tab-duplicate",
        )
        .enabled(st.can_reopen),
        Entry::Sep,
        item(tr!("act.save"), Save, &["Control", "s"], "document-save"),
        item(
            tr!("act.save_as"),
            SaveAs,
            &["Control", "Shift", "s"],
            "document-save-as",
        ),
        item(
            tr!("act.save_all"),
            SaveAll,
            &["Control", "Alt", "s"],
            "document-save-all",
        ),
        Entry::Sep,
        item(
            tr!("act.close_tab"),
            CloseTab,
            &["Control", "w"],
            "tab-close",
        ),
        item(
            tr!("act.close_window"),
            CloseWindow,
            &["Control", "Shift", "w"],
            "window-close",
        ),
    ];
    let edit = vec![
        item(tr!("act.undo"), Undo, &["Control", "z"], "edit-undo"),
        item(tr!("act.redo"), Redo, &["Control", "y"], "edit-redo"),
        Entry::Sep,
        item(tr!("act.cut"), Cut, &["Control", "x"], "edit-cut").enabled(sel),
        item(tr!("act.copy"), Copy, &["Control", "c"], "edit-copy").enabled(sel),
        item(tr!("act.paste"), Paste, &["Control", "v"], "edit-paste"),
        item(tr!("act.delete"), Delete, &["Delete"], "edit-delete").enabled(sel),
        Entry::Sep,
        item(tr!("act.find"), Find, &["Control", "f"], "edit-find"),
        item(tr!("act.find_next"), FindNext, &["F3"], "go-down-search"),
        item(
            tr!("act.find_prev"),
            FindPrev,
            &["Shift", "F3"],
            "go-up-search",
        ),
        item(
            tr!("act.replace"),
            Replace,
            &["Control", "h"],
            "edit-find-replace",
        ),
        item(tr!("act.goto"), GoTo, &["Control", "g"], "go-jump"),
        Entry::Sep,

        item(
            tr!("act.select_all"),
            SelectAll,
            &["Control", "a"],
            "edit-select-all",
        ),
        item(tr!("act.time_date"), TimeDate, &["F5"], "view-calendar-day"),
        Entry::Sep,
        item(tr!("act.font"), Font, &[], "preferences-desktop-font"),
    ];
    let eol: Vec<Entry> = [Eol::Lf, Eol::Crlf]
        .iter()
        .map(|e| item(e.label().into(), SetEol(*e), &[], "").checked(st.eol == *e))
        .collect();
    let enc: Vec<Entry> = Encoding::ALL
        .iter()
        .map(|e| item(e.label().into(), SetEncoding(*e), &[], "").checked(st.encoding == *e))
        .collect();
    let langs: Vec<Entry> = w11ui::i18n::LANGUAGES
        .iter()
        .enumerate()
        .map(|(i, (code, name))| {
            item((*name).into(), SetLanguage(i), &[], "").checked(st.lang == *code)
        })
        .collect();
    let view = vec![
        Entry::Sub {
            label: tr!("act.zoom"),
            children: vec![
                item(tr!("act.zoom_in"), ZoomIn, &["Control", "="], "zoom-in"),
                item(tr!("act.zoom_out"), ZoomOut, &["Control", "-"], "zoom-out"),
                item(
                    tr!("act.zoom_reset"),
                    ZoomReset,
                    &["Control", "0"],
                    "zoom-original",
                ),
            ],
        },
        item(tr!("act.status_bar"), ToggleStatusBar, &[], "").checked(st.status_bar),
        item(tr!("act.word_wrap"), ToggleWordWrap, &[], "").checked(st.word_wrap),
        item(tr!("act.line_numbers"), ToggleLineNumbers, &[], "").checked(st.line_numbers),
        item(tr!("act.minimap"), ToggleMinimap, &[], "").checked(st.minimap),
        Entry::Sep,
        Entry::Sub {
            label: tr!("syn.menu"),
            children: syntax_entries(st),
        },
        Entry::Sub {
            label: tr!("act.line_endings"),
            children: eol,
        },
        Entry::Sub {
            label: tr!("act.encoding"),
            children: enc,
        },
        Entry::Sep,
        Entry::Sub {
            label: tr!("menu.language"),
            children: langs,
        },
    ];
    let tabs: Vec<Entry> = st
        .other_tabs
        .iter()
        .map(|(i, t)| item(t.clone(), CompareTab(*i), &[], ""))
        .collect();
    let mut tools = vec![];
    let compare = &mut tools;
    if tabs.is_empty() {
        compare.push(item(tr!("act.compare_tab"), CompareTab(usize::MAX), &[], "").enabled(false));
    } else {
        compare.push(Entry::Sub {
            label: tr!("act.compare_tab"),
            children: tabs,
        });
    }
    compare.extend([
        item(tr!("act.compare_saved"), CompareSaved, &["Alt", "d"], "document-revert")
            .enabled(st.has_file),
        item(tr!("act.compare_clipboard"), CompareClipboard, &[], "edit-paste"),
        item(tr!("act.compare_file"), CompareFile, &[], "document-open"),
        Entry::Sep,
        item(tr!("act.next_diff"), NextDiff, &["F7"], "go-down").enabled(st.comparing),
        item(tr!("act.prev_diff"), PrevDiff, &["Shift", "F7"], "go-up").enabled(st.comparing),
        item(tr!("act.close_compare"), CloseCompare, &["Escape"], "window-close")
            .enabled(st.comparing),
    ]);
    tools.push(Entry::Sep);
    tools.extend(marks(st));
    tools.push(item(tr!("hl.smart"), ToggleSmartHighlight, &[], "").checked(st.smart_highlight));

    let help = vec![item(tr!("act.about"), About, &[], "help-about")];
    vec![
        (tr!("menu.file"), file),
        (tr!("menu.edit"), edit),
        (tr!("menu.view"), view),
        (tr!("menu.tools"), tools),
        (tr!("menu.help"), help),
    ]
}

/// Same menus for the Plasma global menu.
pub fn global(menus: &[(String, Vec<Entry>)]) -> Vec<M<Action>> {
    fn conv(e: &Entry) -> M<Action> {
        match e {
            Entry::Sep => M::separator(),
            Entry::Sub { label, children } => {
                M::submenu(label.clone(), children.iter().map(conv).collect())
            }
            Entry::Item {
                label,
                action,
                keys,
                enabled,
                icon,
                check,
            } => {
                let mut m = M::action(label.clone(), *action).enabled(*enabled);
                if !keys.is_empty() {
                    m = m.shortcut(keys);
                }
                if !icon.is_empty() {
                    m = m.icon(icon);
                }
                if let Some(c) = check {
                    m = m.checked(*c);
                }
                m
            }
        }
    }
    menus
        .iter()
        .map(|(l, items)| M::submenu(l.clone(), items.iter().map(conv).collect()))
        .collect()
}
