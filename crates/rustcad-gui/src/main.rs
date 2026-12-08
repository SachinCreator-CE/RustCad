//! RustCAD desktop app. Every interactive action is turned into a RustCAD text
//! command and run through the same engine the CLI and MCP server use, so
//! the command log doubles as a script and a tutorial.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui::{
    self, emath::GuiRounding, Align2, Color32, CursorIcon, FontId, Key, KeyboardShortcut, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, Sense,
    Shape as EShape, Stroke, StrokeKind, TextureOptions, Vec2,
};
use rustcad_core::geom::{arc_from_3, Affine};
use rustcad_core::png::View;
use rustcad_core::snap::{self, Snap, SnapKind};
use rustcad_core::{aci, cmd, fmt, io, v2, BBox, Doc, Entity, Shape, V2};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::SystemTime;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tool {
    Line,
    Poly,
    Circle,
    Arc3,
    Rect,
    Move,
    Copy,
    Rotate,
    Scale,
    Mirror,
    Offset,
    Trim,
    Erase,
}

impl Tool {
    fn from_cmd(s: &str) -> Option<Tool> {
        Some(match s.to_ascii_uppercase().as_str() {
            "L" | "LINE" => Tool::Line,
            "PL" | "PLINE" => Tool::Poly,
            "C" | "CIRCLE" => Tool::Circle,
            "A" | "A3" | "ARC" => Tool::Arc3,
            "R" | "RECT" => Tool::Rect,
            "M" | "MOVE" => Tool::Move,
            "CP" | "COPY" => Tool::Copy,
            "RO" | "ROTATE" => Tool::Rotate,
            "SC" | "SCALE" => Tool::Scale,
            "MI" | "MIRROR" => Tool::Mirror,
            "O" | "OFFSET" => Tool::Offset,
            "TR" | "TRIM" => Tool::Trim,
            "E" | "ERASE" | "DEL" => Tool::Erase,
            _ => return None,
        })
    }
    fn needs_sel(self) -> bool {
        matches!(self, Tool::Move | Tool::Copy | Tool::Rotate | Tool::Scale | Tool::Mirror | Tool::Erase)
    }
    fn label(self) -> &'static str {
        match self {
            Tool::Line => "LINE",
            Tool::Poly => "PLINE",
            Tool::Circle => "CIRCLE",
            Tool::Arc3 => "ARC",
            Tool::Rect => "RECT",
            Tool::Move => "MOVE",
            Tool::Copy => "COPY",
            Tool::Rotate => "ROTATE",
            Tool::Scale => "SCALE",
            Tool::Mirror => "MIRROR",
            Tool::Offset => "OFFSET",
            Tool::Trim => "TRIM",
            Tool::Erase => "ERASE",
        }
    }
}

struct Pending {
    tool: Tool,
    pts: Vec<V2>,
    picking_sel: bool,
    offset_d: Option<f64>,
    offset_id: Option<u32>,
    /// Line tool: `doc.rev` right after each segment it drew (one per point
    /// after the first). A segment is the newest undo step only while its
    /// entry still equals `doc.rev`, so `u` never undoes someone else's work.
    seg_revs: Vec<u64>,
}

#[derive(Clone, Copy, PartialEq)]
enum LogKind {
    In,
    Out,
    Err,
}

struct App {
    doc: Doc,
    center: V2,
    zoom: f64,
    view: Rect,
    sel: Vec<u32>,
    pending: Option<Pending>,
    input: String,
    log: Vec<(String, LogKind)>,
    last_input: String,
    osnap: bool,
    ortho: bool,
    grid_snap: bool,
    grid_show: bool,
    snap: Option<Snap>,
    cursor: Option<V2>,
    raw: Option<V2>,
    hover: Option<u32>,
    drag_start: Option<Pos2>,
    fit_next: bool,
    file_mtime: Option<SystemTime>,
    next_poll: f64,
    new_layer: String,
    /// bumped whenever `doc` is replaced (open, reload); with `doc.rev` it
    /// keys every cache, since a new document counts revisions from scratch
    doc_gen: u64,
    cache_key: (u64, u64),
    bboxes: Vec<BBox>,
    /// fill trapezoids per hatch entity, rebuilt with the bbox cache
    fills: std::collections::HashMap<u32, Vec<[V2; 4]>>,
    /// plain parts (lines, label text, outlines) of dimensions and solids
    flats: std::collections::HashMap<u32, Vec<Shape>>,
    /// any visible solid
    has_solids: bool,
    p3d: Preview3d,
    title: String,
    warned_external: bool,
    frames: u64,
    fake_cursor: Option<V2>,
    shot_sent: bool,
    /// widget ids of the command prompt and the new-layer box (last frame)
    cmd_id: Option<egui::Id>,
    layer_id: Option<egui::Id>,
    /// Space pressed on an empty prompt: pans while dragging, finishes on release
    space_down: bool,
    space_panned: bool,
    history: Vec<String>,
    hist_pos: Option<usize>,
    /// close requested with unsaved edits
    ask_close: bool,
    allow_close: bool,
}

/// What the app adds to the command language (Help menu).
const APP_HELP: &str = "App:  Z zoom extents | 3D [iso|four|plan] [dims|nodims] [off]: 3D preview window (F4) | #sel = the selection
      F3 object snap | F7 grid | F8 ortho | F9 grid snap | Space or Enter repeats | Esc cancels | Del erases";

const SEL_COLOR: Color32 = Color32::from_rgb(255, 170, 40);
const PREVIEW: Color32 = Color32::from_rgb(90, 200, 255);
const BG: Color32 = Color32::from_rgb(28, 30, 34);

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// For RUSTCAD_SCREENSHOT: no animations, so a window that has just opened
/// is captured fully drawn rather than halfway through its fade-in.
fn hold_still(ctx: &egui::Context) {
    ctx.all_styles_mut(|s| s.animation_time = 0.0);
}

/// Does a typed line that failed to parse as a point read as a command plus
/// arguments (`C 5,5 3`, `3D four,dims`)? Points may hold spaces and `pi`
/// (`1 + 2, 0`, `pi, 1`), so it takes a command word followed by more text.
fn looks_like_command(s: &str) -> bool {
    let mut words = s.split_whitespace();
    let (Some(w), Some(_)) = (words.next(), words.next()) else { return false };
    w.eq_ignore_ascii_case("3D") || (w.starts_with(|c: char| c.is_ascii_alphabetic()) && w.chars().all(|c| c.is_ascii_alphanumeric()) && !w.eq_ignore_ascii_case("pi"))
}

/// Put the selection in place of each `#sel` selector. A longer name that
/// starts with "sel" (`#selected`, `#sel*`) and quoted text stay as they are.
fn expand_sel(src: &str, sel: &str) -> String {
    let mut out = String::with_capacity(src.len() + sel.len());
    let mut rest = src;
    let mut in_q = false;
    while let Some(c) = rest.chars().next() {
        if in_q {
            let n = if c == '\\' { rest.chars().take(2).map(char::len_utf8).sum() } else { c.len_utf8() };
            out.push_str(&rest[..n]);
            in_q = c != '"';
            rest = &rest[n..];
            continue;
        }
        if let Some(after) = rest.strip_prefix("#sel") {
            if !after.starts_with(|ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '.' | '*')) {
                out.push_str(sel);
                rest = after;
                continue;
            }
        }
        in_q = c == '"';
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// A short word for what a shape is (status bar).
fn kind_word(s: &Shape) -> &'static str {
    match s {
        Shape::Line { .. } => "line",
        Shape::Circle { .. } => "circle",
        Shape::Arc { .. } => "arc",
        Shape::Poly { closed: true, .. } => "closed polyline",
        Shape::Poly { .. } => "polyline",
        Shape::Text { .. } => "text",
        Shape::Hatch { .. } => "fill",
        Shape::Dim { .. } => "dimension",
        Shape::Solid(_) => "solid",
    }
}

/// One line of object info: id, name (written `=name`, the way commands
/// take it) and the shape's command text.
fn ent_info(e: &Entity, text: Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let tf = |color: Color32| egui::TextFormat { font_id: FontId::monospace(11.0), color, ..Default::default() };
    job.append(&format!("#{} ", e.id), 0.0, tf(text.gamma_multiply(0.7)));
    if let Some(n) = &e.name {
        job.append(&format!("={n} "), 0.0, tf(PREVIEW));
    }
    job.append(&fmt::shape(&e.shape, 3), 0.0, tf(text));
    job
}

// ------------------------------------------------------------ 3D preview

/// The longer side of a preview image, in pixels.
const PREVIEW_MAX_PX: f32 = 1600.0;

/// Everything a preview image depends on: it is rendered again only when
/// this changes, never just because a frame is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct ShotKey {
    /// (document generation, revision): an opened or reloaded document
    /// counts revisions from scratch, the generation tells them apart
    doc: (u64, u64),
    view: View,
    dims: bool,
    w: u32,
    h: u32,
}

/// Image size in pixels for an area of `size` points: the area at the
/// screen's pixel density, the longer side capped at `PREVIEW_MAX_PX`.
/// `None` when the area is too small to be worth a render.
fn preview_px(size: Vec2, ppp: f32) -> Option<(u32, u32)> {
    let (w, h) = (size.x * ppp, size.y * ppp);
    if !(w.is_finite() && h.is_finite() && w >= 32.0 && h >= 32.0) {
        return None;
    }
    let k = (PREVIEW_MAX_PX / w.max(h)).min(1.0);
    Some(((w * k).round() as u32, (h * k).round() as u32))
}

/// Start a render when the wanted image is not the one shown and none is in
/// flight. A busy renderer is waited for, so a burst of edits costs one more
/// render rather than one per edit.
fn needs_render(want: &ShotKey, shown: Option<&ShotKey>, busy: Option<&ShotKey>) -> bool {
    busy.is_none() && shown != Some(want)
}

/// What a render needs (layers and the visible objects), as a document of
/// its own that can go to another thread.
fn render_copy(doc: &Doc) -> Doc {
    let mut d = Doc::new();
    d.layers = doc.layers.clone();
    for e in doc.ents().filter(|e| doc.visible(e)) {
        d.add_full(e.layer, e.color, e.shape.clone());
    }
    d
}

type Rendered = Result<egui::ColorImage, String>;

fn render_image(doc: &Doc, k: ShotKey) -> Rendered {
    let png = rustcad_core::png::render(doc, k.w, k.h, k.view, k.dims)?;
    let pm = rustcad_core::png::tiny_skia::Pixmap::decode_png(&png).map_err(|e| e.to_string())?;
    Ok(egui::ColorImage::from_rgba_premultiplied([pm.width() as usize, pm.height() as usize], pm.data()))
}

/// The 3D preview window: shaded views from `png::render`, drawn on a
/// worker thread and kept as a texture until the drawing, the view or the
/// window size changes.
struct Preview3d {
    open: bool,
    view: View,
    dims: bool,
    tex: Option<egui::TextureHandle>,
    /// what `tex` (or `err`) shows
    shown: Option<ShotKey>,
    /// what the open window asked for when last drawn
    want: Option<ShotKey>,
    job: Option<(ShotKey, mpsc::Receiver<Rendered>)>,
    err: Option<String>,
    /// renders started so far
    renders: u64,
}

impl Preview3d {
    fn new() -> Preview3d {
        Preview3d { open: false, view: View::Iso, dims: false, tex: None, shown: None, want: None, job: None, err: None, renders: 0 }
    }

    /// Nothing left to draw: closed, or showing what it was last asked for.
    fn ready(&self) -> bool {
        !self.open || (self.job.is_none() && self.want.is_some() && self.shown == self.want)
    }

    fn start(&mut self, ctx: &egui::Context, key: ShotKey, doc: &Doc) {
        let copy = render_copy(doc);
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new().name("rustcad-3d".into()).spawn(move || {
            let _ = tx.send(render_image(&copy, key));
            ctx.request_repaint();
        });
        self.renders += 1;
        match spawned {
            Ok(_) => self.job = Some((key, rx)),
            Err(e) => {
                self.shown = Some(key);
                self.err = Some(format!("can't start the renderer: {e}"));
            }
        }
    }

    /// Move a finished render, if there is one, into the texture.
    fn poll(&mut self, ctx: &egui::Context) {
        let Some((key, rx)) = &self.job else { return };
        let res = match rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("the renderer stopped".into()),
        };
        self.shown = Some(*key);
        self.job = None;
        match res {
            Ok(img) => {
                self.err = None;
                match &mut self.tex {
                    Some(t) => t.set(img, TextureOptions::LINEAR),
                    None => self.tex = Some(ctx.load_texture("rustcad-3d", img, TextureOptions::LINEAR)),
                }
            }
            Err(e) => self.err = Some(e),
        }
    }

    /// `3D` options: on, off, a view (iso four plan), dims, nodims; any of
    /// them opens the window unless `off` is given. None at all toggles it.
    /// A bad word changes nothing.
    fn apply(&mut self, spec: &str) -> Result<(), String> {
        let words: Vec<String> = spec.split(|c: char| c == ',' || c.is_whitespace()).filter(|w| !w.is_empty()).map(str::to_ascii_lowercase).collect();
        if words.is_empty() {
            self.open = !self.open;
            return Ok(());
        }
        let (mut open, mut view, mut dims) = (true, self.view, self.dims);
        for w in &words {
            match w.as_str() {
                "on" | "1" => open = true,
                "off" | "0" => open = false,
                "dims" => dims = true,
                "nodims" => dims = false,
                _ => match View::parse(w) {
                    Some(v) if v != View::Auto => view = v,
                    // no "3D:" prefix: callers quote the statement, as the core does
                    _ => return Err(format!("unknown option '{w}' (iso four plan dims nodims off)")),
                },
            }
        }
        (self.open, self.view, self.dims) = (open, view, dims);
        Ok(())
    }

    fn describe(&self) -> String {
        if !self.open {
            return "3D preview off".into();
        }
        let v = match self.view {
            View::Four => "four views",
            View::Plan => "plan",
            _ => "iso",
        };
        format!("3D preview: {v}{}", if self.dims { ", dims" } else { "" })
    }
}

impl App {
    fn new(path: Option<PathBuf>) -> App {
        let mut app = App {
            doc: Doc::new(),
            center: V2::default(),
            zoom: 4.0,
            view: Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0)),
            sel: vec![],
            pending: None,
            input: String::new(),
            log: vec![("RustCAD — type HELP, or a command like  R 0,0 100,60  then Enter".into(), LogKind::Out)],
            last_input: String::new(),
            osnap: true,
            ortho: false,
            grid_snap: false,
            grid_show: true,
            snap: None,
            cursor: None,
            raw: None,
            hover: None,
            drag_start: None,
            fit_next: true,
            file_mtime: None,
            next_poll: 0.0,
            new_layer: String::new(),
            doc_gen: 0,
            cache_key: (u64::MAX, u64::MAX),
            bboxes: vec![],
            fills: Default::default(),
            flats: Default::default(),
            has_solids: false,
            p3d: Preview3d::new(),
            title: String::new(),
            warned_external: false,
            frames: 0,
            fake_cursor: None,
            shot_sent: false,
            cmd_id: None,
            layer_id: None,
            space_down: false,
            space_panned: false,
            history: vec![],
            hist_pos: None,
            ask_close: false,
            allow_close: false,
        };
        if let Some(p) = path {
            // a file that exists but can't be read is reported, and the path
            // stays unset, so no save can put an empty drawing in its place
            match io::present(&p) {
                Ok(true) => app.open(&p),
                Ok(false) => app.doc.path = Some(p),
                Err(e) => app.say(format!("! {e}"), LogKind::Err),
            }
        }
        app
    }

    fn say(&mut self, s: impl Into<String>, k: LogKind) {
        for line in s.into().lines() {
            self.log.push((line.to_string(), k));
        }
        if self.log.len() > 2000 {
            self.log.drain(0..500);
        }
    }

    /// Run a RustCAD command (the single path for every edit). False when
    /// a statement failed (the core keeps what ran before it).
    fn exec(&mut self, src: &str) -> bool {
        let src = if src.contains("#sel") && !self.sel.is_empty() { expand_sel(src, &self.sel_tok()) } else { src.to_string() };
        self.say(format!("> {src}"), LogKind::In);
        // Statement by statement, like cmd::run (which stops at the first
        // error and keeps what ran before it), so that we know exactly which
        // statements took effect and can hand our own view commands (Z, 3D)
        // to the app instead of the core.
        let (mut text, mut ok, mut opened, mut saved) = (String::new(), true, false, false);
        for stmt in cmd::split_statements(&src) {
            let s = stmt.trim();
            if s.is_empty() {
                continue;
            }
            let (t, good) = match self.app_cmd(s) {
                Some(Ok(t)) => (t, true),
                Some(Err(e)) => (format!("! {s}: {e}"), false),
                None => {
                    let out = cmd::run(&mut self.doc, s);
                    let word = s.split_whitespace().next().unwrap_or("");
                    opened |= out.ok && word.eq_ignore_ascii_case("OPEN");
                    saved |= out.ok && word.eq_ignore_ascii_case("SAVE");
                    (out.text, out.ok)
                }
            };
            if !t.is_empty() {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&t);
            }
            if !good {
                ok = false;
                break;
            }
        }
        if !text.is_empty() {
            let k = if ok { LogKind::Out } else { LogKind::Err };
            if text.len() > 4000 {
                let cut = (0..=4000).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
                text = format!("{}… ({} chars)", &text[..cut], text.len());
            }
            self.say(text, k);
        }
        let doc = &self.doc;
        self.sel.retain(|id| doc.get(*id).is_some());
        // An OPEN that ran replaced the document, even if a later statement
        // failed: every cache keyed on (doc_gen, rev) must start over.
        if opened {
            self.after_open();
        } else if saved {
            // our own write must not look like an outside edit to poll_file
            self.file_mtime = self.doc.path.as_deref().and_then(mtime);
        }
        ok
    }

    /// The app's own commands, which work on the view and not the document:
    /// `Z`/`ZE` fit the drawing, `3D [options]` drives the preview window.
    /// `None` when `s` is not one of them.
    fn app_cmd(&mut self, s: &str) -> Option<Result<String, String>> {
        let up = s.to_ascii_uppercase();
        if up == "Z" || up == "ZE" {
            self.fit_next = true;
            return Some(Ok(String::new()));
        }
        if up == "3D" || (up.starts_with("3D") && s[2..].starts_with(char::is_whitespace)) {
            return Some(self.p3d.apply(&s[2..]).map(|()| self.p3d.describe()));
        }
        None
    }

    /// Undo: Cmd+Z and Edit > Undo, or the Line tool's `u` (`tool_u`).
    /// When the newest undo step is a segment the active Line tool drew, its
    /// point goes too, so the rubber band and a later `u` follow the drawing.
    /// For `u` with any other step newest (the segment already undone, or
    /// something else done since), the last point is dropped and nothing is
    /// undone.
    fn undo(&mut self, tool_u: bool) {
        let rev = self.doc.rev;
        let Some(pd) = self.pending.as_mut().filter(|pd| pd.tool == Tool::Line && !pd.picking_sel) else {
            self.exec("U");
            return;
        };
        if pd.seg_revs.last() != Some(&rev) {
            if tool_u {
                pd.pts.pop();
                pd.seg_revs.clear();
            } else {
                self.exec("U");
            }
            return;
        }
        pd.seg_revs.pop();
        pd.pts.pop();
        self.exec("U");
        // the doc is back to just after the segment before: that one is now
        // the newest undo step again
        let rev = self.doc.rev;
        if let Some(r) = self.pending.as_mut().and_then(|pd| pd.seg_revs.last_mut()) {
            *r = rev;
        }
    }

    fn open(&mut self, p: &Path) {
        match io::load(p) {
            Ok((d, rep)) => {
                self.doc = d;
                self.say(format!("opened {} n={}{}", p.display(), self.doc.len(), if rep.is_empty() { String::new() } else { format!(" ({rep})") }), LogKind::Out);
                self.after_open();
            }
            Err(e) => self.say(format!("! {e}"), LogKind::Err),
        }
    }

    fn after_open(&mut self) {
        self.doc_gen += 1;
        self.sel.clear();
        self.pending = None;
        self.fit_next = true;
        self.file_mtime = self.doc.path.as_deref().and_then(mtime);
        self.warned_external = false;
    }

    fn save(&mut self, as_new: bool) {
        let path = match (&self.doc.path, as_new) {
            (Some(p), false) if io::ext(p) == "rcad" => Some(p.clone()),
            _ => rfd::FileDialog::new().add_filter("RustCAD drawing", &["rcad"]).set_file_name("drawing.rcad").save_file(),
        };
        if let Some(p) = path {
            self.exec(&format!("SAVE {}", fmt::quote(&p.to_string_lossy())));
        }
    }

    fn export(&mut self, ext: &str) {
        let stem = self.doc.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "drawing".into());
        if let Some(p) = rfd::FileDialog::new().add_filter(ext, &[ext]).set_file_name(format!("{stem}.{ext}")).save_file() {
            self.exec(&format!("EXPORT {}", fmt::quote(&p.to_string_lossy())));
        }
    }

    // ------------------------------------------------------------ view

    fn w2s(&self, p: V2) -> Pos2 {
        let c = self.view.center();
        Pos2::new(c.x + ((p.x - self.center.x) * self.zoom) as f32, c.y - ((p.y - self.center.y) * self.zoom) as f32)
    }

    fn s2w(&self, p: Pos2) -> V2 {
        let c = self.view.center();
        v2(self.center.x + (p.x - c.x) as f64 / self.zoom, self.center.y - (p.y - c.y) as f64 / self.zoom)
    }

    fn fit(&mut self) {
        // everything drawn, as SVG export frames it: a solid's plan also
        // shows the outlines of cut-away parts outside its material box
        // (Doc::bbox stays material-only for INFO and dimension sizing).
        // Not self.bboxes: on open, fit runs before the cache is rebuilt.
        let mut bb = BBox::empty();
        for e in self.doc.ents().filter(|e| self.doc.visible(e)) {
            bb.union(&e.shape.draw_bbox());
        }
        if bb.is_empty() {
            self.center = v2(50.0, 30.0);
            self.zoom = (self.view.width() as f64 / 140.0).max(0.01);
            return;
        }
        let s = bb.size();
        self.center = bb.center();
        let zx = self.view.width() as f64 / s.x.max(1e-9);
        let zy = self.view.height() as f64 / s.y.max(1e-9);
        self.zoom = (zx.min(zy) * 0.9).clamp(1e-6, 1e9);
    }

    fn zoom_at(&mut self, pos: Pos2, f: f64) {
        let before = self.s2w(pos);
        self.zoom = (self.zoom * f).clamp(1e-6, 1e9);
        let after = self.s2w(pos);
        self.center = self.center + (before - after);
    }

    fn grid_step(&self) -> f64 {
        let target = 18.0 / self.zoom;
        let base = 10f64.powf(target.log10().floor());
        for m in [1.0, 2.0, 5.0, 10.0] {
            if base * m >= target {
                return base * m;
            }
        }
        base * 10.0
    }

    fn last_pt(&self) -> Option<V2> {
        self.pending.as_ref().and_then(|p| p.pts.last().copied())
    }

    fn snap_point(&mut self, raw: V2) -> V2 {
        self.snap = None;
        if self.osnap {
            if let Some(s) = snap::find(&self.doc, raw, 12.0 / self.zoom, &[]) {
                self.snap = Some(s);
                return s.p;
            }
        }
        let mut p = raw;
        if self.ortho {
            if let Some(l) = self.last_pt() {
                let d = p - l;
                p = if d.x.abs() >= d.y.abs() { v2(p.x, l.y) } else { v2(l.x, p.y) };
            }
        }
        if self.grid_snap {
            let g = self.grid_step();
            p = v2((p.x / g).round() * g, (p.y / g).round() * g);
        }
        p
    }

    // ----------------------------------------------------------- tools

    fn start_tool(&mut self, t: Tool) {
        if t == Tool::Erase && !self.sel.is_empty() {
            self.exec("E #sel");
            return;
        }
        let picking = t.needs_sel() && self.sel.is_empty();
        self.pending = Some(Pending { tool: t, pts: vec![], picking_sel: picking, offset_d: None, offset_id: None, seg_revs: vec![] });
    }

    fn prompt(&self) -> String {
        let Some(p) = &self.pending else { return "Command:".into() };
        let n = p.pts.len();
        let s = match p.tool {
            _ if p.picking_sel => "select objects, Enter when done",
            Tool::Line => {
                if n == 0 {
                    "first point"
                } else {
                    "next point / length (Enter ends, u undoes)"
                }
            }
            Tool::Poly => {
                if n == 0 {
                    "first point"
                } else {
                    "next point / length (c closes, Enter ends)"
                }
            }
            Tool::Circle => {
                if n == 0 {
                    "center"
                } else {
                    "radius or point"
                }
            }
            Tool::Arc3 => ["start point", "second point", "end point"][n.min(2)],
            Tool::Rect => ["first corner", "opposite corner or @w,h"][n.min(1)],
            Tool::Move | Tool::Copy => ["base point", "destination or distance"][n.min(1)],
            Tool::Rotate => ["center", "angle or point"][n.min(1)],
            Tool::Scale => ["center", "factor, or reference point", "new point"][n.min(2)],
            Tool::Mirror => ["first point of mirror line", "second point"][n.min(1)],
            Tool::Offset => {
                if p.offset_d.is_none() {
                    "offset distance"
                } else if p.offset_id.is_none() {
                    "pick object to offset"
                } else {
                    "pick side"
                }
            }
            Tool::Trim => "pick the piece to cut away (Enter ends)",
            Tool::Erase => "select objects, Enter to erase",
        };
        format!("{}: {}", p.tool.label(), s)
    }

    fn sel_tok(&self) -> String {
        format!("#{}", fmt::ids(&self.sel))
    }

    /// The entity a pick tool (Trim, Offset) means: the one under the
    /// unsnapped cursor for a click, the one at the point itself when typed.
    /// A typed point that hits nothing says so.
    fn pick_at(&mut self, p: V2, click: Option<V2>) -> Option<u32> {
        let at = click.unwrap_or(p);
        let id = snap::pick(&self.doc, at, 8.0 / self.zoom);
        if id.is_none() && click.is_none() {
            self.say(format!("! nothing to pick at {}", fmt::pt(at, 6)), LogKind::Err);
        }
        id
    }

    /// A point for the active tool: `p` is the (snapped or typed) point;
    /// `click` is the raw cursor position when it came from a mouse click,
    /// `None` when it was typed.
    fn tool_point(&mut self, p: V2, click: Option<V2>) {
        let Some(pd) = self.pending.as_mut() else { return };
        if pd.picking_sel {
            return;
        }
        let tool = pd.tool;
        match tool {
            Tool::Line => {
                let Some(&a) = pd.pts.last() else {
                    pd.pts.push(p);
                    return;
                };
                if a.dist(p) <= 1e-12 {
                    return;
                }
                let before = self.doc.rev;
                let ok = self.exec(&format!("L {} {}", fmt::pt(a, 6), fmt::pt(p, 6)));
                let rev = self.doc.rev;
                let Some(pd) = self.pending.as_mut() else { return };
                if ok {
                    pd.pts.push(p);
                    pd.seg_revs.push(rev);
                } else if let Some(r) = pd.seg_revs.last_mut().filter(|r| **r == before) {
                    // A refused segment leaves the chain where it was. Its
                    // rollback bumps doc.rev but adds no undo step, so the
                    // segment before is still the newest one.
                    *r = rev;
                }
            }
            Tool::Poly => pd.pts.push(p),
            Tool::Circle => {
                pd.pts.push(p);
                if pd.pts.len() == 2 {
                    let (c, q) = (pd.pts[0], pd.pts[1]);
                    pd.pts.clear();
                    if c.dist(q) > 1e-12 {
                        self.exec(&format!("C {} {}", fmt::pt(c, 6), fmt::num(c.dist(q), 6)));
                    }
                }
            }
            Tool::Arc3 => {
                pd.pts.push(p);
                if pd.pts.len() == 3 {
                    let v: Vec<String> = pd.pts.drain(..).map(|q| fmt::pt(q, 6)).collect();
                    self.exec(&format!("A3 {}", v.join(" ")));
                }
            }
            Tool::Rect => {
                pd.pts.push(p);
                if pd.pts.len() == 2 {
                    let v: Vec<String> = pd.pts.drain(..).map(|q| fmt::pt(q, 6)).collect();
                    self.exec(&format!("R {}", v.join(" ")));
                }
            }
            Tool::Move | Tool::Copy => {
                pd.pts.push(p);
                if pd.pts.len() == 2 {
                    let d = pd.pts[1] - pd.pts[0];
                    let s = self.sel_tok();
                    if tool == Tool::Move {
                        self.pending = None;
                        self.exec(&format!("M {s} {}", fmt::pt(d, 6)));
                    } else {
                        self.pending.as_mut().unwrap().pts.truncate(1);
                        self.exec(&format!("CP {s} {}", fmt::pt(d, 6)));
                    }
                }
            }
            Tool::Rotate => {
                pd.pts.push(p);
                if pd.pts.len() == 2 {
                    let (c, q) = (pd.pts[0], pd.pts[1]);
                    self.pending = None;
                    let s = self.sel_tok();
                    self.exec(&format!("RO {s} {} {}", fmt::pt(c, 6), fmt::num((q - c).ang(), 6)));
                }
            }
            Tool::Scale => {
                pd.pts.push(p);
                if pd.pts.len() == 3 {
                    let (c, r, q) = (pd.pts[0], pd.pts[1], pd.pts[2]);
                    let base = c.dist(r);
                    if base > 1e-12 && c.dist(q) > 1e-12 {
                        self.pending = None;
                        let s = self.sel_tok();
                        self.exec(&format!("SC {s} {} {}", fmt::pt(c, 6), fmt::num(c.dist(q) / base, 8)));
                    } else {
                        self.pending.as_mut().unwrap().pts.pop();
                    }
                }
            }
            Tool::Mirror => {
                pd.pts.push(p);
                if pd.pts.len() == 2 {
                    let (a, b) = (pd.pts[0], pd.pts[1]);
                    if a.dist(b) < 1e-12 {
                        self.pending.as_mut().unwrap().pts.pop();
                        return;
                    }
                    self.pending = None;
                    let s = self.sel_tok();
                    self.exec(&format!("MI {s} {} {}", fmt::pt(a, 6), fmt::pt(b, 6)));
                }
            }
            Tool::Offset => {
                let Some(d) = pd.offset_d else { return };
                match pd.offset_id {
                    None => {
                        if let Some(id) = self.pick_at(p, click) {
                            self.pending.as_mut().unwrap().offset_id = Some(id);
                        }
                    }
                    Some(id) => {
                        self.pending.as_mut().unwrap().offset_id = None;
                        self.exec(&format!("O #{id} {} {}", fmt::num(d, 6), fmt::pt(p, 6)));
                    }
                }
            }
            Tool::Trim => {
                let at = click.unwrap_or(p);
                if let Some(id) = self.pick_at(p, click) {
                    self.exec(&format!("TR #{id} {}", fmt::pt(at, 6)));
                }
            }
            Tool::Erase => {}
        }
    }

    /// Enter / right-click / Space with empty input.
    fn finish(&mut self) {
        let Some(pd) = self.pending.as_mut() else {
            if !self.last_input.is_empty() {
                let l = self.last_input.clone();
                self.submit(&l);
            }
            return;
        };
        if pd.picking_sel {
            if self.sel.is_empty() {
                self.pending = None;
                return;
            }
            pd.picking_sel = false;
            if pd.tool == Tool::Erase {
                self.pending = None;
                self.exec("E #sel");
            }
            return;
        }
        if pd.tool == Tool::Poly && pd.pts.len() >= 2 {
            let v: Vec<String> = pd.pts.iter().map(|q| fmt::pt(*q, 6)).collect();
            self.pending = None;
            self.exec(&format!("PL {}", v.join(" ")));
            return;
        }
        self.pending = None;
    }

    /// Handle typed input during a tool: point, number, or keyword.
    fn tool_input(&mut self, s: &str) -> bool {
        let sel_tok = self.sel_tok();
        let cursor = self.cursor;
        let doc_last = self.doc.last_pt;
        let Some(pd) = self.pending.as_mut() else { return false };
        let low = s.to_ascii_lowercase();
        let last = pd.pts.last().copied().unwrap_or(doc_last);
        if pd.tool == Tool::Poly && (low == "c" || low == "close") && pd.pts.len() >= 3 {
            let v: Vec<String> = pd.pts.iter().map(|q| fmt::pt(*q, 6)).collect();
            self.pending = None;
            self.exec(&format!("PL {} c", v.join(" ")));
            return true;
        }
        if low == "u" && matches!(pd.tool, Tool::Line | Tool::Poly) && !pd.pts.is_empty() {
            if pd.tool == Tool::Line && pd.pts.len() >= 2 {
                // take back the segment too, but only if it is still the
                // newest undo step (not already undone, nothing done since)
                self.undo(true);
            } else {
                pd.pts.pop();
                pd.seg_revs.clear();
            }
            return true;
        }
        if cmd::is_pt(s) {
            match cmd::parse_pt(s, last) {
                Ok(p) => self.tool_point(p, None),
                // not a point but a full command with coordinates, such as
                // `C 5,5 3` or `3D four,dims`: let submit() run it
                Err(_) if looks_like_command(s) => return false,
                Err(e) => self.say(format!("! {e}"), LogKind::Err),
            }
            return true;
        }
        let Ok(v) = cmd::num(s) else { return false };
        let n = pd.pts.len();
        let cur = cursor.unwrap_or(last);
        let dir = (cur - last).norm();
        if matches!(pd.tool, Tool::Line | Tool::Poly | Tool::Move | Tool::Copy) && !pd.picking_sel {
            if n == 0 {
                self.say("! pick or type the first point (x,y) before a distance", LogKind::Err);
                return true;
            }
            if dir.len() == 0.0 {
                self.say("! point the cursor in the direction to go, or type @dx,dy or @dist<angle", LogKind::Err);
                return true;
            }
        }
        if pd.tool == Tool::Offset && pd.offset_d.is_none() && v.abs() < 1e-12 {
            self.say("! offset distance must not be 0", LogKind::Err);
            return true;
        }
        match pd.tool {
            Tool::Circle if n == 1 => {
                let c = pd.pts[0];
                pd.pts.clear();
                self.exec(&format!("C {} {}", fmt::pt(c, 6), fmt::num(v, 6)));
            }
            Tool::Line | Tool::Poly | Tool::Move | Tool::Copy if n >= 1 && dir.len() > 0.0 => self.tool_point(last + dir * v, None),
            Tool::Rotate if n == 1 => {
                let c = pd.pts[0];
                self.pending = None;
                self.exec(&format!("RO {sel_tok} {} {}", fmt::pt(c, 6), fmt::num(v, 6)));
            }
            Tool::Scale if n == 1 => {
                let c = pd.pts[0];
                self.pending = None;
                self.exec(&format!("SC {sel_tok} {} {}", fmt::pt(c, 6), fmt::num(v, 8)));
            }
            Tool::Offset if pd.offset_d.is_none() => pd.offset_d = Some(v.abs()),
            _ => return false,
        }
        true
    }

    fn submit(&mut self, line: &str) {
        let s = line.trim();
        self.hist_pos = None;
        if !s.is_empty() && self.history.last().map(String::as_str) != Some(s) {
            self.history.push(s.to_string());
            if self.history.len() > 500 {
                self.history.remove(0);
            }
        }
        if s.is_empty() {
            self.finish();
            return;
        }
        if self.pending.is_some() && self.tool_input(s) {
            return;
        }
        self.last_input = s.to_string();
        // A view command that is the line's only statement (a comment may
        // follow) keeps the active tool going. With more statements, exec()
        // runs them one by one, view commands included.
        let stmts: Vec<String> = cmd::split_statements(s).into_iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
        if let [one] = stmts.as_slice() {
            if let Some(r) = self.app_cmd(one) {
                match r {
                    Ok(d) if d.is_empty() => {}
                    Ok(d) => {
                        self.say(format!("> {s}"), LogKind::In);
                        self.say(d, LogKind::Out);
                    }
                    Err(e) => {
                        self.say(format!("> {s}"), LogKind::In);
                        self.say(format!("! {one}: {e}"), LogKind::Err);
                    }
                }
                return;
            }
        }
        if !s.contains(char::is_whitespace) {
            if let Some(t) = Tool::from_cmd(s) {
                self.say(format!("> {s}"), LogKind::In);
                self.start_tool(t);
                return;
            }
        }
        self.pending = None;
        self.exec(s);
    }

    // ------------------------------------------------------- preview

    fn preview(&self, cur: V2) -> Vec<Shape> {
        let Some(pd) = &self.pending else { return vec![] };
        if pd.picking_sel {
            return vec![];
        }
        let p = &pd.pts;
        let ghost = |t: &Affine| -> Vec<Shape> { self.sel.iter().filter_map(|id| self.doc.get(*id)).map(|e| e.shape.transform(t)).collect() };
        let line = |a: V2, b: V2| Shape::Line { a, b };
        match (pd.tool, p.len()) {
            (Tool::Line, 1..) => vec![line(p[p.len() - 1], cur)],
            (Tool::Poly, 1..) => {
                let mut v = p.clone();
                v.push(cur);
                vec![Shape::Poly { pts: v, closed: false }]
            }
            (Tool::Circle, 1) => vec![Shape::Circle { c: p[0], r: p[0].dist(cur).max(1e-9) }, line(p[0], cur)],
            (Tool::Arc3, 1) => vec![line(p[0], cur)],
            (Tool::Arc3, 2) => vec![arc_from_3(p[0], p[1], cur).unwrap_or(line(p[0], cur))],
            (Tool::Rect, 1) => vec![Shape::Poly { pts: vec![p[0], v2(cur.x, p[0].y), cur, v2(p[0].x, cur.y)], closed: true }],
            (Tool::Move | Tool::Copy, 1) => {
                let mut v = ghost(&Affine::translate(cur - p[0]));
                v.push(line(p[0], cur));
                v
            }
            (Tool::Rotate, 1) => {
                let mut v = ghost(&Affine::rotate_about(p[0], (cur - p[0]).ang()));
                v.push(line(p[0], cur));
                v
            }
            (Tool::Scale, 1) => vec![line(p[0], cur)],
            (Tool::Scale, 2) => {
                let b = p[0].dist(p[1]);
                let mut v = if b > 1e-12 { ghost(&Affine::scale_about(p[0], (p[0].dist(cur) / b).max(1e-9))) } else { vec![] };
                v.push(line(p[0], cur));
                v
            }
            (Tool::Mirror, 1) if p[0].dist(cur) > 1e-12 => {
                let mut v = ghost(&Affine::mirror(p[0], cur));
                v.push(line(p[0], cur));
                v
            }
            (Tool::Offset, _) => match (pd.offset_d, pd.offset_id.and_then(|id| self.doc.get(id))) {
                // the side the O command takes: the cursor's, or nothing
                (Some(d), Some(e)) => rustcad_core::cmd::offset_toward(&e.shape, d, cur).into_iter().collect(),
                _ => vec![],
            },
            _ => vec![],
        }
    }

    // --------------------------------------------------------- drawing

    fn draw_fill(&self, painter: &egui::Painter, quads: &[[V2; 4]], color: Color32) {
        let mut mesh = egui::Mesh::default();
        for q in quads {
            let base = mesh.vertices.len() as u32;
            for p in q {
                mesh.colored_vertex(self.w2s(*p), color);
            }
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base, base + 2, base + 3);
        }
        painter.add(egui::Shape::mesh(mesh));
    }

    fn draw_shape(&self, painter: &egui::Painter, s: &Shape, stroke: Stroke) {
        // dimensions and solids draw as their plain parts: lines, label text, outlines
        if let Some(parts) = s.flat() {
            for p in &parts {
                self.draw_shape(painter, p, stroke);
            }
            return;
        }
        if let Shape::Hatch { loops } = s {
            self.draw_fill(painter, &rustcad_core::geom::trapezoids(loops), stroke.color);
            return;
        }
        if let Shape::Text { p, h, rot, s: text } = s {
            let px = (h * self.zoom / 0.72) as f32;
            if px < 4.0 {
                let c = s.text_corners().unwrap();
                painter.line_segment([self.w2s(c[0]), self.w2s(c[1])], Stroke::new(1.0, stroke.color.gamma_multiply(0.5)));
                return;
            }
            let galley = painter.layout_no_wrap(text.clone(), FontId::proportional(px.min(4000.0)), stroke.color);
            let ang = -(rot.to_radians() as f32);
            let up = Vec2::new(ang.sin(), -ang.cos());
            let line_h = galley.size().y / text.lines().count().max(1) as f32;
            let pos = self.w2s(*p) + up * (line_h * 0.80);
            painter.add(egui::epaint::TextShape::new(pos, galley, stroke.color).with_angle(ang));
            return;
        }
        let tol = 0.08 / self.zoom;
        for pl in s.polylines(tol) {
            let pts: Vec<Pos2> = pl.iter().map(|p| self.w2s(*p)).collect();
            if pts.len() == 2 {
                painter.line_segment([pts[0], pts[1]], stroke);
            } else {
                painter.add(EShape::line(pts, stroke));
            }
        }
    }

    fn draw_grid(&self, painter: &egui::Painter) {
        let g = self.grid_step();
        let r = self.view;
        let a = self.s2w(r.left_bottom());
        let b = self.s2w(r.right_top());
        let minor = Color32::from_rgb(38, 41, 47);
        let major = Color32::from_rgb(50, 54, 62);
        if self.grid_show && g * self.zoom >= 8.0 {
            let mut x = (a.x / g).floor() * g;
            while x <= b.x {
                let k = (x / g).round() as i64;
                let c = if k % 5 == 0 { major } else { minor };
                let sx = self.w2s(v2(x, 0.0)).x;
                painter.line_segment([Pos2::new(sx, r.top()), Pos2::new(sx, r.bottom())], Stroke::new(1.0, c));
                x += g;
            }
            let mut y = (a.y / g).floor() * g;
            while y <= b.y {
                let k = (y / g).round() as i64;
                let c = if k % 5 == 0 { major } else { minor };
                let sy = self.w2s(v2(0.0, y)).y;
                painter.line_segment([Pos2::new(r.left(), sy), Pos2::new(r.right(), sy)], Stroke::new(1.0, c));
                y += g;
            }
        }
        let o = self.w2s(V2::default());
        painter.line_segment([Pos2::new(r.left(), o.y), Pos2::new(r.right(), o.y)], Stroke::new(1.0, Color32::from_rgb(110, 50, 50)));
        painter.line_segment([Pos2::new(o.x, r.top()), Pos2::new(o.x, r.bottom())], Stroke::new(1.0, Color32::from_rgb(50, 110, 60)));
    }

    fn draw_snap(&self, painter: &egui::Painter, s: &Snap) {
        let p = self.w2s(s.p);
        let st = Stroke::new(1.6, Color32::from_rgb(170, 255, 90));
        let r = 6.0;
        match s.kind {
            SnapKind::End => {
                painter.rect_stroke(Rect::from_center_size(p, Vec2::splat(2.0 * r)), 0.0, st, StrokeKind::Middle);
            }
            SnapKind::Mid => {
                painter.add(EShape::closed_line(vec![p + Vec2::new(0.0, -r), p + Vec2::new(r, r * 0.8), p + Vec2::new(-r, r * 0.8)], st));
            }
            SnapKind::Center => {
                painter.circle_stroke(p, r, st);
            }
            SnapKind::Quad => {
                painter.add(EShape::closed_line(vec![p + Vec2::new(0.0, -r), p + Vec2::new(r, 0.0), p + Vec2::new(0.0, r), p + Vec2::new(-r, 0.0)], st));
            }
            SnapKind::Int => {
                painter.line_segment([p + Vec2::splat(-r), p + Vec2::splat(r)], st);
                painter.line_segment([p + Vec2::new(-r, r), p + Vec2::new(r, -r)], st);
            }
            SnapKind::Near => {
                painter.add(EShape::closed_line(vec![p + Vec2::new(-r, -r), p + Vec2::new(r, -r), p + Vec2::new(-r, r), p + Vec2::new(r, r)], st));
            }
        }
    }

    fn rebuild_cache(&mut self) {
        let key = (self.doc_gen, self.doc.rev);
        if self.cache_key != key {
            let doc = &self.doc;
            // drawn extent: a solid's cut-away outlines reach past its material box
            self.bboxes = doc.ents().map(|e| e.shape.draw_bbox()).collect();
            self.fills = doc
                .ents()
                .filter_map(|e| if let Shape::Hatch { loops } = &e.shape { Some((e.id, rustcad_core::geom::trapezoids(loops))) } else { None })
                .collect();
            self.flats = doc.ents().filter_map(|e| e.shape.flat().map(|parts| (e.id, parts))).collect();
            self.has_solids = doc.ents().any(|e| doc.visible(e) && matches!(e.shape, Shape::Solid(_)));
            self.cache_key = key;
        }
    }

    // ------------------------------------------------------ viewport

    fn viewport(&mut self, ui: &mut egui::Ui) {
        let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        self.view = resp.rect;
        let painter = painter.with_clip_rect(resp.rect);
        if self.fit_next {
            self.fit();
            self.fit_next = false;
        }
        let ctx = ui.ctx().clone();

        // ---- navigation
        if resp.hovered() {
            let pos = resp.hover_pos().unwrap_or(resp.rect.center());
            let (events, zd) = ctx.input(|i| (i.raw.events.clone(), i.zoom_delta()));
            for ev in events {
                if let egui::Event::MouseWheel { unit, delta, modifiers, .. } = ev {
                    if modifiers.command || modifiers.ctrl {
                        continue; // handled as zoom_delta
                    }
                    match unit {
                        MouseWheelUnit::Point => self.center = self.center + v2(-delta.x as f64, delta.y as f64) * (1.0 / self.zoom),
                        _ => self.zoom_at(pos, 1.18f64.powf(delta.y as f64)),
                    }
                }
            }
            if (zd - 1.0).abs() > 1e-4 {
                self.zoom_at(pos, zd as f64);
            }
        }
        let space = self.space_down;
        if resp.dragged_by(PointerButton::Middle) || (space && resp.dragged_by(PointerButton::Primary)) {
            if space {
                self.space_panned = true;
            }
            let d = resp.drag_delta();
            self.center = self.center + v2(-d.x as f64, d.y as f64) * (1.0 / self.zoom);
        }
        if resp.double_clicked_by(PointerButton::Middle) {
            self.fit();
        }

        // ---- cursor & snapping
        self.raw = resp.hover_pos().map(|p| self.s2w(p)).or(self.fake_cursor);
        self.cursor = self.raw.map(|r| self.snap_point(r));
        if self.raw.is_none() {
            self.snap = None;
        }
        let picking = match &self.pending {
            None => true,
            Some(p) => p.picking_sel || matches!(p.tool, Tool::Trim) || (p.tool == Tool::Offset && p.offset_d.is_some() && p.offset_id.is_none()),
        };
        self.hover = if picking { self.raw.and_then(|r| snap::pick(&self.doc, r, 6.0 / self.zoom)) } else { None };
        if resp.hovered() {
            ctx.set_cursor_icon(if space { CursorIcon::Grab } else { CursorIcon::Crosshair });
        }

        // ---- clicks / box select
        let selecting = self.pending.as_ref().is_none_or(|p| p.picking_sel);
        if selecting && !space {
            if resp.drag_started_by(PointerButton::Primary) {
                // where the button went down, not where the drag was recognised
                self.drag_start = ctx.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos());
            }
            if resp.drag_stopped_by(PointerButton::Primary) {
                if let (Some(a), Some(b)) = (self.drag_start.take(), resp.interact_pointer_pos()) {
                    let crossing = b.x < a.x;
                    let ids = snap::box_select(&self.doc, BBox::of(self.s2w(a), self.s2w(b)), crossing);
                    let shift = ctx.input(|i| i.modifiers.shift);
                    if !shift && self.pending.is_none() {
                        self.sel.clear();
                    }
                    for id in ids {
                        if !self.sel.contains(&id) {
                            self.sel.push(id);
                        }
                    }
                }
            }
        } else {
            self.drag_start = None;
        }
        if resp.clicked_by(PointerButton::Primary) && !space {
            if selecting {
                let shift = ctx.input(|i| i.modifiers.shift);
                match self.hover {
                    Some(id) => {
                        if let Some(k) = self.sel.iter().position(|x| *x == id) {
                            if shift {
                                self.sel.remove(k);
                            }
                        } else {
                            if !shift && self.pending.is_none() {
                                self.sel.clear();
                            }
                            self.sel.push(id);
                        }
                    }
                    None => {
                        if !shift && self.pending.is_none() {
                            self.sel.clear();
                        }
                    }
                }
            } else if let Some(p) = self.cursor {
                self.tool_point(p, Some(self.raw.unwrap_or(p)));
            }
        }
        if resp.clicked_by(PointerButton::Secondary) {
            self.finish();
        }

        // ---- paint
        painter.rect_filled(resp.rect, 0.0, BG);
        self.draw_grid(&painter);
        self.rebuild_cache();
        let vb = BBox::of(self.s2w(resp.rect.left_bottom()), self.s2w(resp.rect.right_top()));
        let min_world = 0.5 / self.zoom;
        for (e, bb) in self.doc.ents().zip(self.bboxes.iter()) {
            if !self.doc.visible(e) || !vb.overlaps(bb) {
                continue;
            }
            let s = bb.size();
            if s.x < min_world && s.y < min_world {
                continue;
            }
            let (r, g, b) = aci::rgb(self.doc.color_of(e), true);
            let mut stroke = Stroke::new(1.2, Color32::from_rgb(r, g, b));
            if self.sel.contains(&e.id) {
                stroke = Stroke::new(2.2, SEL_COLOR);
            } else if self.hover == Some(e.id) {
                stroke = Stroke::new(2.4, Color32::from_rgb(r, g, b));
            }
            if let Some(q) = self.fills.get(&e.id) {
                let c = if self.sel.contains(&e.id) || self.hover == Some(e.id) { stroke.color.gamma_multiply(0.75) } else { stroke.color };
                self.draw_fill(&painter, q, c);
                continue;
            }
            match self.flats.get(&e.id) {
                Some(parts) => parts.iter().for_each(|p| self.draw_shape(&painter, p, stroke)),
                None => self.draw_shape(&painter, &e.shape, stroke),
            }
        }
        if let Some(cur) = self.cursor {
            let pv = Stroke::new(1.2, PREVIEW);
            for s in self.preview(cur) {
                self.draw_shape(&painter, &s, pv);
            }
        }
        if let (Some(a), Some(b)) = (self.drag_start, resp.hover_pos()) {
            let r = Rect::from_two_pos(a, b);
            let crossing = b.x < a.x;
            let (fill, edge) = if crossing {
                (Color32::from_rgba_unmultiplied(60, 200, 90, 30), Color32::from_rgb(80, 220, 110))
            } else {
                (Color32::from_rgba_unmultiplied(60, 120, 255, 30), Color32::from_rgb(90, 150, 255))
            };
            painter.rect_filled(r, 0.0, fill);
            painter.rect_stroke(r, 0.0, Stroke::new(1.0, edge), StrokeKind::Middle);
        }
        if let Some(s) = &self.snap {
            self.draw_snap(&painter, s);
        }
        if let Some(c) = self.cursor {
            let p = self.w2s(c);
            let st = Stroke::new(1.0, Color32::from_gray(200));
            painter.line_segment([p - Vec2::new(14.0, 0.0), p + Vec2::new(14.0, 0.0)], st);
            painter.line_segment([p - Vec2::new(0.0, 14.0), p + Vec2::new(0.0, 14.0)], st);
        }
        if self.pending.is_some() {
            painter.text(resp.rect.left_top() + Vec2::new(10.0, 8.0), Align2::LEFT_TOP, self.prompt(), FontId::monospace(13.0), PREVIEW.gamma_multiply(0.9));
        }
    }

    // ------------------------------------------------------- panels

    fn layers_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Layers");
        ui.add_space(4.0);
        let mut actions: Vec<String> = vec![];
        let mut counts = vec![0usize; self.doc.layers.len()];
        for e in self.doc.ents() {
            if let Some(c) = counts.get_mut(e.layer) {
                *c += 1;
            }
        }
        for (i, l) in self.doc.layers.iter().enumerate() {
            ui.horizontal(|ui| {
                let nm = fmt::name(&l.name);
                if ui.radio(i == self.doc.cur, "").on_hover_text("make current").clicked() && i != self.doc.cur {
                    actions.push(format!("LA {nm}"));
                }
                let mut on = l.on;
                if ui.checkbox(&mut on, "").on_hover_text("visible").changed() {
                    actions.push(format!("{} {nm}", if on { "LAON" } else { "LAOFF" }));
                }
                let (r, g, b) = aci::rgb(l.color, true);
                ui.menu_button(egui::RichText::new("    ").background_color(Color32::from_rgb(r, g, b)), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for c in [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 30, 40, 140, 200, 250] {
                            let (r, g, b) = aci::rgb(c, true);
                            if ui.button(egui::RichText::new("    ").background_color(Color32::from_rgb(r, g, b))).on_hover_text(format!("ACI {c}")).clicked() {
                                actions.push(format!("LA {nm} {c}"));
                                ui.close();
                            }
                        }
                    });
                });
                ui.label(format!("{}  ({})", l.name, counts[i]));
            });
        }
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.new_layer).hint_text("new layer").desired_width(110.0));
            self.layer_id = Some(r.id);
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if (ui.button("Add").clicked() || enter) && !self.new_layer.trim().is_empty() {
                actions.push(format!("LA {}", fmt::name(self.new_layer.trim())));
                self.new_layer.clear();
            }
        });
        ui.separator();
        ui.heading("Selection");
        if self.sel.is_empty() {
            ui.weak("click, or drag a box: left-to-right picks what is inside, right-to-left what it crosses");
        } else {
            ui.label(format!("{} selected  {}", self.sel.len(), self.sel_tok()));
            let names: Vec<String> = self.doc.layers.iter().map(|l| l.name.clone()).collect();
            ui.horizontal(|ui| {
                ui.label("to layer");
                egui::ComboBox::from_id_salt("tolayer").selected_text("…").show_ui(ui, |ui| {
                    for n in &names {
                        if ui.selectable_label(false, n).clicked() {
                            actions.push(format!("CL #sel {}", fmt::name(n)));
                        }
                    }
                });
            });
            egui::ScrollArea::vertical().max_height(260.0).id_salt("selinfo").show(ui, |ui| {
                let text = ui.visuals().text_color();
                for id in self.sel.iter().take(50) {
                    if let Some(e) = self.doc.get(*id) {
                        ui.add(egui::Label::new(ent_info(e, text)).wrap());
                    }
                }
                if self.sel.len() > 50 {
                    ui.weak(format!("… {} more", self.sel.len() - 50));
                }
            });
        }
        for a in actions {
            self.exec(&a);
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("New").clicked() {
                    self.exec("NEW");
                    self.doc.path = None;
                    ui.close();
                }
                if ui.button("Open…  ⌘O").clicked() {
                    ui.close();
                    if let Some(p) = rfd::FileDialog::new().add_filter("Drawings", &["rcad", "dxf"]).pick_file() {
                        self.open(&p);
                    }
                }
                if ui.button("Save  ⌘S").clicked() {
                    ui.close();
                    self.save(false);
                }
                if ui.button("Save As…").clicked() {
                    ui.close();
                    self.save(true);
                }
                ui.separator();
                for ext in ["dxf", "svg"] {
                    if ui.button(format!("Export {}…", ext.to_uppercase())).clicked() {
                        ui.close();
                        self.export(ext);
                    }
                }
            });
            ui.menu_button("Edit", |ui| {
                if ui.add_enabled(self.doc.can_undo(), egui::Button::new("Undo  ⌘Z")).clicked() {
                    self.undo(false);
                }
                if ui.add_enabled(self.doc.can_redo(), egui::Button::new("Redo  ⇧⌘Z")).clicked() {
                    self.exec("REDO");
                }
                if ui.button("Select all  ⌘A").clicked() {
                    self.sel = self.doc.ids();
                }
            });
            ui.menu_button("View", |ui| {
                if ui.button("Zoom extents  (Z)").clicked() {
                    self.fit_next = true;
                }
                ui.checkbox(&mut self.grid_show, "Grid (F7)");
                ui.checkbox(&mut self.p3d.open, "3D preview (F4)");
            });
            ui.menu_button("Help", |ui| {
                ui.label(egui::RichText::new(cmd::HELP).monospace().size(11.0));
                ui.separator();
                ui.label(egui::RichText::new(APP_HELP).monospace().size(11.0));
            });
            ui.separator();
            let tools = [(Tool::Line, "Line", "L"), (Tool::Poly, "Pline", "PL"), (Tool::Circle, "Circle", "C"), (Tool::Arc3, "Arc", "A"), (Tool::Rect, "Rect", "R")];
            let edits = [
                (Tool::Move, "Move", "M"),
                (Tool::Copy, "Copy", "CP"),
                (Tool::Rotate, "Rotate", "RO"),
                (Tool::Scale, "Scale", "SC"),
                (Tool::Mirror, "Mirror", "MI"),
                (Tool::Offset, "Offset", "O"),
                (Tool::Trim, "Trim", "TR"),
                (Tool::Erase, "Erase", "E"),
            ];
            let active = self.pending.as_ref().map(|p| p.tool);
            for group in [&tools[..], &edits[..]] {
                for (t, name, key) in group {
                    if ui.selectable_label(active == Some(*t), *name).on_hover_text(format!("type {key}")).clicked() {
                        self.say(format!("> {key}"), LogKind::In);
                        self.start_tool(*t);
                    }
                }
                ui.separator();
            }
            if ui.button("Explode").on_hover_text("X #sel").clicked() && !self.sel.is_empty() {
                self.exec("X #sel");
            }
            ui.separator();
            ui.toggle_value(&mut self.p3d.open, "3D").on_hover_text("3D preview (F4, or type 3D)");
        });
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let sc = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(m, k)));
        if sc(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) {
            self.exec("REDO");
        }
        if sc(Modifiers::COMMAND, Key::Z) {
            self.undo(false);
        }
        if sc(Modifiers::COMMAND | Modifiers::SHIFT, Key::S) {
            self.save(true);
        }
        if sc(Modifiers::COMMAND, Key::S) {
            self.save(false);
        }
        if sc(Modifiers::COMMAND, Key::O) {
            if let Some(p) = rfd::FileDialog::new().add_filter("Drawings", &["rcad", "dxf"]).pick_file() {
                self.open(&p);
            }
        }
        // keys meant for the prompt stay out of other text boxes (the layer name)
        let focus = ctx.memory(|m| m.focused());
        let elsewhere = focus.is_some_and(|f| Some(f) != self.cmd_id);
        if !elsewhere && self.input.is_empty() && sc(Modifiers::COMMAND, Key::A) {
            self.sel = self.doc.ids();
        }
        if sc(Modifiers::NONE, Key::F3) {
            self.osnap = !self.osnap;
        }
        if sc(Modifiers::NONE, Key::F4) {
            self.p3d.open = !self.p3d.open;
        }
        if sc(Modifiers::NONE, Key::F7) {
            self.grid_show = !self.grid_show;
        }
        if sc(Modifiers::NONE, Key::F8) {
            self.ortho = !self.ortho;
        }
        if sc(Modifiers::NONE, Key::F9) {
            self.grid_snap = !self.grid_snap;
        }
        if sc(Modifiers::NONE, Key::Escape) {
            if self.pending.is_some() {
                self.pending = None;
                self.say("*cancel*", LogKind::Out);
            } else {
                self.sel.clear();
            }
            self.input.clear();
        }
        if !elsewhere && self.input.is_empty() {
            if !self.sel.is_empty() && self.pending.is_none() && sc(Modifiers::NONE, Key::Delete) {
                self.exec("E #sel");
            }
            if sc(Modifiers::NONE, Key::Space) && !self.space_down {
                self.space_down = true;
                self.space_panned = false;
            }
        }
        if self.space_down {
            // the space key also arrives as typed text: keep it out of the prompt
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Text(t) if t == " ")));
            if !ctx.input(|i| i.key_down(Key::Space)) {
                self.space_down = false;
                if !self.space_panned {
                    self.finish();
                }
            }
        }
        if !elsewhere {
            if sc(Modifiers::NONE, Key::ArrowUp) && !self.history.is_empty() {
                let k = self.hist_pos.map_or(self.history.len() - 1, |k| k.saturating_sub(1));
                self.hist_pos = Some(k);
                self.input = self.history[k].clone();
                self.cursor_to_end(ctx);
            }
            if sc(Modifiers::NONE, Key::ArrowDown) {
                if let Some(k) = self.hist_pos {
                    if k + 1 < self.history.len() {
                        self.hist_pos = Some(k + 1);
                        self.input = self.history[k + 1].clone();
                    } else {
                        self.hist_pos = None;
                        self.input.clear();
                    }
                    self.cursor_to_end(ctx);
                }
            }
            if sc(Modifiers::NONE, Key::Enter) {
                let line = std::mem::take(&mut self.input);
                self.submit(&line);
            }
        }
    }

    fn cursor_to_end(&self, ctx: &egui::Context) {
        if let Some(id) = self.cmd_id {
            if let Some(mut st) = egui::TextEdit::load_state(ctx, id) {
                let end = egui::text::CCursor::new(self.input.chars().count());
                st.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                st.store(ctx, id);
            }
        }
    }

    fn command_area(&mut self, ui: &mut egui::Ui) {
        let h = (ui.available_height() - 30.0).max(20.0);
        egui::ScrollArea::vertical().stick_to_bottom(true).max_height(h).auto_shrink([false, false]).show(ui, |ui| {
            let start = self.log.len().saturating_sub(400);
            for (line, k) in &self.log[start..] {
                let c = match k {
                    LogKind::In => Color32::from_gray(150),
                    LogKind::Out => Color32::from_gray(215),
                    LogKind::Err => Color32::from_rgb(255, 110, 100),
                };
                ui.label(egui::RichText::new(line).monospace().size(12.0).color(c));
            }
        });
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(self.prompt()).monospace().color(PREVIEW));
            let te = egui::TextEdit::singleline(&mut self.input).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY);
            let r = ui.add(te);
            self.cmd_id = Some(r.id);
            // only the layer-name box may keep focus; Tab or a click elsewhere comes back here
            let keep = ui.ctx().memory(|m| m.focused()).is_some_and(|f| f != r.id && Some(f) == self.layer_id);
            if !keep && !r.has_focus() {
                r.request_focus();
            }
        });
    }

    fn status(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some(c) = self.cursor {
                ui.label(egui::RichText::new(format!("{:>10}, {:<10}", fmt::num(c.x, 3), fmt::num(c.y, 3))).monospace());
                ui.separator();
            }
            ui.toggle_value(&mut self.osnap, "SNAP").on_hover_text("object snap (F3)");
            ui.toggle_value(&mut self.grid_snap, "GRID").on_hover_text("snap to grid (F9)");
            ui.toggle_value(&mut self.ortho, "ORTHO").on_hover_text("horizontal/vertical (F8)");
            ui.separator();
            ui.label(format!("{} objects", self.doc.len()));
            ui.label(format!("grid {}", fmt::num(self.grid_step(), 6)));
            if let Some(e) = self.hover.and_then(|id| self.doc.get(id)) {
                ui.separator();
                ui.label(format!("#{} {}", e.id, kind_word(&e.shape)));
                if let Some(n) = &e.name {
                    ui.label(egui::RichText::new(n).color(PREVIEW));
                }
            }
            if let Some(p) = &self.doc.path {
                ui.separator();
                ui.weak(p.display().to_string());
            }
        });
    }

    fn poll_file(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        if now < self.next_poll {
            return;
        }
        self.next_poll = now + 0.5;
        let Some(path) = self.doc.path.clone() else { return };
        let m = mtime(&path);
        if m.is_none() || m == self.file_mtime {
            return;
        }
        if self.doc.is_dirty() && !self.doc.is_empty() {
            if !self.warned_external {
                self.say("! file changed on disk; you have unsaved edits (save, or OPEN to reload)", LogKind::Err);
                self.warned_external = true;
            }
            return;
        }
        if let Ok((d, _)) = io::load(&path) {
            if io::ext(&path) == "rcad" && io::to_rcad(&d) == io::to_rcad(&self.doc) {
                self.file_mtime = m; // same drawing: keep ids and undo
                return;
            }
            let first = self.doc.is_empty();
            self.doc = d;
            self.doc_gen += 1;
            // ids are renumbered on load, so an old selection would point at other objects
            self.sel.clear();
            self.hover = None;
            if self.pending.take().is_some() {
                self.say("*cancel* (file reloaded)", LogKind::Out);
            }
            self.say(format!("↻ reloaded {} (n={})", path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(), self.doc.len()), LogKind::Out);
            if first {
                self.fit_next = true;
            }
        }
        self.file_mtime = m;
    }
}

impl App {
    /// Test hooks: RUSTCAD_RUN="cmd;cmd" types commands after start-up,
    /// RUSTCAD_CURSOR="x,y" fakes the world cursor, RUSTCAD_3D="four,dims"
    /// opens the 3D preview (options as for the 3D command), and
    /// RUSTCAD_SCREENSHOT=out.png saves the window to a PNG, once the preview
    /// image is in, and quits.
    fn debug_hooks(&mut self, ctx: &egui::Context) {
        self.frames += 1;
        if self.frames == 1 {
            if std::env::var_os("RUSTCAD_SCREENSHOT").is_some() {
                hold_still(ctx);
            }
            if let Ok(spec) = std::env::var("RUSTCAD_3D") {
                if let Err(e) = self.p3d.apply(&spec) {
                    self.say(format!("! RUSTCAD_3D: {e}"), LogKind::Err);
                }
            }
        }
        if self.frames == 3 {
            if let Ok(run) = std::env::var("RUSTCAD_RUN") {
                for s in cmd::split_statements(&run) {
                    self.submit(&s);
                }
            }
        }
        if let Ok(c) = std::env::var("RUSTCAD_CURSOR") {
            if let Ok(p) = cmd::parse_pt(&c, V2::default()) {
                self.fake_cursor = Some(p);
            }
        }
        let shot = std::env::var("RUSTCAD_SCREENSHOT").ok();
        let delay: f64 = std::env::var("RUSTCAD_SHOT_DELAY").ok().and_then(|d| d.parse().ok()).unwrap_or(0.0);
        let now = ctx.input(|i| i.time);
        if self.frames < 12 || (shot.is_some() && !self.shot_sent) {
            ctx.request_repaint();
        }
        // a preview image being drawn is waited for (but not forever)
        let waiting = !self.p3d.ready() && now < delay + 20.0;
        if self.frames >= 10 && now >= delay && !self.shot_sent && !waiting {
            if let Some(out) = shot {
                self.shot_sent = true;
                let cb = egui::ScreenshotCallback::new(move |img| {
                    let [w, h] = img.resolution();
                    if let Some(mut pm) = rustcad_core::png::tiny_skia::Pixmap::new(w as u32, h as u32) {
                        for (d, c) in pm.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(img.pixels()) {
                            d.copy_from_slice(&c.to_array());
                        }
                        let _ = pm.save_png(&out);
                    }
                    std::process::exit(0);
                });
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(cb));
            }
        }
    }
}

impl App {
    fn close_dialog(&mut self, ctx: &egui::Context) {
        let mut choice = None;
        let r = egui::Modal::new(egui::Id::unique("unsaved")).show(ctx, |ui| {
            ui.heading("Unsaved changes");
            let name = self.doc.path.as_ref().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "this drawing".into());
            ui.label(format!("Save changes to {name} before closing?"));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                    choice = Some(0);
                }
                if ui.button("Don't save").clicked() {
                    choice = Some(1);
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(2);
                }
            });
        });
        if r.should_close() && choice.is_none() {
            choice = Some(2); // Escape or a click outside
        }
        match choice {
            Some(0) => {
                self.ask_close = false;
                self.save(false);
                if !self.doc.is_dirty() {
                    self.allow_close = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            Some(1) => {
                self.ask_close = false;
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(2) => self.ask_close = false,
            _ => {}
        }
    }
}

impl App {
    /// The floating 3D preview window (F4, the 3D button, or typing 3D).
    fn preview_window(&mut self, ctx: &egui::Context) {
        self.p3d.poll(ctx);
        if !self.p3d.open {
            self.p3d.want = None;
            return;
        }
        let size = Vec2::new(540.0, 420.0);
        let pos = Pos2::new((self.view.right() - size.x - 16.0).max(self.view.left() + 8.0), self.view.top() + 16.0);
        let mut open = true;
        egui::Window::new("3D preview")
            .open(&mut open)
            .default_pos(pos)
            .default_size(size)
            .min_size(Vec2::new(240.0, 180.0))
            .show(ctx, |ui| self.preview_ui(ui));
        if !open {
            self.p3d.open = false;
        }
    }

    fn preview_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (v, label, tip) in [
                (View::Iso, "Iso", "isometric view of the solids"),
                (View::Four, "Four", "top, front, right and iso views"),
                (View::Plan, "Plan", "the drawing from above"),
            ] {
                ui.selectable_value(&mut self.p3d.view, v, label).on_hover_text(tip);
            }
            ui.separator();
            ui.checkbox(&mut self.p3d.dims, "Dims").on_hover_text("overall dimensions on the flat views");
            if self.p3d.job.is_some() {
                ui.spinner().on_hover_text("drawing…");
            }
        });
        let (rect, _) = ui.allocate_exact_size(ui.available_size().max(Vec2::new(64.0, 48.0)), Sense::hover());
        if ui.is_sizing_pass() {
            return;
        }
        let ppp = ui.ctx().pixels_per_point();
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 2.0, Color32::WHITE);
        if let Some((w, h)) = preview_px(rect.size(), ppp) {
            let key = ShotKey { doc: (self.doc_gen, self.doc.rev), view: self.p3d.view, dims: self.p3d.dims, w, h };
            self.p3d.want = Some(key);
            if needs_render(&key, self.p3d.shown.as_ref(), self.p3d.job.as_ref().map(|j| &j.0)) {
                self.p3d.start(ui.ctx(), key, &self.doc);
            }
        }
        if let Some(t) = &self.p3d.tex {
            // fit the area keeping the aspect (a resized window shows the old
            // image scaled until the new one is in), pixel for pixel when it fits
            let ts = t.resolution_vec2();
            let mut k = (rect.width() / ts.x).min(rect.height() / ts.y);
            if (k * ppp - 1.0).abs() < 0.02 {
                k = 1.0 / ppp;
            }
            let r = Rect::from_center_size(rect.center(), ts * k);
            let r = Rect::from_min_size(r.min.round_to_pixels(ppp), r.size());
            painter.image(t.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
        let note = |s: &str, c: Color32| painter.text(rect.center_bottom() - Vec2::new(0.0, 10.0), Align2::CENTER_BOTTOM, s, FontId::proportional(13.0), c);
        if let Some(e) = &self.p3d.err {
            note(e, Color32::from_rgb(200, 40, 40));
        } else if !self.has_solids && self.p3d.view == View::Iso {
            note("no solids yet: BOX, CYL, SPH, EXT or S make them", Color32::from_gray(110));
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_file(&ctx);
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if let Some(p) = dropped.into_iter().next() {
            self.open(&p);
        }
        if ctx.input(|i| i.viewport().close_requested()) && self.doc.is_dirty() && !self.doc.is_empty() && !self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.ask_close = true;
        }
        if self.ask_close {
            self.close_dialog(&ctx);
        } else {
            self.shortcuts(&ctx);
        }
        self.debug_hooks(&ctx);

        let name = self.doc.path.as_ref().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "untitled".into());
        let title = format!("{}{} — RustCAD", name, if self.doc.is_dirty() { " •" } else { "" });
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        egui::Panel::top("toolbar").show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status(ui));
        egui::Panel::bottom("cmd").resizable(true).default_size(150.0).show(ui, |ui| self.command_area(ui));
        egui::Panel::right("layers").resizable(true).default_size(230.0).show(ui, |ui| self.layers_panel(ui));
        egui::CentralPanel::no_frame().show(ui, |ui| self.viewport(ui));
        self.preview_window(&ctx);
    }
}

fn main() -> eframe::Result {
    let path = std::env::args().nth(1).map(PathBuf::from);
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1280.0, 800.0]).with_min_inner_size([820.0, 400.0]).with_title("RustCAD").with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "RustCAD",
        opts,
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(App::new(path)))
        }),
    )
}

#[cfg(test)]
mod tests;
