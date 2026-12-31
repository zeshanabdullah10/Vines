//! Trace: follow one wire, column by column.

use crate::model::*;
use crate::theme::{self, *};
use crate::{icon, short, Act, Doc, Sel};
use eframe::egui::*;

#[derive(Default)]
pub struct Trace {
    /// The file picked in each column.
    pub trail: Vec<u32>,
    cols: Vec<Vec<(u32, Wire)>>,
    hidden: Vec<usize>,
    /// Follow callers instead of calls.
    pub up: bool,
    pub all: bool,
    /// Put the picked rows back in view.
    jump: bool,
}
const W: f32 = 262.0;
const LANE: f32 = 58.0;
const STEP: f32 = 32.0;

impl Trace {
    pub fn clear(&mut self) {
        *self = Trace { up: self.up, all: self.all, ..Default::default() };
    }
    /// Starts from the top of the project when the file can be reached from there.
    pub fn open(&mut self, m: &Model, i: u32) {
        self.trail = if self.up { vec![i] } else { m.chain(i).unwrap_or_else(|| vec![i]) };
        self.build(m);
    }
    pub fn build(&mut self, m: &Model) {
        self.cols.clear();
        self.hidden.clear();
        let Some(&top) = self.trail.first() else { return };
        let first: Vec<(u32, Wire)> = if !self.up && m.a.entries.contains(&top) {
            let mut v: Vec<u32> = m.a.entries.clone();
            // The ones that load the most come first: that is usually the main VI.
            v.sort_by_key(|&e| {
                (std::cmp::Reverse(m.a.weight.get(e as usize).copied().unwrap_or(0)), m.low[e as usize].0.clone())
            });
            v.into_iter().map(|e| (e, 0)).collect()
        } else {
            vec![(top, 0)]
        };
        self.cols.push(first);
        self.hidden.push(0);
        for k in 0..self.trail.len() {
            let (v, h) = self.next(m, self.trail[k], self.trail.get(k + 1).copied());
            if v.is_empty() && h == 0 {
                break;
            }
            self.cols.push(v);
            self.hidden.push(h);
        }
        self.jump = true;
    }
    fn next(&self, m: &Model, i: u32, keep: Option<u32>) -> (Vec<(u32, Wire)>, usize) {
        let l = if self.up { m.used_by.of(i) } else { m.uses.of(i) };
        let (mut v, mut h) = (Vec::new(), 0);
        for &x in l {
            if m.builtin[x.0 as usize] && !self.all && keep != Some(x.0) && m.node(x.0).installed != Some(false) {
                h += 1;
            } else {
                v.push(x);
            }
        }
        v.sort_by_cached_key(|&(j, w)| {
            (std::cmp::Reverse(m.mark[j as usize] == 2), j >= m.files(), w == CONTAINS, m.low[j as usize].0.clone())
        });
        (v, h)
    }
    fn pick(&mut self, m: &Model, col: usize, i: u32) {
        self.trail.truncate(col);
        self.trail.push(i);
        self.build(m);
    }
}

pub fn show(ui: &mut Ui, d: &Doc, t: &Skin, tr: &mut Trace, act: &mut Vec<Act>) {
    let m = &d.m;
    if tr.trail.is_empty() {
        let mut v = m.a.entries.clone();
        v.sort_by_key(|&e| std::cmp::Reverse(m.a.weight.get(e as usize).copied().unwrap_or(0)));
        let Some(&e) = v.first().or(m.a.entries.first()) else {
            ui.centered_and_justified(|ui| ui.label("Pick a file on the map or in the list, then trace it here."));
            return;
        };
        tr.trail = vec![e];
        tr.build(m);
    }
    let last = *tr.trail.last().unwrap();
    Frame::new().fill(t.canvas).inner_margin(Margin { left: 16, right: 16, top: 10, bottom: 8 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            for (up, s, tip) in [
                (false, "What it uses", "Step from a file to the files it calls"),
                (true, "What uses it", "Step from a file to its callers"),
            ] {
                if crate::tab(ui, t, tr.up == up, s).on_hover_text(tip).clicked() && tr.up != up {
                    tr.up = up;
                    tr.open(m, last);
                }
            }
            ui.add_space(10.0);
            if ui.checkbox(&mut tr.all, "Show LabVIEW's own VIs").changed() {
                tr.build(m);
            }
            ui.add_space(6.0);
            ui.label(RichText::new("Arrow keys step through").color(t.dim));
        });
    });

    // ---- arrow keys
    if ui.memory(|m| m.focused().is_none()) {
        let key = |k| ui.input(|i| i.key_pressed(k));
        let col = tr.trail.len() - 1;
        if key(Key::ArrowRight) {
            if let Some(&(i, _)) = tr.cols.get(col + 1).and_then(|c| c.first()) {
                tr.pick(m, col + 1, i);
                act.push(Act::Select(Sel::Node(i), false));
            }
        } else if key(Key::ArrowLeft) && col > 0 {
            let i = tr.trail[col - 1];
            tr.pick(m, col - 1, i);
            act.push(Act::Select(Sel::Node(i), false));
        } else if key(Key::ArrowDown) || key(Key::ArrowUp) {
            let c = &tr.cols[col];
            if let Some(at) = c.iter().position(|x| x.0 == tr.trail[col]) {
                let to = if key(Key::ArrowDown) { (at + 1).min(c.len() - 1) } else { at.saturating_sub(1) };
                let i = c[to].0;
                if to != at {
                    tr.pick(m, col, i);
                    act.push(Act::Select(Sel::Node(i), false));
                }
            }
        }
    }

    let full = ui.available_rect_before_wrap();
    ui.painter().rect_filled(full, 0.0, t.canvas);
    let jump = std::mem::take(&mut tr.jump);
    let mut chosen = None;
    let n = tr.cols.len();
    let wide = n as f32 * (W + LANE) + 30.0;
    let mut area = ScrollArea::horizontal().id_salt("trace").auto_shrink([false, false]);
    if jump {
        area = area.horizontal_scroll_offset((wide - full.width()).max(0.0));
    }
    area.show(ui, |ui| {
        let high = ui.available_height();
        let (all, _) = ui.allocate_exact_size(vec2(wide.max(full.width()), high), Sense::hover());
        let mut from: Option<(Rect, Rect)> = None;
        for k in 0..n {
            let col = Rect::from_min_size(all.min + vec2(16.0 + k as f32 * (W + LANE), 6.0), vec2(W, high - 14.0));
            let list = &tr.cols[k];
            let picked = tr.trail.get(k).copied();
            let head = match k {
                0 if tr.up => "Selected file".to_string(),
                0 if list.len() > 1 => format!("Top-level files ({})", list.len()),
                0 => "Selected file".into(),
                _ => {
                    let s = short(&m.node(tr.trail[k - 1]).name);
                    if tr.up {
                        format!("{s} is used by")
                    } else {
                        format!("{s} uses")
                    }
                }
            };
            let g = theme::line(ui.painter(), &head, strong(12.5), t.dim, W);
            ui.painter().galley(col.min + vec2(2.0, 0.0), g, t.dim);
            let extra = if tr.hidden[k] > 0 { 26.0 } else { 0.0 };
            let body = (list.len() as f32 * STEP + 8.0).min(col.height() - 24.0 - extra).max(STEP);
            let boxed = Rect::from_min_size(col.min + vec2(0.0, 22.0), vec2(W, body));
            if !list.is_empty() {
                ui.painter().rect(boxed, 8.0, t.card, Stroke::new(1.0_f32, t.line), StrokeKind::Outside);
            }
            let mut spots: Vec<(Rect, Wire, bool)> = Vec::new();
            let at = picked.and_then(|p| list.iter().position(|x| x.0 == p));
            let mut spot = None;
            if !list.is_empty() {
                let mut child =
                    ui.new_child(UiBuilder::new().max_rect(boxed.shrink2(vec2(3.0, 4.0))).id_salt(("col", k)));
                child.set_clip_rect(boxed.intersect(ui.clip_rect()));
                child.spacing_mut().item_spacing.y = 0.0;
                let mut s = ScrollArea::vertical().id_salt(("rows", k)).auto_shrink([false, false]);
                if let (true, Some(a)) = (jump, at) {
                    s = s.vertical_scroll_offset((a as f32 * STEP - body / 2.0 + STEP).max(0.0));
                } else if jump {
                    s = s.vertical_scroll_offset(0.0);
                }
                let out = s.show_rows(&mut child, STEP, list.len(), |ui, range| {
                    for j in range {
                        let (i, w) = list[j];
                        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), STEP), Sense::click());
                        let me = picked == Some(i);
                        let end = me && i == last && k + 1 == tr.trail.len();
                        let p = ui.painter();
                        if me {
                            p.rect_filled(r.shrink(1.0), 5.0, t.pick);
                            if end {
                                p.rect_stroke(r.shrink(1.0), 5.0, Stroke::new(1.6_f32, t.accent), StrokeKind::Inside);
                            }
                        } else if resp.hovered() {
                            p.rect_filled(r.shrink(1.0), 5.0, t.hover);
                        }
                        let ir = Rect::from_center_size(r.left_center() + vec2(19.0, 0.0), vec2(22.0, 22.0));
                        icon(p, d, i, ir, 1.0, None, ui.clip_rect());
                        let count = if tr.up {
                            m.used_by.of(i).len()
                        } else {
                            m.uses.of(i).iter().filter(|x| tr.all || !m.builtin[x.0 as usize]).count()
                        };
                        let tail = if count > 0 {
                            theme::line(p, &format!("{count} ›"), font(12.0), t.dim, 60.0)
                        } else {
                            theme::line(p, "", font(12.0), t.dim, 60.0)
                        };
                        let mark = m.mark[i as usize];
                        let col = if mark == 2 { t.error } else { t.ink };
                        let room = r.right()
                            - 10.0
                            - tail.size().x
                            - 6.0
                            - (ir.right() + 8.0)
                            - if mark == 1 { 12.0 } else { 0.0 };
                        let g = theme::line(
                            p,
                            short(&m.node(i).name),
                            if me { strong(13.0) } else { font(13.0) },
                            col,
                            room,
                        );
                        if mark == 1 {
                            p.circle_filled(pos2(ir.right() + 8.0 + g.size().x + 9.0, r.center().y), 3.2, t.warn);
                        }
                        p.galley(pos2(ir.right() + 8.0, r.center().y - g.size().y / 2.0), g, col);
                        p.galley(
                            pos2(r.right() - 9.0 - tail.size().x, r.center().y - tail.size().y / 2.0),
                            tail,
                            t.dim,
                        );
                        spots.push((r, w, me));
                        if resp.hovered() {
                            act.push(Act::Hover(i));
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }
                        if resp.clicked() {
                            chosen = Some((k, i));
                        }
                        resp.context_menu(|ui| crate::menu(ui, d, i, act));
                    }
                });
                if let Some(a) = at {
                    // Where the picked row is, even when it has been scrolled out of the box.
                    let y = out.inner_rect.top() - out.state.offset.y + (a as f32 + 0.5) * STEP;
                    spot = Some(y.clamp(boxed.top() + 6.0, boxed.bottom() - 6.0));
                }
            }
            if tr.hidden[k] > 0 {
                let s = format!("+ {} of LabVIEW's own", tr.hidden[k]);
                let y = if list.is_empty() { boxed.top() } else { boxed.bottom() + 6.0 };
                let g = theme::line(ui.painter(), &s, font(12.0), t.dim, W);
                ui.painter().galley(pos2(col.left() + 4.0, y), g, t.dim);
            }
            // ---- wires from the picked row to this column
            if let Some((src, sbox)) = from {
                let p = ui.painter().with_clip_rect(full.intersect(ui.clip_rect()));
                let bus = sbox.right() + LANE * 0.46;
                spots.sort_by_key(|s| s.2);
                for (r, w, me) in &spots {
                    let y = r.center().y;
                    if y < boxed.top() + 3.0 || y > boxed.bottom() - 3.0 {
                        continue;
                    }
                    let pts = [
                        pos2(sbox.right() + 1.0, src.center().y),
                        pos2(bus, src.center().y),
                        pos2(bus, y),
                        pos2(boxed.left() - 1.0, y),
                    ];
                    let quiet = tr.trail.len() > k && !me;
                    let col = t.wire(*w as usize).gamma_multiply(if quiet { 0.42 } else { 1.0 });
                    theme::wire(&p, &pts, Stroke::new(if *me { 3.0_f32 } else { 1.6 }, col), *w == BROKEN);
                }
            }
            from = spot.map(|y| (Rect::from_center_size(pos2(boxed.right(), y), vec2(2.0, 2.0)), boxed));
        }
    });
    if let Some((k, i)) = chosen {
        tr.pick(m, k, i);
        act.push(Act::Select(Sel::Node(i), false));
    }
}
