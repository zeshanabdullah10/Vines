//! The window: opening projects, the answer on the left, details on the right.

use crate::disk::{self, Progress};
use crate::map::{self, Camera, Want};
use crate::model::{self, Loaded, What, CONTAINS};
use crate::theme::{self, *};
use crate::trace::{self, Trace};
use crate::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};
use vines_core::analyze::*;
use vines_core::model::flag;
use vines_core::pkg::Source;
use vines_core::report;

#[derive(Clone, Copy, PartialEq, Default)]
pub enum View {
    #[default]
    Map,
    Trace,
    Files,
}
#[derive(Clone, Copy, PartialEq, Default)]
enum Show {
    #[default]
    Project,
    Problems,
    Unused,
    Everything,
}
#[derive(Default)]
struct Files {
    show: Show,
    by: usize,
    down: bool,
    rows: Vec<u32>,
    key: Option<(String, usize, bool, u8)>,
}
struct Job {
    rx: Receiver<Result<Loaded, String>>,
    watch: Arc<Progress>,
    name: String,
    since: Instant,
}

pub struct App {
    dark: Option<bool>,
    applied: Option<bool>,
    doc: Option<Doc>,
    what: Option<What>,
    job: Option<Job>,
    view: View,
    sel: Sel,
    focus: Focus,
    past: Vec<Sel>,
    ahead: Vec<Sel>,
    cam: Camera,
    trace: Trace,
    files: Files,
    open: Option<usize>,
    query: String,
    hits: Vec<u32>,
    hit: usize,
    asked: String,
    find: bool,
    hover: Option<String>,
    note: Option<(String, Instant)>,
    /// `(argument for the engine, name to show)` of each LabVIEW on this PC.
    installs: Vec<(String, String)>,
    labview: Option<usize>,
    recent: Vec<PathBuf>,
}

fn settings() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA").or_else(|| std::env::var_os("XDG_CONFIG_HOME"))?;
    Some(PathBuf::from(base).join("Vines").join("settings.txt"))
}

impl App {
    pub fn new(cc: &eframe::CreationContext, first: Option<PathBuf>) -> App {
        theme::install(&cc.egui_ctx);
        let mut recent = vec![];
        let mut dark = None;
        for l in settings().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default().lines() {
            match l.split_once('=') {
                Some(("theme", v)) => dark = Some(v == "dark"),
                Some(("recent", v)) => recent.push(PathBuf::from(v)),
                _ => {}
            }
        }
        let installs: Vec<(String, String)> = disk::installs()
            .into_iter()
            .map(|(y, x86, _)| {
                if x86 {
                    (format!("{y}-32"), format!("LabVIEW {y} (32-bit)"))
                } else {
                    (y.clone(), format!("LabVIEW {y}"))
                }
            })
            .collect();
        let mut a = App {
            dark,
            applied: None,
            doc: None,
            what: None,
            job: None,
            view: View::Map,
            sel: Sel::None,
            focus: Focus::default(),
            past: vec![],
            ahead: vec![],
            cam: Camera::default(),
            trace: Trace::default(),
            files: Files { by: 3, down: true, ..Default::default() },
            open: None,
            query: String::new(),
            hits: vec![],
            hit: 0,
            asked: String::new(),
            find: false,
            hover: None,
            note: None,
            labview: None,
            installs,
            recent,
        };
        if let Some(p) = first {
            a.start(&cc.egui_ctx, What::Path(p));
        }
        a
    }

    fn save(&self) {
        let Some(p) = settings() else { return };
        let mut s = String::new();
        if let Some(d) = self.dark {
            s += if d { "theme=dark\n" } else { "theme=light\n" };
        }
        for r in self.recent.iter().take(8) {
            s += &format!("recent={}\n", r.display());
        }
        let _ = p.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(p, s);
    }

    fn start(&mut self, ctx: &Context, w: What) {
        if let Some(j) = &self.job {
            j.watch.stop.store(true, Relaxed);
        }
        let name = match &w {
            What::Path(p) => {
                p.file_name().map_or_else(|| p.display().to_string(), |s| s.to_string_lossy().into_owned())
            }
            What::Sample => "the sample project".into(),
        };
        if let What::Path(p) = &w {
            self.recent.retain(|x| x != p);
            self.recent.insert(0, p.clone());
            self.recent.truncate(8);
            self.save();
        }
        // "auto" picks the version the project was saved in when that one is installed.
        let lv = match self.labview {
            Some(i) => self.installs.get(i).map(|x| x.0.clone()),
            None => (!self.installs.is_empty()).then(|| "auto".to_string()),
        };
        let (tx, rx) = channel();
        let watch = Arc::new(Progress::default());
        let (w2, ctx2) = (watch.clone(), ctx.clone());
        let copy = match &w {
            What::Path(p) => What::Path(p.clone()),
            What::Sample => What::Sample,
        };
        std::thread::spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| model::load(&copy, lv.as_deref(), &w2)));
            let _ = tx.send(r.unwrap_or_else(|_| Err("Something went wrong while reading this project.".into())));
            ctx2.request_repaint();
        });
        self.job = Some(Job { rx, watch, name, since: Instant::now() });
        self.what = Some(w);
    }

    fn finish(&mut self, ctx: &Context) {
        let Some(j) = &self.job else { return };
        let Ok(r) = j.rx.try_recv() else {
            ctx.request_repaint_after(Duration::from_millis(50));
            return;
        };
        self.job = None;
        match r {
            Err(e) if e.is_empty() => {}
            Err(e) => self.say(e),
            Ok(l) => {
                // A rescan keeps the place and the selection, so a fix can be seen to work.
                let same = self.doc.as_ref().is_some_and(|d| d.m.root == l.m.root && d.m.name == l.m.name);
                let keep = match (&self.sel, &self.doc) {
                    (Sel::Node(i), Some(d)) if same => Some(d.m.node(*i).path.clone()),
                    _ => None,
                };
                let opt = TextureOptions {
                    magnification: TextureFilter::Nearest,
                    mipmap_mode: Some(TextureFilter::Linear),
                    ..TextureOptions::LINEAR
                };
                let tex = ctx.load_texture("icons", l.sheet, opt);
                self.doc = Some(Doc { m: l.m, tex, late: Default::default() });
                self.past.clear();
                self.ahead.clear();
                self.trace.clear();
                self.files.key = None;
                self.asked.clear();
                self.hits.clear();
                self.sel = Sel::None;
                self.focus = Focus::default();
                if !same {
                    self.cam = Camera::default();
                    self.view = View::Map;
                    self.open = None;
                    self.query.clear();
                }
                let d = self.doc.as_ref().unwrap();
                if let Some(i) = keep.and_then(|p| d.m.a.nodes.iter().position(|n| n.path == p)) {
                    self.select(Sel::Node(i as u32), false);
                }
                let t = format!("{} - Vines", self.doc.as_ref().unwrap().m.name);
                ctx.send_viewport_cmd(ViewportCommand::Title(t));
            }
        }
    }

    fn say(&mut self, s: impl Into<String>) {
        self.note = Some((s.into(), Instant::now()));
    }

    fn select(&mut self, s: Sel, look: bool) {
        let Some(d) = &self.doc else { return };
        // A library stands for its whole card.
        let s = match s {
            Sel::Node(i) => match d.m.map.at[i as usize].0 {
                c if c != NOWHERE && d.m.map.cards[c as usize].node == Some(i) => Sel::Card(c),
                _ => Sel::Node(i),
            },
            s => s,
        };
        if s != self.sel {
            if self.sel != Sel::None {
                self.past.push(std::mem::replace(&mut self.sel, s.clone()));
                if self.past.len() > 200 {
                    self.past.remove(0);
                }
            }
            self.ahead.clear();
            self.focus = Focus::new(&d.m, &s);
            self.sel = s;
        }
        if look {
            self.cam.want = Want::Focus;
        }
    }
    fn step(&mut self, back: bool) {
        let Some(d) = &self.doc else { return };
        let (a, b) = if back { (&mut self.past, &mut self.ahead) } else { (&mut self.ahead, &mut self.past) };
        if let Some(s) = a.pop() {
            b.push(std::mem::replace(&mut self.sel, s));
            self.focus = Focus::new(&d.m, &self.sel);
            self.cam.want = Want::Focus;
            if let (Sel::Node(i), View::Trace) = (&self.sel, self.view) {
                self.trace.open(&d.m, *i);
            }
        }
    }
    fn go(&mut self, v: View) {
        if v == View::Trace && self.view != v {
            if let (Sel::Node(i), Some(d)) = (&self.sel, &self.doc) {
                if self.trace.trail.last() != Some(i) {
                    self.trace.open(&d.m, *i);
                }
            }
        }
        if v == View::Map && self.view != v && self.sel != Sel::None {
            self.cam.want = Want::Focus;
        }
        self.view = v;
    }

    fn run(&mut self, ctx: &Context, acts: Vec<Act>) {
        for a in acts {
            match a {
                Act::Select(s, look) => {
                    if look && self.view != View::Map {
                        self.view = View::Map;
                    }
                    self.select(s, look);
                }
                Act::Trace(i) => {
                    self.select(Sel::Node(i), false);
                    self.trace.up = false;
                    if let Some(d) = &self.doc {
                        self.trace.open(&d.m, i);
                    }
                    self.view = View::Trace;
                }
                Act::Hover(i) => self.hover = self.doc.as_ref().map(|d| d.m.node(i).path.clone()),
                Act::Say(s) => self.hover = Some(s).filter(|s| !s.is_empty()),
                Act::View(v) => self.go(v),
                Act::Fit => self.cam.want = Want::All,
                Act::Shut(on) => {
                    if self.view != View::Map {
                        self.go(View::Map);
                    }
                    if let Some(d) = self.doc.as_mut().filter(|d| d.m.map.shut != on) {
                        let m = &mut d.m;
                        std::mem::swap(&mut m.map, &mut m.other);
                        self.focus = Focus::new(m, &self.sel);
                        self.cam = Camera::default();
                        self.cam.want = if self.sel == Sel::None || on { Want::All } else { Want::Focus };
                    }
                }
                Act::Copy(s) => {
                    ctx.copy_text(s);
                    self.say("Copied");
                }
                Act::Reveal(i) | Act::Launch(i) => {
                    let Some(d) = &self.doc else { continue };
                    let Some(p) = real_path(&d.m, i) else {
                        self.say("That file is no longer there. Press F5 to read the project again.");
                        continue;
                    };
                    let r = if matches!(a, Act::Reveal(_)) { reveal(&p) } else { launch(&p) };
                    if let Err(e) = r {
                        self.say(format!("Windows could not open it: {e}"));
                    }
                }
            }
        }
    }

    fn pick_folder(&mut self, ctx: &Context) {
        if let Some(p) = rfd::FileDialog::new().set_title("Choose a LabVIEW project folder").pick_folder() {
            self.start(ctx, What::Path(p));
        }
    }
    fn pick_file(&mut self, ctx: &Context) {
        let f = rfd::FileDialog::new()
            .set_title("Choose a zip or a LabVIEW file")
            .add_filter(
                "Zip, package or LabVIEW file",
                &["zip", "vip", "vi", "llb", "lvclass", "lvlib", "lvproj", "seq"],
            )
            .pick_file();
        if let Some(p) = f {
            // A project file means its whole folder.
            let p = if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lvproj")) {
                p.parent().map_or(p.clone(), Path::to_path_buf)
            } else {
                p
            };
            self.start(ctx, What::Path(p));
        }
    }
    fn export(&mut self, kind: usize) {
        let Some(d) = &self.doc else { return };
        let m = &d.m;
        let (file, s) = match kind {
            0 => ("requirements.md", report::markdown(&m.a, &m.name)),
            1 => ("links.csv", report::csv(&m.a)),
            2 => ("vines.json", report::json(&m.a, &m.name)),
            _ => ("vines.sarif", report::sarif(&m.a)),
        };
        let Some(p) = rfd::FileDialog::new().set_file_name(file).save_file() else { return };
        match std::fs::write(&p, s) {
            Ok(()) => self.say(format!("Saved {}", p.display())),
            Err(e) => self.say(format!("Could not save: {e}")),
        }
    }
}

fn real_path(m: &Model, i: u32) -> Option<PathBuf> {
    let f = m.file(i)?;
    let p = if m.root.is_dir() { m.root.join(&f.path) } else { m.root.clone() };
    // A member of an .llb: show the library that holds it.
    p.ancestors().take(4).find(|p| p.exists()).filter(|p| *p != m.root || m.root.is_file()).map(Path::to_path_buf)
}
#[cfg(windows)]
fn reveal(p: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    let p = p.to_string_lossy().replace('/', "\\");
    std::process::Command::new("explorer").raw_arg(format!("/select,\"{p}\"")).spawn().map(|_| ())
}
#[cfg(windows)]
fn launch(p: &Path) -> std::io::Result<()> {
    std::process::Command::new("explorer").arg(p.to_string_lossy().replace('/', "\\")).spawn().map(|_| ())
}
#[cfg(not(windows))]
fn reveal(p: &Path) -> std::io::Result<()> {
    launch(p.parent().unwrap_or(p))
}
#[cfg(not(windows))]
fn launch(p: &Path) -> std::io::Result<()> {
    std::process::Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" }).arg(p).spawn().map(|_| ())
}

impl eframe::App for App {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        if self.applied == Some(true) { DARK.canvas } else { LIGHT.canvas }.to_normalized_gamma_f32()
    }
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        #[cfg(feature = "bench")]
        if let Some(s) = _frame.info().cpu_usage {
            eprintln!("frame {:.2} ms", s * 1000.0);
            eprintln!("----");
        }
        let dark = self.dark.unwrap_or_else(|| ctx.input(|i| i.raw.system_theme) == Some(egui::Theme::Dark));
        let t: &'static Skin = if dark { &DARK } else { &LIGHT };
        if self.applied != Some(dark) {
            ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
            theme::apply(ctx, t);
            self.applied = Some(dark);
        }
        self.finish(ctx);
        if let Some(p) = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone())) {
            let p = if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lvproj")) {
                p.parent().map_or(p.clone(), Path::to_path_buf)
            } else {
                p
            };
            self.start(ctx, What::Path(p));
        }
        self.keys(ctx);
        self.hover = None;
        let mut acts = vec![];
        if self.doc.is_none() || self.job.as_ref().is_some_and(|j| j.since.elapsed() > Duration::from_millis(250)) {
            self.welcome(ctx, t);
        } else {
            self.bar(ctx, t, &mut acts);
            self.answer(ctx, t, &mut acts);
            self.details(ctx, t, &mut acts);
            CentralPanel::default().frame(Frame::new().fill(t.canvas)).show(ctx, |ui| {
                let d = self.doc.as_ref().unwrap();
                ui.spacing_mut().item_spacing.y = 0.0;
                match self.view {
                    View::Map => {
                        map::show(ui, d, t, &mut self.cam, &self.sel, &self.focus, &mut acts);
                        if !self.cam.whole {
                            back_out(ui, t, &mut acts);
                        }
                    }
                    View::Trace => trace::show(ui, d, t, &mut self.trace, &mut acts),
                    View::Files => table(ui, d, t, &mut self.files, &self.query, &self.sel, &mut acts),
                }
            });
            self.results(ctx, t, &mut acts);
        }
        self.run(ctx, acts);
        self.overlay(ctx, t);
    }
}

impl App {
    fn keys(&mut self, ctx: &Context) {
        let k = |m: Modifiers, key: Key| ctx.input_mut(|i| i.consume_key(m, key));
        if k(Modifiers::COMMAND, Key::O) {
            self.pick_folder(ctx);
        }
        if k(Modifiers::NONE, Key::F5) {
            if let Some(w) = self.what.take() {
                self.start(ctx, w);
            }
        }
        if self.doc.is_none() {
            return;
        }
        for (key, shut) in [(Key::Num1, true), (Key::Num2, false)] {
            if k(Modifiers::COMMAND, key) {
                self.run(ctx, vec![Act::Shut(shut)]);
            }
        }
        for (key, v) in [(Key::Num3, View::Trace), (Key::Num4, View::Files)] {
            if k(Modifiers::COMMAND, key) {
                self.go(v);
            }
        }
        let typing = ctx.memory(|m| m.focused().is_some());
        if k(Modifiers::COMMAND, Key::F) || !typing && k(Modifiers::NONE, Key::Slash) {
            self.find = true;
        }
        let (back, fwd) = ctx.input(|i| {
            (i.pointer.button_pressed(PointerButton::Extra1), i.pointer.button_pressed(PointerButton::Extra2))
        });
        if back || k(Modifiers::ALT, Key::ArrowLeft) {
            self.step(true);
        }
        if fwd || k(Modifiers::ALT, Key::ArrowRight) {
            self.step(false);
        }
        if !typing {
            if k(Modifiers::NONE, Key::Escape) {
                self.select(Sel::None, false);
            }
            if self.view != View::Trace && k(Modifiers::NONE, Key::Enter) {
                if let Sel::Node(i) = self.sel {
                    self.run(ctx, vec![Act::Trace(i)]);
                }
            }
        }
    }

    // ------------------------------------------------------------ first screen
    fn welcome(&mut self, ctx: &Context, t: &Skin) {
        CentralPanel::default().frame(Frame::new().fill(t.canvas)).show(ctx, |ui| {
            let full = ui.max_rect();
            let wide = 560f32.min(full.width() - 40.0);
            let left = full.center().x - wide / 2.0;
            if let Some(j) = &self.job {
                let r = Rect::from_min_size(pos2(left, full.center().y - 80.0), vec2(wide, 200.0));
                let mut stop = false;
                ui.scope_builder(UiBuilder::new().max_rect(r), |ui| {
                    ui.label(RichText::new(format!("Reading {}", j.name)).font(strong(22.0)));
                    ui.add_space(8.0);
                    let (n, d) = (j.watch.total.load(Relaxed), j.watch.done.load(Relaxed));
                    let (b, _) = ui.allocate_exact_size(vec2(wide, 8.0), Sense::hover());
                    ui.painter().rect_filled(b, 4.0, t.line);
                    if d > 0 {
                        let w = b.width() * d as f32 / n.max(1) as f32;
                        ui.painter().rect_filled(Rect::from_min_size(b.min, vec2(w, 8.0)), 4.0, t.accent);
                    }
                    ui.add_space(4.0);
                    let s = if d == 0 { format!("Found {} LabVIEW files so far", num(n)) } else if d < n { format!("{} of {} files", num(d), num(n)) } else { "Working out the links".into() };
                    ui.label(RichText::new(s).color(t.dim));
                    let o = j.watch.online.load(Relaxed);
                    if o > 0 {
                        ui.label(RichText::new(format!("{} of them are only in OneDrive, so Windows is downloading them first.", num(o))).color(t.dim));
                    }
                    ui.add_space(8.0);
                    stop = ui.button("Cancel").clicked();
                });
                if stop {
                    j.watch.stop.store(true, Relaxed);
                    self.job = None;
                }
                return;
            }
            let rows = self.recent.len().min(6) as f32;
            let high = 292.0 + if rows > 0.0 { 40.0 + rows * 34.0 } else { 0.0 };
            let r = Rect::from_min_size(pos2(left, (full.center().y - high / 2.0).max(24.0)), vec2(wide, high));
            let over = ctx.input(|i| !i.raw.hovered_files.is_empty());
            #[cfg(feature = "bench")]
            let over = over || std::env::var_os("VINES_OVER").is_some();
            let mut open = None;
            ui.scope_builder(UiBuilder::new().max_rect(r), |ui| {
                let (a, _) = ui.allocate_exact_size(vec2(96.0, 74.0), Sense::hover());
                arrow(ui.painter(), a, true, t.ink, if over { t.accent } else { t.card });
                ui.add_space(10.0);
                ui.label(RichText::new("What does this LabVIEW project need?").font(strong(27.0)));
                ui.add_space(2.0);
                ui.label(RichText::new("Drop a project folder anywhere in this window. Vines only reads your files. It never changes them and does not need LabVIEW.").font(font(15.0)).color(t.dim));
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if primary(ui, t, "Open project folder").clicked() {
                        self.pick_folder(ctx);
                    }
                    if ui.button("Open zip or single VI").clicked() {
                        self.pick_file(ctx);
                    }
                    if ui.add(Button::new("Try the sample").frame(false)).clicked() {
                        self.start(ctx, What::Sample);
                    }
                });
                if rows > 0.0 {
                    ui.add_space(22.0);
                    ui.label(RichText::new("Recent").font(strong(13.0)).color(t.dim));
                    for p in self.recent.iter().take(6) {
                        let (r, resp) = ui.allocate_exact_size(vec2(wide, 30.0), Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(r.expand2(vec2(8.0, 0.0)), 6.0, t.hover);
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }
                        let name = p.file_name().map_or_else(|| p.display().to_string(), |s| s.to_string_lossy().into_owned());
                        let g = theme::line(ui.painter(), &name, strong(14.0), t.ink, wide * 0.5);
                        let x = r.left() + g.size().x + 12.0;
                        let folder = theme::line(ui.painter(), &p.parent().unwrap_or(p).display().to_string(), font(12.5), t.dim, r.right() - x);
                        ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, t.ink);
                        ui.painter().galley(pos2(x, r.center().y - folder.size().y / 2.0), folder, t.dim);
                        if resp.clicked() {
                            open = Some(p.clone());
                        }
                    }
                }
            });
            if let Some(p) = open {
                if p.exists() {
                    self.start(ctx, What::Path(p));
                } else {
                    self.recent.retain(|x| *x != p);
                    self.save();
                    self.say("That folder is no longer there.");
                }
            }
        });
    }

    // ------------------------------------------------------------ top bar
    fn bar(&mut self, ctx: &Context, t: &Skin, acts: &mut Vec<Act>) {
        TopBottomPanel::top("bar")
            .exact_height(54.0)
            .frame(Frame::new().fill(t.panel).inner_margin(Margin::symmetric(14, 11)))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let shut = self.doc.as_ref().is_some_and(|d| d.m.map.shut);
                    for (s, v, tip) in [
                        ("Libraries", true, "One line for each library or folder (Ctrl+1)"),
                        ("All files", false, "Every file, inside its library (Ctrl+2)"),
                    ] {
                        if tab(ui, t, self.view == View::Map && shut == v, s).on_hover_text(tip).clicked() {
                            acts.push(Act::Shut(v));
                        }
                    }
                    for (v, s, tip) in [
                        (View::Trace, "Trace", "Follow the calls one by one (Ctrl+3)"),
                        (View::Files, "Table", "A list you can sort (Ctrl+4)"),
                    ] {
                        if tab(ui, t, self.view == v, s).on_hover_text(tip).clicked() {
                            acts.push(Act::View(v));
                        }
                    }
                    ui.add_space(8.0);
                    let (b, f) = (!self.past.is_empty(), !self.ahead.is_empty());
                    if ui
                        .add_enabled(b, Button::new("←").min_size(vec2(32.0, 30.0)))
                        .on_hover_text("Back (Alt+Left)")
                        .clicked()
                    {
                        self.step(true);
                    }
                    if ui
                        .add_enabled(f, Button::new("→").min_size(vec2(32.0, 30.0)))
                        .on_hover_text("Forward (Alt+Right)")
                        .clicked()
                    {
                        self.step(false);
                    }
                    ui.add_space(4.0);
                    let right = 470.0;
                    let w = (ui.available_width() - right).clamp(150.0, 420.0);
                    let e = ui.add_sized(
                        [w, 30.0],
                        TextEdit::singleline(&mut self.query)
                            .hint_text("Find a VI, class or DLL")
                            .id_salt("find")
                            .margin(Margin::symmetric(10, 6))
                            .vertical_align(Align::Center),
                    );
                    if std::mem::take(&mut self.find) {
                        e.request_focus();
                        if let Some(mut s) = TextEdit::load_state(ctx, e.id) {
                            s.cursor.set_char_range(Some(text::CCursorRange::two(
                                text::CCursor::new(0),
                                text::CCursor::new(self.query.chars().count()),
                            )));
                            s.store(ctx, e.id);
                        }
                    }
                    let spot = (e.rect, e.has_focus() || e.lost_focus());
                    ctx.data_mut(|d| d.insert_temp(Id::new("find-rect"), spot));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if primary(ui, t, "Open").on_hover_text("Open another project folder (Ctrl+O)").clicked() {
                            self.pick_folder(ctx);
                        }
                        ui.menu_button("Save as", |ui| {
                            ui.set_min_width(220.0);
                            for (k, s) in [
                                "Requirements for a README",
                                "Every link (CSV)",
                                "Everything (JSON)",
                                "Problems for CI (SARIF)",
                            ]
                            .iter()
                            .enumerate()
                            {
                                if ui.add(Button::new(*s).frame(false).min_size(vec2(220.0, 26.0))).clicked() {
                                    ui.close();
                                    self.export(k);
                                }
                            }
                        });
                        if ui.button("Read again").on_hover_text("After you change something in LabVIEW (F5)").clicked()
                        {
                            if let Some(w) = self.what.take() {
                                self.start(ctx, w);
                            }
                        }
                        let dark = self.applied == Some(true);
                        if ui.button(if dark { "Light" } else { "Dark" }).on_hover_text("Change the colours").clicked()
                        {
                            self.dark = Some(!dark);
                            self.save();
                        }
                    });
                });
            });
    }

    /// Search results, under the search box.
    fn results(&mut self, ctx: &Context, t: &Skin, acts: &mut Vec<Act>) {
        let Some(d) = &self.doc else { return };
        let Some((r, on)) = ctx.data(|x| x.get_temp::<(Rect, bool)>(Id::new("find-rect"))) else { return };
        if self.view == View::Files || !on || self.query.trim().is_empty() {
            return;
        }
        if self.asked != self.query {
            self.hits = d.m.search(&self.query, 200);
            self.asked = self.query.clone();
            self.hit = 0;
        }
        let (down, up, enter) =
            ctx.input(|i| (i.key_pressed(Key::ArrowDown), i.key_pressed(Key::ArrowUp), i.key_pressed(Key::Enter)));
        if down {
            self.hit = (self.hit + 1).min(self.hits.len().saturating_sub(1));
        }
        if up {
            self.hit = self.hit.saturating_sub(1);
        }
        let mut go = enter.then(|| self.hits.get(self.hit).copied()).flatten();
        Area::new(Id::new("hits")).order(Order::Foreground).fixed_pos(r.left_bottom() + vec2(0.0, 5.0)).show(
            ctx,
            |ui| {
                Frame::popup(ui.style()).inner_margin(5).show(ui, |ui| {
                    let w = r.width().max(440.0);
                    ui.set_width(w);
                    if self.hits.is_empty() {
                        ui.add_space(4.0);
                        ui.label(RichText::new("  Nothing here has that name").color(t.dim));
                        ui.add_space(4.0);
                        return;
                    }
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let n = self.hits.len();
                    let mut s = ScrollArea::vertical().max_height(420.0).auto_shrink([false, true]);
                    if down || up {
                        s = s.vertical_scroll_offset((self.hit as f32 * 40.0 - 180.0).max(0.0));
                    }
                    s.show_rows(ui, 40.0, n, |ui, range| {
                        for k in range {
                            let i = self.hits[k];
                            let (q, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                            if k == self.hit || resp.hovered() {
                                ui.painter().rect_filled(q, 6.0, if k == self.hit { t.pick } else { t.hover });
                            }
                            two_lines(ui, d, t, i, q);
                            if resp.is_pointer_button_down_on() || resp.clicked() {
                                go = Some(i);
                            }
                        }
                    });
                });
            },
        );
        if let Some(i) = go {
            self.query.clear();
            self.asked.clear();
            ctx.memory_mut(|m| {
                if let Some(f) = m.focused() {
                    m.surrender_focus(f)
                }
            });
            if self.view == View::Trace {
                acts.push(Act::Trace(i));
            } else {
                acts.push(Act::Select(Sel::Node(i), true));
            }
        }
    }

    // ------------------------------------------------------------ the answer
    fn answer(&mut self, ctx: &Context, t: &Skin, acts: &mut Vec<Act>) {
        let frame = Frame::new().fill(t.panel);
        let mut again = false;
        SidePanel::left("answer").resizable(true).default_width(310.0).width_range(250.0..=460.0).frame(frame).show(
            ctx,
            |ui| {
                let d = self.doc.as_ref().unwrap();
                let m = &d.m;
                ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    Frame::new().inner_margin(Margin { left: 16, right: 14, top: 14, bottom: 16 }).show(ui, |ui| {
                        ui.label(RichText::new(&m.name).font(strong(17.0)));
                        ui.add_space(6.0);
                        ui.horizontal_top(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(46.0, 40.0), Sense::hover());
                            arrow(ui.painter(), r, m.ready, t.ink, if m.ready { t.good } else { t.card });
                            ui.add_space(2.0);
                            ui.add(Label::new(RichText::new(&m.verdict).font(strong(15.0))).wrap());
                        });
                        let links = m.a.edges.len();
                        ui.label(
                            RichText::new(format!(
                                "{} files and {} links, read in {:.2} s",
                                num(m.a.files.len()),
                                num(links),
                                m.took
                            ))
                            .color(t.dim)
                            .font(font(12.5)),
                        );

                        let mut need = m.a.to_install().peekable();
                        if need.peek().is_some() {
                            heading(ui, t, "Install first");
                        }
                        if !self.installs.is_empty() && !m.root.as_os_str().is_empty() {
                            let now = match (self.labview, &m.checked) {
                                (Some(i), _) => self.installs[i].1.clone(),
                                (None, Some(c)) => c.clone(),
                                _ => "None".into(),
                            };
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Checked on").color(t.dim).font(font(12.5)));
                                ComboBox::from_id_salt("lv").selected_text(now).width(150.0).show_ui(ui, |ui| {
                                    again |= ui.selectable_value(&mut self.labview, None, "Best match").changed();
                                    for (k, x) in self.installs.iter().enumerate() {
                                        again |= ui.selectable_value(&mut self.labview, Some(k), &x.1).changed();
                                    }
                                });
                            });
                        }
                        for (n, p) in need {
                            let has =
                                m.a.installed_scan
                                    .then(|| {
                                        let is = |w| n.items.iter().any(|&i| m.a.nodes[i as usize].installed == w);
                                        if is(Some(false)) {
                                            Some(false)
                                        } else if is(Some(true)) {
                                            Some(true)
                                        } else {
                                            None
                                        }
                                    })
                                    .flatten();
                            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::click());
                            let card = package_card(m, n.package);
                            let on = matches!(self.sel, Sel::Card(c) if Some(c) == card);
                            if on || resp.hovered() {
                                ui.painter().rect_filled(
                                    r.expand2(vec2(6.0, 0.0)),
                                    6.0,
                                    if on { t.pick } else { t.hover },
                                );
                            }
                            let b = Rect::from_center_size(r.left_center() + vec2(14.0, 0.0), vec2(28.0, 28.0));
                            let col = source_colour(m, n.package);
                            ui.painter().rect_filled(b, 5.0, col);
                            let ink = if p.source == Source::Ni { Color32::from_gray(20) } else { Color32::WHITE };
                            ui.painter().text(b.center(), Align2::CENTER_CENTER, initials(&p.name), strong(11.0), ink);
                            let x = b.right() + 10.0;
                            let state = match has {
                                Some(true) => ("Installed", t.good),
                                Some(false) => ("Not installed", t.error),
                                None => (p.source.how(), t.dim),
                            };
                            let g = theme::line(ui.painter(), &p.name, strong(13.0), t.ink, r.right() - x);
                            ui.painter().galley(pos2(x, r.top() + 4.0), g, t.ink);
                            let sub = if has.is_some() {
                                format!("{}, {}", state.0, p.source.how())
                            } else {
                                state.0.to_string()
                            };
                            let g = theme::line(ui.painter(), &sub, font(12.0), state.1, r.right() - x);
                            ui.painter().galley(pos2(x, r.top() + 22.0), g, state.1);
                            if resp.clicked() {
                                let to = card.map_or_else(|| Sel::Set(p.name.clone(), n.users.clone()), Sel::Card);
                                acts.push(Act::Select(to, true));
                            }
                        }

                        let f = &m.a.findings;
                        if f.is_empty() {
                            heading(ui, t, "Nothing to fix");
                        }
                        let mut last = None;
                        for (k, x) in f.iter().enumerate() {
                            let fix = x.severity != Severity::Info;
                            if last != Some(fix) {
                                heading(ui, t, if fix { "Fix" } else { "Good to know" });
                                last = Some(fix);
                            }
                            let col = match x.severity {
                                Severity::Error => t.error,
                                Severity::Warning => t.warn,
                                Severity::Info => t.dim,
                            };
                            let here = self.open == Some(k);
                            let g = ui.painter().layout(
                                x.title.clone(),
                                if here { strong(13.0) } else { font(13.0) },
                                t.ink,
                                ui.available_width() - 24.0,
                            );
                            let (r, resp) =
                                ui.allocate_exact_size(vec2(ui.available_width(), g.size().y + 12.0), Sense::click());
                            if resp.hovered() || here {
                                ui.painter().rect_filled(
                                    r.expand2(vec2(6.0, 0.0)),
                                    6.0,
                                    if here { t.pick } else { t.hover },
                                );
                            }
                            ui.painter().circle_filled(pos2(r.left() + 6.0, r.top() + 14.0), 4.5, col);
                            ui.painter().galley(pos2(r.left() + 20.0, r.top() + 6.0), g, t.ink);
                            if resp.clicked() {
                                self.open = (!here).then_some(k);
                                if !here {
                                    acts.push(Act::Select(Sel::Set(x.title.clone(), x.nodes.clone()), true));
                                } else {
                                    acts.push(Act::Select(Sel::None, false));
                                }
                            }
                        }
                    });
                });
            },
        );
        if again {
            if let Some(w) = self.what.take() {
                self.start(ctx, w);
            }
        }
    }

    // ------------------------------------------------------------ details
    /// A strip that is always there, so nothing on the map shifts when a file is picked. It
    /// reads like the map: callers on the left, the file, then what it uses.
    fn details(&mut self, ctx: &Context, t: &Skin, acts: &mut Vec<Act>) {
        let frame = Frame::new().fill(t.panel).inner_margin(Margin { left: 16, right: 6, top: 10, bottom: 4 });
        TopBottomPanel::bottom("details").resizable(true).default_height(232.0).height_range(150.0..=460.0).frame(frame).show(ctx, |ui| {
            let d = self.doc.as_ref().unwrap();
            let m = &d.m;
            let all = ui.available_rect_before_wrap();
            ui.allocate_rect(all, Sense::hover());
            // On the map of libraries the strip is where the files are listed, so give them room.
            let listed = m.map.shut && matches!(self.sel, Sel::Card(_));
            let side = if listed { (all.width() * 0.24).max(170.0) } else { ((all.width() - 372.0) / 2.0).max(170.0) };
            let cut = [all.left(), all.left() + side, all.right() - side, all.right()];
            let mut part = |k: usize, salt: &str, f: &mut dyn FnMut(&mut Ui)| {
                let r = Rect::from_min_max(pos2(cut[k], all.top()), pos2(cut[k + 1] - 14.0, all.bottom()));
                let mut c = ui.new_child(UiBuilder::new().max_rect(r).id_salt((k, salt)));
                c.set_clip_rect(r.expand2(vec2(7.0, 0.0)));
                ScrollArea::vertical().auto_shrink([false, false]).id_salt((k, salt)).show(&mut c, |ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    f(ui);
                });
            };
            match &self.sel {
                Sel::Node(i) => {
                    let i = *i;
                    let salt = i.to_string();
                    let mut up: Vec<(u32, u8)> = m.used_by.of(i).to_vec();
                    up.sort_by_cached_key(|x| (x.0 >= m.files(), m.low[x.0 as usize].0.clone()));
                    let (own, mut down): (Vec<_>, Vec<_>) = m.uses.of(i).iter().copied().partition(|x| m.builtin[x.0 as usize] && m.node(x.0).installed != Some(false));
                    down.sort_by_cached_key(|x| (std::cmp::Reverse(m.mark[x.0 as usize] == 2), x.0 >= m.files(), x.1, m.low[x.0 as usize].0.clone()));
                    let (parts, down): (Vec<_>, Vec<_>) = down.into_iter().partition(|x| x.1 == CONTAINS);
                    part(0, &salt, &mut |ui| list(ui, d, t, "Used by", "Nothing uses it", &up, &self.sel, acts));
                    part(1, &salt, &mut |ui| file_details(ui, d, t, i, acts));
                    part(2, &salt, &mut |ui| {
                        if down.is_empty() && parts.is_empty() && !own.is_empty() {
                            list(ui, d, t, "Uses only LabVIEW's own VIs:", "", &own, &self.sel, acts);
                            return;
                        }
                        if !down.is_empty() || parts.is_empty() {
                            list(ui, d, t, "Uses", "It uses no other files", &down, &self.sel, acts);
                        }
                        list(ui, d, t, "Contains", "", &parts, &self.sel, acts);
                        list(ui, d, t, "LabVIEW's own VIs", "", &own, &self.sel, acts);
                    });
                }
                Sel::Card(k) => {
                    let c = &m.map.cards[*k as usize];
                    let salt = format!("c{k}");
                    let inside: HashSet<u32> = c.rows.iter().copied().collect();
                    let gather = |up: bool| {
                        let mut v: Vec<(u32, u8)> = c
                            .rows
                            .iter()
                            .flat_map(|&i| if up { m.used_by.of(i) } else { m.uses.of(i) }.iter().copied())
                            .filter(|x| !inside.contains(&x.0) && (!m.builtin[x.0 as usize] || m.node(x.0).installed == Some(false)) && x.1 != CONTAINS)
                            .collect();
                        v.sort_by_cached_key(|x| (x.0 >= m.files(), m.low[x.0 as usize].0.clone(), x.0));
                        v.dedup_by_key(|x| x.0);
                        v
                    };
                    let (up, down) = (gather(true), gather(false));
                    part(0, &salt, &mut |ui| list(ui, d, t, "Used by", "Nothing outside it uses it", &up, &self.sel, acts));
                    part(1, &salt, &mut |ui| {
                        ui.add(Label::new(RichText::new(&c.title).font(strong(17.0))).wrap());
                        let n = c.rows.len();
                        let mut s = format!("{} file{}", num(n), if n == 1 { "" } else { "s" });
                        if let Some(p) = c.package.map(|p| &m.a.packages[p as usize]) {
                            s = if p.source == Source::Unknown {
                                "Vines does not know this add-on. Look up the folder name on vipm.io.".into()
                            } else {
                                format!("Get it from: {}", p.source.how())
                            };
                            if let Some(id) = &p.id {
                                s += &format!("\nPackage id: {id}");
                            }
                        } else if let Some(l) = c.node {
                            s = format!("{s}, {}", m.node(l).path);
                        }
                        ui.add(Label::new(RichText::new(s).color(t.dim)).wrap());
                        if let Some(l) = c.node {
                            buttons(ui, d, t, l, acts);
                        }
                        if listed {
                            grid(ui, d, t, &c.rows, 190.0, &self.sel, acts);
                        }
                    });
                    part(2, &salt, &mut |ui| list(ui, d, t, "Uses", "It uses nothing outside itself", &down, &self.sel, acts));
                }
                Sel::Set(name, v) => {
                    let r = Rect::from_min_max(all.min, pos2(all.right() - 8.0, all.bottom()));
                    let mut c = ui.new_child(UiBuilder::new().max_rect(r));
                    c.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(name).font(strong(16.0)));
                        if let Some(f) = self.open.and_then(|k| m.a.findings.get(k)).filter(|f| f.title == *name) {
                            ui.label(RichText::new(f.fix).color(t.dim));
                        }
                    });
                    c.add_space(4.0);
                    ScrollArea::vertical().auto_shrink([false, false]).id_salt(name).show(&mut c, |ui| grid(ui, d, t, v, 250.0, &self.sel, acts));
                }
                Sel::None => {
                    let (one, two) = if self.view != View::Map {
                        (["Click a file", "What uses it shows up here on the left, what it uses on the right."], ["Double-click a file", "Traces the calls that lead to it, one column per step."])
                    } else if m.map.shut {
                        (
                            ["Click a library", "Its wires appear, and its files are listed here. Callers show up on the left, what it uses on the right."],
                            ["Double-click a library", "Opens the map of every file, at that library."],
                        )
                    } else {
                        (
                            ["Click a file", "Its wires appear. Callers show up here on the left, what it uses on the right. Click a card's title for the whole library."],
                            ["Double-click a file", "Traces the calls that lead to it, one column per step."],
                        )
                    };
                    for (k, [a, b]) in [(0, one), (1, two)] {
                        part(k, "none", &mut |ui| {
                            ui.label(RichText::new(a).font(strong(16.0)));
                            ui.add(Label::new(RichText::new(b).color(t.dim)).wrap());
                        });
                    }
                    part(2, "none", &mut |ui| {
                        ui.label(RichText::new("Wire colours").font(strong(16.0)));
                        for (k, (s, ..)) in WIRES.iter().enumerate().filter(|x| x.0 != CONTAINS as usize) {
                            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
                            theme::wire(ui.painter(), &[r.left_center(), r.left_center() + vec2(30.0, 0.0)], Stroke::new(2.5_f32, t.wire(k)), k == 5);
                            ui.painter().text(r.left_center() + vec2(40.0, 0.0), Align2::LEFT_CENTER, s, font(13.0), t.ink);
                        }
                    });
                }
            }
        });
    }

    fn overlay(&mut self, ctx: &Context, t: &Skin) {
        if let Some(g) = self.hover.clone() {
            Area::new(Id::new("path"))
                .order(Order::Foreground)
                .interactable(false)
                .anchor(Align2::CENTER_BOTTOM, [0.0, -10.0])
                .show(ctx, |ui| {
                    Frame::new()
                        .fill(t.ink)
                        .corner_radius(6)
                        .inner_margin(Margin::symmetric(10, 5))
                        .show(ui, |ui| ui.add(Label::new(RichText::new(g).color(t.panel).font(font(12.5))).extend()));
                });
        }
        let old = self.note.as_ref().is_some_and(|n| n.1.elapsed() > Duration::from_secs(6));
        if old {
            self.note = None;
        }
        if let Some((s, _)) = &self.note {
            ctx.request_repaint_after(Duration::from_millis(500));
            Area::new(Id::new("note")).order(Order::Tooltip).anchor(Align2::CENTER_BOTTOM, [0.0, -46.0]).show(
                ctx,
                |ui| {
                    Frame::new().fill(t.ink).corner_radius(8).inner_margin(Margin::symmetric(16, 10)).show(ui, |ui| {
                        ui.set_max_width(560.0);
                        ui.add(Label::new(RichText::new(s).color(t.panel)).wrap_mode(TextWrapMode::Extend));
                    });
                },
            );
        }
        if self.doc.is_some() && ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let r = ctx.content_rect();
            let p = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("drop")));
            p.rect_filled(r, 0.0, t.canvas.gamma_multiply(0.93));
            p.rect_stroke(r.shrink(16.0), 12.0, Stroke::new(3.0_f32, t.accent), StrokeKind::Inside);
            p.text(r.center(), Align2::CENTER_CENTER, "Drop to open this project", strong(26.0), t.ink);
        }
    }
}

// ---------------------------------------------------------------- pieces

pub fn num(n: usize) -> String {
    let s = n.to_string();
    let mut o = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            o.push(',');
        }
        o.push(c);
    }
    o
}
fn initials(s: &str) -> String {
    let s = s.trim_start_matches("NI-").trim_start_matches("NI ");
    let v: String =
        s.split([' ', '-']).filter_map(|w| w.chars().next()).filter(|c| c.is_alphanumeric()).take(2).collect();
    v.to_uppercase()
}
fn heading(ui: &mut Ui, t: &Skin, s: &str) {
    ui.add_space(14.0);
    ui.label(RichText::new(s).font(strong(14.0)).color(t.ink));
}
fn primary(ui: &mut Ui, t: &Skin, s: &str) -> Response {
    ui.add(
        Button::new(RichText::new(s).font(strong(13.5)).color(t.accent_ink))
            .fill(t.accent)
            .stroke(Stroke::NONE)
            .min_size(vec2(0.0, 30.0)),
    )
}
fn folder(m: &Model, i: u32) -> String {
    let p = &m.node(i).path;
    p.rsplit_once('/').map_or(String::new(), |x| x.0.to_string())
}
fn two_lines(ui: &Ui, d: &Doc, t: &Skin, i: u32, r: Rect) {
    let p = ui.painter();
    let b = Rect::from_center_size(r.left_center() + vec2(20.0, 0.0), vec2(26.0, 26.0));
    icon(p, d, i, b, 1.0, None, ui.clip_rect());
    let x = b.right() + 9.0;
    let col = if d.m.mark[i as usize] == 2 { t.error } else { t.ink };
    let g = theme::line(p, &d.m.node(i).name, strong(13.0), col, r.right() - x - 6.0);
    p.galley(pos2(x, r.top() + 4.0), g, col);
    let g = theme::line(p, &folder(&d.m, i), font(12.0), t.dim, r.right() - x - 6.0);
    p.galley(pos2(x, r.top() + 21.0), g, t.dim);
}

/// One file in a side list. The bar on the left is the colour of its wire.
fn node_row(ui: &mut Ui, d: &Doc, t: &Skin, i: u32, w: Option<u8>, sel: &Sel, acts: &mut Vec<Act>) {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 27.0), Sense::click());
    let p = ui.painter();
    let on = matches!(sel, Sel::Node(x) if *x == i);
    if on || resp.hovered() {
        p.rect_filled(r.expand2(vec2(6.0, 0.0)), 5.0, if on { t.pick } else { t.hover });
    }
    if let Some(w) = w {
        p.rect_filled(Rect::from_min_size(r.min + vec2(-3.0, 5.0), vec2(3.0, 17.0)), 1.5, t.wire(w as usize));
    }
    let b = Rect::from_center_size(r.left_center() + vec2(15.0, 0.0), vec2(20.0, 20.0));
    icon(p, d, i, b, 1.0, None, ui.clip_rect());
    let mark = d.m.mark[i as usize];
    let col = if mark == 2 { t.error } else { t.ink };
    let g = theme::line(p, short(&d.m.node(i).name), font(13.0), col, r.right() - b.right() - 10.0);
    let end = b.right() + 8.0 + g.size().x + 10.0;
    p.galley(pos2(b.right() + 8.0, r.center().y - g.size().y / 2.0), g, col);
    // Where it lives, when it comes from somewhere else.
    let c = d.m.map.at[i as usize].0;
    if w.is_some() && c != NOWHERE && r.right() - end > 50.0 {
        let g = theme::line(p, &d.m.map.cards[c as usize].title, font(12.0), t.dim, r.right() - end - 4.0);
        p.galley(pos2(end, r.center().y - g.size().y / 2.0), g, t.dim);
    }
    if resp.hovered() {
        acts.push(Act::Hover(i));
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if resp.double_clicked() {
        acts.push(Act::Trace(i));
    } else if resp.clicked() {
        acts.push(Act::Select(Sel::Node(i), true));
    }
    resp.context_menu(|ui| menu(ui, d, i, acts));
}

fn list(ui: &mut Ui, d: &Doc, t: &Skin, title: &str, none: &str, v: &[(u32, u8)], sel: &Sel, acts: &mut Vec<Act>) {
    if v.is_empty() {
        if !none.is_empty() {
            ui.label(RichText::new(none).color(t.dim));
        }
        return;
    }
    ui.label(RichText::new(format!("{title} {}", num(v.len()))).font(strong(14.0)));
    let id = ui.id().with((title, "more"));
    let max = ui.data(|x| x.get_temp::<usize>(id)).unwrap_or(24);
    ui.spacing_mut().item_spacing.y = 0.0;
    for &(i, w) in v.iter().take(max) {
        node_row(ui, d, t, i, Some(w), sel, acts);
    }
    ui.spacing_mut().item_spacing.y = 5.0;
    ui.add_space(8.0);
    if v.len() > max && ui.button(format!("Show {} more", num((v.len() - max).min(400)))).clicked() {
        ui.data_mut(|x| x.insert_temp(id, max + 400));
    }
}

/// Files in as many columns as fit.
fn grid(ui: &mut Ui, d: &Doc, t: &Skin, v: &[u32], wide: f32, sel: &Sel, acts: &mut Vec<Act>) {
    let cols = (ui.available_width() / wide).floor().max(1.0) as usize;
    let w = ui.available_width() / cols as f32;
    let (area, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), v.len().div_ceil(cols) as f32 * 27.0), Sense::hover());
    let seen = ui.clip_rect();
    let first = ((seen.top() - area.top()) / 27.0).floor().max(0.0) as usize;
    let last = (((seen.bottom() - area.top()) / 27.0).ceil().max(0.0) as usize).min(v.len().div_ceil(cols));
    for y in first..last {
        for (x, &i) in v.iter().skip(y * cols).take(cols).enumerate() {
            let r = Rect::from_min_size(area.min + vec2(x as f32 * w, y as f32 * 27.0), vec2(w - 16.0, 27.0));
            let mut c = ui.new_child(UiBuilder::new().max_rect(r).id_salt(("cell", i)));
            node_row(&mut c, d, t, i, None, sel, acts);
        }
    }
}

/// A way back to the whole map, shown once part of it is out of sight.
fn back_out(ui: &mut Ui, t: &Skin, acts: &mut Vec<Act>) {
    let r = Rect::from_min_size(ui.max_rect().left_bottom() + vec2(16.0, -46.0), vec2(170.0, 30.0));
    let b = Button::new("Show the whole map").fill(t.panel).stroke(Stroke::new(1.0_f32, t.line));
    let mut c = ui.new_child(UiBuilder::new().max_rect(r));
    if c.add(b).on_hover_text("Press F").clicked() {
        acts.push(Act::Fit);
    }
}

fn file_details(ui: &mut Ui, d: &Doc, t: &Skin, i: u32, acts: &mut Vec<Act>) {
    let m = &d.m;
    let n = m.node(i);
    ui.horizontal_top(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
        icon(ui.painter(), d, i, r, 1.0, None, ui.clip_rect());
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add(Label::new(RichText::new(&n.name).font(strong(16.0))).wrap());
            ui.add(Label::new(RichText::new(&n.path).color(t.dim).font(font(12.5))).wrap());
        });
    });
    let small = |ui: &mut Ui, s: String, c: Color32| {
        ui.add(Label::new(RichText::new(s).color(c).font(font(12.5))).wrap());
    };
    let why = match n.kind {
        NodeKind::Missing => Some("Missing. The callers expect it there."),
        NodeKind::Outside if n.installed != Some(true) => Some("Expected outside the project folder."),
        NodeKind::Searched => Some("A TestStand sequence calls it. It is not in this folder."),
        NodeKind::External if n.installed == Some(false) => Some("Not found in the LabVIEW on this PC."),
        _ => None,
    };
    buttons(ui, d, t, i, acts);
    if let Some(w) = why {
        ui.add(Label::new(RichText::new(w).color(t.error).font(strong(12.5))).wrap());
    }
    if let Some(l) = n.last_seen.as_ref().filter(|l| **l != n.path) {
        small(ui, format!("Last seen at {l}"), t.dim);
    }
    if let Some(p) = m.source(i).filter(|p| p.source != Source::LabVIEW) {
        small(ui, format!("Part of {} ({})", p.name, p.source.how()), t.dim);
    }
    if let Some(f) = m.file(i) {
        if let Some(v) = f.version {
            let by = f.saved_by.as_ref().map_or(String::new(), |b| format!(", saved by {b}"));
            small(ui, format!("{}{by}", v.product()), t.dim);
        }
        if !f.owner.is_empty() {
            let c = m.map.at[i as usize].0;
            let text = RichText::new(format!("In {}", f.owner.join(" › "))).font(font(12.5));
            if c == NOWHERE {
                ui.label(text.color(t.dim));
            } else if ui
                .add(Label::new(text.color(t.ink).underline()).sense(Sense::click()))
                .on_hover_cursor(CursorIcon::PointingHand)
                .clicked()
            {
                acts.push(Act::Select(Sel::Card(c), true));
            }
        }
        if let Some(e) = &f.error {
            small(ui, format!("Could not read it: {e}"), t.error);
        }
        let tags: Vec<&str> = flag::NAMES.iter().filter(|x| f.flags & x.0 != 0).map(|x| x.1).collect();
        if !tags.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
                for s in tags {
                    Frame::new()
                        .fill(t.hover)
                        .corner_radius(5)
                        .inner_margin(Margin::symmetric(7, 2))
                        .show(ui, |ui| ui.label(RichText::new(s).font(font(12.0))));
                }
            });
        }
    }
    // Walking the whole graph is worth doing once per selection, not once per frame.
    let id = Id::new("reach");
    let (at, pull, hit) =
        ui.data(|x| x.get_temp::<(u32, usize, usize)>(id)).filter(|x| x.0 == i).unwrap_or_else(|| {
            let nf = m.a.files.len();
            let c = |g: &Adj| {
                g.reach(&[i]).iter().take(nf).filter(|v| **v).count().saturating_sub(((i as usize) < nf) as usize)
            };
            (i, c(&m.a.load), c(&m.a.users))
        });
    ui.data_mut(|x| x.insert_temp(id, (at, pull, hit)));
    if pull > 0 {
        small(
            ui,
            format!("Opening it loads {} other project file{}.", num(pull), if pull == 1 { "" } else { "s" }),
            t.ink,
        );
    }
    if hit > 0 {
        let s = if hit == 1 { "" } else { "s" };
        let gone = m.mark[i as usize] == 2 && m.file(i).is_none();
        small(
            ui,
            if gone {
                format!("{} file{s} cannot load without it.", num(hit))
            } else {
                format!("Changing it can affect {} file{s}.", num(hit))
            },
            t.ink,
        );
    }
}

fn buttons(ui: &mut Ui, d: &Doc, t: &Skin, i: u32, acts: &mut Vec<Act>) {
    let m = &d.m;
    ui.horizontal_wrapped(|ui| {
        if primary(ui, t, "Trace").on_hover_text("How the project gets here, step by step (Enter)").clicked() {
            acts.push(Act::Trace(i));
        }
        if m.file(i).is_some() && !m.root.as_os_str().is_empty() {
            if ui.button("Show in folder").clicked() {
                acts.push(Act::Reveal(i));
            }
            if ui.button("Open in LabVIEW").clicked() {
                acts.push(Act::Launch(i));
            }
        }
    });
}

/// The plain list: sortable, filtered by the search box.
fn table(ui: &mut Ui, d: &Doc, t: &Skin, f: &mut Files, query: &str, sel: &Sel, acts: &mut Vec<Act>) {
    let m = &d.m;
    let nf = m.a.files.len();
    Frame::new().inner_margin(Margin { left: 16, right: 16, top: 10, bottom: 8 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            for (s, n) in [
                (Show::Project, "In the project"),
                (Show::Problems, "Problems"),
                (Show::Unused, "No callers"),
                (Show::Everything, "Everything it needs"),
            ] {
                if tab(ui, t, f.show == s, n).clicked() {
                    f.show = s;
                }
            }
        });
    });
    let count = |i: u32, up: bool| if up { m.used_by.of(i).len() } else { m.uses.of(i).len() };
    let weight = |i: u32| (m.a.weight.get(i as usize).copied().unwrap_or(0) as usize).saturating_sub(1);
    let key = (query.trim().to_lowercase(), f.by, f.down, f.show as u8);
    if f.key.as_ref() != Some(&key) {
        let mut v: Vec<u32> = match f.show {
            Show::Project => (0..nf as u32).collect(),
            Show::Problems => (0..m.a.nodes.len() as u32).filter(|&i| m.mark[i as usize] > 0).collect(),
            Show::Unused => m.a.unused.clone(),
            Show::Everything => (0..m.a.nodes.len() as u32).collect(),
        };
        let words: Vec<&str> = key.0.split_whitespace().collect();
        if !words.is_empty() {
            v.retain(|&i| words.iter().all(|w| m.low[i as usize].0.contains(w) || m.low[i as usize].1.contains(w)));
        }
        use rayon::slice::ParallelSliceMut;
        let name = |i: u32| &m.low[i as usize].0;
        v.par_sort_by(|&a, &b| {
            let c = match f.by {
                0 => name(a).cmp(name(b)),
                1 => m.low[a as usize].1.cmp(&m.low[b as usize].1),
                2 => count(a, true).cmp(&count(b, true)),
                3 => count(a, false).cmp(&count(b, false)),
                4 => weight(a).cmp(&weight(b)),
                _ => m.file(a).and_then(|x| x.version).cmp(&m.file(b).and_then(|x| x.version)),
            };
            if f.down { c.reverse() } else { c }.then_with(|| name(a).cmp(name(b)))
        });
        f.rows = v;
        f.key = Some(key);
    }
    let full = ui.available_width() - 32.0 - 14.0;
    let fixed = [86.0, 70.0, 104.0, 112.0];
    let rest = (full - fixed.iter().sum::<f32>()).max(320.0);
    let w = [rest * 0.44, rest * 0.56, fixed[0], fixed[1], fixed[2], fixed[3]];
    let names = ["Name", "Folder", "Used by", "Uses", "Brings in", "Saved in"];
    let tips = [
        "",
        "",
        "Files that use this one",
        "Files this one uses",
        "Other files that load only because of this one",
        "",
    ];
    Frame::new().inner_margin(Margin { left: 16, right: 16, top: 0, bottom: 0 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for k in 0..6 {
                let (r, resp) = ui.allocate_exact_size(vec2(w[k], 28.0), Sense::click());
                let s = if f.by == k {
                    format!("{} {}", names[k], if f.down { "↓" } else { "↑" })
                } else {
                    names[k].into()
                };
                let col = if f.by == k || resp.hovered() { t.ink } else { t.dim };
                let g = theme::line(ui.painter(), &s, strong(12.5), col, w[k] - 8.0);
                let x = if (2..5).contains(&k) { r.right() - 14.0 - g.size().x } else { r.left() + 8.0 };
                ui.painter().galley(pos2(x, r.center().y - g.size().y / 2.0), g, col);
                if resp.clicked() {
                    f.down = if f.by == k { !f.down } else { k >= 2 };
                    f.by = k;
                }
                if !tips[k].is_empty() {
                    resp.on_hover_text(tips[k]);
                }
            }
        });
        let boxed = ui.available_rect_before_wrap();
        let boxed = Rect::from_min_max(boxed.min, pos2(boxed.right(), boxed.bottom() - 14.0));
        ui.painter().rect(boxed, 8.0, t.card, Stroke::new(1.0_f32, t.line), StrokeKind::Outside);
        if f.rows.is_empty() {
            ui.painter().text(
                boxed.center_top() + vec2(0.0, 40.0),
                Align2::CENTER_CENTER,
                if query.trim().is_empty() { "Nothing in this list" } else { "Nothing here matches the search" },
                font(14.0),
                t.dim,
            );
        }
        let mut c = ui.new_child(UiBuilder::new().max_rect(boxed.shrink(3.0)));
        c.spacing_mut().item_spacing.y = 0.0;
        ScrollArea::vertical().auto_shrink([false, false]).show_rows(&mut c, 30.0, f.rows.len(), |ui, range| {
            for k in range {
                let i = f.rows[k];
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
                let p = ui.painter();
                let on = matches!(sel, Sel::Node(x) if *x == i);
                if on || resp.hovered() {
                    p.rect_filled(r, 4.0, if on { t.pick } else { t.hover });
                }
                let ir = Rect::from_center_size(r.left_center() + vec2(18.0, 0.0), vec2(20.0, 20.0));
                icon(p, d, i, ir, 1.0, None, ui.clip_rect());
                let mark = m.mark[i as usize];
                let col = if mark == 2 { t.error } else { t.ink };
                let mut x = r.left() - 3.0;
                let put = |s: &str, x: f32, w: f32, right: bool, c: Color32| {
                    let g = theme::line(p, s, font(13.0), c, w);
                    let x = if right { x + w - g.size().x } else { x };
                    p.galley(pos2(x, r.center().y - g.size().y / 2.0), g, c);
                };
                put(&m.node(i).name, ir.right() + 8.0, w[0] - 50.0, false, col);
                if mark > 0 {
                    p.circle_filled(pos2(x + w[0] - 12.0, r.center().y), 3.6, if mark == 2 { t.error } else { t.warn });
                }
                x += w[0];
                put(&folder(m, i), x + 8.0, w[1] - 16.0, false, t.dim);
                x += w[1];
                put(&num(count(i, true)), x, w[2] - 14.0, true, t.ink);
                x += w[2];
                put(&num(count(i, false)), x, w[3] - 14.0, true, t.ink);
                x += w[3];
                if weight(i) > 0 {
                    put(&num(weight(i)), x, w[4] - 14.0, true, t.ink);
                }
                x += w[4];
                if let Some(v) = m.file(i).and_then(|f| f.version) {
                    put(&v.product(), x + 8.0, w[5] - 10.0, false, t.dim);
                }
                if resp.double_clicked() {
                    acts.push(Act::Trace(i));
                } else if resp.clicked() {
                    acts.push(Act::Select(Sel::Node(i), false));
                }
                resp.context_menu(|ui| menu(ui, d, i, acts));
            }
        });
    });
}
