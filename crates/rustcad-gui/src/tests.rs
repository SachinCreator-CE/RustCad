//! Headless GUI tests: drive the real `App::ui` with synthetic egui events
//! (a key press plus its Text event, the way egui-winit sends them).

use super::*;
use eframe::egui::{Event, PointerButton as PB};

fn kev(k: Key, pressed: bool, m: Modifiers) -> Event {
    Event::Key { key: k, physical_key: Some(k), pressed, repeat: false, modifiers: m }
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rustcad-gui-test-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}

struct H {
    ctx: egui::Context,
    app: App,
    frame: eframe::Frame,
    t: f64,
    close: bool,
    /// what the last frame painted
    shapes: Vec<egui::epaint::ClippedShape>,
}

impl H {
    fn new() -> H {
        Self::with(App::new(None))
    }
    fn with(app: App) -> H {
        let ctx = egui::Context::default();
        ctx.set_visuals(egui::Visuals::dark());
        let mut h = H { ctx, app, frame: eframe::Frame::_new_kittest(), t: 1.0, close: false, shapes: vec![] };
        h.wait(0.5);
        h
    }
    fn step(&mut self, events: Vec<Event>) {
        self.t += 1.0 / 60.0;
        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
            time: Some(self.t),
            events,
            focused: true,
            ..Default::default()
        };
        if std::mem::take(&mut self.close) {
            raw.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
        }
        let (app, frame) = (&mut self.app, &mut self.frame);
        let mut out = self.ctx.run_ui(raw, |ui| eframe::App::ui(app, ui, frame));
        out.textures_delta.clear();
        self.shapes = out.shapes;
    }
    /// Every piece of text the last frame painted.
    fn texts(&self) -> Vec<String> {
        fn walk(s: &EShape, out: &mut Vec<String>) {
            match s {
                EShape::Text(t) => out.push(t.galley.text().to_string()),
                EShape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = vec![];
        self.shapes.iter().for_each(|c| walk(&c.shape, &mut out));
        out
    }
    /// Did the last frame paint a line through both world points (within a pixel)?
    fn drew_line_through(&self, a: V2, b: V2) -> bool {
        fn walk(s: &EShape, out: &mut Vec<Vec<Pos2>>) {
            match s {
                EShape::LineSegment { points, .. } => out.push(points.to_vec()),
                EShape::Path(p) => out.push(p.points.clone()),
                EShape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut lines = vec![];
        self.shapes.iter().for_each(|c| walk(&c.shape, &mut lines));
        let (pa, pb) = (self.app.w2s(a), self.app.w2s(b));
        lines.iter().any(|l| l.iter().any(|p| p.distance(pa) < 1.0) && l.iter().any(|p| p.distance(pb) < 1.0))
    }
    /// Step until the 3D preview shows what it was last asked for.
    fn wait_preview(&mut self) {
        for _ in 0..2000 {
            self.step(vec![]);
            if self.app.p3d.ready() && self.app.p3d.want.is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("the 3D preview never finished: {}", self.errors());
    }
    fn wait(&mut self, secs: f64) {
        for _ in 0..((secs * 60.0).ceil() as usize) {
            self.step(vec![]);
        }
    }
    fn key(&mut self, k: Key) {
        self.step(vec![kev(k, true, Modifiers::NONE)]);
        self.step(vec![kev(k, false, Modifiers::NONE)]);
    }
    fn space(&mut self) {
        self.step(vec![kev(Key::Space, true, Modifiers::NONE), Event::Text(" ".into())]);
        self.step(vec![kev(Key::Space, false, Modifiers::NONE)]);
    }
    fn typ(&mut self, s: &str) {
        for ch in s.chars() {
            if ch == ' ' {
                self.space();
            } else {
                self.step(vec![Event::Text(ch.to_string())]);
            }
        }
    }
    fn view(&mut self) {
        self.app.center = v2(15.0, 10.0);
        self.app.zoom = 10.0;
        self.app.fit_next = false;
        self.step(vec![]);
    }
    fn at(&self, x: f64, y: f64) -> Pos2 {
        self.app.w2s(v2(x, y))
    }
    fn mv(&mut self, p: Pos2) {
        self.step(vec![Event::PointerMoved(p)]);
    }
    fn click(&mut self, p: Pos2) {
        self.mv(p);
        self.step(vec![Event::PointerButton { pos: p, button: PB::Primary, pressed: true, modifiers: Modifiers::NONE }]);
        self.step(vec![Event::PointerButton { pos: p, button: PB::Primary, pressed: false, modifiers: Modifiers::NONE }]);
        self.step(vec![]);
    }
    fn drag(&mut self, a: Pos2, b: Pos2) {
        self.mv(a);
        self.step(vec![Event::PointerButton { pos: a, button: PB::Primary, pressed: true, modifiers: Modifiers::NONE }]);
        for i in 1..=10 {
            self.mv(a + (b - a) * (i as f32 / 10.0));
        }
        self.step(vec![Event::PointerButton { pos: b, button: PB::Primary, pressed: false, modifiers: Modifiers::NONE }]);
        self.step(vec![]);
    }
    fn focus_layer_box(&mut self) {
        let id = self.app.layer_id.expect("layer box drawn");
        self.ctx.memory_mut(|m| m.request_focus(id));
        self.step(vec![]);
        assert_eq!(self.ctx.memory(|m| m.focused()), Some(id));
    }
    fn errors(&self) -> String {
        self.app.log.iter().filter(|(_, k)| *k == LogKind::Err).map(|(s, _)| s.as_str()).collect::<Vec<_>>().join(" | ")
    }
}

#[test]
fn space_and_enter_repeat_once_without_stray_text() {
    let mut h = H::new();
    h.app.submit("R 0,0 10,10");
    h.space();
    assert_eq!(h.app.doc.len(), 2);
    assert_eq!(h.app.input, "");
    h.space();
    assert_eq!(h.app.doc.len(), 3, "second Space repeats too");
    h.key(Key::Enter);
    assert_eq!(h.app.doc.len(), 4);
    h.typ("ab");
    assert_eq!(h.app.input, "ab");
}

#[test]
fn space_drag_pans_and_does_not_repeat() {
    let mut h = H::new();
    h.app.submit("R 0,0 10,10");
    h.view();
    let c0 = h.app.center;
    h.step(vec![kev(Key::Space, true, Modifiers::NONE), Event::Text(" ".into())]);
    let a = h.at(5.0, 5.0);
    h.mv(a);
    h.step(vec![Event::PointerButton { pos: a, button: PB::Primary, pressed: true, modifiers: Modifiers::NONE }]);
    for i in 1..=10 {
        h.mv(a + Vec2::new(8.0 * i as f32, 0.0));
    }
    h.step(vec![Event::PointerButton { pos: a + Vec2::new(80.0, 0.0), button: PB::Primary, pressed: false, modifiers: Modifiers::NONE }]);
    h.step(vec![kev(Key::Space, false, Modifiers::NONE)]);
    h.step(vec![]);
    assert!(h.app.center.x < c0.x - 5.0, "panned left by ~8 units: {:?} -> {:?}", c0, h.app.center);
    assert_eq!(h.app.doc.len(), 1, "pan must not repeat the last command");
    assert!(h.app.sel.is_empty(), "pan must not box-select");
    assert_eq!(h.app.input, "");
}

#[test]
fn layer_box_keeps_its_keys() {
    let mut h = H::new();
    h.app.submit("R 0,0 10,10");
    h.app.sel = vec![1];
    h.focus_layer_box();
    h.typ("a b");
    assert_eq!(h.app.new_layer, "a b");
    h.key(Key::Backspace);
    assert_eq!(h.app.new_layer, "a ");
    h.key(Key::Delete);
    assert_eq!(h.app.doc.len(), 1, "no repeat, no erase from the layer box");
    assert_eq!(h.app.sel, vec![1]);
    h.app.new_layer = "walls".into();
    h.step(vec![]);
    h.key(Key::Enter);
    assert!(h.app.doc.layer_idx("walls").is_some(), "Enter adds the layer");
    assert_eq!(h.app.doc.len(), 1);
    h.typ("L");
    assert_eq!(h.app.input, "L", "focus returns to the prompt");
}

#[test]
fn backspace_never_erases_delete_does() {
    let mut h = H::new();
    h.app.submit("R 0,0 10,10");
    h.view();
    let (a, b) = (h.at(-3.0, 13.0), h.at(13.0, -3.0));
    h.drag(a, b);
    assert_eq!(h.app.sel, vec![1]);
    h.key(Key::Backspace);
    assert_eq!(h.app.doc.len(), 1);
    h.key(Key::Delete);
    assert_eq!(h.app.doc.len(), 0);
}

#[test]
fn tab_does_not_trap_focus() {
    let mut h = H::new();
    h.key(Key::Tab);
    h.step(vec![]);
    h.typ("L");
    assert_eq!(h.app.input, "L");
}

#[test]
fn typed_save_keeps_undo() {
    let path = tmp("save.rcad");
    let _ = std::fs::remove_file(&path);
    let mut h = H::new();
    h.app.submit("R 0,0 10,10; C 5,5 2");
    h.app.submit(&format!("SAVE {}", fmt::quote(&path.to_string_lossy())));
    h.wait(1.5);
    assert!(h.app.doc.can_undo(), "SAVE must not trigger a self-reload: {}", h.errors());
    assert!(!h.app.log.iter().any(|(s, _)| s.contains("reloaded")));
    h.app.submit("SAVE");
    h.wait(1.0);
    assert!(h.app.doc.can_undo());
}

#[test]
fn reload_clears_stale_selection() {
    let path = tmp("ren.rcad");
    std::fs::write(&path, (1..=6).map(|w| format!("R 0,0 {w},{w}\n")).collect::<String>()).unwrap();
    let mut h = H::with(App::new(Some(path.clone())));
    h.app.sel = vec![5];
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&path, [1, 3, 4, 5, 6].iter().map(|w| format!("R 0,0 {w},{w}\n")).collect::<String>()).unwrap();
    h.wait(1.2);
    assert_eq!(h.app.doc.len(), 5);
    assert!(h.app.sel.is_empty());
}

#[test]
fn history_recall() {
    let mut h = H::new();
    h.app.submit("C 0,0 1");
    h.app.submit("C 0,0 2");
    h.key(Key::ArrowUp);
    assert_eq!(h.app.input, "C 0,0 2");
    h.key(Key::ArrowUp);
    assert_eq!(h.app.input, "C 0,0 1");
    h.key(Key::ArrowDown);
    assert_eq!(h.app.input, "C 0,0 2");
    h.key(Key::ArrowDown);
    assert_eq!(h.app.input, "");
}

#[test]
fn distance_without_direction_explains() {
    let mut h = H::new();
    h.view();
    h.app.submit("L");
    let a = h.at(0.0, 0.0);
    h.click(a);
    h.app.submit("25");
    assert!(h.errors().contains("direction"), "{}", h.errors());
    assert!(h.app.pending.is_some(), "tool stays active");
}

#[test]
fn line_chain_by_clicks() {
    let mut h = H::new();
    h.view();
    h.app.submit("L");
    for (x, y) in [(0.0, 0.0), (30.0, 0.0), (30.0, 20.0)] {
        let p = h.at(x, y);
        h.click(p);
    }
    assert_eq!(h.app.doc.len(), 2);
}

#[test]
fn close_with_unsaved_edits_asks() {
    let mut h = H::new();
    h.app.submit("C 0,0 1");
    h.close = true;
    h.step(vec![]);
    assert!(h.app.ask_close);
    h.key(Key::Escape);
    h.step(vec![]);
    assert!(!h.app.ask_close, "Escape cancels");
    assert_eq!(h.app.doc.len(), 1);
}

#[test]
fn preview_size_is_capped_and_keeps_aspect() {
    assert_eq!(preview_px(Vec2::new(500.0, 400.0), 1.0), Some((500, 400)));
    assert_eq!(preview_px(Vec2::new(500.0, 400.0), 2.0), Some((1000, 800)));
    let (w, h) = preview_px(Vec2::new(1200.0, 600.0), 2.0).unwrap();
    assert_eq!((w, h), (1600, 800), "longer side capped, aspect kept");
    assert_eq!(preview_px(Vec2::new(20.0, 400.0), 1.0), None, "too thin to render");
    assert_eq!(preview_px(Vec2::new(f32::NAN, 400.0), 1.0), None);
}

#[test]
fn preview_renders_only_when_its_key_changes() {
    let k = ShotKey { doc: (0, 3), view: View::Iso, dims: false, w: 400, h: 300 };
    assert!(needs_render(&k, None, None), "nothing shown yet");
    assert!(!needs_render(&k, Some(&k), None), "same image: no render");
    assert!(needs_render(&ShotKey { doc: (0, 4), ..k }, Some(&k), None), "edit");
    assert!(needs_render(&ShotKey { doc: (1, 3), ..k }, Some(&k), None), "other document, same revision");
    assert!(needs_render(&ShotKey { view: View::Four, ..k }, Some(&k), None));
    assert!(needs_render(&ShotKey { dims: true, ..k }, Some(&k), None));
    assert!(needs_render(&ShotKey { w: 401, ..k }, Some(&k), None), "resize");
    assert!(!needs_render(&ShotKey { doc: (0, 4), ..k }, Some(&k), Some(&k)), "a busy renderer is waited for");
}

#[test]
fn preview_options_parse() {
    let mut p = Preview3d::new();
    p.apply("").unwrap();
    assert!(p.open, "bare 3D toggles on");
    p.apply("").unwrap();
    assert!(!p.open, "and off");
    p.apply("four, dims").unwrap();
    assert!(p.open && p.view == View::Four && p.dims);
    p.apply("plan nodims off").unwrap();
    assert!(!p.open && p.view == View::Plan && !p.dims);
    assert!(p.apply("iso bogus").is_err());
    assert!(!p.open && p.view == View::Plan, "a bad word changes nothing");
    assert!(p.apply("auto").is_err(), "auto is not a preview view");
}

#[test]
fn dimension_draws_lines_and_label() {
    let mut h = H::new();
    h.app.submit("DIM 0,0 30,0 5 2");
    assert_eq!(h.app.doc.len(), 1, "{}", h.errors());
    h.view();
    assert!(h.drew_line_through(v2(0.0, 5.0), v2(30.0, 5.0)), "dimension line");
    assert!(h.drew_line_through(v2(0.0, 0.8), v2(0.0, 6.2)), "extension line");
    assert!(h.texts().iter().any(|t| t == "30"), "label text: {:?}", h.texts());
}

#[test]
fn solid_draws_its_plan_outline() {
    let mut h = H::new();
    h.app.submit("S box(0,0,0 20,10,5) - cyl(10,5,-2 3 9)");
    assert!(h.app.doc.ents().any(|e| matches!(e.shape, Shape::Solid(_))), "{}", h.errors());
    h.view();
    assert!(h.drew_line_through(v2(0.0, 0.0), v2(20.0, 0.0)), "box outline");
    assert!(h.drew_line_through(v2(13.0, 5.0), v2(7.0, 5.0)), "hole outline");
    assert!(h.app.has_solids);
}

#[test]
fn solids_and_dims_hover_and_select() {
    let mut h = H::new();
    h.app.submit("BOX 0,0 20,10 5 =block");
    h.app.submit("DIM 0,0 20,0 -6 2 =width");
    assert_eq!(h.app.doc.len(), 2, "{}", h.errors());
    h.view();
    // on the box's top edge
    let p = h.at(10.0, 10.0);
    h.mv(p);
    h.step(vec![]);
    assert_eq!(h.app.hover, Some(1), "hovering the solid outline");
    let t = h.texts();
    assert!(t.iter().any(|s| s == "#1 solid") && t.iter().any(|s| s == "block"), "status shows kind and name: {t:?}");
    h.click(p);
    assert_eq!(h.app.sel, vec![1]);
    // the dimension line sits 6 below the measured edge
    let q = h.at(10.0, -6.0);
    h.click(q);
    assert_eq!(h.app.sel, vec![2], "clicking the dimension line picks it");
    h.step(vec![]);
    assert!(h.texts().iter().any(|s| s.starts_with("#2 =width DIM")), "selection info shows the name: {:?}", h.texts());
    h.key(Key::Delete);
    assert_eq!(h.app.doc.len(), 1, "a picked dimension erases like anything else");
}

#[test]
fn new_commands_run_from_the_prompt() {
    let mut h = H::new();
    h.app.submit("R 0,0 40,20 =plate");
    h.app.submit("EXT #plate 4 =slab");
    h.app.submit("CYL 10,10 3 10 -2 =pin");
    h.app.submit("SUB #slab #pin");
    h.app.submit("AD #:S 5");
    assert_eq!(h.errors(), "");
    let solids = h.app.doc.ents().filter(|e| matches!(e.shape, Shape::Solid(_))).count();
    assert_eq!(solids, 1, "the pin was cut out of the slab");
    assert!(h.app.doc.ents().any(|e| matches!(e.shape, Shape::Dim { .. })), "AD added dimensions");
    h.app.submit("AREA #:S");
    assert!(h.app.log.iter().any(|(s, _)| s.contains("vol=")), "AREA reports the volume");
}

#[test]
fn preview_window_renders_once_per_change() {
    let mut h = H::new();
    h.app.submit("BOX 0,0 40,20 10; DIM 0,0 40,0 -8 3");
    h.app.submit("3D iso");
    assert!(h.app.p3d.open);
    h.wait_preview();
    assert_eq!(h.app.p3d.renders, 1);
    assert!(h.app.p3d.tex.is_some() && h.app.p3d.err.is_none(), "{:?}", h.app.p3d.err);
    let k = h.app.p3d.shown.unwrap();
    assert!(k.w <= 1600 && k.h <= 1600 && k.w >= 32);
    h.wait(0.5);
    assert_eq!(h.app.p3d.renders, 1, "idle frames never render again");

    h.app.submit("C 60,10 5");
    h.wait_preview();
    assert_eq!(h.app.p3d.renders, 2, "an edit renders once");

    h.app.p3d.dims = true;
    h.wait_preview();
    h.app.p3d.view = View::Four;
    h.wait_preview();
    assert_eq!(h.app.p3d.renders, 4, "dims and view each render once");

    h.key(Key::F4);
    assert!(!h.app.p3d.open, "F4 closes it");
    h.app.submit("C 80,10 5");
    h.wait(0.3);
    assert_eq!(h.app.p3d.renders, 4, "a closed window does not render");
    h.key(Key::F4);
    h.wait_preview();
    assert_eq!(h.app.p3d.renders, 5, "reopening catches up with the edit");
}

#[test]
fn preview_rerenders_for_a_reopened_document() {
    let path = tmp("gen.rcad");
    std::fs::write(&path, "BOX 0,0 10,10 10\n").unwrap();
    let mut h = H::with(App::new(Some(path.clone())));
    h.app.submit("3D");
    h.wait_preview();
    let first = h.app.p3d.shown.unwrap();
    // loading the same file again gives a document at the same revision
    h.app.open(&path);
    h.wait_preview();
    let second = h.app.p3d.shown.unwrap();
    assert_eq!(first.doc.1, second.doc.1, "same revision number");
    assert_ne!(first.doc.0, second.doc.0, "but another document generation");
    assert_eq!(h.app.p3d.renders, 2);
    // the typed OPEN command counts as a new document too
    h.app.submit(&format!("OPEN {}", fmt::quote(&path.to_string_lossy())));
    h.wait_preview();
    assert_ne!(h.app.p3d.shown.unwrap().doc.0, second.doc.0);
    assert_eq!(h.app.p3d.renders, 3, "{}", h.errors());
}

#[test]
fn open_then_failing_statement_still_counts_as_a_new_document() {
    let (a, b) = (tmp("open-a.rcad"), tmp("open-b.rcad"));
    std::fs::write(&a, "BOX 0,0 10,10 10\nC 50,50 5\n").unwrap();
    std::fs::write(&b, "CYL 0,0 30 40\n").unwrap();
    let mut h = H::with(App::new(Some(a.clone())));
    h.app.submit("3D iso");
    h.wait_preview();
    h.view();
    h.app.sel = vec![1];
    let gen = h.app.doc_gen;
    // the OPEN runs, then a later statement fails: the document is replaced all the same
    h.app.submit(&format!("OPEN {}; MOVE 99 1,1", fmt::quote(&b.to_string_lossy())));
    assert!(h.errors().contains("MOVE 99"), "{}", h.errors());
    assert_eq!(h.app.doc.len(), 1);
    assert_eq!(h.app.doc_gen, gen + 1, "a new document generation");
    assert!(h.app.sel.is_empty(), "the old selection is dropped");
    assert!(!h.errors().contains("changed on disk"), "{}", h.errors());
    h.view();
    assert!(!h.drew_line_through(v2(0.0, 0.0), v2(10.0, 0.0)), "the old box outline is gone");
    let flat = h.app.flats.get(&1).map(|v| v.as_slice());
    assert!(matches!(flat, Some([Shape::Circle { r, .. }]) if (*r - 30.0).abs() < 1e-9), "the cylinder is drawn as a circle: {flat:?}");
    h.wait_preview();
    assert_eq!(h.app.p3d.renders, 2, "the preview shows the new document");
    assert_eq!(h.app.p3d.shown.unwrap().doc.0, h.app.doc_gen);
    // an OPEN that fails does not count
    let gen = h.app.doc_gen;
    h.app.submit("C 1,1 1; OPEN /no/such/file.rcad");
    assert_eq!(h.app.doc_gen, gen, "{}", h.errors());
}

#[test]
fn app_commands_work_inside_a_multi_statement_line() {
    let (a, b) = (tmp("multi-a.rcad"), tmp("multi-b.rcad"));
    std::fs::write(&a, "BOX 0,0 10,10 10\n").unwrap();
    std::fs::write(&b, "CYL 0,0 30 40\n").unwrap();
    let mut h = H::with(App::new(Some(a.clone())));
    h.app.submit(&format!("OPEN {}; 3D four,dims", fmt::quote(&b.to_string_lossy())));
    assert_eq!(h.errors(), "");
    assert!(h.app.p3d.open && h.app.p3d.view == View::Four && h.app.p3d.dims);
    h.view();
    h.app.submit("C 100,100 1; ZE");
    assert_eq!(h.errors(), "");
    assert!(h.app.fit_next, "ZE in a line fits the view");
    assert_eq!(h.app.doc.len(), 2);
    h.app.submit("C 0,0 1; 3D bogus; C 5,5 1");
    assert!(h.errors().contains("bogus"), "{}", h.errors());
    assert_eq!(h.app.doc.len(), 3, "statements stop at the first error, as in the core");
}

#[test]
fn full_commands_with_commas_run_while_a_tool_is_active() {
    let mut h = H::new();
    h.app.submit("L");
    h.app.submit("0,0");
    h.app.submit("3D four,dims");
    assert_eq!(h.errors(), "");
    assert!(h.app.p3d.open && h.app.p3d.view == View::Four && h.app.p3d.dims);
    assert!(h.app.pending.is_some(), "the 3D preview does not cancel the tool");
    h.app.submit("10,0");
    assert_eq!(h.app.doc.len(), 1, "the line tool carried on: {}", h.errors());
    h.app.submit("C 5,5 3");
    assert_eq!(h.errors(), "");
    assert_eq!(h.app.doc.len(), 2, "a typed command runs");
    assert!(h.app.pending.is_none(), "and ends the tool, as without one");
    // points that only look odd still go to the tool
    h.app.submit("L");
    h.app.submit("1 + 2, 0");
    h.app.submit("pi, 1");
    assert_eq!(h.app.doc.len(), 3, "{}", h.errors());
    h.app.submit("10, 2x");
    assert!(h.errors().contains("bad number"), "a mistyped point is reported: {}", h.errors());
    assert!(h.app.pending.is_some(), "and keeps the tool");
}

/// Opacity (colour alpha, 0..=1) of every painted text with this string.
fn text_opacity(shapes: &[egui::epaint::ClippedShape], want: &str) -> Vec<f32> {
    fn walk(s: &EShape, want: &str, out: &mut Vec<f32>) {
        match s {
            EShape::Text(t) if t.galley.text() == want => {
                let c = t.override_text_color.unwrap_or(t.fallback_color);
                out.push(t.opacity_factor * c.a() as f32 / 255.0);
            }
            EShape::Vec(v) => v.iter().for_each(|s| walk(s, want, out)),
            _ => {}
        }
    }
    let mut out = vec![];
    shapes.iter().for_each(|c| walk(&c.shape, want, &mut out));
    out
}

/// Open the 3D preview and return the title's opacity on the first frame
/// that paints it (egui sizes a new window on an invisible first pass).
fn first_preview_title_opacity(h: &mut H) -> Vec<f32> {
    h.app.submit("3D");
    for _ in 0..10 {
        h.step(vec![]);
        let o = text_opacity(&h.shapes, "3D preview");
        if !o.is_empty() {
            return o;
        }
    }
    panic!("the preview window title was never painted");
}

#[test]
fn screenshot_hook_draws_windows_without_fading() {
    // control: a window that has just opened fades in
    let mut h = H::new();
    let first = first_preview_title_opacity(&mut h);
    h.wait(1.0);
    let settled = text_opacity(&h.shapes, "3D preview");
    assert!(first.len() == 1 && settled.len() == 1 && first[0] < settled[0] - 0.05, "fading in: {first:?} then {settled:?}");
    // with the capture settings it is drawn whole at once
    let mut h = H::new();
    hold_still(&h.ctx);
    let o = first_preview_title_opacity(&mut h);
    assert_eq!(o, settled, "drawn at full opacity from its first frame");
}

#[test]
fn a_line_that_starts_with_3d_runs_every_statement() {
    let mut h = H::new();
    h.app.submit("3D four; C 0,0 5");
    assert_eq!(h.errors(), "");
    assert!(h.app.p3d.open && h.app.p3d.view == View::Four);
    assert_eq!(h.app.doc.len(), 1, "the statement after 3D ran");
    h.app.submit("3D iso // open the preview");
    assert_eq!(h.errors(), "", "a comment is stripped as for any command");
    assert!(h.app.p3d.open && h.app.p3d.view == View::Iso);
    // with a tool active a lone view command (comment and all) keeps the tool
    h.app.submit("L");
    h.app.submit("0,0");
    h.app.submit("3D plan // look down");
    assert_eq!(h.errors(), "");
    assert!(h.app.p3d.view == View::Plan && h.app.pending.is_some());
    h.app.submit("10,0");
    assert_eq!(h.app.doc.len(), 2, "the line tool carried on: {}", h.errors());
    h.app.submit("Z // fit");
    assert!(h.app.pending.is_some() && h.app.fit_next);
}

#[test]
fn line_tool_u_never_undoes_work_it_did_not_do() {
    // a segment already undone with Cmd+Z
    let mut h = H::new();
    h.app.submit("C 50,50 5");
    h.view();
    h.app.submit("L");
    h.app.submit("0,0");
    h.app.submit("10,0");
    assert_eq!(h.app.doc.len(), 2);
    h.step(vec![kev(Key::Z, true, Modifiers::COMMAND)]);
    h.step(vec![kev(Key::Z, false, Modifiers::COMMAND)]);
    assert_eq!(h.app.doc.len(), 1, "Cmd+Z took the segment back");
    assert_eq!(h.app.pending.as_ref().map(|p| p.pts.len()), Some(1), "and its point");
    h.app.submit("u");
    assert_eq!(h.app.doc.len(), 1, "u kept the circle drawn before the tool");
    assert!(h.app.doc.get(1).is_some());
    // a segment the core refused
    let mut h = H::new();
    h.app.submit("C 50,50 5");
    h.app.submit("L");
    h.app.submit("0,0");
    h.app.submit("1e300,0");
    assert!(h.errors().contains("nothing changed"), "{}", h.errors());
    assert_eq!(h.app.pending.as_ref().map(|p| p.pts.len()), Some(1), "a refused point is not kept");
    h.app.submit("u");
    assert_eq!(h.app.doc.len(), 1, "u kept the circle");
    // a refused segment after a good one: u still takes the good one back
    let mut h = H::new();
    h.app.submit("C 50,50 5");
    h.app.submit("L");
    h.app.submit("0,0");
    h.app.submit("10,0");
    h.app.submit("1e300,0");
    assert_eq!(h.app.doc.len(), 2, "{}", h.errors());
    assert_eq!(h.app.pending.as_ref().map(|p| p.pts.len()), Some(2));
    h.app.submit("u");
    assert_eq!(h.app.doc.len(), 1, "the segment went, the circle stayed");
    assert!(h.app.doc.get(1).is_some());
    // and u still peels back the tool's own segments, one after another
    let mut h = H::new();
    h.app.submit("C 50,50 5");
    h.app.submit("L");
    for p in ["0,0", "10,0", "10,10", "0,10"] {
        h.app.submit(p);
    }
    assert_eq!(h.app.doc.len(), 4);
    h.app.submit("u");
    h.app.submit("u");
    assert_eq!(h.app.doc.len(), 2);
    h.app.submit("u");
    assert_eq!(h.app.doc.len(), 1, "back to the circle");
    h.app.submit("u");
    assert_eq!(h.app.doc.len(), 1, "the chain is empty: nothing more is undone");
    assert!(h.app.doc.get(1).is_some());
    // after u, the chain carries on from the point before
    h.app.submit("5,5");
    h.app.submit("6,5");
    assert_eq!(h.app.doc.len(), 2, "{}", h.errors());
}

#[test]
fn typed_points_pick_for_trim_and_offset() {
    let mut h = H::new();
    h.app.submit("L 0,0 30,0; L 10,-5 10,5; L 20,-5 20,5");
    h.view();
    let over3 = h.at(20.0, 3.0);
    h.mv(over3);
    h.app.submit("TR");
    h.app.submit("5,0");
    assert!(h.app.log.iter().any(|(s, _)| s == "> TR #1 5,0"), "{}", h.errors());
    assert!(matches!(h.app.doc.get(3).map(|e| &e.shape), Some(Shape::Line { b, .. }) if (b.y - 5.0).abs() < 1e-9), "line #3 under the mouse untouched");
    h.app.submit("");
    let mut h = H::new();
    h.app.submit("L 0,0 30,0; L 0,20 30,20");
    h.view();
    let over2 = h.at(15.0, 20.0);
    h.mv(over2);
    h.app.submit("O");
    h.app.submit("2");
    h.app.submit("15,0");
    h.app.submit("15,-5");
    assert!(h.app.log.iter().any(|(s, _)| s == "> O #1 2 15,-5"), "{}", h.errors());
    // a typed point that hits nothing says so
    h.app.submit("15,50");
    assert!(h.errors().contains("nothing to pick"), "{}", h.errors());
}

#[test]
fn zoom_extents_frames_a_solids_cut_away_outline() {
    let mut h = H::new();
    h.app.submit("S box(0,0,0 100,60,20) - cyl(100,30,-10 20 40); Z");
    assert_eq!(h.errors(), "");
    h.step(vec![]);
    h.step(vec![]);
    let v = h.app.view;
    let (lo, hi) = (h.app.s2w(v.left_bottom()), h.app.s2w(v.right_top()));
    assert!(lo.x <= 0.0 && hi.x >= 120.0 && lo.y <= 0.0 && hi.y >= 60.0, "visible {lo:?}..{hi:?}");
}

#[test]
fn preview_errors_name_the_statement_once() {
    let mut h = H::new();
    h.app.submit("3D bogus");
    h.app.submit("C 0,0 1; 3D bogus");
    let want = "! 3D bogus: unknown option 'bogus' (iso four plan dims nodims off)";
    let errs: Vec<&str> = h.app.log.iter().filter(|(_, k)| *k == LogKind::Err).map(|(s, _)| s.as_str()).collect();
    assert_eq!(errs, [want, "+1", want]);
}
