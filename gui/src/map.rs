//! The map: every file in a fixed place, wires only for what is selected.

use crate::model::*;
use crate::theme::{self, *};
use crate::{icon, short, Act, Doc, Focus, Sel};
use eframe::egui::*;
use vines_core::pkg::Source;

#[derive(Default)]
pub struct Camera {
    /// Screen position of the map's corner, from the corner of the view.
    pub o: Vec2,
    pub k: f32,
    /// What to bring into view when the size of the view is known.
    pub want: Want,
    seen: Vec2,
    /// The person has not moved the map since it was fitted.
    pub whole: bool,
}
#[derive(Default, Clone, Copy, PartialEq)]
pub enum Want {
    #[default]
    Nothing,
    All,
    /// The files in focus, if they are not already comfortably visible.
    Focus,
}

const TOP: f32 = 44.0;

impl Camera {
    fn fit(&mut self, view: Vec2, r: Rect, most: f32) {
        let k = ((view.x - 48.0) / r.width().max(1.0)).min((view.y - TOP - 16.0) / r.height().max(1.0));
        self.k = k.clamp(0.012, most);
        // Start at the top like a page, in the middle from side to side.
        self.o = vec2((view.x - r.width() * self.k) / 2.0, TOP) - r.min.to_vec2() * self.k;
    }
    pub fn zoom(&mut self, f: f32, at: Vec2) {
        let k = (self.k * f).clamp(0.012, 2.4);
        self.o = at - (at - self.o) * (k / self.k);
        self.k = k;
        self.whole = false;
    }
}

fn tint(c: &Card, t: &Skin) -> Color32 {
    let h = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
    let base = match c.look {
        Look::Library => h(0x3f78c0),
        Look::Class => h(0xb04a34),
        Look::Folder => h(0x707886),
        Look::Package(Source::Ni) => h(0xd9a800),
        Look::Package(Source::Vipm) => h(0x2f7fd6),
        Look::Package(Source::Unknown) => h(0xc9660f),
        Look::Package(_) | Look::System => h(0x7a5fb0),
        Look::Lost => h(0xc91e35),
        Look::Asked => h(0xb87400),
    };
    let (a, b) = (Rgba::from(base), Rgba::from(t.card));
    let k = if t.dark { 0.42 } else { 0.20 };
    Color32::from(a * k + b * (1.0 - k))
}

pub fn show(ui: &mut Ui, d: &Doc, t: &Skin, cam: &mut Camera, sel: &Sel, focus: &Focus, act: &mut Vec<Act>) {
    let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    let p = ui.painter_at(rect);
    let m = &d.m;
    p.rect_filled(rect, 0.0, t.canvas);
    let view = rect.size();
    if cam.k == 0.0 || cam.want == Want::All || cam.whole && cam.seen != view {
        cam.fit(view, Rect::from_min_size(Pos2::ZERO, m.map.size), 1.15);
        cam.whole = true;
        // Names have to stay readable, even if that leaves part of a huge map out of sight.
        if m.map.shut && cam.k < 0.38 {
            cam.k = 0.55;
            cam.o = vec2(24.0, TOP);
            cam.whole = false;
        }
    }
    if cam.want == Want::Focus {
        bring(cam, view, d, sel, focus);
    }
    cam.want = Want::Nothing;
    cam.seen = view;

    // ---- moving about. The map follows the hand and stops with it.
    if resp.dragged() {
        cam.o += resp.drag_delta();
        cam.whole = false;
    }
    let over = resp.hover_pos();
    if let Some(at) = over {
        let (steps, pinch) = ui.input(|i| {
            let mut s = 0.0;
            for e in &i.events {
                if let Event::MouseWheel { unit, delta, .. } = e {
                    s += match unit {
                        MouseWheelUnit::Point => delta.y / 60.0,
                        MouseWheelUnit::Line => delta.y,
                        MouseWheelUnit::Page => delta.y * 4.0,
                    };
                }
            }
            (s, i.zoom_delta())
        });
        if steps != 0.0 {
            cam.zoom(1.18f32.powf(steps), at - rect.min);
        } else if pinch != 1.0 {
            cam.zoom(pinch, at - rect.min);
        }
    }
    if ui.memory(|m| m.focused().is_none()) {
        let (f, plus, minus) = ui.input(|i| {
            (
                i.key_pressed(Key::F) || i.key_pressed(Key::Home),
                i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals),
                i.key_pressed(Key::Minus),
            )
        });
        if f {
            cam.want = Want::All;
            ui.ctx().request_repaint();
        }
        if plus || minus {
            cam.zoom(if plus { 1.25 } else { 0.8 }, view / 2.0);
        }
    }

    let k = cam.k;
    let org = rect.min + cam.o;
    let to = |r: Rect| Rect::from_min_size(org + r.min.to_vec2() * k, r.size() * k);
    let world = |q: Pos2| ((q - org) / k).to_pos2();
    let lit = !focus.on.is_empty();
    let fade = |c: Color32, on: bool| if lit && !on { c.gamma_multiply(0.30) } else { c };

    // ---- what is under the pointer
    let mut hot: Option<(usize, Option<u32>)> = None;
    if let Some(q) = over.filter(|_| !resp.dragged()) {
        let w = world(q);
        if let Some(c) = m.map.cards.iter().position(|c| c.rect.contains(w)) {
            hot = Some((c, if m.map.shut { None } else { m.map.cards[c].hit(w) }));
        }
    }

    // ---- column headings
    let size = (13.0 * k).clamp(11.5, 15.0);
    let mut edge = f32::MIN;
    for (x, s) in &m.map.bands {
        let x = org.x + x * k;
        if s.is_empty() || x < edge {
            continue;
        }
        let g = theme::line(&p, s, strong(size), t.dim, 260.0);
        // The last heading may be wider than its column.
        let x = if x < rect.right() - 40.0 { x.min(rect.right() - g.size().x - 10.0) } else { x };
        edge = x + g.size().x + 14.0;
        p.galley(pos2(x, (org.y - 10.0 - g.size().y).max(rect.top() + 8.0)), g, t.dim);
    }

    // Wires run underneath the cards, so they never cross a name.
    wires(&p, d, t, focus, &to, k, matches!(sel, Sel::Card(_)));

    // ---- cards
    let mut pics = Mesh::with_texture(d.tex.id());
    let words = k >= 0.5;
    let shadow = Color32::from_black_alpha(if t.dark { 60 } else { 16 });
    for (ci, c) in m.map.cards.iter().enumerate() {
        let r = to(c.rect);
        if !r.intersects(rect) {
            continue;
        }
        let on = !lit || focus.cards.contains(&(ci as u32));
        if m.map.shut {
            let me = match sel {
                Sel::Card(x) => *x == ci as u32,
                Sel::Node(i) => m.map.at[*i as usize].0 == ci as u32,
                _ => false,
            };
            tile(&p, t, c, r, k, on, lit && on, me, hot == Some((ci, None)));
            continue;
        }
        let round = CornerRadius::same((8.0 * k).clamp(1.0, 9.0) as u8);
        if k > 0.3 && on {
            p.rect_filled(r.translate(vec2(0.0, 2.0 * k)).expand(1.0), round, shadow);
        }
        p.rect_filled(r, round, if on { t.card } else { t.canvas.lerp_to_gamma(t.card, 0.62) });
        let q = p.with_clip_rect(r.intersect(rect));
        let head = Rect::from_min_size(r.min, vec2(r.width(), HEAD * k));
        q.rect_filled(head, CornerRadius { nw: round.nw, ne: round.ne, sw: 0, se: 0 }, fade(tint(c, t), on));

        // Only the rows on screen.
        let step = ROW * k;
        let top = head.bottom() + 3.0 * k;
        let first = (((rect.top() - top) / step).floor().max(0.0)) as usize;
        let last = ((((rect.bottom() - top) / step).ceil()).max(0.0) as usize).min(c.tall);
        let pic = (18.0 * k).max(1.5);
        for col in 0..c.rows.len().div_ceil(c.tall) {
            let x = r.left() + col as f32 * c.wide * k;
            if x > rect.right() || x + c.wide * k < rect.left() {
                continue;
            }
            for row in first..last {
                let Some(&i) = c.rows.get(col * c.tall + row) else { break };
                let rr = Rect::from_min_size(pos2(x, top + row as f32 * step), vec2(c.wide * k, step));
                let yes = focus.on.contains(&i);
                let me = matches!(sel, Sel::Node(s) if *s == i);
                let hover = hot == Some((ci, Some(i)));
                if me {
                    q.rect_filled(rr.shrink2(vec2(2.0 * k, 0.0)), 4.0 * k, t.pick);
                    q.rect_stroke(
                        rr.shrink2(vec2(2.0 * k, 0.0)),
                        4.0 * k,
                        Stroke::new((1.6 * k).max(1.4), t.accent),
                        StrokeKind::Inside,
                    );
                } else if yes {
                    q.rect_filled(
                        rr.shrink2(vec2(2.0 * k, 0.5 * k)),
                        4.0 * k,
                        t.wire(0).gamma_multiply(if t.dark { 0.26 } else { 0.13 }),
                    );
                } else if hover {
                    q.rect_filled(rr.shrink2(vec2(2.0 * k, 0.0)), 4.0 * k, t.hover);
                }
                let full = !lit || yes || hover;
                let ir = Rect::from_min_size(pos2(rr.left() + 8.0 * k, rr.center().y - pic / 2.0), vec2(pic, pic));
                icon(&q, d, i, ir, if full { 1.0 } else { 0.25 }, Some(&mut pics), r.intersect(rect));
                let mark = m.mark[i as usize];
                let text = Rect::from_min_max(
                    pos2(ir.right() + 7.0 * k, rr.top()),
                    pos2(rr.right() - if mark > 0 { 18.0 } else { 7.0 } * k, rr.bottom()),
                );
                if words {
                    let col = if mark == 2 { t.error } else { t.ink };
                    let g = theme::line(
                        &q,
                        short(&m.node(i).name),
                        font((13.5 * k * 2.0).round() / 2.0),
                        if full { col } else { col.gamma_multiply(0.34) },
                        text.width(),
                    );
                    q.galley(pos2(text.left(), rr.center().y - g.size().y / 2.0), g, col);
                } else if step > 2.4 {
                    // Too small to read: a bar as long as the name keeps the shape of the list.
                    let w = (m.node(i).name.len() as f32 * 6.6 * k).min(text.width());
                    let h = (step * 0.22).max(0.8);
                    let col = if mark == 2 { t.error } else { t.dim.gamma_multiply(0.45) };
                    q.rect_filled(
                        Rect::from_min_size(pos2(text.left(), rr.center().y - h / 2.0), vec2(w, h)),
                        0.0,
                        if full { col } else { col.gamma_multiply(0.4) },
                    );
                }
                if mark > 0 && step > 5.0 {
                    let col = if mark == 2 { t.error } else { t.warn };
                    q.circle_filled(
                        pos2(rr.right() - 9.0 * k, rr.center().y),
                        (3.6 * k).max(1.6),
                        if full { col } else { col.gamma_multiply(0.4) },
                    );
                }
            }
        }
        let line = if hot == Some((ci, None)) || matches!(sel, Sel::Card(x) if *x == ci as u32) {
            t.accent
        } else if c.look == Look::Lost {
            t.error
        } else {
            t.line
        };
        p.rect_stroke(r, round, Stroke::new(1.0_f32, fade(line, on)), StrokeKind::Outside);
        // The name stays readable at any zoom, over the card if need be.
        if r.width() > 34.0 {
            let px = ((14.0 * k).clamp(11.0, 21.0) * 2.0).round() / 2.0;
            let n = c.rows.len();
            let tail = theme::line(&q, &n.to_string(), font(px - 1.0), fade(t.dim, on), 80.0);
            let room = r.width() - 14.0;
            let both = room > tail.size().x + 60.0 && k > 0.35;
            let g = theme::line(
                &q,
                &c.title,
                strong(px),
                fade(t.ink, on),
                room - if both { tail.size().x + 8.0 } else { 0.0 },
            );
            let h = (HEAD * k).max(g.size().y + 3.0);
            if h > HEAD * k + 0.5 {
                let band = Rect::from_min_size(r.min, vec2(r.width(), h));
                d.late.borrow_mut().push((band, round, fade(tint(c, t), on), g.clone(), r.intersect(rect)));
            } else {
                let y = r.top() + (h - g.size().y) / 2.0;
                q.galley(pos2(r.left() + 8.0 * k.max(0.6), y), g, t.ink);
                if both {
                    q.galley(
                        pos2(r.right() - 8.0 * k - tail.size().x, r.top() + (h - tail.size().y) / 2.0),
                        tail,
                        t.dim,
                    );
                }
            }
        }
    }
    p.add(Shape::mesh(pics));
    for (band, round, fill, g, clip) in d.late.borrow_mut().drain(..) {
        let q = p.with_clip_rect(clip);
        q.rect_filled(band, CornerRadius { nw: round.nw, ne: round.ne, sw: 0, se: 0 }, fill);
        q.galley(pos2(band.left() + 5.0, band.top() + 1.5), g, t.ink);
    }

    overview(ui, &p, rect, d, t, cam, &resp);

    // ---- clicks
    if let Some((c, row)) = hot {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        let card = &m.map.cards[c];
        if let (true, Some(&i)) = (m.map.shut, card.rows.first()) {
            // Several folders can share a name, so say where this one is.
            if card.node.is_some() {
                act.push(Act::Hover(i));
            } else if card.look == Look::Folder {
                act.push(Act::Say(vines_core::util::dir_name(&m.node(i).path).to_string()));
            }
        }
        if let Some(i) = row {
            act.push(Act::Hover(i));
            if !words {
                let _ = resp.clone().on_hover_ui_at_pointer(|ui| {
                    ui.label(&m.node(i).name);
                });
            }
        }
        if resp.double_clicked() {
            if m.map.shut {
                act.push(Act::Select(Sel::Card(c as u32), false));
                act.push(Act::Shut(false));
            } else if let Some(i) = row {
                act.push(Act::Trace(i));
            }
        } else if resp.clicked() {
            act.push(Act::Select(row.map_or(Sel::Card(c as u32), Sel::Node), false));
        } else if resp.secondary_clicked() {
            if let Some(i) = row {
                act.push(Act::Select(Sel::Node(i), false));
            }
        }
    } else if resp.clicked() {
        act.push(Act::Select(Sel::None, false));
    }
    if let Sel::Node(i) = sel {
        resp.context_menu(|ui| crate::menu(ui, d, *i, act));
    }
}

/// A library as one line: its name, how many files it holds, and whether any need fixing.
#[allow(clippy::too_many_arguments)]
fn tile(p: &Painter, t: &Skin, c: &crate::model::Card, r: Rect, k: f32, on: bool, lit: bool, me: bool, hot: bool) {
    let round = CornerRadius::same((7.0 * k).clamp(2.0, 8.0) as u8);
    p.rect_filled(r, round, if on { t.card } else { t.canvas.lerp_to_gamma(t.card, 0.62) });
    let fill = if me { t.pick } else { tint(c, t) };
    p.rect_filled(r, round, if on { fill } else { fill.gamma_multiply(0.30) });
    let line = if me || hot {
        t.accent
    } else if c.look == Look::Lost {
        t.error
    } else if lit {
        t.wire(0)
    } else {
        t.line
    };
    p.rect_stroke(
        r,
        round,
        Stroke::new(if me || lit { 1.6 } else { 1.0_f32 }, if on || hot { line } else { line.gamma_multiply(0.30) }),
        StrokeKind::Outside,
    );
    let q = p.with_clip_rect(r.intersect(p.clip_rect()));
    let px = ((14.0 * k).clamp(10.5, 21.0) * 2.0).round() / 2.0;
    let dim = |c: Color32| if on || hot { c } else { c.gamma_multiply(0.34) };
    let pad = (10.0 * k).max(4.0);
    let mut right = r.right() - pad;
    if k > 0.55 {
        let g = theme::line(&q, &crate::app::num(c.rows.len()), font(px - 1.0), dim(t.dim), 80.0);
        right -= g.size().x;
        q.galley(pos2(right, r.center().y - g.size().y / 2.0), g, t.dim);
        right -= 6.0 * k;
    }
    if c.gone + c.warn > 0 && c.look != Look::Lost {
        let s = (3.8 * k).max(2.0);
        q.circle_filled(pos2(right - s, r.center().y), s, dim(if c.gone > 0 { t.error } else { t.warn }));
        right -= s * 2.0 + 4.0 * k;
    }
    let g = theme::line(&q, &c.title, strong(px), dim(t.ink), right - r.left() - pad);
    q.galley(pos2(r.left() + pad, r.center().y - g.size().y / 2.0), g, t.ink);
}

/// Moves the view only when it has to, and never further than needed to read the names.
fn bring(cam: &mut Camera, view: Vec2, d: &Doc, sel: &Sel, focus: &Focus) {
    let map = &d.m.map;
    let mut r = Rect::NOTHING;
    match sel {
        Sel::Node(i) if map.row(*i).is_some() => r = map.row(*i).unwrap(),
        Sel::Card(c) => r = map.cards[*c as usize].rect,
        _ => focus.on.iter().filter_map(|&i| map.row(i)).for_each(|x| r = r.union(x)),
    }
    if !r.is_positive() {
        return;
    }
    let before = (cam.k, cam.o);
    let single = matches!(sel, Sel::Node(_));
    if single {
        if cam.k < if map.shut { 0.42 } else { 0.62 } {
            cam.k = 0.9;
        }
        let s = Rect::from_min_size((cam.o + r.min.to_vec2() * cam.k).to_pos2(), r.size() * cam.k);
        if !Rect::from_min_size(Pos2::ZERO, view).shrink(70.0).contains_rect(s) {
            cam.o = view / 2.0 - r.center().to_vec2() * cam.k;
        }
    } else if matches!(sel, Sel::Card(_)) && !map.shut {
        // A library too tall for the window starts at its top.
        let s = Rect::from_min_size((cam.o + r.min.to_vec2() * cam.k).to_pos2(), r.size() * cam.k);
        if cam.k < 0.62 || !Rect::from_min_size(Pos2::ZERO, view).contains_rect(s) {
            cam.fit(view, r.expand2(vec2(220.0, 0.0)), 1.15);
            if cam.k < 0.62 {
                cam.k = 0.8;
                cam.o = vec2((view.x - r.width() * cam.k) / 2.0, TOP) - r.min.to_vec2() * cam.k;
            }
        }
    } else {
        let s = Rect::from_min_size((cam.o + r.min.to_vec2() * cam.k).to_pos2(), r.size() * cam.k);
        if cam.k < if map.shut { 0.0 } else { 0.4 } || !Rect::from_min_size(Pos2::ZERO, view).contains_rect(s) {
            cam.fit(view, r.expand(30.0), 1.15);
        }
    }
    // Only once it has moved is there a way back to offer.
    if before != (cam.k, cam.o) {
        cam.whole = false;
    }
}

/// Links as they run on a block diagram. All of them leave the selected file through one
/// upright bus, so each can be followed by eye.
fn wires(p: &Painter, d: &Doc, t: &Skin, f: &Focus, to: &dyn Fn(Rect) -> Rect, k: f32, area: bool) {
    let map = &d.m.map;
    let z = k.clamp(0.45, 1.3);
    let many = f.wires.len();
    let mut all = Vec::with_capacity(many.min(900));
    for &(a, b, w) in f.wires.iter().take(900) {
        let (Some(ra), Some(rb)) = (map.row(a), map.row(b)) else { continue };
        let (ca, cb) =
            (to(map.cards[map.at[a as usize].0 as usize].rect), to(map.cards[map.at[b as usize].0 as usize].rect));
        let (mut ra, mut rb) = (to(ra), to(rb));
        // With no single file in the middle, a row can be both ends: keep the two apart.
        if f.main.is_none() && (!area || map.shut) {
            ra = ra.translate(vec2(0.0, -4.0 * z));
            rb = rb.translate(vec2(0.0, 4.0 * z));
        }
        // Rows deep inside a wide card still leave from their own edge.
        let me_first = !matches!(f.main, Some(x) if x == b);
        let off = (13.0 + w as f32 * 3.4) * z;
        let pts = if rb.left() >= ra.right() - 1.0 && cb.left() > ca.right() {
            let x = if me_first { ca.right() + off } else { cb.left() - off - 5.0 * z };
            [ra.right_center(), pos2(x, ra.center().y), pos2(x, rb.center().y), rb.left_center() - vec2(5.0 * z, 0.0)]
        } else if cb.right() < ca.left() {
            let x = if me_first { ca.left() - off } else { cb.right() + off + 5.0 * z };
            [ra.left_center(), pos2(x, ra.center().y), pos2(x, rb.center().y), rb.right_center() + vec2(5.0 * z, 0.0)]
        } else {
            let x = ca.right().max(cb.right()) + off;
            [ra.right_center(), pos2(x, ra.center().y), pos2(x, rb.center().y), rb.right_center() + vec2(5.0 * z, 0.0)]
        };
        all.push((pts, w));
    }
    #[cfg(feature = "bench")]
    for (pts, w) in &all {
        eprintln!("wire {w} {}", pts.iter().map(|q| format!("{:.1},{:.1}", q.x, q.y)).collect::<Vec<_>>().join(" "));
    }
    let strength = if area && many > 120 { 0.5 } else { 1.0 };
    let width = (2.0 * z).max(1.2);
    // The clear edge goes under all of them, so wires that meet are not cut apart.
    for (pts, _) in &all {
        p.add(Shape::line(pts.to_vec(), Stroke::new(width + 2.6, t.canvas.gamma_multiply(0.75 * strength))));
    }
    for (pts, w) in &all {
        let col = t.wire(*w as usize).gamma_multiply(strength);
        theme::wire(p, pts, Stroke::new(width, col), *w == BROKEN);
        // An arrowhead on the file that is used.
        let e = pts[3];
        let s = if pts[2].x < e.x { 1.0 } else { -1.0 };
        let (h, l) = (4.2 * z, 6.5 * z);
        p.add(Shape::convex_polygon(
            vec![e + vec2(s * 5.0 * z, 0.0), e + vec2(s * 5.0 * z - s * l, -h), e + vec2(s * 5.0 * z - s * l, h)],
            col,
            Stroke::NONE,
        ));
    }
}

/// A small picture of the whole map. Shown only while part of it is out of sight.
fn overview(ui: &Ui, p: &Painter, rect: Rect, d: &Doc, t: &Skin, cam: &mut Camera, resp: &Response) {
    let size = d.m.map.size;
    let all = Rect::from_min_size(rect.min + cam.o, size * cam.k);
    if rect.expand(24.0).contains_rect(all) {
        return;
    }
    let s = (190.0 / size.x).min(120.0 / size.y);
    let r = Rect::from_min_size(rect.right_bottom() - vec2(size.x * s + 26.0, size.y * s + 26.0), size * s);
    let b = r.expand(8.0);
    p.rect(b, 7.0, t.panel.gamma_multiply(0.96), Stroke::new(1.0_f32, t.line), StrokeKind::Outside);
    for c in &d.m.map.cards {
        let q = Rect::from_min_size(r.min + c.rect.min.to_vec2() * s, (c.rect.size() * s).max(vec2(1.0, 1.0)));
        p.rect_filled(q, 0.0, if c.look == Look::Lost { t.error } else { t.dim.gamma_multiply(0.45) });
    }
    let seen = Rect::from_min_size(r.min - cam.o * (s / cam.k), rect.size() * (s / cam.k)).intersect(b);
    p.rect_stroke(seen, 2.0, Stroke::new(1.6_f32, t.accent), StrokeKind::Inside);
    if let Some(q) = resp
        .interact_pointer_pos()
        .filter(|q| b.contains(*q) || ui.input(|i| i.pointer.press_origin()).is_some_and(|o| b.contains(o)))
    {
        if ui.input(|i| i.pointer.primary_down()) {
            cam.o = rect.size() / 2.0 - (q - r.min) / s * cam.k;
            cam.whole = false;
            ui.ctx().request_repaint();
        }
    }
}
