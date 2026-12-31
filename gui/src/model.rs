//! What the window shows: one analysed project, its icons, and a fixed place for every file.

use crate::disk;
use eframe::egui::{pos2, vec2, Color32, ColorImage, Pos2, Rect, Vec2};
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::time::Instant;
use vines_core::analyze::*;
use vines_core::model::*;
use vines_core::pkg::{Source, Table};
use vines_core::util::{dir_name, file_name, Map as Fast};
use vines_core::{demo, report};

/// Index into [`crate::theme::WIRES`].
pub type Wire = u8;
pub const CONTAINS: Wire = 3;
pub const BROKEN: Wire = 5;

pub fn wire_of(r: Role) -> Wire {
    match r {
        Role::Call | Role::Launch | Role::Variable | Role::Resource => 0,
        Role::TypeDef => 1,
        Role::Class | Role::Parent => 2,
        Role::Member | Role::Owner => CONTAINS,
        Role::Dll | Role::Assembly | Role::ActiveX => 4,
    }
}

/// Neighbours of every node, with the reason, in one flat list.
pub struct Links {
    ix: Vec<u32>,
    to: Vec<(u32, Wire)>,
}
impl Links {
    fn build(n: usize, mut e: Vec<(u32, u32, Wire)>) -> Links {
        // One line per pair. A real use beats mere membership.
        e.par_sort_unstable_by_key(|x| (x.0, x.1, x.2 == CONTAINS, x.2));
        e.dedup_by_key(|x| (x.0, x.1));
        let mut ix = vec![0u32; n + 1];
        for x in &e {
            ix[x.0 as usize + 1] += 1;
        }
        for i in 0..n {
            ix[i + 1] += ix[i];
        }
        Links { ix, to: e.into_iter().map(|x| (x.1, x.2)).collect() }
    }
    pub fn of(&self, n: u32) -> &[(u32, Wire)] {
        &self.to[self.ix[n as usize] as usize..self.ix[n as usize + 1] as usize]
    }
}

pub struct Model {
    pub a: Analysis,
    pub name: String,
    /// Folder that paths start from. Empty for the sample.
    pub root: PathBuf,
    pub ready: bool,
    pub verdict: String,
    /// The LabVIEW installation that add-ons were checked against.
    pub checked: Option<String>,
    pub took: f32,
    /// Lower-case name and path, for searching.
    pub low: Vec<(String, String)>,
    /// 0 fine, 1 warning, 2 error.
    pub mark: Vec<u8>,
    /// Ships with LabVIEW, so it is hidden unless asked for.
    pub builtin: Vec<bool>,
    pub uses: Links,
    pub used_by: Links,
    /// Position in the icon sheet, or `u32::MAX` for files that have no picture of their own.
    pub cell: Vec<u32>,
    pub sheet_rows: u32,
    pub map: Map,
    /// The same cards the other way: libraries only, or with every file.
    pub other: Map,
}

pub struct Loaded {
    pub m: Model,
    pub sheet: ColorImage,
}

pub enum What {
    Path(PathBuf),
    Sample,
}

/// Runs on its own thread, so the window never waits.
pub fn load(what: &What, labview: Option<&str>, watch: &disk::Progress) -> Result<Loaded, String> {
    let t = Instant::now();
    let (recs, root) = match what {
        What::Path(p) => (disk::read_watched(p, watch)?, p.clone()),
        What::Sample => (demo::records(), PathBuf::new()),
    };
    if watch.stop.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(String::new());
    }
    if recs.is_empty() {
        return Err(
            "There are no LabVIEW files in there. Choose the folder that holds the .lvproj or .vi files.".into()
        );
    }
    let mut table = Table::default();
    let own = root.join("vines-packages.txt");
    if let (true, Ok(s)) = (root.is_dir(), std::fs::read_to_string(&own)) {
        table.add(&s).map_err(|e| format!("{}: {e}", own.display()))?;
    }
    let min = recs.iter().filter(|f| f.kind.is_vi()).filter_map(|f| f.version).max().map(|v| v.product());
    let lv = match labview {
        Some(w) if !matches!(what, What::Sample) => disk::LabView::open(w, min).ok(),
        _ => None,
    };
    let exists = |p: &str| root.join(p).exists();
    let a = analyze(
        recs,
        Options {
            table: Some(table),
            install: lv.as_ref().map(|l| l as &dyn Install),
            exists: root.is_dir().then_some(&exists as &dyn Fn(&str) -> bool),
        },
    );
    let checked = lv.map(|l| file_name(&l.dir.to_string_lossy().replace('\\', "/")).to_string());
    Ok(build(a, title(what, &root), root.clone(), checked, t))
}

fn title(w: &What, root: &Path) -> String {
    match w {
        What::Sample => "Sample project".into(),
        What::Path(_) => {
            root.file_name().map_or_else(|| root.display().to_string(), |s| s.to_string_lossy().into_owned())
        }
    }
}

fn build(a: Analysis, name: String, root: PathBuf, checked: Option<String>, t: Instant) -> Loaded {
    let n = a.nodes.len();
    let nf = a.files.len();
    let mut mark = vec![0u8; n];
    for f in &a.findings {
        let v = match f.severity {
            Severity::Error => 2,
            // Shared names and loops say little about any one file.
            Severity::Warning if f.nodes.len() < 200 => 1,
            _ => continue,
        };
        f.nodes.iter().for_each(|&i| mark[i as usize] = mark[i as usize].max(v));
    }
    let builtin: Vec<bool> = a
        .nodes
        .iter()
        .map(|x| match x.kind {
            NodeKind::External | NodeKind::Dll | NodeKind::ActiveX => {
                x.package.is_none_or(|p| a.packages[p as usize].source == Source::LabVIEW)
                    && x.kind == NodeKind::External
            }
            _ => false,
        })
        .collect();
    let bad = |i: u32| match a.nodes[i as usize].kind {
        NodeKind::Missing => true,
        NodeKind::Outside => a.nodes[i as usize].installed != Some(true),
        NodeKind::External => a.nodes[i as usize].installed == Some(false),
        _ => false,
    };
    let wire = |e: &Edge| if bad(e.to) { BROKEN } else { wire_of(e.role) };
    let uses =
        Links::build(n, a.edges.iter().filter(|e| e.role != Role::Owner).map(|e| (e.from, e.to, wire(e))).collect());
    let used_by = Links::build(
        n,
        a.edges
            .iter()
            .filter(|e| !matches!(e.role, Role::Owner | Role::Member))
            .map(|e| (e.to, e.from, wire(e)))
            .collect(),
    );
    let low = a.nodes.par_iter().map(|x| (x.name.to_lowercase(), x.path.to_lowercase())).collect();
    let (cell, sheet, sheet_rows) = icons(&a, nf);
    let (ready, verdict) = report::verdict(&a);
    #[cfg(feature = "bench")]
    eprintln!("before the map {:?}", t.elapsed());
    let (map, other) = Map::new(&a, &builtin, &uses, &mark);
    #[cfg(feature = "bench")]
    eprintln!("after the map {:?}", t.elapsed());
    let m = Model {
        a,
        name,
        root,
        ready,
        verdict,
        checked,
        took: t.elapsed().as_secs_f32(),
        low,
        mark,
        builtin,
        uses,
        used_by,
        cell,
        sheet_rows,
        map,
        other,
    };
    Loaded { m, sheet }
}

impl Model {
    pub fn files(&self) -> u32 {
        self.a.files.len() as u32
    }
    pub fn node(&self, i: u32) -> &Node {
        &self.a.nodes[i as usize]
    }
    pub fn file(&self, i: u32) -> Option<&FileRec> {
        self.a.files.get(i as usize)
    }
    pub fn source(&self, i: u32) -> Option<&vines_core::pkg::Package> {
        self.node(i).package.map(|p| &self.a.packages[p as usize])
    }
    /// Shortest chain of calls from a top-level file to this one.
    pub fn chain(&self, to: u32) -> Option<Vec<u32>> {
        let n = self.a.nodes.len();
        let mut prev = vec![u32::MAX; n];
        // Start from files that list something real, and prefer VIs over tests and sequences.
        let mut q: Vec<u32> = self.a.entries.clone();
        q.extend((0..self.files()).filter(|&i| self.a.files[i as usize].kind == Kind::Sequence));
        q.iter().for_each(|&e| prev[e as usize] = e);
        let mut k = 0;
        while k < q.len() {
            let x = q[k];
            k += 1;
            if x == to {
                let mut p = vec![to];
                let mut c = to;
                while prev[c as usize] != c {
                    c = prev[c as usize];
                    p.push(c);
                }
                p.reverse();
                return Some(p);
            }
            for &(y, _) in self.uses.of(x) {
                if prev[y as usize] == u32::MAX {
                    prev[y as usize] = x;
                    q.push(y);
                }
            }
        }
        None
    }
    /// Best matches first: name starts with the text, then name, then folder.
    pub fn search(&self, q: &str, max: usize) -> Vec<u32> {
        let words: Vec<String> = q.to_lowercase().replace('\\', "/").split_whitespace().map(String::from).collect();
        if words.is_empty() {
            return vec![];
        }
        let mut v: Vec<(u8, usize, u32)> = self
            .low
            .par_iter()
            .enumerate()
            .filter_map(|(i, (name, path))| {
                if !words.iter().all(|w| name.contains(w.as_str()) || path.contains(w.as_str())) {
                    return None;
                }
                let far = (i >= self.a.files.len()) as u8;
                let rank = if name.starts_with(&words[0]) {
                    0
                } else if name.contains(&words[0]) {
                    2
                } else {
                    4
                };
                Some((rank + far, name.len(), i as u32))
            })
            .collect();
        v.par_sort_unstable();
        v.truncate(max);
        v.into_iter().map(|x| x.2).collect()
    }
}

// ------------------------------------------------------------------ icons

/// Icons per row of the sheet.
pub const ACROSS: u32 = 64;

/// The palette behind LabVIEW's 256-colour icons: a 6 x 6 x 6 cube, then four ramps.
fn palette() -> [Color32; 256] {
    let l = [255u8, 204, 153, 102, 51, 0];
    let t = [238u8, 221, 187, 170, 136, 119, 85, 68, 34, 17];
    let mut p = [Color32::BLACK; 256];
    for i in 0..215 {
        p[i] = Color32::from_rgb(l[i / 36], l[i / 6 % 6], l[i % 6]);
    }
    for (k, &v) in t.iter().enumerate() {
        p[215 + k] = Color32::from_rgb(v, 0, 0);
        p[225 + k] = Color32::from_rgb(0, v, 0);
        p[235 + k] = Color32::from_rgb(0, 0, v);
        p[245 + k] = Color32::from_gray(v);
    }
    p[0] = Color32::WHITE;
    p
}

/// Every distinct icon once, side by side.
fn icons(a: &Analysis, nf: usize) -> (Vec<u32>, ColorImage, u32) {
    let mut cell = vec![u32::MAX; a.nodes.len()];
    let mut seen: Fast<&[u8; 1024], u32> = Fast::default();
    let mut order: Vec<&[u8; 1024]> = Vec::new();
    for (i, f) in a.files.iter().enumerate().take(nf) {
        let Some(b) = f.icon.as_deref().filter(|b| b.iter().any(|&v| v != 0)) else { continue };
        let k = *seen.entry(b).or_insert_with(|| {
            order.push(b);
            order.len() as u32 - 1
        });
        // Beyond this the sheet would be too tall for some graphics cards.
        cell[i] = if k < ACROSS * 500 { k } else { u32::MAX };
    }
    order.truncate(ACROSS as usize * 500);
    let rows = (order.len() as u32).div_ceil(ACROSS).max(1);
    let w = ACROSS as usize * 32;
    let mut px = vec![Color32::TRANSPARENT; w * rows as usize * 32];
    let pal = palette();
    px.par_chunks_mut(w * 32).zip(order.par_chunks(ACROSS as usize)).for_each(|(strip, row)| {
        for (k, b) in row.iter().enumerate() {
            for y in 0..32 {
                for x in 0..32 {
                    strip[y * w + k * 32 + x] = pal[b[y * 32 + x] as usize];
                }
            }
        }
    });
    (cell, ColorImage::new([w, rows as usize * 32], px), rows)
}

// ------------------------------------------------------------------ the map

pub const ROW: f32 = 24.0;
pub const HEAD: f32 = 32.0;
const PAD: f32 = 6.0;
/// Room for wires between two columns of cards.
const LANE: f32 = 44.0;
const GAP: f32 = 14.0;
/// Room between two stacks of cards in the same column.
const SIDE: f32 = 30.0;

/// Height of a card that shows only its name.
pub const TILE: f32 = 34.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    Library,
    Class,
    Folder,
    Package(Source),
    System,
    Lost,
    Asked,
}

#[derive(Clone)]
pub struct Card {
    pub title: String,
    pub look: Look,
    /// The library file itself, or the package.
    pub node: Option<u32>,
    pub package: Option<u32>,
    pub rows: Vec<u32>,
    pub rect: Rect,
    /// Width of one column of rows, and rows in it.
    pub wide: f32,
    pub tall: usize,
    /// Files in it that are missing, and files with something else to fix.
    pub gone: u32,
    pub warn: u32,
}
impl Card {
    pub fn row(&self, k: usize) -> Rect {
        let (c, r) = (k / self.tall, k % self.tall);
        let p = self.rect.min + vec2(c as f32 * self.wide, HEAD + PAD / 2.0 + r as f32 * ROW);
        Rect::from_min_size(p, vec2(self.wide, ROW))
    }
    pub fn hit(&self, p: Pos2) -> Option<u32> {
        let q = p - self.rect.min - vec2(0.0, HEAD + PAD / 2.0);
        if q.y < 0.0 || q.x < 0.0 {
            return None;
        }
        let (c, r) = ((q.x / self.wide) as usize, (q.y / ROW) as usize);
        (r < self.tall).then(|| self.rows.get(c * self.tall + r).copied()).flatten()
    }
}

/// Cards in columns, from the files that start everything on the left to what they rest on.
/// Nothing here depends on chance, so a project always looks the same.
#[derive(Clone)]
pub struct Map {
    /// Only the names of the libraries, for projects too large to show every file at once.
    pub shut: bool,
    pub cards: Vec<Card>,
    /// `(card, row)` of each node.
    pub at: Vec<(u32, u32)>,
    pub bands: Vec<(f32, String)>,
    pub size: Vec2,
}
/// The room a map usually gets, for choosing its shape.
const VIEW: Vec2 = vec2(1080.0, 530.0);
pub const NOWHERE: u32 = u32::MAX;

impl Map {
    fn new(a: &Analysis, builtin: &[bool], uses: &Links, mark: &[u8]) -> (Map, Map) {
        let nf = a.files.len();
        let home = homes(&a.files, &a.edges);
        let mut cards: Vec<Card> = Vec::new();
        let mut by: Fast<(u8, String), u32> = Fast::default();
        let mut at = vec![(NOWHERE, 0u32); a.nodes.len()];
        let mut put = |key: (u8, String), make: &dyn Fn() -> Card, i: u32, cards: &mut Vec<Card>| {
            let k = *by.entry(key).or_insert_with(|| {
                cards.push(make());
                cards.len() as u32 - 1
            });
            cards[k as usize].rows.push(i);
            at[i as usize].0 = k;
        };
        let new = |title: String, look, node, package| Card {
            title,
            look,
            node,
            package,
            rows: vec![],
            rect: Rect::NOTHING,
            wide: 0.0,
            tall: 1,
            gone: 0,
            warn: 0,
        };
        for (i, f) in a.files.iter().enumerate() {
            let lib = if f.kind.is_lib() { i as u32 } else { home[i] };
            let l = &a.files[lib as usize];
            if l.kind.is_lib() {
                let look = if l.kind == Kind::Library { Look::Library } else { Look::Class };
                let name = l.name().rsplit_once('.').map_or(l.name(), |x| x.0).to_string();
                put((0, lib.to_string()), &|| new(name.clone(), look, Some(lib), None), i as u32, &mut cards);
            } else {
                let d = dir_name(&f.path).trim_end_matches('/').to_string();
                let name = if d.is_empty() { "Project folder".into() } else { file_name(&d).to_string() };
                put((1, d), &|| new(name.clone(), Look::Folder, None, None), i as u32, &mut cards);
            }
        }
        // Outside the project: only what project files name themselves.
        let mut direct = vec![false; a.nodes.len()];
        for i in 0..nf as u32 {
            uses.of(i).iter().for_each(|x| direct[x.0 as usize] = true);
        }
        for i in nf..a.nodes.len() {
            let n = &a.nodes[i];
            let gone = matches!(n.kind, NodeKind::Missing) || n.kind == NodeKind::Outside && n.installed != Some(true);
            if !direct[i] || builtin[i] && n.installed != Some(false) {
                continue;
            }
            let i = i as u32;
            if gone {
                put((2, String::new()), &|| new("Missing files".into(), Look::Lost, None, None), i, &mut cards);
            } else if builtin[i as usize] {
                put(
                    (2, "LabVIEW".into()),
                    &|| new("Missing from LabVIEW".into(), Look::Lost, None, None),
                    i,
                    &mut cards,
                );
            } else if n.kind == NodeKind::Searched {
                put(
                    (3, String::new()),
                    &|| new("TestStand looks for these elsewhere".into(), Look::Asked, None, None),
                    i,
                    &mut cards,
                );
            } else if let Some(p) = n.package.filter(|&p| a.packages[p as usize].source != Source::LabVIEW) {
                let q = &a.packages[p as usize];
                put((4, p.to_string()), &|| new(q.name.clone(), Look::Package(q.source), None, Some(p)), i, &mut cards);
            } else {
                put(
                    (5, String::new()),
                    &|| new("DLLs, .NET and ActiveX".into(), Look::System, None, None),
                    i,
                    &mut cards,
                );
            }
        }
        drop(put);
        let key = |i: u32| (Some(i) != None, a.nodes[i as usize].name.to_lowercase());
        cards.par_iter_mut().for_each(|c| {
            let own = c.node;
            c.rows.sort_by_cached_key(|&i| (Some(i) != own, key(i)));
            c.gone = c.rows.iter().filter(|&&i| mark[i as usize] == 2).count() as u32;
            c.warn = c.rows.iter().filter(|&&i| mark[i as usize] == 1).count() as u32;
        });
        for (k, c) in cards.iter().enumerate() {
            for (r, &i) in c.rows.iter().enumerate() {
                at[i as usize] = (k as u32, r as u32);
            }
        }
        let mut open = Map { shut: false, cards, at, bands: vec![], size: Vec2::ZERO };
        let mut shut = Map { shut: true, ..open.clone() };
        let scale = open.place(a, uses, &mut shut);
        // Show every file while the names can still be read. After that, the libraries.
        if scale < 0.5 && open.cards.len() >= 8 {
            (shut, open)
        } else {
            (open, shut)
        }
    }

    /// Arranges both maps. Returns how large this one appears in a usual window.
    fn place(&mut self, a: &Analysis, uses: &Links, shut: &mut Map) -> f32 {
        let n = self.cards.len();
        let nf = a.files.len() as u32;
        let mut e: Vec<(u32, u32)> = Vec::new();
        for i in 0..nf {
            if a.files[i as usize].kind == Kind::Project {
                continue;
            }
            for &(j, w) in uses.of(i) {
                let (x, y) = (self.at[i as usize].0, self.at[j as usize].0);
                if w != CONTAINS && x != y && x != NOWHERE && y != NOWHERE {
                    e.push((x, y));
                }
            }
        }
        e.sort_unstable();
        e.dedup();
        let out = Adj::build(n, e.iter().copied());
        // Cards that need each other share a column.
        let mut comp = vec![NOWHERE; n];
        let mut size = 0u32;
        for c in components(&out) {
            c.iter().for_each(|&x| comp[x as usize] = size);
            size += 1;
        }
        for x in comp.iter_mut().filter(|x| **x == NOWHERE) {
            *x = size;
            size += 1;
        }
        let ce: Vec<(u32, u32)> =
            e.iter().map(|x| (comp[x.0 as usize], comp[x.1 as usize])).filter(|x| x.0 != x.1).collect();
        let (down, up) =
            (Adj::build(size as usize, ce.iter().copied()), Adj::build(size as usize, ce.iter().map(|x| (x.1, x.0))));
        let mut wait: Vec<u32> = (0..size).map(|i| up.of(i).len() as u32).collect();
        let mut q: Vec<u32> = (0..size).filter(|&i| wait[i as usize] == 0).collect();
        let mut level = vec![0u32; size as usize];
        let mut k = 0;
        while k < q.len() {
            let x = q[k];
            k += 1;
            for &y in down.of(x) {
                level[y as usize] = level[y as usize].max(level[x as usize] + 1);
                wait[y as usize] -= 1;
                if wait[y as usize] == 0 {
                    q.push(y);
                }
            }
        }
        // A tool that only one deep card uses belongs next to it, not at the far left.
        let mut start = vec![false; size as usize];
        for &i in &a.entries {
            if self.at[i as usize].0 != NOWHERE {
                start[comp[self.at[i as usize].0 as usize] as usize] = true;
            }
        }
        for &x in q.iter().rev() {
            if !start[x as usize] {
                if let Some(l) = down.of(x).iter().map(|&y| level[y as usize]).min() {
                    level[x as usize] = level[x as usize].max(l.saturating_sub(1));
                }
            }
        }
        let deep = level.iter().copied().max().unwrap_or(0);
        // Bands: called code by depth, then loose files, add-ons, and what is not here.
        let inn = Adj::build(n, e.iter().map(|x| (x.1, x.0)));
        let band: Vec<u32> = (0..n)
            .map(|c| match self.cards[c].look {
                Look::Lost | Look::Asked | Look::Package(_) | Look::System => deep + 3,
                _ if out.of(c as u32).is_empty()
                    && inn.of(c as u32).is_empty()
                    && !start[comp[c] as usize]
                    && deep > 0 =>
                {
                    deep + 2
                }
                _ => level[comp[c] as usize],
            })
            .collect();
        for c in &mut self.cards {
            let long = c.rows.iter().map(|&i| a.nodes[i as usize].name.chars().count()).max().unwrap_or(0);
            let long = (long as f32 * 6.9 + 44.0).max(c.title.chars().count() as f32 * 7.9 + 40.0);
            c.wide = long.clamp(112.0, 246.0).round();
        }
        // Try a few heights and keep the one that shows the project largest in a window.
        let mut tall: Vec<f32> = (0..26).map(|k| 330.0 * 1.22f32.powi(k)).collect();
        let area: f32 =
            self.cards.iter().map(|c| (c.wide + SIDE) * (c.rows.len() as f32 * ROW + HEAD + GAP + PAD)).sum();
        tall.retain(|h| *h > area.sqrt() * 0.4 && *h < area.sqrt() * 2.2 + 700.0);
        let best = tall
            .iter()
            .map(|&h| {
                let s = self.arrange(h, &band, &inn, deep);
                ((VIEW.x / s.x).min(VIEW.y / s.y), h)
            })
            .max_by(|a, b| a.0.total_cmp(&b.0));
        self.size = self.arrange(best.map_or(900.0, |x| x.1), &band, &inn, deep);

        // Small maps keep the letters at a readable size, so their tiles have to be wider.
        let longest = {
            let mut v: Vec<usize> = shut.cards.iter().map(|c| c.title.chars().count()).collect();
            v.sort_unstable();
            v.get(v.len() * 9 / 10).copied().unwrap_or(8).min(30) as f32
        };
        let mut best = (0f32, 0f32, 10f32, 1f32);
        for extra in [1.0, 1.2, 1.45, 1.75] {
            for k in 4..70 {
                // It cannot come out larger than its height allows.
                if best.0 > 0.0 && VIEW.y / (k as f32 * (TILE + 8.0)) < best.0 {
                    break;
                }
                let s = shut.tiles(k as f32 * (TILE + 8.0), extra, &band, &inn, deep);
                let z = (VIEW.x / s.x).min(VIEW.y / s.y).min(1.0);
                let room = shut.cards.first().map_or(1.0, |c| c.wide) * z
                    - 20.0 * z.max(0.4)
                    - if z > 0.55 { 26.0 } else { 0.0 };
                let fits = (room / (longest * (14.0 * z).max(10.5) * 0.58)).min(1.0);
                let p = (z * fits * fits, -s.y / s.x, k as f32, extra);
                if (p.0, p.1) > (best.0, best.1) || best.0 == 0.0 {
                    best = p;
                }
            }
        }
        shut.size = shut.tiles(best.2 * (TILE + 8.0), best.3, &band, &inn, deep);
        (VIEW.x / self.size.x).min(VIEW.y / self.size.y)
    }

    /// Lays out names only, in reading order: whatever calls stands left of, or above, what
    /// it calls. Levels share a column when they are short, so the names stay large.
    fn tiles(&mut self, high: f32, extra: f32, band: &[u32], inn: &Adj, deep: u32) -> Vec2 {
        let n = self.cards.len();
        let wide = self
            .cards
            .iter()
            .map(|c| c.title.chars().count() as f32 * 7.9 + 58.0)
            .fold(150.0, f32::max)
            .min(236.0)
            .round()
            * extra;
        self.bands.clear();
        let mut order: Vec<u32> = (0..n as u32).collect();
        order.sort_by_key(|&c| band[c as usize]);
        let (mut x, mut y, mut bottom, mut k) = (0f32, 0f32, 0f32, 0);
        let mut mid = vec![0f32; n];
        while k < n {
            let b = band[order[k] as usize];
            let end = order[k..].iter().position(|&c| band[c as usize] != b).map_or(n, |p| k + p);
            let pull = |c: u32| {
                let v: Vec<f32> =
                    inn.of(c).iter().filter(|&&p| band[p as usize] < b).map(|&p| mid[p as usize]).collect();
                if v.is_empty() {
                    f32::MAX
                } else {
                    v.iter().sum::<f32>() / v.len() as f32
                }
            };
            let mut list: Vec<(bool, f32, u32)> =
                order[k..end].iter().map(|&c| (self.cards[c as usize].look != Look::Lost, pull(c), c)).collect();
            list.sort_by(|p, q| {
                let c = |i: u32| &self.cards[i as usize];
                p.0.cmp(&q.0)
                    .then(p.1.total_cmp(&q.1))
                    .then(c(q.2).rows.len().cmp(&c(p.2).rows.len()))
                    .then(c(p.2).title.cmp(&c(q.2).title))
            });
            let need = list.len() as f32 * (TILE + 8.0);
            if y > 0.0 && (b > deep || y > high * 0.5 && y + need > high) {
                x += wide + LANE;
                y = 0.0;
            }
            let title = match b.checked_sub(deep) {
                Some(3) => "Outside this project",
                Some(2) => "On their own",
                _ if b == 0 => "Starts here",
                _ => "",
            };
            if y == 0.0 {
                self.bands.push((x, title.into()));
            }
            for &(_, _, c) in &list {
                if y > 0.0 && y + TILE > high {
                    x += wide + LANE;
                    y = 0.0;
                }
                let card = &mut self.cards[c as usize];
                (card.wide, card.tall) = (wide, 1);
                card.rect = Rect::from_min_size(pos2(x, y), vec2(wide, TILE));
                mid[c as usize] = y;
                y += TILE + 8.0;
                bottom = bottom.max(y - 8.0);
            }
            k = end;
        }
        vec2(x + wide, bottom.max(1.0))
    }

    /// Puts every card in its place for stacks of about this height, and returns the size.
    fn arrange(&mut self, high: f32, band: &[u32], inn: &Adj, deep: u32) -> Vec2 {
        let n = self.cards.len();
        for c in &mut self.cards {
            let most = (((high - HEAD - PAD) / ROW).max(6.0)) as usize;
            let cols = c.rows.len().div_ceil(most).max(1);
            c.tall = c.rows.len().div_ceil(cols).max(1);
            c.rect = Rect::from_min_size(Pos2::ZERO, vec2(c.wide * cols as f32, c.tall as f32 * ROW + HEAD + PAD));
        }
        self.bands.clear();
        let mut order: Vec<u32> = (0..n as u32).collect();
        order.sort_by_key(|&c| band[c as usize]);
        let (mut x, mut bottom) = (0f32, 0f32);
        let mut mid = vec![0f32; n];
        let mut k = 0;
        while k < n {
            let b = band[order[k] as usize];
            let end = order[k..].iter().position(|&c| band[c as usize] != b).map_or(n, |p| k + p);
            let list = &order[k..end];
            // Next to whatever already placed cards point at it, so wires stay short and cross
            // less. What is missing comes first.
            let pull = |c: u32| {
                let v: Vec<f32> =
                    inn.of(c).iter().filter(|&&p| band[p as usize] < b).map(|&p| mid[p as usize]).collect();
                if v.is_empty() {
                    f32::MAX
                } else {
                    v.iter().sum::<f32>() / v.len() as f32
                }
            };
            let first = |c: u32| match self.cards[c as usize].look {
                Look::Lost => 0,
                Look::Asked => 1,
                _ => 2,
            };
            let mut list: Vec<(i32, f32, u32)> = list.iter().map(|&c| (first(c), pull(c), c)).collect();
            list.sort_by(|p, q| {
                let c = |i: u32| &self.cards[i as usize];
                p.0.cmp(&q.0)
                    .then(p.1.total_cmp(&q.1))
                    .then(c(q.2).rows.len().cmp(&c(p.2).rows.len()))
                    .then(c(p.2).title.cmp(&c(q.2).title))
            });
            let title = match b.checked_sub(deep) {
                Some(3) => "Outside this project",
                Some(2) => "On their own",
                _ if b == 0 => "Starts here",
                _ if b == deep => "Lowest level",
                _ => "",
            };
            self.bands.push((x, title.into()));
            let (mut y, mut wide) = (0f32, 0f32);
            for &(_, _, c) in &list {
                let s = self.cards[c as usize].rect.size();
                if y > 0.0 && y + s.y > high {
                    x += wide + SIDE;
                    y = 0.0;
                    wide = 0.0;
                }
                self.cards[c as usize].rect = Rect::from_min_size(pos2(x, y), s);
                mid[c as usize] = y + s.y / 2.0;
                y += s.y + GAP;
                wide = wide.max(s.x);
                bottom = bottom.max(y - GAP);
            }
            x += wide + LANE;
            k = end;
        }
        vec2((x - LANE).max(1.0), bottom.max(1.0))
    }

    pub fn row(&self, i: u32) -> Option<Rect> {
        let (c, r) = self.at[i as usize];
        let card = self.cards.get(c as usize)?;
        Some(if self.shut { card.rect } else { card.row(r as usize) })
    }
}

/// Picture and colour for files that have no icon of their own.
pub fn badge(m: &Model, i: u32) -> (Color32, &'static str) {
    let n = m.node(i);
    let h = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
    if let Some(f) = m.file(i) {
        return match f.kind {
            Kind::Library => (h(0x4d83c4), "LIB"),
            Kind::Class => (h(0xa8432f), "CLS"),
            Kind::Project => (h(0x5d6470), "PRJ"),
            Kind::XControl => (h(0x3f8f73), "XCT"),
            Kind::XNode => (h(0x3f8f73), "XND"),
            Kind::Packed => (h(0x6a55a8), "PPL"),
            Kind::Dll => (h(0xb8660c), "DLL"),
            Kind::Exe => (h(0xb8660c), "EXE"),
            Kind::Sequence => (h(0x2d8f49), "SEQ"),
            _ => (h(0x7a818d), "VI"),
        };
    }
    match n.kind {
        NodeKind::Missing | NodeKind::Outside => (h(0xc01326), "?"),
        NodeKind::Searched => (h(0xa86400), "?"),
        NodeKind::Dll => (h(0xb8660c), "DLL"),
        NodeKind::Assembly => (h(0x5b3fa6), ".N"),
        NodeKind::ActiveX => (h(0x5b3fa6), "COM"),
        NodeKind::Variable => (h(0x1c7f78), "VAR"),
        _ => match m.source(i).map(|p| p.source) {
            Some(Source::Ni) => (h(0xf2c318), "NI"),
            Some(Source::Vipm) => (h(0x2f7fd6), "PM"),
            Some(Source::Unknown) => (h(0xb8590e), "?"),
            _ => (h(0x7a818d), "VI"),
        },
    }
}
