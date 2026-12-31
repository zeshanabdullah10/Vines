//! Colours, type and the few drawing helpers every view shares.

use eframe::egui::{self, epaint, *};
use std::sync::Arc;

pub struct Skin {
    pub dark: bool,
    pub canvas: Color32,
    pub panel: Color32,
    pub card: Color32,
    pub line: Color32,
    pub ink: Color32,
    pub dim: Color32,
    pub hover: Color32,
    pub pick: Color32,
    pub accent: Color32,
    pub accent_ink: Color32,
    pub error: Color32,
    pub warn: Color32,
    pub good: Color32,
}
const fn c(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}
pub static LIGHT: Skin = Skin {
    dark: false,
    canvas: c(0xeceef2),
    panel: c(0xf8f9fb),
    card: c(0xffffff),
    line: c(0xd3d7df),
    ink: c(0x15181d),
    dim: c(0x5a616d),
    hover: c(0xe9edf4),
    pick: c(0xffe7cc),
    accent: c(0xc45200),
    accent_ink: c(0xffffff),
    error: c(0xc01326),
    warn: c(0x8f5a00),
    good: c(0x14783c),
};
pub static DARK: Skin = Skin {
    dark: true,
    canvas: c(0x111317),
    panel: c(0x191c21),
    card: c(0x20242b),
    line: c(0x363c46),
    ink: c(0xeceef2),
    dim: c(0xa3aab6),
    hover: c(0x2b313b),
    pick: c(0x5a3714),
    accent: c(0xc45200),
    accent_ink: c(0xffffff),
    error: c(0xff7380),
    warn: c(0xf0b34a),
    good: c(0x5fcf8d),
};

/// The wire colours of the program, in the order of [`crate::model::Wire`].
pub const WIRES: [(&str, u32, u32); 6] = [
    ("Calls", 0x2d6fe0, 0x6ea2ff),
    ("Type definitions", 0xd11c80, 0xff72b8),
    ("Classes", 0xa8432f, 0xe88a73),
    ("Contains", 0x7d8491, 0x9aa2b0),
    ("Add-ons and DLLs", 0xc96f0c, 0xf5a34d),
    ("Broken", 0xd21f35, 0xff6675),
];
impl Skin {
    pub fn wire(&self, w: usize) -> Color32 {
        c(if self.dark { WIRES[w].2 } else { WIRES[w].1 })
    }
}

pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}
pub fn font(px: f32) -> FontId {
    FontId::new(px, FontFamily::Proportional)
}
pub fn strong(px: f32) -> FontId {
    FontId::new(px, bold())
}

pub fn install(ctx: &Context) {
    let mut f = FontDefinitions::empty();
    f.font_data.insert("r".into(), Arc::new(FontData::from_static(include_bytes!("../assets/Inter-Regular.otf"))));
    f.font_data.insert("b".into(), Arc::new(FontData::from_static(include_bytes!("../assets/Inter-SemiBold.otf"))));
    let (mut r, mut b) = (vec!["r".to_string()], vec!["b".to_string()]);
    // File names can be in any script. Windows' own font covers what Inter does not.
    if let Ok(d) = std::fs::read("C:\\Windows\\Fonts\\segoeui.ttf") {
        f.font_data.insert("s".into(), Arc::new(FontData::from_owned(d)));
        r.push("s".into());
        b.push("s".into());
    }
    f.families.insert(FontFamily::Proportional, r.clone());
    f.families.insert(FontFamily::Monospace, r);
    f.families.insert(bold(), b);
    ctx.set_fonts(f);
}

pub fn apply(ctx: &Context, t: &Skin) {
    let mut s = Style::default();
    s.animation_time = 0.0;
    s.scroll_animation = egui::style::ScrollAnimation::none();
    s.text_styles = [
        (TextStyle::Small, font(12.0)),
        (TextStyle::Body, font(13.5)),
        (TextStyle::Button, font(13.5)),
        (TextStyle::Heading, strong(19.0)),
        (TextStyle::Monospace, font(13.0)),
    ]
    .into();
    s.spacing.item_spacing = vec2(8.0, 6.0);
    s.spacing.button_padding = vec2(12.0, 6.0);
    s.spacing.interact_size.y = 30.0;
    s.spacing.scroll = egui::style::ScrollStyle {
        floating: true,
        bar_width: 7.0,
        floating_width: 6.0,
        floating_allocated_width: 6.0,
        foreground_color: true,
        dormant_background_opacity: 0.0,
        active_background_opacity: 0.0,
        interact_background_opacity: 0.0,
        dormant_handle_opacity: 0.16,
        active_handle_opacity: 0.30,
        interact_handle_opacity: 0.55,
        ..egui::style::ScrollStyle::floating()
    };
    let mut v = if t.dark { Visuals::dark() } else { Visuals::light() };
    v.override_text_color = Some(t.ink);
    v.panel_fill = t.panel;
    v.window_fill = t.card;
    v.window_stroke = Stroke::new(1.0_f32, t.line);
    v.window_corner_radius = 10.into();
    v.menu_corner_radius = 8.into();
    v.extreme_bg_color = t.card;
    v.faint_bg_color = t.hover;
    v.selection.bg_fill = t.pick;
    v.selection.stroke = Stroke::new(1.0_f32, t.ink);
    v.hyperlink_color = t.wire(0);
    v.popup_shadow = epaint::Shadow {
        offset: [0, 6],
        blur: 22,
        spread: 0,
        color: Color32::from_black_alpha(if t.dark { 120 } else { 40 }),
    };
    v.window_shadow = v.popup_shadow;
    let w = &mut v.widgets;
    for (x, bg, st) in [
        (&mut w.noninteractive, t.panel, t.line),
        (&mut w.inactive, t.card, t.line),
        (&mut w.hovered, t.hover, t.dim),
        (&mut w.active, t.pick, t.accent),
        (&mut w.open, t.hover, t.dim),
    ] {
        x.bg_fill = bg;
        x.weak_bg_fill = bg;
        x.bg_stroke = Stroke::new(1.0_f32, st);
        x.fg_stroke = Stroke::new(1.0_f32, t.ink);
        x.corner_radius = 7.into();
        x.expansion = 0.0;
    }
    s.visuals = v;
    ctx.set_style(s);
}

/// One line of text cut with an ellipsis to fit `w`.
pub fn line(p: &Painter, s: &str, f: FontId, col: Color32, w: f32) -> Arc<Galley> {
    let mut j = text::LayoutJob::simple_singleline(s.to_owned(), f, col);
    j.wrap =
        text::TextWrapping {
            max_width: w.max(1.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…')
        };
    p.layout_job(j)
}

/// LabVIEW's run arrow. Whole when the project can open, split when it cannot.
pub fn arrow(p: &Painter, r: Rect, whole: bool, ink: Color32, fill: Color32) {
    let u = r.width() / 100.0;
    let at = |x: f32, y: f32| pos2(r.left() + x * u, r.center().y + y * u);
    let pen = Stroke::new((6.0 * u).max(1.4), ink);
    let part = |shaft: [Pos2; 4], head: Option<[Pos2; 3]>, edge: Vec<Pos2>| {
        p.add(Shape::convex_polygon(shaft.to_vec(), fill, Stroke::NONE));
        if let Some(h) = head {
            p.add(Shape::convex_polygon(h.to_vec(), fill, Stroke::NONE));
        }
        p.add(Shape::closed_line(edge, pen));
    };
    let head = [at(52.0, -36.0), at(97.0, 0.0), at(52.0, 36.0)];
    if whole {
        let e = vec![at(4.0, -16.0), at(52.0, -16.0), head[0], head[1], head[2], at(52.0, 16.0), at(4.0, 16.0)];
        part([at(4.0, -16.0), at(53.0, -16.0), at(53.0, 16.0), at(4.0, 16.0)], Some(head), e);
    } else {
        let e = vec![at(3.0, -12.0), at(27.0, -12.0), at(18.0, 4.0), at(27.0, 20.0), at(3.0, 20.0)];
        part([at(3.0, -12.0), at(22.0, -12.0), at(22.0, 20.0), at(3.0, 20.0)], None, e);
        let e = vec![
            at(45.0, -20.0),
            at(56.0, -20.0),
            at(56.0, -38.0),
            head[1],
            at(56.0, 32.0),
            at(56.0, 13.0),
            at(45.0, 13.0),
            at(36.0, -4.0),
        ];
        part(
            [at(41.0, -20.0), at(57.0, -20.0), at(57.0, 13.0), at(41.0, 13.0)],
            Some([at(56.0, -38.0), head[1], at(56.0, 32.0)]),
            e,
        );
    }
}

/// A block-diagram wire: straight runs with small rounded corners.
pub fn wire(p: &Painter, pts: &[Pos2], s: Stroke, dashed: bool) {
    let mut o = Vec::with_capacity(pts.len() * 5);
    o.push(pts[0]);
    for w in pts.windows(3) {
        let (a, b, c) = (w[0], w[1], w[2]);
        let r = 7f32.min(a.distance(b) / 2.0).min(b.distance(c) / 2.0);
        if r < 0.5 {
            o.push(b);
            continue;
        }
        let (i, j) = (b + (a - b).normalized() * r, b + (c - b).normalized() * r);
        for k in 0..=4 {
            let t = k as f32 / 4.0;
            let q = i.lerp(b, t).lerp(b.lerp(j, t), t);
            o.push(q);
        }
    }
    o.push(pts[pts.len() - 1]);
    if dashed {
        p.extend(Shape::dashed_line(&o, s, 7.0, 4.0));
    } else {
        p.add(Shape::line(o, s));
    }
}
