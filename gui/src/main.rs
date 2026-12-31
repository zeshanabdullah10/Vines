//! Vines for Windows: one window that shows what a LabVIEW project needs.
#![windows_subsystem = "windows"]

mod app;
#[path = "../../cli/src/disk.rs"]
#[allow(dead_code)]
mod disk;
mod map;
mod model;
mod theme;
mod trace;

use eframe::egui::{self, *};
use model::{Look, Model, ACROSS, CONTAINS, NOWHERE};
use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::Arc;
use theme::*;

/// An open project.
pub struct Doc {
    pub m: Model,
    pub tex: TextureHandle,
    /// Card names drawn after the icons, so nothing covers them.
    pub late: RefCell<Vec<(Rect, CornerRadius, Color32, Arc<Galley>, Rect)>>,
}

#[derive(Clone, PartialEq, Default, Debug)]
pub enum Sel {
    #[default]
    None,
    Node(u32),
    Card(u32),
    /// A named group of files, such as everything one finding is about.
    Set(String, Vec<u32>),
}

/// What the views ask the window to do.
pub enum Act {
    /// The flag says whether the map should bring it into view.
    Select(Sel, bool),
    Trace(u32),
    Hover(u32),
    /// Text for the line at the foot of the window.
    Say(String),
    Reveal(u32),
    Launch(u32),
    Copy(String),
    View(app::View),
    /// Libraries only, or every file.
    Shut(bool),
    /// The whole map.
    Fit,
}

/// The files and wires that stand out while something is selected.
#[derive(Default)]
pub struct Focus {
    pub on: HashSet<u32>,
    pub cards: HashSet<u32>,
    pub wires: Vec<(u32, u32, u8)>,
    pub main: Option<u32>,
}
impl Focus {
    pub fn new(m: &Model, s: &Sel) -> Focus {
        let mut f = Focus::default();
        let map = &m.map;
        let shown = |i: u32| map.at[i as usize].0 != NOWHERE;
        match s {
            Sel::None => {}
            Sel::Set(_, v) => {
                f.on.extend(v.iter().filter(|&&i| shown(i)));
                f.between(m);
            }
            Sel::Node(i) => {
                f.main = Some(*i);
                f.on.insert(*i);
                for &(j, w) in m.used_by.of(*i).iter().filter(|x| shown(x.0)) {
                    f.on.insert(j);
                    f.wires.push((j, *i, w));
                }
                for &(j, w) in m.uses.of(*i).iter().filter(|x| shown(x.0)) {
                    f.on.insert(j);
                    if w != CONTAINS {
                        f.wires.push((*i, j, w));
                    }
                }
                if !shown(*i) {
                    f.wires.clear();
                }
            }
            Sel::Card(c) => {
                f.cards.insert(*c);
                for &i in &map.cards[*c as usize].rows {
                    f.on.insert(i);
                    let away = |j: u32| shown(j) && map.at[j as usize].0 != *c;
                    for &(j, w) in m.used_by.of(i).iter().filter(|x| away(x.0) && x.1 != CONTAINS) {
                        f.on.insert(j);
                        f.wires.push((j, i, w));
                    }
                    for &(j, w) in m.uses.of(i).iter().filter(|x| away(x.0) && x.1 != CONTAINS) {
                        f.on.insert(j);
                        f.wires.push((i, j, w));
                    }
                }
            }
        }
        f.cards.extend(f.on.iter().map(|&i| map.at[i as usize].0).filter(|&c| c != NOWHERE));
        if map.shut {
            // One wire between two libraries, however many files are behind it.
            let mut seen = HashSet::new();
            f.wires.sort_unstable_by_key(|x| (x.2 != model::BROKEN, x.2));
            f.wires.retain(|x| {
                let (a, b) = (map.at[x.0 as usize].0, map.at[x.1 as usize].0);
                a != b && seen.insert((a, b))
            });
        }
        f
    }

    /// The links that explain a group of files: who calls the missing ones, and what ties
    /// the others to each other.
    fn between(&mut self, m: &Model) {
        let map = &m.map;
        let mut set: Vec<u32> = self.on.iter().copied().collect();
        set.sort_unstable();
        if set.len() > 400 {
            return;
        }
        for &i in set.iter().filter(|&&i| m.mark[i as usize] == 2) {
            for &(j, w) in m.used_by.of(i).iter().filter(|x| map.at[x.0 as usize].0 != NOWHERE) {
                self.on.insert(j);
                self.wires.push((j, i, w));
            }
        }
        // Libraries are tied together by the files inside them.
        let whole: HashSet<u32> = set
            .iter()
            .map(|&i| map.at[i as usize].0)
            .filter(|&c| map.cards[c as usize].node.is_some_and(|n| self.on.contains(&n)))
            .collect();
        let from: Vec<u32> = if whole.len() > 1 {
            whole.iter().flat_map(|&c| map.cards[c as usize].rows.iter().copied()).collect()
        } else {
            set
        };
        for &i in &from {
            for &(j, w) in m.uses.of(i).iter().filter(|x| x.1 != CONTAINS && x.0 != i && m.mark[x.0 as usize] != 2) {
                let (a, b) = (map.at[i as usize].0, map.at[j as usize].0);
                if b != NOWHERE
                    && if whole.len() > 1 {
                        a != b && whole.contains(&b)
                    } else {
                        self.on.contains(&i) && self.on.contains(&j)
                    }
                {
                    self.wires.push((i, j, w));
                }
            }
        }
        for &(a, b, _) in &self.wires {
            self.on.insert(a);
            self.on.insert(b);
        }
    }
}

/// File name as LabVIEW people say it.
pub fn short(n: &str) -> &str {
    n.strip_suffix(".vi").or_else(|| n.strip_suffix(".VI")).unwrap_or(n)
}

/// The file's own icon, or a badge that says what it is. Pictures go into `batch` when
/// there is one, so a whole screen of them is a single draw call.
pub fn icon(p: &Painter, d: &Doc, i: u32, r: Rect, alpha: f32, batch: Option<&mut Mesh>, clip: Rect) {
    let k = d.m.cell[i as usize];
    if k != u32::MAX {
        let (w, h) = (ACROSS as f32, d.m.sheet_rows as f32);
        let (x, y) = ((k % ACROSS) as f32, (k / ACROSS) as f32);
        let uv = Rect::from_min_max(pos2(x / w, y / h), pos2((x + 1.0) / w, (y + 1.0) / h));
        let col = Color32::WHITE.gamma_multiply(alpha);
        match batch {
            Some(m) => {
                // Cut to the clip rectangle by hand, because the batch has none of its own.
                let q = r.intersect(clip);
                if q.is_positive() {
                    let fx = |v: f32| uv.left() + (v - r.left()) / r.width() * uv.width();
                    let fy = |v: f32| uv.top() + (v - r.top()) / r.height() * uv.height();
                    m.add_rect_with_uv(
                        q,
                        Rect::from_min_max(pos2(fx(q.left()), fy(q.top())), pos2(fx(q.right()), fy(q.bottom()))),
                        col,
                    );
                }
            }
            None => {
                p.image(d.tex.id(), r, uv, col);
            }
        }
        return;
    }
    let (c, s) = model::badge(&d.m, i);
    p.rect_filled(r, r.width() * 0.12, c.gamma_multiply(alpha));
    if r.width() > 11.0 {
        let px = r.width()
            * if s.len() > 2 {
                0.40
            } else if s.len() > 1 {
                0.5
            } else {
                0.66
            };
        let ink = if c.r() as u32 + c.g() as u32 > 400 { Color32::from_gray(20) } else { Color32::WHITE };
        p.text(r.center(), Align2::CENTER_CENTER, s, strong((px * 2.0).round() / 2.0), ink.gamma_multiply(alpha));
    }
}

/// A flat switch, used for the views and the trace direction.
pub fn tab(ui: &mut Ui, t: &Skin, on: bool, s: &str) -> Response {
    let g = ui.painter().layout_no_wrap(s.to_owned(), if on { strong(13.5) } else { font(13.5) }, t.ink);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 24.0, 30.0), Sense::click());
    let fill = if on {
        t.ink
    } else if resp.hovered() {
        t.hover
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(r, 7.0, fill);
    ui.painter().galley_with_override_text_color(r.center() - g.size() / 2.0, g, if on { t.panel } else { t.ink });
    resp.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, on, s));
    resp
}

/// Right-click menu of a file.
pub fn menu(ui: &mut Ui, d: &Doc, i: u32, act: &mut Vec<Act>) {
    let n = d.m.node(i);
    ui.set_min_width(190.0);
    let mut item = |ui: &mut Ui, s: &str, a: Act| {
        if ui.add(Button::new(s).frame(false).min_size(vec2(190.0, 26.0))).clicked() {
            act.push(a);
            ui.close();
        }
    };
    item(ui, "Trace the calls", Act::Trace(i));
    if d.m.map.at[i as usize].0 != NOWHERE {
        item(ui, "Show on the map", Act::Select(Sel::Node(i), true));
    }
    if d.m.file(i).is_some() && !d.m.root.as_os_str().is_empty() {
        ui.separator();
        item(ui, "Show in folder", Act::Reveal(i));
        item(ui, "Open in LabVIEW", Act::Launch(i));
    }
    ui.separator();
    item(ui, "Copy path", Act::Copy(n.path.clone()));
}

/// Colour of a card, for lists that name packages.
pub fn source_colour(m: &Model, package: u32) -> Color32 {
    use vines_core::pkg::Source;
    match m.a.packages[package as usize].source {
        Source::Ni => Color32::from_rgb(0xf2, 0xc3, 0x18),
        Source::Vipm => Color32::from_rgb(0x2f, 0x7f, 0xd6),
        Source::Unknown => Color32::from_rgb(0xb8, 0x59, 0x0e),
        _ => Color32::from_rgb(0x7a, 0x81, 0x8d),
    }
}
pub fn package_card(m: &Model, package: u32) -> Option<u32> {
    m.map.cards.iter().position(|c| c.package == Some(package) && matches!(c.look, Look::Package(_))).map(|x| x as u32)
}

fn window_icon() -> egui::IconData {
    let raw = include_bytes!("../assets/icon.rgba");
    egui::IconData { rgba: raw.to_vec(), width: 64, height: 64 }
}

fn main() {
    let first = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    // Reading thousands of small files is mostly waiting, so use more threads than cores.
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    let _ = rayon::ThreadPoolBuilder::new().num_threads((cores * 2).clamp(8, 48)).build_global();
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Vines")
            .with_inner_size([1440.0, 880.0])
            .with_min_inner_size([900.0, 560.0])
            .with_icon(window_icon())
            .with_maximized(true)
            .with_drag_and_drop(true),
        centered: true,
        ..Default::default()
    };
    let r = eframe::run_native("Vines", options, Box::new(|cc| Ok(Box::new(app::App::new(cc, first)))));
    if let Err(e) = r {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("Vines could not open its window")
            .set_description(format!(
                "This PC's graphics driver did not provide OpenGL. Updating the driver usually fixes it.\n\n{e}"
            ))
            .show();
    }
}
