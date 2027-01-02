//! Compare view of a tab (Notepad++ ComparePlus style): two columns side by side that scroll
//! together, added / removed / changed / moved lines tinted, the words that differ marked inside
//! changed lines, a map of the differences beside the scroll bar. It replaces the editor of its
//! tab until it is closed (Esc); each tab has its own.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use egui::text::LayoutJob;
use egui::{Align, Color32, FontId, Rect, RichText, Sense, Stroke, TextFormat, Ui, pos2, vec2};
use w11ui::ctxmenu;
use w11ui::icons::{self, Icon};
use w11ui::tokens as tk;

use crate::doc::Doc;
use crate::textdiff::{self, Comparison, Kind, Options};

/// Unchanged lines kept around a difference when only differences are shown.
const CONTEXT: usize = 3;
/// Bytes of a line laid out (the rest of a very long line is not shown).
const LINE_MAX: usize = 4000;
/// Width of the map of differences.
const MAP_W: f32 = 12.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// Text of a tab (by id), as it is now.
    Tab(String),
    /// The file of a tab as saved on disk.
    Saved(PathBuf),
    File(PathBuf),
    Clipboard,
}

pub struct Side {
    pub source: Source,
    pub name: String,
    pub text: Arc<String>,
    /// Byte offset of each line.
    starts: Vec<usize>,
    /// Tab source: generation of the tab the text was taken at.
    generation: u64,
}

impl Side {
    pub fn new(source: Source, name: String, text: String, generation: u64) -> Side {
        let starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        Side {
            source,
            name,
            text: Arc::new(text),
            starts,
            generation,
        }
    }

    fn line(&self, l: usize) -> &str {
        let Some(&s) = self.starts.get(l) else {
            return "";
        };
        let e = self
            .starts
            .get(l + 1)
            .map_or(self.text.len(), |&e| e - 1);
        &self.text[s..e]
    }

    fn lines(&self) -> usize {
        self.starts.len()
    }
}

/// A row on screen: a row of the comparison, or unchanged rows folded away.
#[derive(Clone, Copy)]
enum Vis {
    Row(usize),
    Gap { from: usize, to: usize },
}

pub struct View {
    pub left: Side,
    pub right: Side,
    pub opts: Options,
    /// Only differences (with a few lines around them).
    pub fold: bool,
    result: Option<Arc<Comparison>>,
    job: Option<Receiver<Comparison>>,
    current: Option<usize>,
    /// Row on screen to bring into view.
    scroll_to: Option<usize>,
    scroll_offset: Option<f32>,
    /// First rows of the folded runs the user opened.
    expanded: HashSet<usize>,
    vis: Vec<Vis>,
    /// Row on screen of each difference.
    hunk_vis: Vec<usize>,
    hscroll: f32,
    max_w: f32,
}

/// What the view asks the app to do.
pub enum Request {
    Close,
    /// Line (0-based) of a tab: go there.
    GoTo { tab: String, line: usize },
    /// Ignore options or "only differences" changed: the default for the next comparison.
    Remember(Options, bool),
    /// Read the sources again and compare (files are read in `View::again`).
    Again,
}

impl View {
    pub fn new(left: Side, right: Side, opts: Options, fold: bool, ctx: &egui::Context) -> View {
        let mut v = View {
            left,
            right,
            opts,
            fold,
            result: None,
            job: None,
            current: None,
            scroll_to: None,
            scroll_offset: None,
            expanded: HashSet::new(),
            vis: vec![],
            hunk_vis: vec![],
            hscroll: 0.0,
            max_w: 0.0,
        };
        v.run(ctx);
        v
    }

    /// Compare (background thread).
    fn run(&mut self, ctx: &egui::Context) {
        let (a, b) = (self.left.text.clone(), self.right.text.clone());
        let o = self.opts;
        let (tx, rx) = channel();
        let c = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(textdiff::compare(&a, &b, &o));
            c.request_repaint();
        });
        self.job = Some(rx);
    }

    fn poll(&mut self) {
        let Some(rx) = &self.job else { return };
        let Ok(r) = rx.try_recv() else { return };
        self.job = None;
        let first = self.result.is_none();
        let keep = self.current;
        self.result = Some(Arc::new(r));
        self.expanded.clear();
        self.rebuild();
        let n = self.hunk_vis.len();
        // a new comparison goes to the first difference; a comparison again stays near
        self.current = match keep {
            Some(k) if !first && n > 0 => Some(k.min(n - 1)),
            _ if n > 0 => Some(0),
            _ => None,
        };
        if first {
            self.scroll_to = self.current.map(|k| self.hunk_vis[k]);
        }
    }

    /// Texts of tabs changed since they were compared: compare again.
    pub fn sync(&mut self, docs: &[Doc], ctx: &egui::Context) {
        let mut changed = false;
        for s in [&mut self.left, &mut self.right] {
            if let Source::Tab(id) = &s.source {
                if let Some(d) = docs.iter().find(|d| &d.id == id) {
                    if d.generation != s.generation {
                        *s = Side::new(s.source.clone(), d.title(), d.text.clone(), d.generation);
                        changed = true;
                    }
                }
            }
        }
        if changed {
            self.run(ctx);
        }
    }

    /// Read files and the tabs again and compare (the clipboard stays as it was taken).
    pub fn again(&mut self, docs: &[Doc], ctx: &egui::Context) {
        for s in [&mut self.left, &mut self.right] {
            match &s.source {
                Source::Saved(p) | Source::File(p) => {
                    if let Ok(b) = std::fs::read(p) {
                        let t = crate::doc::decode(&b).text;
                        *s = Side::new(s.source.clone(), s.name.clone(), t, 0);
                    }
                }
                Source::Tab(id) => {
                    if let Some(d) = docs.iter().find(|d| &d.id == id) {
                        *s = Side::new(s.source.clone(), d.title(), d.text.clone(), d.generation);
                    }
                }
                Source::Clipboard => {}
            }
        }
        self.run(ctx);
    }

    pub fn swap(&mut self, ctx: &egui::Context) {
        std::mem::swap(&mut self.left, &mut self.right);
        self.run(ctx);
    }

    pub fn step(&mut self, forward: bool) {
        let n = self.hunk_vis.len();
        if n == 0 {
            return;
        }
        let k = match self.current {
            None if forward => 0,
            None => n - 1,
            Some(k) if forward => (k + 1) % n,
            Some(k) => (k + n - 1) % n,
        };
        self.current = Some(k);
        self.scroll_to = Some(self.hunk_vis[k]);
    }

    /// Rows on screen, folding long runs of unchanged rows.
    fn rebuild(&mut self) {
        self.vis.clear();
        self.hunk_vis.clear();
        let Some(c) = &self.result else { return };
        let n = c.rows.len();
        let mut i = 0;
        while i < n {
            if let Some(h) = c.rows[i].hunk {
                if self.hunk_vis.len() <= h as usize {
                    self.hunk_vis.push(self.vis.len());
                }
                self.vis.push(Vis::Row(i));
                i += 1;
                continue;
            }
            let mut j = i;
            while j < n && c.rows[j].hunk.is_none() {
                j += 1;
            }
            // unchanged run i..j: CONTEXT rows next to a difference, the rest folded
            let lead = if i == 0 { 0 } else { CONTEXT };
            let tail = if j == n { 0 } else { CONTEXT };
            if self.fold && j - i > lead + tail + 1 && !self.expanded.contains(&(i + lead)) {
                for k in i..i + lead {
                    self.vis.push(Vis::Row(k));
                }
                self.vis.push(Vis::Gap {
                    from: i + lead,
                    to: j - tail,
                });
                for k in j - tail..j {
                    self.vis.push(Vis::Row(k));
                }
            } else {
                for k in i..j {
                    self.vis.push(Vis::Row(k));
                }
            }
            i = j;
        }
    }

    /// "2 of 7", for the bar.
    fn position(&self) -> Option<String> {
        let n = self.hunk_vis.len();
        (n > 0).then(|| {
            tr!(
                "cmp.position",
                k = self.current.map_or("–".into(), |k| (k + 1).to_string()),
                n = n
            )
        })
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
}

pub fn kind_color(k: Kind, v: &egui::Visuals) -> Color32 {
    let c = tk::colors(v);
    match k {
        Kind::Added => c.success,
        Kind::Removed => c.danger,
        Kind::Changed => c.warning,
        Kind::Moved => c.info,
        Kind::Same | Kind::Ignored => Color32::TRANSPARENT,
    }
}

/// The bar above the columns: what differs, options, previous / next, swap, close.
pub fn bar(ui: &mut Ui, v: &mut View, out: &mut Vec<Request>) {
    let ctx = ui.ctx().clone();
    v.poll();
    let vis = ui.visuals().clone();
    let c = tk::colors(&vis);
    let mut refold = false;
    let mut again = false;
    let mut swap = false;
    let mut step = None;
    egui::Panel::top("compare_bar")
        .exact_size(tk::TOOLBAR_H)
        .frame(
            egui::Frame::new()
                .fill(vis.panel_fill)
                .inner_margin(tk::margin_bar_single()),
        )
        .show_separator_line(true)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = tk::SPACE_12;
                match &v.result {
                    _ if v.busy() && v.result.is_none() => {
                        ui.add(egui::Spinner::new().size(tk::ICON_SM));
                        ui.label(tr!("cmp.comparing"));
                    }
                    Some(r) if r.is_equal() => {
                        ui.label(RichText::new(tr!("cmp.equal")).color(c.success).strong());
                    }
                    Some(r) => {
                        for (k, n, key) in [
                            (Kind::Added, r.added, "cmp.added"),
                            (Kind::Removed, r.removed, "cmp.removed"),
                            (Kind::Changed, r.changed, "cmp.changed"),
                            (Kind::Moved, r.moved, "cmp.moved"),
                        ] {
                            if n > 0 {
                                let t = match key {
                                    "cmp.added" => tr!("cmp.added", n = n),
                                    "cmp.removed" => tr!("cmp.removed", n = n),
                                    "cmp.changed" => tr!("cmp.changed", n = n),
                                    _ => tr!("cmp.moved", n = n),
                                };
                                ui.label(RichText::new(t).color(kind_color(k, &vis)));
                            }
                        }
                        if r.timed_out {
                            ui.label(RichText::new(tr!("cmp.rough")).color(c.text_secondary))
                                .on_hover_text(tr!("cmp.rough_tip"));
                        }
                    }
                    None => {}
                }
                if v.busy() && v.result.is_some() {
                    ui.add(egui::Spinner::new().size(tk::ICON_SM));
                }
                tk::vsep(ui);
                if w11ui::check::checkbox(ui, &mut v.fold, tr!("cmp.fold")).changed() {
                    refold = true;
                }
                ui.menu_button(tr!("cmp.options"), |ui| {
                    ctxmenu::begin(ui);
                    let before = v.opts;
                    let o = &mut v.opts;
                    for (flag, label) in [
                        (&mut o.ignore_case, tr!("cmp.ignore_case")),
                        (&mut o.ignore_spaces, tr!("cmp.ignore_spaces")),
                        (&mut o.ignore_empty, tr!("cmp.ignore_empty")),
                        (&mut o.detect_moves, tr!("cmp.detect_moves")),
                    ] {
                        if ctxmenu::check(ui, *flag, &label).clicked() {
                            *flag = !*flag;
                        }
                    }
                    if v.opts != before {
                        again = true;
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = tk::SPACE_2;
                    if icons::button(ui, Icon::Close, &tr!("cmp.close"), false).clicked() {
                        out.push(Request::Close);
                    }
                    ui.add_space(tk::SPACE_6);
                    if ui.add(w11ui::button::standard(tr!("cmp.swap"))).clicked() {
                        swap = true;
                    }
                    ui.add_space(tk::SPACE_6);
                    if icons::button(ui, Icon::Refresh, &tr!("cmp.again"), false).clicked() {
                        out.push(Request::Again);
                    }
                    if !v.hunk_vis.is_empty() {
                        ui.add_space(tk::SPACE_4);
                        tk::vsep(ui);
                        ui.add_space(tk::SPACE_4);
                        if icons::button(ui, Icon::Down, &tr!("cmp.next"), false).clicked() {
                            step = Some(true);
                        }
                        if icons::button(ui, Icon::Up, &tr!("cmp.prev"), false).clicked() {
                            step = Some(false);
                        }
                        if let Some(p) = v.position() {
                            ui.add_space(tk::SPACE_6);
                            ui.label(RichText::new(p).color(c.text_secondary));
                        }
                    }
                });
            });
        });
    if refold {
        v.expanded.clear();
        v.rebuild();
        v.scroll_to = v.current.and_then(|k| v.hunk_vis.get(k).copied());
        out.push(Request::Remember(v.opts, v.fold));
    }
    if swap {
        v.swap(&ctx);
    } else if again {
        // options changed: compare the same texts again
        if !out.iter().any(|r| matches!(r, Request::Remember(..))) {
            out.push(Request::Remember(v.opts, v.fold));
        }
        v.run(&ctx);
    }
    if let Some(f) = step {
        v.step(f);
    }
}

fn text_job(
    line: &str,
    spans: &[std::ops::Range<usize>],
    font: &FontId,
    fg: Color32,
    mark: Color32,
) -> LayoutJob {
    let mut end = line.len().min(LINE_MAX);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    let line = &line[..end];
    let mut job = LayoutJob::default();
    let plain = TextFormat::simple(font.clone(), fg);
    let marked = TextFormat {
        background: mark,
        ..plain.clone()
    };
    let mut at = 0;
    for r in spans {
        let (s, e) = (r.start.min(end), r.end.min(end));
        if s > at {
            job.append(&line[at..s], 0.0, plain.clone());
        }
        if e > s {
            job.append(&line[s..e], 0.0, marked.clone());
        }
        at = at.max(e);
    }
    if at < line.len() {
        job.append(&line[at..], 0.0, plain);
    }
    job.wrap.max_width = f32::INFINITY;
    job
}

/// The two columns.
pub fn body(ui: &mut Ui, v: &mut View, font: &FontId, bg: Color32, fg: Color32, out: &mut Vec<Request>) {
    let vis = ui.visuals().clone();
    let c = tk::colors(&vis);
    let full = ui.available_rect_before_wrap();
    ui.painter().rect_filled(full, 0.0, bg);
    let row_h = (ui.fonts_mut(|f| f.row_height(font)) + 4.0).round();
    let char_w = ui.fonts_mut(|f| f.glyph_width(font, '0'));
    let small = FontId::monospace(tk::TEXT_SMALL);
    let digits = v.left.lines().max(v.right.lines()).to_string().len().max(3) as f32;
    let gutter = digits * ui.fonts_mut(|f| f.glyph_width(&small, '0')) + 16.0;

    // headers: name of each side
    let head = Rect::from_min_size(full.min, vec2(full.width(), tk::CONTROL_H));
    ui.painter().rect_filled(head, 0.0, vis.panel_fill);
    let cols_w = full.width() - MAP_W;
    let half = (cols_w / 2.0).floor();
    for (k, s) in [(0, &v.left), (1, &v.right)] {
        let r = Rect::from_min_size(
            pos2(full.min.x + k as f32 * half, head.min.y),
            vec2(half, head.height()),
        );
        let label = match &s.source {
            Source::Saved(_) => tr!("cmp.saved", name = s.name),
            Source::Clipboard => tr!("cmp.clipboard"),
            _ => s.name.clone(),
        };
        let g = ui.painter().layout_no_wrap(label, FontId::proportional(tk::TEXT_SMALL), c.text_secondary);
        ui.painter()
            .with_clip_rect(r.shrink2(vec2(8.0, 0.0)))
            .galley(pos2(r.min.x + 12.0, r.center().y - g.size().y / 2.0), g, c.text_secondary);
        let resp = ui.interact(r, ui.scope_id().with(("cmp_head", k)), Sense::hover());
        if let Source::Saved(p) | Source::File(p) = &s.source {
            resp.on_hover_text(p.display().to_string());
        }
    }
    ui.painter().vline(full.min.x + half, head.y_range(), Stroke::new(1.0, c.stroke_divider));
    ui.painter().hline(head.x_range(), head.bottom() - 0.5, Stroke::new(1.0, c.stroke_divider));

    let Some(res) = v.result.clone() else {
        ui.advance_cursor_after_rect(full);
        return;
    };
    let body_r = Rect::from_min_max(pos2(full.min.x, head.max.y), full.max);
    let area_r = Rect::from_min_max(body_r.min, pos2(body_r.max.x - MAP_W, body_r.max.y));
    let map_r = Rect::from_min_max(pos2(area_r.max.x, body_r.min.y), body_r.max);
    let text_w = half - gutter - 12.0;

    // horizontal scrolling moves the text of both columns
    if ui.rect_contains_pointer(area_r) {
        let dx = ui.input(|i| i.smooth_scroll_delta.x);
        if dx != 0.0 {
            v.hscroll = (v.hscroll - dx).clamp(0.0, (v.max_w - text_w + 24.0).max(0.0));
        }
    }
    let mut area = egui::ScrollArea::vertical()
        .id_salt("cmp_rows")
        .auto_shrink(false);
    let view_h = area_r.height();
    if let Some(r) = v.scroll_to.take() {
        area = area.vertical_scroll_offset((r as f32 * row_h - view_h / 3.0).max(0.0));
    } else if let Some(o) = v.scroll_offset.take() {
        area = area.vertical_scroll_offset(o.max(0.0));
    }
    let cur = v.current;
    let mut clicked_hunk = None;
    let mut open_gap = None;
    let mut max_w = 0f32;
    let hscroll = v.hscroll;
    let sout = ui
        .scope_builder(egui::UiBuilder::new().max_rect(area_r), |ui| {
            area.show_rows(ui, row_h, v.vis.len(), |ui, range| {
                for k in range {
                    let w = ui.available_width();
                    let (rect, resp) = ui.allocate_exact_size(vec2(w, row_h), Sense::click());
                    let half = (w / 2.0).floor();
                    match v.vis[k] {
                        Vis::Gap { from, to } => {
                            if resp.hovered() {
                                ui.painter().rect_filled(rect, 0.0, c.subtle_hover);
                            }
                            ui.painter().text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                tr!("cmp.folded", n = to - from),
                                FontId::proportional(tk::TEXT_SMALL),
                                c.text_secondary,
                            );
                            if resp.clicked() {
                                open_gap = Some(from);
                            }
                            resp.on_hover_text(tr!("cmp.unfold"));
                        }
                        Vis::Row(i) => {
                            let row = &res.rows[i];
                            let is_cur = row.hunk.is_some() && row.hunk.map(|h| h as usize) == cur;
                            let tint = if is_cur { 0.26 } else { 0.13 };
                            for (col, side, src) in
                                [(0, &row.a, &v.left), (1, &row.b, &v.right)]
                            {
                                let r = Rect::from_min_size(
                                    pos2(rect.min.x + col as f32 * half, rect.min.y),
                                    vec2(half, row_h),
                                );
                                match side {
                                    Some(s) => {
                                        let kc = kind_color(s.kind, &vis);
                                        if kc != Color32::TRANSPARENT {
                                            ui.painter().rect_filled(r, 0.0, kc.gamma_multiply(tint));
                                        }
                                        ui.painter().text(
                                            pos2(r.min.x + gutter - 8.0, r.center().y),
                                            egui::Align2::RIGHT_CENTER,
                                            (s.line + 1).to_string(),
                                            small.clone(),
                                            c.text_secondary,
                                        );
                                        let line = src.line(s.line as usize);
                                        let job = text_job(
                                            line,
                                            &s.spans,
                                            font,
                                            fg,
                                            kc.gamma_multiply(0.42),
                                        );
                                        let g = ui.fonts_mut(|f| f.layout_job(job));
                                        max_w = max_w.max(g.size().x);
                                        let tr_ = Rect::from_min_max(
                                            pos2(r.min.x + gutter, r.min.y),
                                            pos2(r.max.x - 4.0, r.max.y),
                                        );
                                        ui.painter()
                                            .with_clip_rect(tr_.intersect(ui.clip_rect()))
                                            .galley(
                                                pos2(
                                                    tr_.min.x + 4.0 - hscroll,
                                                    r.center().y - g.size().y / 2.0,
                                                ),
                                                g,
                                                fg,
                                            );
                                        // double click: that line in its tab
                                        if resp.double_clicked()
                                            && resp
                                                .interact_pointer_pos()
                                                .is_some_and(|p| r.contains(p))
                                        {
                                            if let Source::Tab(id) = &src.source {
                                                out.push(Request::GoTo {
                                                    tab: id.clone(),
                                                    line: s.line as usize,
                                                });
                                            }
                                        }
                                    }
                                    None if row.hunk.is_some() => {
                                        // nothing on this side: light hatching
                                        let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
                                        let mut x = r.min.x - row_h;
                                        while x < r.max.x {
                                            p.line_segment(
                                                [pos2(x, r.max.y), pos2(x + row_h, r.min.y)],
                                                Stroke::new(1.0, c.stroke_divider.gamma_multiply(0.6)),
                                            );
                                            x += 8.0;
                                        }
                                    }
                                    None => {}
                                }
                            }
                            if is_cur {
                                ui.painter().vline(
                                    rect.min.x + 1.5,
                                    rect.y_range(),
                                    Stroke::new(tk::STROKE_INDICATOR, vis.selection.stroke.color),
                                );
                            }
                            if resp.clicked() {
                                if let Some(h) = row.hunk {
                                    clicked_hunk = Some(h as usize);
                                }
                            }
                            if let Source::Tab(_) = (if resp
                                .hover_pos()
                                .is_some_and(|p| p.x < rect.min.x + half)
                            {
                                &v.left
                            } else {
                                &v.right
                            })
                            .source
                            {
                                resp.on_hover_text_at_pointer(tr!("cmp.goto_tip"));
                            }
                        }
                    }
                    ui.painter().vline(
                        rect.min.x + half,
                        rect.y_range(),
                        Stroke::new(1.0, c.stroke_divider),
                    );
                    ui.painter().vline(
                        rect.min.x + gutter - 0.5,
                        rect.y_range(),
                        Stroke::new(1.0, c.stroke_hairline),
                    );
                    ui.painter().vline(
                        rect.min.x + half + gutter - 0.5,
                        rect.y_range(),
                        Stroke::new(1.0, c.stroke_hairline),
                    );
                }
            })
        })
        .inner;
    v.max_w = v.max_w.max(max_w);
    let _ = char_w;
    if let Some(h) = clicked_hunk {
        v.current = Some(h);
    }
    if let Some(from) = open_gap {
        v.expanded.insert(from);
        v.rebuild();
    }

    // map of the differences over the whole comparison, the part in view framed
    let total = v.vis.len().max(1) as f32;
    let p = ui.painter();
    p.rect_filled(map_r, 0.0, vis.panel_fill);
    p.vline(map_r.min.x + 0.5, map_r.y_range(), Stroke::new(1.0, c.stroke_divider));
    let inner = map_r.shrink2(vec2(2.0, 2.0));
    let scale = inner.height() / total;
    for (k, vr) in v.vis.iter().enumerate() {
        let Vis::Row(i) = *vr else { continue };
        let row = &res.rows[i];
        if row.hunk.is_none() {
            continue;
        }
        let kind = [&row.a, &row.b]
            .into_iter()
            .flatten()
            .map(|s| s.kind)
            .find(|k| !matches!(k, Kind::Same | Kind::Ignored));
        let Some(kind) = kind else { continue };
        let y = inner.min.y + k as f32 * scale;
        p.rect_filled(
            Rect::from_min_size(pos2(inner.min.x + 1.0, y), vec2(inner.width() - 1.0, scale.max(2.0))),
            0.0,
            kind_color(kind, &vis),
        );
    }
    let content_h = sout.content_size.y.max(1.0);
    let y0 = inner.min.y + sout.state.clamped_offset().y / content_h * inner.height();
    let y1 = inner.min.y + (sout.state.clamped_offset().y + sout.inner_rect.height()) / content_h * inner.height();
    p.rect_stroke(
        Rect::from_min_max(pos2(map_r.min.x + 1.0, y0), pos2(map_r.max.x, y1.min(inner.max.y))),
        2.0,
        Stroke::new(1.0, c.text_secondary),
        egui::StrokeKind::Inside,
    );
    let mresp = ui.interact(map_r, ui.scope_id().with("cmp_map"), Sense::click_and_drag());
    if let Some(pp) = mresp.interact_pointer_pos() {
        if mresp.clicked() || mresp.dragged() {
            let f = ((pp.y - inner.min.y) / inner.height()).clamp(0.0, 1.0);
            v.scroll_offset = Some(f * content_h - sout.inner_rect.height() / 2.0);
            ui.ctx().request_repaint();
        }
    }
    ui.advance_cursor_after_rect(full);
}
