//! Compare two texts line by line, the way Notepad++'s ComparePlus does:
//!
//! 1. Every line becomes a key after the ignore options (case, spaces) and is interned, so two
//!    lines are equal when their keys are; empty lines can be left out of the comparison.
//! 2. Myers' diff (linear space) over the keys gives blocks of equal, removed and added lines.
//! 3. In a block where lines were removed and added, lines that look alike (words in common,
//!    at least [`RESEMBLANCE`]) are paired as *changed*, keeping their order.
//! 4. A removed line found exactly once among the added ones (and the other way round) is
//!    *moved*.
//! 5. In a changed pair the words that differ are marked, and inside replaced words the
//!    characters, when most of them are kept.

use std::collections::HashMap;
use std::ops::Range;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Two lines pair as "changed" when this share of their characters is in words they have in
/// common.
pub const RESEMBLANCE: f32 = 0.4;
/// Pairing in a block of removed × added lines only up to this many pairs; larger blocks are
/// shown removed and added.
const PAIR_LIMIT: usize = 40_000;
/// A comparison gives up refining after this long (rest: whole blocks removed / added).
const TIME_LIMIT: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub ignore_case: bool,
    /// Spaces and tabs at the ends of a line do not count, and a run of them inside counts as one.
    pub ignore_spaces: bool,
    /// Empty lines (or lines of spaces) are left out of the comparison.
    pub ignore_empty: bool,
    pub detect_moves: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            ignore_case: false,
            ignore_spaces: false,
            ignore_empty: false,
            detect_moves: true,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Myers

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Equal { a: usize, b: usize, n: usize },
    Delete { a: usize, n: usize },
    Insert { b: usize, n: usize },
}

/// Shortest edit script from `a` to `b`. After `deadline` the rest is a plain delete + insert.
pub fn diff<T: PartialEq>(a: &[T], b: &[T], deadline: Option<Instant>) -> Vec<Op> {
    let mut out = vec![];
    let max = (a.len() + b.len()).div_ceil(2) + 2;
    let mut vf = V::new(max);
    let mut vb = V::new(max);
    conquer(a, 0..a.len(), b, 0..b.len(), &mut vf, &mut vb, deadline, &mut out);
    // merge neighbours of the same kind
    let mut merged: Vec<Op> = Vec::with_capacity(out.len());
    for op in out {
        match (merged.last_mut(), op) {
            (Some(Op::Equal { n, .. }), Op::Equal { n: m, .. }) => *n += m,
            (Some(Op::Delete { n, .. }), Op::Delete { n: m, .. }) => *n += m,
            (Some(Op::Insert { n, .. }), Op::Insert { n: m, .. }) => *n += m,
            _ => merged.push(op),
        }
    }
    merged
}

struct V {
    off: isize,
    v: Vec<usize>,
}

impl V {
    fn new(max: usize) -> V {
        V {
            off: max as isize + 1,
            v: vec![0; 2 * max + 3],
        }
    }
}

impl std::ops::Index<isize> for V {
    type Output = usize;
    fn index(&self, k: isize) -> &usize {
        &self.v[(k + self.off) as usize]
    }
}

impl std::ops::IndexMut<isize> for V {
    fn index_mut(&mut self, k: isize) -> &mut usize {
        &mut self.v[(k + self.off) as usize]
    }
}

fn prefix<T: PartialEq>(a: &[T], ar: Range<usize>, b: &[T], br: Range<usize>) -> usize {
    a[ar].iter().zip(&b[br]).take_while(|(x, y)| x == y).count()
}

fn suffix<T: PartialEq>(a: &[T], ar: Range<usize>, b: &[T], br: Range<usize>) -> usize {
    a[ar]
        .iter()
        .rev()
        .zip(b[br].iter().rev())
        .take_while(|(x, y)| x == y)
        .count()
}

/// Middle snake of Myers' linear-space algorithm: a point on an optimal path.
fn middle<T: PartialEq>(
    a: &[T],
    ar: Range<usize>,
    b: &[T],
    br: Range<usize>,
    vf: &mut V,
    vb: &mut V,
    deadline: Option<Instant>,
) -> Option<(usize, usize)> {
    let n = ar.len();
    let m = br.len();
    let delta = n as isize - m as isize;
    let odd = delta & 1 == 1;
    vf[1] = 0;
    vb[1] = 0;
    let d_max = (n + m).div_ceil(2) + 1;
    for d in 0..d_max as isize {
        if deadline.is_some_and(|t| Instant::now() > t) {
            return None;
        }
        let mut k = d;
        while k >= -d {
            let mut x = if k == -d || (k != d && vf[k - 1] < vf[k + 1]) {
                vf[k + 1]
            } else {
                vf[k - 1] + 1
            };
            let y = (x as isize - k) as usize;
            let (x0, y0) = (x, y);
            if x < n && y < m {
                x += prefix(a, ar.start + x..ar.end, b, br.start + y..br.end);
            }
            vf[k] = x;
            if odd && (k - delta).abs() < d && vf[k] + vb[-(k - delta)] >= n {
                return Some((x0 + ar.start, y0 + br.start));
            }
            k -= 2;
        }
        let mut k = d;
        while k >= -d {
            let mut x = if k == -d || (k != d && vb[k - 1] < vb[k + 1]) {
                vb[k + 1]
            } else {
                vb[k - 1] + 1
            };
            let mut y = (x as isize - k) as usize;
            if x < n && y < m {
                let s = suffix(a, ar.start..ar.start + n - x, b, br.start..br.start + m - y);
                x += s;
                y += s;
            }
            vb[k] = x;
            if !odd && (k - delta).abs() <= d && vb[k] + vf[-(k - delta)] >= n {
                return Some((n - x + ar.start, m - y + br.start));
            }
            k -= 2;
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn conquer<T: PartialEq>(
    a: &[T],
    mut ar: Range<usize>,
    b: &[T],
    mut br: Range<usize>,
    vf: &mut V,
    vb: &mut V,
    deadline: Option<Instant>,
    out: &mut Vec<Op>,
) {
    let p = prefix(a, ar.clone(), b, br.clone());
    if p > 0 {
        out.push(Op::Equal {
            a: ar.start,
            b: br.start,
            n: p,
        });
    }
    ar.start += p;
    br.start += p;
    let s = suffix(a, ar.clone(), b, br.clone());
    ar.end -= s;
    br.end -= s;
    if ar.is_empty() && br.is_empty() {
        // nothing
    } else if ar.is_empty() {
        out.push(Op::Insert {
            b: br.start,
            n: br.len(),
        });
    } else if br.is_empty() {
        out.push(Op::Delete {
            a: ar.start,
            n: ar.len(),
        });
    } else if let Some((x, y)) = middle(a, ar.clone(), b, br.clone(), vf, vb, deadline) {
        conquer(a, ar.start..x, b, br.start..y, vf, vb, deadline, out);
        conquer(a, x..ar.end, b, y..br.end, vf, vb, deadline, out);
    } else {
        out.push(Op::Delete {
            a: ar.start,
            n: ar.len(),
        });
        out.push(Op::Insert {
            b: br.start,
            n: br.len(),
        });
    }
    if s > 0 {
        out.push(Op::Equal {
            a: ar.end,
            b: br.end,
            n: s,
        });
    }
}

// ---------------------------------------------------------------------------------------------
// Result

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Same,
    /// Only in the right text.
    Added,
    /// Only in the left text.
    Removed,
    /// Paired with a line of the other side that looks like it.
    Changed,
    /// The same line is somewhere else on the other side.
    Moved,
    /// Left out of the comparison (empty line with "ignore empty lines").
    Ignored,
}

#[derive(Clone, Debug)]
pub struct Side {
    /// Line number (0-based) in its text.
    pub line: u32,
    pub kind: Kind,
    /// Byte ranges in the line that differ (changed lines).
    pub spans: Vec<Range<usize>>,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub a: Option<Side>,
    pub b: Option<Side>,
    /// Index in [`Comparison::hunks`] for the rows of a difference.
    pub hunk: Option<u32>,
}

/// Rows that differ, one after the other.
#[derive(Clone, Debug)]
pub struct Hunk {
    /// First row (the view finds the rows by `Row::hunk`).
    #[cfg_attr(not(test), allow(dead_code))]
    pub row: usize,
    pub rows: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Comparison {
    pub rows: Vec<Row>,
    pub hunks: Vec<Hunk>,
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
    pub moved: usize,
    /// Refining stopped at the time limit.
    pub timed_out: bool,
}

impl Comparison {
    pub fn is_equal(&self) -> bool {
        self.hunks.is_empty()
    }
}

// ---------------------------------------------------------------------------------------------
// Lines and words

fn line_key(line: &str, o: &Options) -> String {
    let s: String = if o.ignore_spaces {
        let mut out = String::with_capacity(line.len());
        for (k, w) in line.split([' ', '\t']).filter(|w| !w.is_empty()).enumerate() {
            if k > 0 {
                out.push(' ');
            }
            out.push_str(w);
        }
        out
    } else {
        line.to_string()
    };
    if o.ignore_case { s.to_lowercase() } else { s }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Space,
    Word,
    Other,
}

fn class(c: char) -> CharClass {
    if c == ' ' || c == '\t' {
        CharClass::Space
    } else if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else {
        CharClass::Other
    }
}

struct Word {
    range: Range<usize>,
    key: String,
    space: bool,
    chars: usize,
}

impl PartialEq for Word {
    fn eq(&self, o: &Word) -> bool {
        self.key == o.key
    }
}

/// Words of a line: runs of letters / digits / `_`, runs of spaces, single other characters.
fn words(line: &str, o: &Options) -> Vec<Word> {
    let mut out: Vec<Word> = vec![];
    let mut start = 0;
    let mut prev: Option<CharClass> = None;
    let mut push = |r: Range<usize>, cl: CharClass| {
        let s = &line[r.clone()];
        let space = cl == CharClass::Space;
        let key = if space && o.ignore_spaces {
            " ".to_string()
        } else if o.ignore_case {
            s.to_lowercase()
        } else {
            s.to_string()
        };
        out.push(Word {
            chars: s.chars().count(),
            range: r,
            key,
            space,
        });
    };
    for (i, c) in line.char_indices() {
        let cl = class(c);
        if let Some(p) = prev {
            if p != cl || cl == CharClass::Other {
                push(start..i, p);
                start = i;
            }
        }
        prev = Some(cl);
    }
    if let Some(p) = prev {
        push(start..line.len(), p);
    }
    out
}

/// Share of the characters (spaces left out) of both lines that are in words in common.
fn resemblance(a: &[Word], b: &[Word], deadline: Option<Instant>) -> f32 {
    let total: usize = a
        .iter()
        .chain(b)
        .filter(|w| !w.space)
        .map(|w| w.chars)
        .sum();
    if total == 0 {
        return if a == b { 1.0 } else { 0.0 };
    }
    let mut common = 0;
    // words replaced by others (between two runs of equal words): a pair that is mostly the
    // same letters (`old_name` → `new_name`, `colour` → `color`) counts with the letters in common
    let (mut gone, mut came): (Vec<&Word>, Vec<&Word>) = (vec![], vec![]);
    let flush = |gone: &mut Vec<&Word>, came: &mut Vec<&Word>, common: &mut usize| {
        for (x, y) in gone.iter().zip(came.iter()) {
            *common += similar_chars(&x.key, &y.key, deadline);
        }
        gone.clear();
        came.clear();
    };
    for op in diff(a, b, deadline) {
        match op {
            Op::Equal { a: i, n, .. } => {
                flush(&mut gone, &mut came, &mut common);
                common += a[i..i + n]
                    .iter()
                    .filter(|w| !w.space)
                    .map(|w| w.chars)
                    .sum::<usize>();
            }
            Op::Delete { a: i, n } => gone.extend(a[i..i + n].iter().filter(|w| !w.space)),
            Op::Insert { b: j, n } => came.extend(b[j..j + n].iter().filter(|w| !w.space)),
        }
    }
    flush(&mut gone, &mut came, &mut common);
    ((2 * common) as f32 / total as f32).min(1.0)
}

/// Characters two words have in common, when they are at least half alike (2 × common ≥ half
/// of all their characters; else 0).
fn similar_chars(x: &str, y: &str, deadline: Option<Instant>) -> usize {
    let (x, y): (Vec<char>, Vec<char>) = (x.chars().collect(), y.chars().collect());
    if x.len() < 3 || y.len() < 3 || x.len() + y.len() > 400 {
        return 0;
    }
    let common: usize = diff(&x, &y, deadline)
        .iter()
        .map(|op| match op {
            Op::Equal { n, .. } => *n,
            _ => 0,
        })
        .sum();
    if 4 * common >= x.len() + y.len() { common } else { 0 }
}

fn push_span(v: &mut Vec<Range<usize>>, r: Range<usize>) {
    if r.is_empty() {
        return;
    }
    match v.last_mut() {
        Some(l) if l.end >= r.start => l.end = l.end.max(r.end),
        _ => v.push(r),
    }
}

/// Byte ranges that differ in a changed pair: words, and characters inside replaced words when
/// most of them are kept.
fn inline_spans(
    la: &str,
    lb: &str,
    wa: &[Word],
    wb: &[Word],
    o: &Options,
    deadline: Option<Instant>,
) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let (mut sa, mut sb) = (vec![], vec![]);
    let ops = diff(wa, wb, deadline);
    let span = |w: &[Word], r: Range<usize>| -> Range<usize> {
        if r.is_empty() {
            return 0..0;
        }
        w[r.start].range.start..w[r.end - 1].range.end
    };
    // words only made of spaces do not count when spaces are ignored
    let marked = |w: &[Word], r: Range<usize>| !(o.ignore_spaces && w[r].iter().all(|x| x.space));
    let mut k = 0;
    while k < ops.len() {
        match (ops[k], ops.get(k + 1).copied()) {
            (Op::Delete { a, n }, Some(Op::Insert { b, n: m }))
            | (Op::Insert { b, n: m }, Some(Op::Delete { a, n })) => {
                k += 2;
                let ra = span(wa, a..a + n);
                let rb = span(wb, b..b + m);
                let ca: Vec<char> = chars_key(&la[ra.clone()], o);
                let cb: Vec<char> = chars_key(&lb[rb.clone()], o);
                let mut refined = false;
                if ca.len() + cb.len() <= 4000 {
                    let cops = diff(&ca, &cb, deadline);
                    let same: usize = cops
                        .iter()
                        .map(|op| match op {
                            Op::Equal { n, .. } => 2 * n,
                            _ => 0,
                        })
                        .sum();
                    if same as f32 >= 0.5 * (ca.len() + cb.len()) as f32 {
                        refined = true;
                        let ba = char_bytes(&la[ra.clone()], ra.start);
                        let bb = char_bytes(&lb[rb.clone()], rb.start);
                        for op in cops {
                            match op {
                                Op::Delete { a, n } => push_span(&mut sa, ba[a]..ba[a + n]),
                                Op::Insert { b, n } => push_span(&mut sb, bb[b]..bb[b + n]),
                                Op::Equal { .. } => {}
                            }
                        }
                    }
                }
                if !refined {
                    if marked(wa, a..a + n) {
                        push_span(&mut sa, ra);
                    }
                    if marked(wb, b..b + m) {
                        push_span(&mut sb, rb);
                    }
                }
            }
            (Op::Delete { a, n }, _) => {
                k += 1;
                if marked(wa, a..a + n) {
                    push_span(&mut sa, span(wa, a..a + n));
                }
            }
            (Op::Insert { b, n }, _) => {
                k += 1;
                if marked(wb, b..b + n) {
                    push_span(&mut sb, span(wb, b..b + n));
                }
            }
            (Op::Equal { .. }, _) => k += 1,
        }
    }
    (sa, sb)
}

fn chars_key(s: &str, o: &Options) -> Vec<char> {
    if o.ignore_case {
        s.chars().flat_map(char::to_lowercase).collect()
    } else {
        s.chars().collect()
    }
}

/// Byte offset of every char of `s` (plus its end), shifted by `base`.
fn char_bytes(s: &str, base: usize) -> Vec<usize> {
    s.char_indices()
        .map(|(i, _)| base + i)
        .chain([base + s.len()])
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Compare

/// One removed and added block: lines (indices into the kept lines of each side).
struct Block {
    a: Range<usize>,
    b: Range<usize>,
    /// Pairs (a, b) of changed lines, in order.
    pairs: Vec<(usize, usize)>,
}

/// Pair alike lines of a block, keeping the order (the pairs that together look most alike).
fn pair_lines(
    a: &[Vec<Word>],
    b: &[Vec<Word>],
    deadline: Option<Instant>,
    timed_out: &mut bool,
) -> Vec<(usize, usize)> {
    let (n, m) = (a.len(), b.len());
    if n == 0 || m == 0 {
        return vec![];
    }
    if n * m > PAIR_LIMIT {
        return vec![];
    }
    let mut sim = vec![0f32; n * m];
    for i in 0..n {
        for j in 0..m {
            if deadline.is_some_and(|t| Instant::now() > t) {
                *timed_out = true;
                return vec![];
            }
            let r = resemblance(&a[i], &b[j], deadline);
            sim[i * m + j] = if r >= RESEMBLANCE { r } else { 0.0 };
        }
    }
    // best[i][j]: best total of the first i and j lines
    let w = m + 1;
    let mut best = vec![0f32; (n + 1) * w];
    for i in 1..=n {
        for j in 1..=m {
            let s = sim[(i - 1) * m + j - 1];
            let diag = if s > 0.0 {
                best[(i - 1) * w + j - 1] + s
            } else {
                0.0
            };
            best[i * w + j] = best[(i - 1) * w + j].max(best[i * w + j - 1]).max(diag);
        }
    }
    let mut out = vec![];
    let (mut i, mut j) = (n, m);
    while i > 0 && j > 0 {
        let s = sim[(i - 1) * m + j - 1];
        let here = best[i * w + j];
        if s > 0.0 && here == best[(i - 1) * w + j - 1] + s {
            out.push((i - 1, j - 1));
            i -= 1;
            j -= 1;
        } else if here == best[(i - 1) * w + j] {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    out.reverse();
    out
}

/// Lines of one side for a run of kept lines `r` (kinds from `kind`), with the lines left out
/// of the comparison between them, and up to line `upto` when a pair follows.
fn run_lines(
    idx: &[usize],
    r: Range<usize>,
    upto: Option<usize>,
    next: &mut usize,
    kind: impl Fn(usize) -> Kind,
) -> Vec<(usize, Kind)> {
    let mut out = vec![];
    for i in r {
        while *next < idx[i] {
            out.push((*next, Kind::Ignored));
            *next += 1;
        }
        out.push((idx[i], kind(i)));
        *next = idx[i] + 1;
    }
    if let Some(u) = upto {
        while *next < u {
            out.push((*next, Kind::Ignored));
            *next += 1;
        }
    }
    out
}

/// [`diff`] of line keys, leaving out first the lines the other side does not have at all
/// (they can never be equal; GNU diff does the same): two very different texts are then quick.
fn diff_lines(a: &[u32], b: &[u32], deadline: Option<Instant>) -> Vec<Op> {
    let in_a: std::collections::HashSet<u32> = a.iter().copied().collect();
    let in_b: std::collections::HashSet<u32> = b.iter().copied().collect();
    let ma: Vec<usize> = (0..a.len()).filter(|&i| in_b.contains(&a[i])).collect();
    let mb: Vec<usize> = (0..b.len()).filter(|&j| in_a.contains(&b[j])).collect();
    let fa: Vec<u32> = ma.iter().map(|&i| a[i]).collect();
    let fb: Vec<u32> = mb.iter().map(|&j| b[j]).collect();
    let mut out = vec![];
    let (mut pa, mut pb) = (0, 0);
    let emit = |out: &mut Vec<Op>, pa: &mut usize, pb: &mut usize, x: usize, y: usize| {
        if x > *pa {
            out.push(Op::Delete { a: *pa, n: x - *pa });
        }
        if y > *pb {
            out.push(Op::Insert { b: *pb, n: y - *pb });
        }
        *pa = x;
        *pb = y;
    };
    for op in diff(&fa, &fb, deadline) {
        if let Op::Equal { a: x, b: y, n } = op {
            for k in 0..n {
                let (i, j) = (ma[x + k], mb[y + k]);
                emit(&mut out, &mut pa, &mut pb, i, j);
                match out.last_mut() {
                    Some(Op::Equal { a, n, .. }) if *a + *n == i => *n += 1,
                    _ => out.push(Op::Equal { a: i, b: j, n: 1 }),
                }
                pa = i + 1;
                pb = j + 1;
            }
        }
    }
    emit(&mut out, &mut pa, &mut pb, a.len(), b.len());
    out
}

pub fn compare(a: &str, b: &str, o: &Options) -> Comparison {
    let deadline = Some(Instant::now() + TIME_LIMIT);
    let mut timed_out = false;
    let la: Vec<&str> = a.split('\n').collect();
    let lb: Vec<&str> = b.split('\n').collect();
    let mut ids: HashMap<String, u32> = HashMap::new();
    let mut intern = |s: String| {
        let n = ids.len() as u32;
        *ids.entry(s).or_insert(n)
    };
    let empty = |l: &str| l.trim_matches([' ', '\t']).is_empty();
    // kept lines: (line number, key id)
    let keep = |lines: &[&str], intern: &mut dyn FnMut(String) -> u32| -> (Vec<usize>, Vec<u32>) {
        let mut idx = vec![];
        let mut key = vec![];
        for (i, l) in lines.iter().enumerate() {
            if o.ignore_empty && empty(l) {
                continue;
            }
            idx.push(i);
            key.push(intern(line_key(l, o)));
        }
        (idx, key)
    };
    let (ia, ka) = keep(&la, &mut intern);
    let (ib, kb) = keep(&lb, &mut intern);
    let ops = diff_lines(&ka, &kb, deadline);
    if deadline.is_some_and(|t| Instant::now() > t) {
        timed_out = true;
    }

    // removed + added blocks, with their alike lines paired
    let mut blocks: Vec<Block> = vec![];
    let mut k = 0;
    while k < ops.len() {
        let (mut ar, mut br) = match ops[k] {
            Op::Equal { .. } => {
                k += 1;
                continue;
            }
            Op::Delete { a, n } => (a..a + n, 0..0),
            Op::Insert { b, n } => (0..0, b..b + n),
        };
        k += 1;
        if let Some(op) = ops.get(k) {
            match *op {
                Op::Insert { b, n } if br.is_empty() => {
                    br = b..b + n;
                    k += 1;
                }
                Op::Delete { a, n } if ar.is_empty() => {
                    ar = a..a + n;
                    k += 1;
                }
                _ => {}
            }
        }
        // an empty range sits where the other side's block is
        if ar.is_empty() {
            let at = match ops[..k - 1].last() {
                Some(Op::Equal { a, n, .. }) => a + n,
                _ => 0,
            };
            ar = at..at;
        }
        if br.is_empty() {
            let at = match ops[..k - 1].last() {
                Some(Op::Equal { b, n, .. }) => b + n,
                _ => 0,
            };
            br = at..at;
        }
        let pairs = if !ar.is_empty() && !br.is_empty() && !timed_out {
            let wa: Vec<Vec<Word>> = ar.clone().map(|i| words(la[ia[i]], o)).collect();
            let wb: Vec<Vec<Word>> = br.clone().map(|j| words(lb[ib[j]], o)).collect();
            pair_lines(&wa, &wb, deadline, &mut timed_out)
                .into_iter()
                .map(|(i, j)| (ar.start + i, br.start + j))
                .collect()
        } else {
            vec![]
        };
        blocks.push(Block {
            a: ar,
            b: br,
            pairs,
        });
    }

    // moved lines: a removed line whose key is found once among the added lines, and only once
    // among the removed ones
    let mut moved_a = vec![false; ia.len()];
    let mut moved_b = vec![false; ib.len()];
    if o.detect_moves {
        let mut seen: HashMap<u32, (i32, i32)> = HashMap::new();
        let mut pa = vec![false; ia.len()];
        let mut pb = vec![false; ib.len()];
        for bl in &blocks {
            for &(i, j) in &bl.pairs {
                pa[i] = true;
                pb[j] = true;
            }
        }
        let note = |slot: &mut i32, i: usize| *slot = if *slot == -1 { i as i32 } else { -2 };
        for bl in &blocks {
            for i in bl.a.clone().filter(|&i| !pa[i] && !empty(la[ia[i]])) {
                let e = seen.entry(ka[i]).or_insert((-1, -1));
                note(&mut e.0, i);
            }
            for j in bl.b.clone().filter(|&j| !pb[j] && !empty(lb[ib[j]])) {
                let e = seen.entry(kb[j]).or_insert((-1, -1));
                note(&mut e.1, j);
            }
        }
        for (i, j) in seen.into_values() {
            if i >= 0 && j >= 0 {
                moved_a[i as usize] = true;
                moved_b[j as usize] = true;
            }
        }
    }

    // rows
    let mut c = Comparison {
        timed_out,
        ..Default::default()
    };
    let (mut na, mut nb) = (0usize, 0usize); // next line of each text not in a row yet
    let side = |line: usize, kind: Kind| Side {
        line: line as u32,
        kind,
        spans: vec![],
    };
    // lines left out of the comparison before lines `to_a` / `to_b`: side by side
    let skipped = |rows: &mut Vec<Row>, na: &mut usize, nb: &mut usize, ta: usize, tb: usize| {
        while *na < ta || *nb < tb {
            let a = (*na < ta).then(|| side(*na, Kind::Ignored));
            let b = (*nb < tb).then(|| side(*nb, Kind::Ignored));
            *na += a.is_some() as usize;
            *nb += b.is_some() as usize;
            rows.push(Row { a, b, hunk: None });
        }
    };
    let end_a = |i: usize| ia.get(i).copied().unwrap_or(la.len());
    let end_b = |j: usize| ib.get(j).copied().unwrap_or(lb.len());
    let mut bi = 0;
    let mut k = 0; // kept line of a
    let mut j = 0; // kept line of b
    loop {
        let next = blocks.get(bi);
        // equal lines up to the next block
        let (stop_a, stop_b) = next.map_or((ia.len(), ib.len()), |bl| (bl.a.start, bl.b.start));
        while k < stop_a && j < stop_b {
            skipped(&mut c.rows, &mut na, &mut nb, ia[k], ib[j]);
            c.rows.push(Row {
                a: Some(side(ia[k], Kind::Same)),
                b: Some(side(ib[j], Kind::Same)),
                hunk: None,
            });
            na = ia[k] + 1;
            nb = ib[j] + 1;
            k += 1;
            j += 1;
        }
        let Some(bl) = next else { break };
        bi += 1;
        skipped(&mut c.rows, &mut na, &mut nb, end_a(bl.a.start), end_b(bl.b.start));
        let hunk = c.hunks.len() as u32;
        let first = c.rows.len();
        // runs between pairs: removed and added side by side, then the pair; lines left out of
        // the comparison inside the block stay in it
        let mut pi = bl.a.start;
        let mut pj = bl.b.start;
        let stops = bl.pairs.iter().map(|&p| Some(p)).chain([None]);
        for p in stops {
            let (ta, tb) = p.unwrap_or((bl.a.end, bl.b.end));
            let ra = run_lines(&ia, pi..ta, p.map(|(x, _)| ia[x]), &mut na, |i| {
                if moved_a[i] {
                    Kind::Moved
                } else {
                    Kind::Removed
                }
            });
            let rb = run_lines(&ib, pj..tb, p.map(|(_, y)| ib[y]), &mut nb, |j| {
                if moved_b[j] {
                    Kind::Moved
                } else {
                    Kind::Added
                }
            });
            for r in 0..ra.len().max(rb.len()) {
                let a = ra.get(r).map(|&(l, kind)| side(l, kind));
                let b = rb.get(r).map(|&(l, kind)| side(l, kind));
                match a.as_ref().map(|s| s.kind) {
                    Some(Kind::Moved) => c.moved += 1,
                    Some(Kind::Removed) => c.removed += 1,
                    _ => {}
                }
                if b.as_ref().is_some_and(|s| s.kind == Kind::Added) {
                    c.added += 1;
                }
                c.rows.push(Row {
                    a,
                    b,
                    hunk: Some(hunk),
                });
            }
            pi = ta;
            pj = tb;
            if let Some((x, y)) = p {
                let (lx, ly) = (la[ia[x]], lb[ib[y]]);
                let (sa, sb) = if timed_out {
                    (vec![0..lx.len()], vec![0..ly.len()])
                } else {
                    inline_spans(lx, ly, &words(lx, o), &words(ly, o), o, deadline)
                };
                c.changed += 1;
                c.rows.push(Row {
                    a: Some(Side {
                        line: ia[x] as u32,
                        kind: Kind::Changed,
                        spans: sa,
                    }),
                    b: Some(Side {
                        line: ib[y] as u32,
                        kind: Kind::Changed,
                        spans: sb,
                    }),
                    hunk: Some(hunk),
                });
                na = ia[x] + 1;
                nb = ib[y] + 1;
                pi = x + 1;
                pj = y + 1;
            }
        }
        c.hunks.push(Hunk {
            row: first,
            rows: c.rows.len() - first,
        });
        k = bl.a.end;
        j = bl.b.end;
    }
    skipped(&mut c.rows, &mut na, &mut nb, la.len(), lb.len());
    // a block whose rows came out empty (cannot happen, but keep hunks and rows in step)
    c.hunks.retain(|h| h.rows > 0);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lcs(a: &[u8], b: &[u8]) -> usize {
        let mut t = vec![vec![0usize; b.len() + 1]; a.len() + 1];
        for i in 1..=a.len() {
            for j in 1..=b.len() {
                t[i][j] = if a[i - 1] == b[j - 1] {
                    t[i - 1][j - 1] + 1
                } else {
                    t[i - 1][j].max(t[i][j - 1])
                };
            }
        }
        t[a.len()][b.len()]
    }

    /// Applying the script to `a` gives `b`, and it keeps as much as the LCS.
    fn check(a: &[u8], b: &[u8]) {
        let ops = diff(a, b, None);
        let mut out = vec![];
        let mut kept = 0;
        let (mut pa, mut pb) = (0, 0);
        for op in ops {
            match op {
                Op::Equal { a: x, b: y, n } => {
                    assert_eq!((x, y), (pa, pb));
                    assert_eq!(a[x..x + n], b[y..y + n]);
                    out.extend_from_slice(&a[x..x + n]);
                    kept += n;
                    pa += n;
                    pb += n;
                }
                Op::Delete { a: x, n } => {
                    assert_eq!(x, pa);
                    pa += n;
                }
                Op::Insert { b: y, n } => {
                    assert_eq!(y, pb);
                    out.extend_from_slice(&b[y..y + n]);
                    pb += n;
                }
            }
        }
        assert_eq!((pa, pb), (a.len(), b.len()));
        assert_eq!(out, b);
        assert_eq!(kept, lcs(a, b), "{a:?} {b:?}");
    }

    #[test]
    fn myers_is_minimal() {
        check(b"", b"");
        check(b"abc", b"");
        check(b"", b"abc");
        check(b"abcabba", b"cbabac");
        check(b"abc", b"abc");
        // pseudo random
        let mut s: u32 = 7;
        let mut r = || {
            s = s.wrapping_mul(1103515245).wrapping_add(12345);
            (s >> 16) as usize
        };
        for _ in 0..600 {
            let n = r() % 14;
            let m = r() % 14;
            let a: Vec<u8> = (0..n).map(|_| b"abc"[r() % 3]).collect();
            let b: Vec<u8> = (0..m).map(|_| b"abc"[r() % 3]).collect();
            check(&a, &b);
        }
    }

    #[test]
    fn line_diff_is_minimal() {
        let mut s: u32 = 11;
        let mut r = || {
            s = s.wrapping_mul(1103515245).wrapping_add(12345);
            (s >> 16) as usize
        };
        for _ in 0..600 {
            let a: Vec<u32> = (0..r() % 14).map(|_| (r() % 5) as u32).collect();
            let b: Vec<u32> = (0..r() % 14).map(|_| (r() % 5) as u32).collect();
            let ops = diff_lines(&a, &b, None);
            let mut out = vec![];
            let (mut pa, mut pb, mut kept) = (0, 0, 0);
            for op in ops {
                match op {
                    Op::Equal { a: x, b: y, n } => {
                        assert_eq!((x, y), (pa, pb));
                        assert_eq!(a[x..x + n], b[y..y + n]);
                        out.extend_from_slice(&a[x..x + n]);
                        kept += n;
                        pa += n;
                        pb += n;
                    }
                    Op::Delete { a: x, n } => {
                        assert_eq!(x, pa);
                        pa += n;
                    }
                    Op::Insert { b: y, n } => {
                        assert_eq!(y, pb);
                        out.extend_from_slice(&b[y..y + n]);
                        pb += n;
                    }
                }
            }
            assert_eq!(out, b);
            let a8: Vec<u8> = a.iter().map(|&x| x as u8).collect();
            let b8: Vec<u8> = b.iter().map(|&x| x as u8).collect();
            assert_eq!(kept, lcs(&a8, &b8));
        }
    }

    fn kinds(c: &Comparison) -> Vec<(Option<Kind>, Option<Kind>)> {
        c.rows
            .iter()
            .map(|r| (r.a.as_ref().map(|s| s.kind), r.b.as_ref().map(|s| s.kind)))
            .collect()
    }

    use Kind::*;

    #[test]
    fn same_text() {
        let c = compare("a\nb\n", "a\nb\n", &Options::default());
        assert!(c.is_equal());
        assert_eq!(c.rows.len(), 3);
    }

    #[test]
    fn added_removed_changed() {
        let a = "one\nthe quick brown fox\nthree\nfour";
        let b = "one\nthe quick red fox\nthree\nfour\nfive";
        let c = compare(a, b, &Options::default());
        assert_eq!(
            kinds(&c),
            vec![
                (Some(Same), Some(Same)),
                (Some(Changed), Some(Changed)),
                (Some(Same), Some(Same)),
                (Some(Same), Some(Same)),
                (None, Some(Added)),
            ]
        );
        assert_eq!((c.added, c.removed, c.changed), (1, 0, 1));
        assert_eq!(c.hunks.len(), 2);
        let r = &c.rows[1];
        let sa = &r.a.as_ref().unwrap().spans;
        let sb = &r.b.as_ref().unwrap().spans;
        assert_eq!(&"the quick brown fox"[sa[0].clone()], "brown");
        assert_eq!(&"the quick red fox"[sb[0].clone()], "red");
    }

    #[test]
    fn chars_inside_a_word() {
        let c = compare("let counter = 1;", "let counters = 1;", &Options::default());
        let b = c.rows[0].b.as_ref().unwrap();
        assert_eq!(b.kind, Changed);
        assert_eq!(&"let counters = 1;"[b.spans[0].clone()], "s");
    }

    #[test]
    fn unlike_lines_are_removed_and_added() {
        let c = compare("alpha beta\n", "gamma delta\n", &Options::default());
        assert_eq!(kinds(&c)[0], (Some(Removed), Some(Added)));
    }

    #[test]
    fn moved_line() {
        let a = "a\nmoved line\nb\nc\nd";
        let b = "a\nb\nc\nmoved line\nd";
        let c = compare(a, b, &Options::default());
        assert_eq!(c.moved, 1);
        assert!(kinds(&c).contains(&(Some(Moved), None)));
        assert!(kinds(&c).contains(&(None, Some(Moved))));
        let c = compare(
            a,
            b,
            &Options {
                detect_moves: false,
                ..Default::default()
            },
        );
        assert_eq!((c.moved, c.added, c.removed), (0, 1, 1));
    }

    #[test]
    fn ignore_options() {
        let o = Options {
            ignore_case: true,
            ignore_spaces: true,
            ignore_empty: true,
            ..Default::default()
        };
        let c = compare("Hello  World\n\nx", "hello world \nx", &o);
        assert!(c.is_equal(), "{:?}", kinds(&c));
        // the empty line is still shown, on its own
        assert!(kinds(&c).contains(&(Some(Ignored), None)));
        let c = compare("Hello\n", "hello\n", &Options::default());
        assert!(!c.is_equal());
    }

    #[test]
    fn spaces_not_marked_when_ignored() {
        let o = Options {
            ignore_spaces: true,
            ..Default::default()
        };
        let c = compare("a  b c", "a b d", &o);
        let sa = &c.rows[0].a.as_ref().unwrap().spans;
        assert_eq!(sa.len(), 1);
        assert_eq!(&"a  b c"[sa[0].clone()], "c");
    }

    #[test]
    fn every_line_in_one_row() {
        let a = "x\n\n1\n2\n\n3\nq\nz";
        let b = "\ny\n1\n\n2 changed\n3\nw\nz\n";
        for ignore_empty in [false, true] {
            let o = Options {
                ignore_empty,
                ..Default::default()
            };
            let c = compare(a, b, &o);
            let la: Vec<u32> = c.rows.iter().filter_map(|r| r.a.as_ref()).map(|s| s.line).collect();
            let lb: Vec<u32> = c.rows.iter().filter_map(|r| r.b.as_ref()).map(|s| s.line).collect();
            assert_eq!(la, (0..a.split('\n').count() as u32).collect::<Vec<_>>());
            assert_eq!(lb, (0..b.split('\n').count() as u32).collect::<Vec<_>>());
            for h in &c.hunks {
                assert!(c.rows[h.row].hunk.is_some());
            }
        }
    }
}

#[cfg(test)]
mod resemble {
    use super::*;

    #[test]
    fn renamed_word_is_changed() {
        let c = compare("old_function(a, b, c);\n", "new_function(a, b, c, d);\n", &Options::default());
        assert_eq!((c.changed, c.added, c.removed), (1, 0, 0));
        let c = compare("the cat sat on the mat\n", "a dog ran in my yard\n", &Options::default());
        assert_eq!(c.changed, 0);
    }
}

#[cfg(test)]
mod bench {
    use super::*;

    #[test]
    #[ignore]
    fn large() {
        let a: Vec<String> = (0..100_000).map(|i| format!("line {i} some text here {}", i * 7 % 13)).collect();
        let mut b = a.clone();
        for k in 0..500 {
            let i = k * 197;
            b[i] = format!("{} edited", b[i]);
        }
        b.insert(500, "new".into());
        b.remove(9000);
        let (a, b) = (a.join("\n"), b.join("\n"));
        let t = Instant::now();
        let c = compare(&a, &b, &Options::default());
        eprintln!("similar: {:?} hunks {} changed {}", t.elapsed(), c.hunks.len(), c.changed);
        let x: String = (0..30_000).map(|i| format!("x{i}\n")).collect();
        let y: String = (0..30_000).map(|i| format!("y{i}\n")).collect();
        let t = Instant::now();
        let c = compare(&x, &y, &Options::default());
        eprintln!("different: {:?} rows {} timed out {}", t.elapsed(), c.rows.len(), c.timed_out);
    }
}
