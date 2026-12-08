//! Behaviour of the named-object, transaction, dimension and 3D features,
//! checked through the command language the way the CLI, GUI and MCP
//! server use it.

use rustcad_core::geom::{dim_parts, text_width, Affine};
use rustcad_core::solid::{Solid, B3, CYL_N};
use rustcad_core::{cmd, io, v2, Doc, Shape, V2};
use std::path::PathBuf;

// ------------------------------------------------------------ helpers

fn ok(d: &mut Doc, s: &str) -> String {
    let o = cmd::run(d, s);
    assert!(o.ok, "{s}: {}", o.text);
    o.text
}

/// A single statement that must fail and leave the drawing as it was.
fn bad(d: &mut Doc, s: &str) -> String {
    let (before, n, next) = (io::to_rcad(d), d.len(), probe_next_id(d));
    let o = cmd::run(d, s);
    assert!(!o.ok, "{s} should fail: {}", o.text);
    assert_eq!(io::to_rcad(d), before, "{s} changed the drawing");
    assert_eq!(d.len(), n);
    assert_eq!(probe_next_id(d), next, "{s} used up an id");
    o.text
}

/// The id the next new object would get (found with a read-only run).
fn probe_next_id(d: &mut Doc) -> u32 {
    let o = cmd::run_ro(d, "L 0,0 1,0");
    o.text.trim_start_matches('+').parse().unwrap()
}

fn doc(s: &str) -> Doc {
    let mut d = Doc::new();
    ok(&mut d, s);
    d
}

/// Ids a selection picks, read back from LS.
fn sel(d: &mut Doc, s: &str) -> Vec<u32> {
    let o = cmd::run_ro(d, &format!("LS {s}"));
    assert!(o.ok, "{s}: {}", o.text);
    o.text.lines().map(|l| l.split_whitespace().next().unwrap().trim_start_matches('#').parse().unwrap()).collect()
}

fn name_of(d: &Doc, id: u32) -> Option<String> {
    d.get(id).unwrap().name.clone()
}

fn solid(d: &Doc, id: u32) -> Solid {
    match &d.get(id).unwrap().shape {
        Shape::Solid(s) => (**s).clone(),
        s => panic!("#{id} is not a solid: {s:?}"),
    }
}

/// Total mesh volume of the solids a selection picks.
fn mvol(d: &mut Doc, s: &str) -> f64 {
    sel(d, s).iter().map(|&id| solid(d, id).mesh().volume()).sum()
}

/// `vol=` from AREA (4 decimals).
fn vol(d: &mut Doc, s: &str) -> f64 {
    let t = ok(d, &format!("AREA {s}"));
    field(&t, "vol=")
}

fn field(t: &str, key: &str) -> f64 {
    let i = t.find(key).unwrap_or_else(|| panic!("no {key} in {t}")) + key.len();
    t[i..].split_whitespace().next().unwrap().parse().unwrap()
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol * b.abs().max(1.0)
}

#[track_caller]
fn assert_close(a: f64, b: f64, tol: f64) {
    assert!(close(a, b, tol), "{a} != {b} (tol {tol})");
}

#[track_caller]
fn assert_b3(b: B3, min: [f64; 3], max: [f64; 3]) {
    let got = [b.min.x, b.min.y, b.min.z, b.max.x, b.max.y, b.max.z];
    let want = [min[0], min[1], min[2], max[0], max[1], max[2]];
    for (g, w) in got.iter().zip(want) {
        assert!((g - w).abs() < 1e-6, "bbox {got:?} != {want:?}");
    }
}

/// Area of a regular n-gon of circumradius r (what CYL and EXT of a circle are).
fn ngon_area(r: f64, n: u32) -> f64 {
    0.5 * n as f64 * r * r * (std::f64::consts::TAU / n as f64).sin()
}

fn out_dir() -> PathBuf {
    let base = std::env::var_os("RUSTCAD_TEST_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let d = base.join(format!("rustcad-features-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn seg_eq(p: (V2, V2), q: (V2, V2)) -> bool {
    let near = |a: V2, b: V2| a.dist(b) < 1e-9;
    (near(p.0, q.0) && near(p.1, q.1)) || (near(p.0, q.1) && near(p.1, q.0))
}

fn line_of(s: &Shape) -> (V2, V2) {
    match s {
        Shape::Line { a, b } => (*a, *b),
        s => panic!("not a line: {s:?}"),
    }
}

// --------------------------------------------------------------- names

#[test]
fn names_assign_select_and_rename() {
    let mut d = doc("C 0,0 1 =hole; L 0,0 10,0 10,10 =edge; R 0,0 4,4");
    assert_eq!(name_of(&d, 1).as_deref(), Some("hole"));
    assert_eq!(name_of(&d, 2).as_deref(), Some("edge.1"));
    assert_eq!(name_of(&d, 3).as_deref(), Some("edge.2"));
    assert_eq!(name_of(&d, 4), None);
    assert_eq!(sel(&mut d, "#hole"), vec![1]);
    assert_eq!(sel(&mut d, "#edge.2"), vec![3]);
    assert_eq!(sel(&mut d, "#edge*"), vec![2, 3]);
    assert_eq!(sel(&mut d, "#hole,edge.1"), vec![1, 2]);
    assert!(ok(&mut d, "LS #hole").ends_with("=hole"));
    // several created: name.1 name.2 ...
    ok(&mut d, "CP #hole 5,0 3 =h");
    assert_eq!(sel(&mut d, "#h.*"), vec![5, 6, 7]);
    assert_eq!(sel(&mut d, "#h*"), vec![1, 5, 6, 7], "a glob is a prefix: hole matches too");
    assert_eq!(name_of(&d, 7).as_deref(), Some("h.3"));
    // copies never inherit a name
    ok(&mut d, "CP #hole 0,9; MI #hole 0,5 1,5");
    assert_eq!(name_of(&d, 8), None);
    assert_eq!(name_of(&d, 9), None);
    // rename, then clear
    assert_eq!(ok(&mut d, "N #hole pin"), "~1");
    bad(&mut d, "LS #hole");
    assert_eq!(sel(&mut d, "#pin"), vec![1]);
    ok(&mut d, "N #pin -");
    assert_eq!(name_of(&d, 1), None);
    ok(&mut d, "N #h* -");
    assert!(d.ents().all(|e| e.name.as_deref().is_none_or(|n| !n.starts_with('h'))));
    assert_eq!(sel(&mut d, "#edge*"), vec![2, 3]);
    // a name in a solid expression and in a boolean
    let mut d = doc("BOX 0,0 10,10 10 =b; CYL 5,5 2 20 -5 =t; S #b - #t =cut");
    assert_eq!(sel(&mut d, "#cut"), vec![3]);
    ok(&mut d, "SUB #b #t");
    assert_eq!(sel(&mut d, "#b"), vec![1]);
    bad(&mut d, "LS #t");
    // erase by name; undo brings the name back
    ok(&mut d, "E #cut");
    bad(&mut d, "LS #cut");
    ok(&mut d, "U");
    assert_eq!(sel(&mut d, "#cut"), vec![3]);
}

#[test]
fn names_reject_duplicates_and_bad_names() {
    let mut d = doc("C 0,0 1 =pin; C 5,0 1");
    bad(&mut d, "C 0,0 2 =pin");
    bad(&mut d, "C 0,0 2 =PIN");
    bad(&mut d, "N #2 Pin");
    ok(&mut d, "L 0,0 1,0 2,0 =pin"); // pin.1 and pin.2 are other names
    assert_eq!((name_of(&d, 3).as_deref(), name_of(&d, 4).as_deref()), (Some("pin.1"), Some("pin.2")));
    bad(&mut d, "L 0,0 1,0 2,0 =PIN");
    ok(&mut d, "N #pin Pin"); // a new spelling of its own name is fine
    assert_eq!(name_of(&d, 1).as_deref(), Some("Pin"));
    for b in ["C 0,0 1 =1abc", "C 0,0 1 =a-b", "C 0,0 1 =", "C 0,0 1 =a,b", "C 0,0 1 =a*", "N #2 9x", "N #2 a b", "N #1-2 two", "M #1 1,0 =x", "LS =x", "=x", "N #2 \"x y\""] {
        bad(&mut d, b);
    }
    let long = "n".repeat(64);
    ok(&mut d, &format!("C 9,9 1 ={long}"));
    bad(&mut d, &format!("C 9,9 1 ={long}x"));
    // numbered names must fit the limit too (a saved file must load)
    let n63 = "m".repeat(63);
    let e = bad(&mut d, &format!("L 0,0 1,0 2,0 ={n63}"));
    assert!(e.contains("too long"), "{e}");
    ok(&mut d, &format!("L 0,0 1,0 2,0 ={}", "m".repeat(62)));
    let text = io::to_rcad(&d);
    assert_eq!(io::to_rcad(&io::from_rcad(&text).unwrap()), text);
}

#[test]
fn names_case_insensitive_glob_and_kind() {
    let mut d = doc("C 0,0 1 =Écrou; C 3,0 1 =bolt.a; C 6,0 1 =bolt.b; R 0,0 1,1 =Plate; DIM 0,0 10,0 =w; BOX 0,0 1,1 1 =blk; T 0,0 1 \"t\"; A 0,0 2 0 90; H 0,0 1,0 1,1");
    assert_eq!(sel(&mut d, "#écrou"), vec![1]);
    assert_eq!(sel(&mut d, "#ÉCROU"), vec![1]);
    assert_eq!(sel(&mut d, "#PLATE"), vec![4]);
    assert_eq!(sel(&mut d, "#BOLT*"), vec![2, 3]);
    assert_eq!(sel(&mut d, "#bolt.*"), vec![2, 3]);
    assert_eq!(sel(&mut d, "#*"), (1..=9).collect::<Vec<_>>());
    bad(&mut d, "LS #zz*");
    bad(&mut d, "LS #nothing");
    assert_eq!(sel(&mut d, "#:C"), vec![1, 2, 3]);
    assert_eq!(sel(&mut d, "#:pl"), vec![4]);
    assert_eq!(sel(&mut d, "#:DIM"), vec![5]);
    assert_eq!(sel(&mut d, "#:dim"), vec![5]);
    assert_eq!(sel(&mut d, "#:S"), vec![6]);
    assert_eq!(sel(&mut d, "#:T"), vec![7]);
    assert_eq!(sel(&mut d, "#:A"), vec![8]);
    assert_eq!(sel(&mut d, "#:H"), vec![9]);
    bad(&mut d, "LS #:L");
    bad(&mut d, "LS #:XYZ");
    // INFO counts the new kinds
    let info = ok(&mut d, "INFO");
    assert!(info.contains("DIM=1") && info.contains("S=1"), "{info}");
}

#[test]
fn names_survive_save_and_load() {
    let mut d = doc("LA walls 3; R 0,0 10,10 =room; LA 0; C 5,5 1 =lamp; BOX 0,0 2,2 2 =crate; DIM 0,0 10,0 -2 =w; T 1,1 1 \"=not a name\" =label; L 0,0 1,1 2,0 =seg");
    let text = io::to_rcad(&d);
    for want in ["PL 0,0 10,0 10,10 0,10 c =room", "C 5,5 1 =lamp", "S box(0,0,0 2,2,2) =crate", "DIM 0,0 10,0 -2 0.2777777777777778 =w", "T 1,1 1 \"=not a name\" =label", "L 0,0 1,1 =seg.1", "L 1,1 2,0 =seg.2"] {
        assert!(text.lines().any(|l| l == want), "missing {want:?} in\n{text}");
    }
    let back = io::from_rcad(&text).unwrap();
    assert_eq!(io::to_rcad(&back), text);
    let names = |d: &Doc| d.ents().map(|e| e.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&back), names(&d));
    // through a real file too, and the names select afterwards
    let p = out_dir().join("names.rcad");
    io::save(&d, &p).unwrap();
    let (mut d2, rep) = io::load(&p).unwrap();
    assert!(rep.is_empty());
    assert_eq!(io::to_rcad(&d2), text);
    assert_eq!(sel(&mut d2, "#crate"), sel(&mut d, "#crate"));
    assert_eq!(sel(&mut d2, "#seg*").len(), 2);
    assert!(!d2.is_dirty());
}

// -------------------------------------------------------- transactions

#[test]
fn tx_all_or_nothing_single_undo() {
    let mut d = Doc::new();
    let o = cmd::run_tx(&mut d, "BOX 0,0 10,10 10 =a; CYL 5,5 2 20 -5 =t; SUB #a #t; DIM 0,0 10,0 -2; N #a plate", false);
    assert!(o.ok && o.changed, "{}", o.text);
    assert_eq!(d.len(), 2);
    assert_eq!(sel(&mut d, "#plate"), vec![1]);
    let after = io::to_rcad(&d);
    assert!(d.undo(), "one undo step");
    assert!(d.is_empty());
    assert!(!d.can_undo(), "the whole batch was a single step");
    assert!(d.redo());
    assert_eq!(io::to_rcad(&d), after);

    // a failing statement takes back everything before it
    let before = io::to_rcad(&d);
    let o = cmd::run_tx(&mut d, "C 0,0 1 =c1; M #plate 5,0; E #99; C 9,9 1", false);
    assert!(!o.ok && !o.changed);
    assert!(o.text.contains("! E #99") && o.text.contains("nothing applied"), "{}", o.text);
    assert_eq!(io::to_rcad(&d), before);
    assert_eq!(probe_next_id(&mut d), 4, "ids are not used up");
    assert!(d.can_undo());
    d.undo();
    assert!(d.is_empty(), "the failed batch left no undo step of its own");
    d.redo();

    // dry run: report as if applied, apply nothing
    let o = cmd::run_tx(&mut d, "C 0,0 1; AREA #$", true);
    assert!(o.ok && !o.changed);
    assert!(o.text.starts_with("+4") && o.text.contains("a=3.1416") && o.text.contains("dry run"), "{}", o.text);
    assert_eq!(io::to_rcad(&d), before);

    // a batch that changes nothing adds no undo step and keeps redo
    ok(&mut d, "C 1,1 1");
    ok(&mut d, "U");
    assert!(d.can_redo());
    let o = cmd::run_tx(&mut d, "C 0,0 1; E #$; LS; INFO", false);
    assert!(o.ok && !o.changed, "{}", o.text);
    assert!(d.can_redo(), "a no-op batch keeps the redo history");
    assert_eq!(io::to_rcad(&d), before);
}

#[test]
fn tx_restores_last_point_last_new_and_saved_state() {
    let mut d = doc("L 0,0 3,4");
    let p = out_dir().join("tx.rcad");
    ok(&mut d, &format!("SAVE {}", p.display()));
    assert!(!d.is_dirty());
    assert_eq!(d.last_pt, v2(3.0, 4.0));
    assert_eq!(d.last_new, vec![1]);
    for (src, dry) in [("L @1,1 @1,1; C @ 1; E #77", false), ("L @1,1 @1,1; C @ 1", true), ("PL @5,5 @1,0 c; U", false)] {
        let o = cmd::run_tx(&mut d, src, dry);
        assert!(!o.changed, "{src}");
        assert_eq!(d.last_pt, v2(3.0, 4.0), "{src}");
        assert_eq!(d.last_new, vec![1], "{src}");
        assert!(!d.is_dirty(), "{src}: a batch that applied nothing keeps the drawing saved");
        assert_eq!(d.len(), 1);
    }
    // success keeps the batch's last point and new ids
    let o = cmd::run_tx(&mut d, "L @1,1 @1,1", false);
    assert!(o.ok);
    assert_eq!(d.last_pt, v2(5.0, 6.0));
    assert_eq!(d.last_new, vec![2]);
    assert!(d.is_dirty());
    // @ points inside a batch chain from each other
    let o = cmd::run_tx(&mut d, "L 0,0 @10,0; L @ @0,10", false);
    assert!(o.ok);
    assert_eq!(d.last_pt, v2(10.0, 10.0));
}

#[test]
fn tx_refuses_history_and_file_commands() {
    let mut d = doc("C 0,0 1");
    let dir = out_dir();
    for s in ["U", "UNDO", "REDO", "U 2"].map(String::from).into_iter().chain(["OPEN", "SAVE", "EXPORT", "IMPORT"].iter().map(|c| format!("{c} {}", dir.join("x.rcad").display()))) {
        let before = io::to_rcad(&d);
        let o = cmd::run_tx(&mut d, &format!("C 5,5 1; {s}"), false);
        assert!(!o.ok, "{s} allowed in a transaction: {}", o.text);
        assert_eq!(io::to_rcad(&d), before);
        let o = cmd::run_ro(&mut d, &s);
        assert!(!o.ok, "{s} allowed read-only: {}", o.text);
    }
    assert!(!dir.join("x.rcad").exists());
}

#[test]
fn run_ro_leaves_doc_untouched() {
    let mut d = doc("R 0,0 10,10 =r; BOX 0,0 5,5 5 =b; LA x 2; CO 3");
    ok(&mut d, "C 1,1 1; U"); // something to redo
    let (before, n, lp, ln) = (io::to_rcad(&d), d.len(), d.last_pt, d.last_new.clone());
    let o = cmd::run_ro(&mut d, "C 50,50 1; LS #$; E #*; LA y 4; CO 9; NEW; INFO");
    assert!(o.ok && !o.changed, "{}", o.text);
    assert!(o.text.contains("#3 C 50,50 1") && o.text.ends_with("n=0 layers=1 cur=0"), "{}", o.text);
    assert_eq!(io::to_rcad(&d), before);
    assert_eq!((d.len(), d.last_pt, d.last_new.clone()), (n, lp, ln));
    assert!(d.can_redo(), "redo history kept");
    // queries report on the real drawing
    let o = cmd::run_ro(&mut d, "AREA #b; BB #r");
    assert!(o.text.contains("vol=125") && o.text.contains("0,0 10,10 w=10 h=10"), "{}", o.text);
    // a failing query still changes nothing
    let o = cmd::run_ro(&mut d, "E #r; E #nope");
    assert!(!o.ok);
    assert_eq!(io::to_rcad(&d), before);
}

// ---------------------------------------------------------- dimensions

#[test]
fn dim_geometry_and_labels() {
    let mut d = doc("DIM 0,0 100,0 -10 5 =d");
    let Shape::Dim { a, b, off, h } = d.get(1).unwrap().shape.clone() else { panic!() };
    assert_eq!((a, b, off, h), (v2(0.0, 0.0), v2(100.0, 0.0), -10.0, 5.0));
    let parts = d.get(1).unwrap().shape.flat().unwrap();
    assert_eq!(parts.len(), 6);
    // extension lines start a gap off the points and pass the dimension line
    assert!(seg_eq(line_of(&parts[0]), (v2(0.0, -2.0), v2(0.0, -13.0))), "{:?}", parts[0]);
    assert!(seg_eq(line_of(&parts[1]), (v2(100.0, -2.0), v2(100.0, -13.0))), "{:?}", parts[1]);
    assert!(seg_eq(line_of(&parts[2]), (v2(0.0, -10.0), v2(100.0, -10.0))));
    for t in &parts[3..5] {
        let (p, q) = line_of(t);
        assert_close(p.dist(q), 5.0, 1e-12); // ticks are one text height long
    }
    let Shape::Text { p, h: th, rot, s } = &parts[5] else { panic!("{:?}", parts[5]) };
    assert_eq!((s.as_str(), *th, *rot), ("100", 5.0, 0.0));
    // centred over the line, just above it
    assert!((p.x + text_width("100", 5.0) / 2.0 - 50.0).abs() < 1e-9 && p.y > -10.0 && p.y < -5.0, "{p:?}");
    assert_eq!(dim_parts(a, b, off, h), parts);
    // the bounding box covers the dimension's parts
    let bb = d.get(1).unwrap().shape.bbox();
    assert!(bb.min.y <= -13.0 && bb.max.x >= 100.0, "{bb:?}");
    // labels: length to 2 decimals, always upright
    let label = |d: &Doc, id: u32| match d.get(id).unwrap().shape.flat().unwrap().last() {
        Some(Shape::Text { s, rot, .. }) => (s.clone(), *rot),
        x => panic!("{x:?}"),
    };
    ok(&mut d, "DIM 0,0 3,4; DIM 0,0 1,1; DIM 0,0 0,50; DIM 0,50 0,0; DIM 10,0 0,0; DIM 0,0 -10,-10");
    assert_eq!(label(&d, 2).0, "5");
    assert_eq!(label(&d, 3).0, "1.41");
    assert_eq!(label(&d, 4), ("50".to_string(), 90.0));
    assert_eq!(label(&d, 5), ("50".to_string(), 90.0));
    assert_eq!(label(&d, 6), ("10".to_string(), 0.0));
    assert_eq!(label(&d, 7).1, 45.0);
    // defaults: offset = length / 8, text = the last dimension's
    let Shape::Dim { off, h, .. } = d.get(2).unwrap().shape else { panic!() };
    assert_eq!((off, h), (5.0 / 8.0, 5.0));
    ok(&mut d, "DIM 0,0 40,0 0");
    let Shape::Dim { off, h, .. } = d.get(8).unwrap().shape else { panic!() };
    assert_eq!((off, h), (0.0, 5.0));
    assert_eq!(d.get(8).unwrap().shape.flat().unwrap().len(), 4, "no extension lines at offset 0");
    // AREA/length and errors
    assert!(ok(&mut d, "AREA #d").contains("len=100"));
    bad(&mut d, "DIM 1,1 1,1");
    bad(&mut d, "DIM 0,0 1,0 1 0");
    bad(&mut d, "DIM 0,0 1,0 1 -2");
    bad(&mut d, "DIM 0,0");
    bad(&mut d, "DIM 0,0 1,0 x");
}

#[test]
fn autodim_overall() {
    let mut d = doc("R 0,0 100,60 =r; C 100,60 10");
    assert_eq!(ok(&mut d, "AD #r =ov"), "+3-4");
    assert_eq!(sel(&mut d, "#ov*"), vec![3, 4]);
    let off: f64 = 100.0 / 12.0;
    let h = 100.0 / 36.0;
    assert_eq!(d.get(3).unwrap().shape, Shape::Dim { a: v2(0.0, 0.0), b: v2(100.0, 0.0), off: -off, h });
    assert_eq!(d.get(4).unwrap().shape, Shape::Dim { a: v2(100.0, 0.0), b: v2(100.0, 60.0), off: -off, h });
    // width below the outline, height to its right
    let p3 = d.get(3).unwrap().shape.flat().unwrap();
    let p4 = d.get(4).unwrap().shape.flat().unwrap();
    assert!(seg_eq(line_of(&p3[2]), (v2(0.0, -off), v2(100.0, -off))));
    assert!(seg_eq(line_of(&p4[2]), (v2(100.0 + off, 0.0), v2(100.0 + off, 60.0))));
    let labels: Vec<String> = [p3, p4].iter().map(|p| if let Some(Shape::Text { s, .. }) = p.last() { s.clone() } else { panic!() }).collect();
    assert_eq!(labels, ["100", "60"]);
    // several objects, an explicit offset (sign ignored), and solids
    ok(&mut d, "AD #r,2 -5");
    // later dimensions keep the drawing's text height, whatever their offset
    assert_eq!(d.get(5).unwrap().shape, Shape::Dim { a: v2(0.0, 0.0), b: v2(110.0, 0.0), off: -5.0, h });
    ok(&mut d, "BOX 0,0 30,20 5 =b; AD #b 2");
    assert_eq!(d.get(8).unwrap().shape, Shape::Dim { a: v2(0.0, 0.0), b: v2(30.0, 0.0), off: -2.0, h });
    ok(&mut d, "L 0,0 10,0 =flat");
    bad(&mut d, "AD #flat");
    bad(&mut d, "AD");
}

// --------------------------------------------------------------- solids

#[test]
fn primitive_volumes_via_area() {
    let mut d = doc("BOX 0,0 10,20 30 =b; CYL 0,0 5 10 =c; SPH 0,0 5 =s; BOX 0,0 10,20 -30 5 =down; CYL 0,0 5 -10 =cd");
    let t = ok(&mut d, "AREA #b");
    assert_eq!(t, "#1 vol=6000 surf=2200");
    let cyl = ngon_area(5.0, CYL_N) * 10.0;
    assert_close(vol(&mut d, "#c"), cyl, 1e-4);
    assert_close(mvol(&mut d, "#c"), cyl, 1e-6);
    assert_close(cyl, std::f64::consts::PI * 250.0, 3e-3);
    let sph = vol(&mut d, "#s");
    assert_close(sph, mvol(&mut d, "#s"), 1e-4);
    let exact = 4.0 / 3.0 * std::f64::consts::PI * 125.0;
    assert!(sph < exact && sph > exact * 0.97, "sphere {sph} vs {exact}");
    // negative heights grow downward, same volume
    assert_close(vol(&mut d, "#down"), 6000.0, 1e-4);
    assert_close(mvol(&mut d, "#down"), 6000.0, 1e-9);
    assert_b3(solid(&d, 4).bbox3(), [0.0, 0.0, -25.0], [10.0, 20.0, 5.0]);
    assert_b3(solid(&d, 5).bbox3(), [-5.0, -5.0, -10.0], [5.0, 5.0, 0.0]);
    // z0 / z placement
    ok(&mut d, "BOX 0,0 1,1 1 7; CYL 0,0 1 2 3; SPH 0,0 1 4");
    assert_b3(solid(&d, 6).bbox3(), [0.0, 0.0, 7.0], [1.0, 1.0, 8.0]);
    assert_b3(solid(&d, 7).bbox3(), [-1.0, -1.0, 3.0], [1.0, 1.0, 5.0]);
    assert_b3(solid(&d, 8).bbox3(), [-1.0, -1.0, 3.0], [1.0, 1.0, 5.0]);
    // several selected: one line each plus the total
    let t = ok(&mut d, "AREA #b,down");
    assert!(t.ends_with("total=12000"), "{t}");
    // degenerate input is refused
    for b in ["BOX 0,0 0,10 5", "BOX 0,0 10,10 0", "CYL 0,0 0 5", "CYL 0,0 -1 5", "CYL 0,0 1 0", "SPH 0,0 0", "SPH 0,0 -2", "BOX 0,0 1e300,1 1", "BOX 0,0 10,10", "CYL 0,0 1", "SPH 0,0"] {
        bad(&mut d, b);
    }
    // the plan view of a solid is its footprint
    let plan = d.get(1).unwrap().shape.flat().unwrap();
    assert_eq!(plan, vec![Shape::Poly { pts: vec![v2(0.0, 0.0), v2(10.0, 0.0), v2(10.0, 20.0), v2(0.0, 20.0)], closed: true }]);
    assert!(ok(&mut d, "BB #c").starts_with("-5,-5 5,5"));
}

#[test]
fn extrude_profiles() {
    let mut d = doc("LA parts 5; CO 3; R 0,0 10,5 =r; CO 0; LA 0; C 20,0 5 =c; H 0,0 10,0 10,10 0,10 / 2,2 4,2 4,4 2,4 =h; PL 30,0 40,0 40,10 30,10 c =outer; C 35,5 2 =inner; PL 0,0 5,5 =open; PL 0,0 1,1 2,2 c =flatpl");
    assert_eq!(ok(&mut d, "EXT #r 4 =er"), "+8");
    assert_close(vol(&mut d, "#er"), 200.0, 1e-4);
    assert_close(mvol(&mut d, "#er"), 200.0, 1e-9);
    let e = d.get(8).unwrap();
    assert_eq!((d.layers[e.layer].name.as_str(), e.color), ("parts", 3), "keeps layer and colour");
    assert_b3(solid(&d, 8).bbox3(), [0.0, 0.0, 0.0], [10.0, 5.0, 4.0]);
    // circle -> cylinder, with z0
    ok(&mut d, "EXT #c 2 3 =ec");
    assert_eq!(solid(&d, 9), Solid::Cyl { c: rustcad_core::solid::v3(20.0, 0.0, 3.0), r: 5.0, h: 2.0, n: CYL_N });
    // a fill with a hole
    ok(&mut d, "EXT #h 3 =eh");
    assert_close(vol(&mut d, "#eh"), 96.0 * 3.0, 1e-4);
    assert_close(mvol(&mut d, "#eh"), 96.0 * 3.0, 1e-9);
    // a closed polyline with a circle inside, as one solid with a hole
    ok(&mut d, "EXT #outer,inner 2 -1 one =plate");
    assert_close(vol(&mut d, "#plate"), (100.0 - ngon_area(2.0, CYL_N)) * 2.0, 1e-4);
    assert_close(mvol(&mut d, "#plate"), (100.0 - ngon_area(2.0, CYL_N)) * 2.0, 1e-9);
    assert_b3(solid(&d, 11).bbox3(), [30.0, 0.0, -1.0], [40.0, 10.0, 1.0]);
    // with `each`: one solid per profile (the circle a peg)
    assert_eq!(ok(&mut d, "EXT #outer,inner 1 each"), "+12-13");
    // negative height grows down
    ok(&mut d, "EXT #r -2 =down");
    assert_b3(solid(&d, 14).bbox3(), [0.0, 0.0, -2.0], [10.0, 5.0, 0.0]);
    // open and arealess outlines are skipped; nothing closed is an error
    assert_eq!(ok(&mut d, "EXT #r,open,flatpl 1"), "+15");
    bad(&mut d, "EXT #open 5");
    bad(&mut d, "EXT #flatpl 5");
    bad(&mut d, "EXT #r 0");
    bad(&mut d, "EXT #r");
    bad(&mut d, "EXT #r one");
    bad(&mut d, "EXT #r x");
}

#[test]
fn boolean_volumes_inclusion_exclusion() {
    let setup = "BOX 0,0 10,10 10 =a; CYL 10,5 3 10 -2 =b";
    let mut d = doc(setup);
    let (va, vb) = (mvol(&mut d, "#a"), mvol(&mut d, "#b"));
    let ix = {
        let mut d = doc(setup);
        assert_eq!(ok(&mut d, "IX #a #b"), "~1 -2");
        mvol(&mut d, "#a")
    };
    let un = {
        let mut d = doc(setup);
        assert_eq!(ok(&mut d, "UN #a #b"), "~1 -2");
        assert_eq!(d.len(), 1, "the tool is used up");
        assert_eq!(name_of(&d, 1).as_deref(), Some("a"));
        mvol(&mut d, "#a")
    };
    let sub = {
        let mut d = doc(setup);
        assert_eq!(ok(&mut d, "SUB #a #b"), "~1 -2");
        mvol(&mut d, "#a")
    };
    // the box holds half the cylinder over 8 of its 10 height
    assert_close(ix, ngon_area(3.0, CYL_N) / 2.0 * 8.0, 1e-6);
    assert_close(un + ix, va + vb, 1e-6);
    assert_close(sub, va - ix, 1e-6);
    // boxes: exact numbers
    let mut d = doc("BOX 0,0 10,10 10 =p; BOX 5,5 15,15 10 =q; BOX 0,0 10,10 10 =r; BOX 5,5 15,15 10 =s; BOX 0,0 10,10 10 =t; BOX 5,5 15,15 10 =u");
    ok(&mut d, "UN #p #q; SUB #r #s; IX #t #u");
    assert_close(vol(&mut d, "#p"), 1750.0, 1e-4);
    assert_close(mvol(&mut d, "#p"), 1750.0, 1e-9);
    assert_close(vol(&mut d, "#r"), 750.0, 1e-4);
    assert_close(mvol(&mut d, "#r"), 750.0, 1e-9);
    assert_close(vol(&mut d, "#t"), 250.0, 1e-4);
    assert_close(mvol(&mut d, "#t"), 250.0, 1e-9);
    assert_b3(solid(&d, 5).mesh().bbox(), [5.0, 5.0, 0.0], [10.0, 10.0, 10.0]);
    // several at once; SUB with several targets and tools
    let mut d = doc("BOX 0,0 1,1 1; BOX 2,0 3,1 1; BOX 4,0 5,1 1; CYL 0.5,0.5 0.2 3 -1; CYL 2.5,0.5 0.2 3 -1");
    ok(&mut d, "SUB #1-2 #4,5");
    assert_eq!(d.len(), 3);
    let hole = 1.0 - ngon_area(0.2, CYL_N);
    assert_close(vol(&mut d, "#1"), hole, 1e-4);
    assert_close(mvol(&mut d, "#1"), hole, 1e-9);
    assert_close(vol(&mut d, "#2"), hole, 1e-4);
    assert_close(mvol(&mut d, "#2"), hole, 1e-9);
    ok(&mut d, "UN #:S");
    assert_close(vol(&mut d, "#1"), 2.0 * hole + 1.0, 1e-4);
    assert_close(mvol(&mut d, "#1"), 2.0 * hole + 1.0, 1e-9);
    // refusals leave everything as it was
    let mut d = doc("BOX 0,0 1,1 1 =a; BOX 5,5 6,6 1 =far; C 0,0 1 =flat; BOX 0,0 1,1 1 =same");
    let e = bad(&mut d, "IX #a #far");
    assert!(e.contains("empty"), "{e}");
    bad(&mut d, "SUB #a #a");
    bad(&mut d, "SUB #a #same #a");
    bad(&mut d, "UN #a");
    bad(&mut d, "UN #a #flat");
    bad(&mut d, "SUB #flat #a");
    let e = bad(&mut d, "SUB #a #same");
    assert!(e.contains("empty"), "{e}");
    // disjoint union is fine; a disjoint tool removes nothing
    ok(&mut d, "SUB #a #far");
    assert_close(vol(&mut d, "#a"), 1.0, 1e-4);
    assert_close(mvol(&mut d, "#a"), 1.0, 1e-9);
    ok(&mut d, "BOX 5,5 6,6 1 =far2; UN #a #far2");
    assert_close(vol(&mut d, "#a"), 2.0, 1e-4);
    assert_close(mvol(&mut d, "#a"), 2.0, 1e-9);
}

#[test]
fn mz_rx_ry_move_bbox() {
    let mut d = doc("BOX 0,0 10,20 30 =b; C 0,0 1 =flat");
    ok(&mut d, "MZ #b 5");
    assert_b3(solid(&d, 1).bbox3(), [0.0, 0.0, 5.0], [10.0, 20.0, 35.0]);
    ok(&mut d, "MZ #b -5");
    // about the x axis through the origin: (x, y, z) -> (x, -z, y)
    ok(&mut d, "RX #b 90");
    assert_b3(solid(&d, 1).mesh().bbox(), [0.0, -30.0, 0.0], [10.0, 0.0, 20.0]);
    assert_b3(solid(&d, 1).bbox3(), [0.0, -30.0, 0.0], [10.0, 0.0, 20.0]);
    assert_close(vol(&mut d, "#b"), 6000.0, 1e-4);
    assert_close(mvol(&mut d, "#b"), 6000.0, 1e-9);
    // its plan follows the turned solid
    assert!(ok(&mut d, "BB #b").starts_with("0,-30 10,0"));
    ok(&mut d, "U");
    // about the y axis: (x, y, z) -> (z, y, -x)
    ok(&mut d, "RY #b 90");
    assert_b3(solid(&d, 1).mesh().bbox(), [0.0, 0.0, -10.0], [30.0, 20.0, 0.0]);
    ok(&mut d, "U");
    // pivots: RX s deg y,z and RY s deg x,z
    ok(&mut d, "RX #b 90 0,15");
    assert_b3(solid(&d, 1).mesh().bbox(), [0.0, -15.0, 15.0], [10.0, 15.0, 35.0]);
    ok(&mut d, "U; RY #b 180 5,0");
    assert_b3(solid(&d, 1).mesh().bbox(), [0.0, 0.0, -30.0], [10.0, 20.0, 0.0]);
    assert_close(vol(&mut d, "#b"), 6000.0, 1e-4);
    assert_close(mvol(&mut d, "#b"), 6000.0, 1e-9);
    // a full turn and back
    ok(&mut d, "U; RX #b 30; RX #b -30");
    assert_b3(solid(&d, 1).mesh().bbox(), [0.0, 0.0, 0.0], [10.0, 20.0, 30.0]);
    // moving after turning keeps the turn
    ok(&mut d, "RY #b 90; MZ #b 10; M #b 1,2");
    assert_b3(solid(&d, 1).mesh().bbox(), [1.0, 2.0, 0.0], [31.0, 22.0, 10.0]);
    // 2D shapes are skipped; selecting only 2D is an error
    assert_eq!(ok(&mut d, "MZ #* 1"), "~1");
    bad(&mut d, "MZ #flat 1");
    bad(&mut d, "RX #flat 10");
    bad(&mut d, "RY #flat 10");
    bad(&mut d, "MZ #b");
    bad(&mut d, "RX #b");
    bad(&mut d, "RX #b 10 1");
}

#[test]
fn edits_apply_to_solids() {
    let setup = "BOX 0,0 10,20 30 =b";
    let mut d = doc(setup);
    ok(&mut d, "M #b 5,5");
    assert_b3(solid(&d, 1).bbox3(), [5.0, 5.0, 0.0], [15.0, 25.0, 30.0]);
    ok(&mut d, "M #b 5,5 0,0");
    assert_b3(solid(&d, 1).bbox3(), [0.0, 0.0, 0.0], [10.0, 20.0, 30.0]);
    ok(&mut d, "RO #b 0,0 90");
    assert_b3(solid(&d, 1).mesh().bbox(), [-20.0, 0.0, 0.0], [0.0, 10.0, 30.0]);
    assert_close(vol(&mut d, "#b"), 6000.0, 1e-4);
    assert_close(mvol(&mut d, "#b"), 6000.0, 1e-9);
    // a uniform scale scales height too
    let mut d = doc(setup);
    ok(&mut d, "SC #b 0,0 2");
    assert_b3(solid(&d, 1).bbox3(), [0.0, 0.0, 0.0], [20.0, 40.0, 60.0]);
    assert_close(vol(&mut d, "#b"), 48000.0, 1e-4);
    assert_close(mvol(&mut d, "#b"), 48000.0, 1e-9);
    // mirror copies: inside out never (positive volumes), in every form
    let mut d = doc("BOX 0,0 10,20 30 =b; CYL 0,0 2 4 =c; SPH 5,5 2 =s; R 0,0 4,3; EXT #$ 2 =e; S box(0,0,0 1,1,1) - sph(0,0,0 0.5) =x");
    ok(&mut d, "RO #e 0,0 30; RX #x 40");
    let vols: Vec<f64> = sel(&mut d, "#:S").iter().map(|&id| solid(&d, id).mesh().volume()).collect();
    ok(&mut d, "MI #:S 0,0 0,1");
    let copies = d.last_new.clone();
    assert_eq!(copies.len(), 5);
    for (k, id) in copies.iter().enumerate() {
        let v = solid(&d, *id).mesh().volume();
        assert!(v > 0.0 && close(v, vols[k], 1e-9), "mirrored #{id}: {v} vs {}", vols[k]);
    }
    assert_b3(solid(&d, copies[0]).bbox3(), [-10.0, 0.0, 0.0], [0.0, 20.0, 30.0]);
    // mirror in place (m), across a slanted line
    ok(&mut d, "MI #b 0,0 1,1 m");
    assert_b3(solid(&d, 1).mesh().bbox(), [0.0, 0.0, 0.0], [20.0, 10.0, 30.0]);
    assert_close(solid(&d, 1).mesh().volume(), 6000.0, 1e-9);
    // copies and arrays
    let mut d = doc(setup);
    assert_eq!(ok(&mut d, "CP #b 20,0 2"), "+2-3");
    assert_b3(solid(&d, 3).bbox3(), [40.0, 0.0, 0.0], [50.0, 20.0, 30.0]);
    ok(&mut d, "AR #1 2 2 50 50; PA #1 0,0 4");
    assert_eq!(d.len(), 3 + 3 + 3);
    assert!(d.ents().all(|e| matches!(e.shape, Shape::Solid(_))));
    // what has no meaning for a solid is refused
    bad(&mut d, "O #1 2");
    bad(&mut d, "TR #1 5,5");
    bad(&mut d, "X #1");
}

#[test]
fn edits_apply_to_dims() {
    let src = Shape::Dim { a: v2(0.0, 0.0), b: v2(100.0, 0.0), off: -10.0, h: 5.0 };
    let mut d = doc("DIM 0,0 100,0 -10 5 =d");
    ok(&mut d, "M #d 5,5");
    assert_eq!(d.get(1).unwrap().shape, Shape::Dim { a: v2(5.0, 5.0), b: v2(105.0, 5.0), off: -10.0, h: 5.0 });
    ok(&mut d, "U; RO #d 0,0 90");
    let Shape::Dim { a, b, off, h } = d.get(1).unwrap().shape else { panic!() };
    assert!(a.dist(v2(0.0, 0.0)) < 1e-12 && b.dist(v2(0.0, 100.0)) < 1e-9 && off == -10.0 && h == 5.0);
    ok(&mut d, "U; SC #d 0,0 2");
    assert_eq!(d.get(1).unwrap().shape, Shape::Dim { a: v2(0.0, 0.0), b: v2(200.0, 0.0), off: -20.0, h: 10.0 });
    if let Some(Shape::Text { s, .. }) = d.get(1).unwrap().shape.flat().unwrap().last() {
        assert_eq!(s, "200", "the label measures the new length");
    }
    ok(&mut d, "U");
    // mirror: the dimension lines land exactly where mirroring them would
    for (p1, p2) in [(v2(0.0, 0.0), v2(1.0, 0.0)), (v2(0.0, 0.0), v2(0.0, 1.0)), (v2(3.0, -2.0), v2(7.0, 5.0))] {
        let t = Affine::mirror(p1, p2);
        let want: Vec<(V2, V2)> = src.flat().unwrap()[..3].iter().map(line_of).map(|(a, b)| (t.apply(a), t.apply(b))).collect();
        let mut d = doc("DIM 0,0 100,0 -10 5 =d");
        ok(&mut d, &format!("MI #d {},{} {},{}", p1.x, p1.y, p2.x, p2.y));
        let got = d.get(2).unwrap().shape.flat().unwrap();
        for (w, g) in want.iter().zip(&got[..3]) {
            assert!(seg_eq(*w, line_of(g)), "mirror {p1:?} {p2:?}: {w:?} vs {g:?}");
        }
        assert!(matches!(got.last(), Some(Shape::Text { s, .. }) if s == "100"));
        assert_eq!(name_of(&d, 2), None);
    }
    // MI ... m across the x axis flips the side
    ok(&mut d, "MI #d 0,0 1,0 m");
    assert_eq!(d.get(1).unwrap().shape, Shape::Dim { a: v2(0.0, 0.0), b: v2(100.0, 0.0), off: 10.0, h: 5.0 });
    // copies, arrays
    assert_eq!(ok(&mut d, "CP #d 0,20 2"), "+2-3");
    assert_eq!(d.get(3).unwrap().shape, Shape::Dim { a: v2(0.0, 40.0), b: v2(100.0, 40.0), off: 10.0, h: 5.0 });
    bad(&mut d, "O #d 1");
    bad(&mut d, "TR #d 50,0");
}

#[test]
fn explode_dim_and_erase_by_name() {
    let mut d = doc("LA dims 2; CO 6; DIM 0,0 100,0 -10 5 =d; CO 0; LA 0; R 0,0 1,1 =r");
    let parts = d.get(1).unwrap().shape.flat().unwrap();
    let o = ok(&mut d, "X #d =part");
    assert_eq!(o, "-1 +3-8");
    assert!(d.get(1).is_none());
    let made: Vec<Shape> = (3..=8).map(|id| d.get(id).unwrap().shape.clone()).collect();
    assert_eq!(made, parts);
    for id in 3..=8 {
        let e = d.get(id).unwrap();
        assert_eq!((d.layers[e.layer].name.as_str(), e.color), ("dims", 6));
        assert_eq!(e.name.clone(), Some(format!("part.{}", id - 2)));
    }
    assert_eq!(sel(&mut d, "#:T"), vec![8]);
    ok(&mut d, "U");
    assert_eq!(sel(&mut d, "#d"), vec![1]);
    assert_eq!(d.len(), 2);
    // X of several kinds at once
    assert_eq!(ok(&mut d, "X #*"), "-1-2 +3-12");
    ok(&mut d, "U");
    // erase by name, glob and kind
    ok(&mut d, "E #d");
    assert_eq!(sel(&mut d, "#*"), vec![2]);
    ok(&mut d, "U; E #:DIM");
    assert_eq!(sel(&mut d, "#*"), vec![2]);
    ok(&mut d, "U; E #*");
    assert!(d.is_empty());
    ok(&mut d, "U");
    assert_eq!(d.len(), 2);
}

// ------------------------------------------------------- undo and files

#[test]
fn undo_redo_every_new_command() {
    let setup = "R 0,0 10,10 =r; C 20,20 3 =c; BOX 0,0 10,10 10 =a; CYL 10,5 3 10 -2 =b; DIM 0,0 10,0 -2 =d; BOX 30,0 40,10 5 =k";
    let cases = [
        "DIM 0,0 5,5 1 1 =nd", "AD #r", "AD #* 3 =ad", "BOX 0,0 1,1 1", "CYL 0,0 1 1 =cc", "SPH 0,0 1 2", "EXT #r 3", "EXT #r,c 2 0 one =pl",
        "S box(0,0,0 1,1,1) | rz(45) =s", "S #a + #k", "UN #a #b", "SUB #a #b", "IX #a #b", "UN #:S", "MZ #a 3", "RX #a 30", "RY #a 30 1,1",
        "N #r room", "N #r -", "N #* -", "X #d =p", "E #a", "E #:S", "M #:S 1,1", "RO #d 0,0 90", "SC #a 0,0 2", "MI #:DIM 0,0 0,1", "MI #a 0,0 1,0 m", "CP #a 1,1 3 =cp",
        "CO #a 3", "CL #:S solids", "NEW",
    ];
    for c in cases {
        let mut d = doc(setup);
        let before = (io::to_rcad(&d), d.ents().cloned().collect::<Vec<_>>());
        let o = cmd::run(&mut d, c);
        assert!(o.ok && o.changed, "{c}: {}", o.text);
        let after = (io::to_rcad(&d), d.ents().cloned().collect::<Vec<_>>());
        assert_ne!(after, before, "{c} changed nothing");
        ok(&mut d, "U");
        assert_eq!((io::to_rcad(&d), d.ents().cloned().collect::<Vec<_>>()), before, "undo of {c}");
        ok(&mut d, "REDO");
        assert_eq!((io::to_rcad(&d), d.ents().cloned().collect::<Vec<_>>()), after, "redo of {c}");
        // the undone step does not reuse ids
        ok(&mut d, "U; REDO; U");
        assert_eq!(io::to_rcad(&d), before.0);
    }
}

#[test]
fn rcad_round_trip_every_new_shape() {
    let mut d = doc(concat!(
        "LA \"3d parts\" 4; BOX 0,0 10,20 30 =b; CYL 1.5,2.5 0.75 3 -1 =c; SPH 1,2 3 4 =s; LA 0; ",
        "H 0,0 10,0 10,10 0,10 / 2,2 4,2 4,4; EXT #$ 3 1 =e; R 0,0 1,1; C 0.5,0.5 0.2; EXT #6,7 0.1 0 one; ",
        "S box(0,0,0 4,4,4) - cyl(2,2,-1 1 6) + sph(0,0,0 1) & box(-9,-9,-9 9,9,9) =x; S cyl(0,0,0 1 1 7) + sph(0,0,1 1 8); ",
        "S box(0,0,0 1,1,1) | rz(30 1,1) | rx(15) | ry(-20 0,0,1) | sc(1.5) | mv(1,2,3) =t; CO 5; DIM 0,0 1/3,2/3 0.1 0.05 =d; CO 0; AD #b; ",
        "BOX 50,0 60,10 10 =m; MI #m 0,0 0,1 m; RO #m 0,0 33; RX #m 10; SC #m 1,1 1.25; MZ #m -0.5"
    ));
    let text = io::to_rcad(&d);
    for want in [
        "LA \"3d parts\" 4",
        "S box(0,0,0 10,20,30) =b",
        "S cyl(1.5,2.5,-1 0.75 3) =c",
        "S sph(1,2,4 3) =s",
        "S ext(1 3 0,0 10,0 10,10 0,10 / 2,2 4,2 4,4) =e",
        "S cyl(0,0,0 1 1 7) + sph(0,0,1 1 8)",
        "DIM 0,0 0.3333333333333333,0.6666666666666666 0.1 0.05 =d",
    ] {
        assert!(text.lines().any(|l| l == want), "missing {want:?} in\n{text}");
    }
    assert!(text.lines().any(|l| l.starts_with("S ext(0 0.1 0,0 1,0 1,1 0,1 / ") && l.split(" / ").nth(1).unwrap().split(' ').count() == CYL_N as usize), "{text}");
    assert!(text.contains("CO 5\nDIM"), "{text}");
    let back = io::from_rcad(&text).unwrap();
    assert_eq!(io::to_rcad(&back), text);
    // exact: same shapes, bit for bit
    let shapes = |d: &Doc| d.ents().map(|e| (e.shape.clone(), e.name.clone(), e.layer, e.color)).collect::<Vec<_>>();
    assert_eq!(shapes(&back), shapes(&d));
    // meshes agree
    for id in sel(&mut d, "#:S") {
        let (m1, m2) = (solid(&d, id).mesh(), solid(&back, id).mesh());
        assert_eq!(m1.tris.len(), m2.tris.len());
        assert_eq!(m1.volume(), m2.volume());
    }
    // saving twice gives the same file
    let p = out_dir().join("shapes.rcad");
    io::save(&d, &p).unwrap();
    let (d2, _) = io::load(&p).unwrap();
    io::save(&d2, &p).unwrap();
    assert_eq!(std::fs::read_to_string(&p).unwrap(), text);
}

#[test]
fn stl_and_obj_export() {
    let mut d = doc("BOX 0,0 10,10 10 =plate; CYL 5,5 2 20 -5 =hole; SUB #plate #hole; SPH 30,0 3; LA hidden 1; BOX 50,0 51,1 1; LAOFF hidden; R 0,0 1,1");
    let dir = out_dir();
    let tris: usize = [1u32, 3].iter().map(|&id| solid(&d, id).mesh().tris.len()).sum();
    // binary STL: 80-byte header, triangle count, 50 bytes a triangle
    let p = dir.join("part.stl");
    assert!(io::save(&d, &p).unwrap().starts_with("saved"));
    let b = std::fs::read(&p).unwrap();
    assert!(b.starts_with(b"RustCAD"));
    let n = u32::from_le_bytes(b[80..84].try_into().unwrap()) as usize;
    assert_eq!(n, tris, "hidden layers are left out");
    assert_eq!(b.len(), 84 + 50 * n);
    let f = |o: usize| f32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as f64;
    let mut vol = 0.0;
    for k in 0..n {
        let o = 84 + 50 * k;
        let nl = (f(o).powi(2) + f(o + 4).powi(2) + f(o + 8).powi(2)).sqrt();
        assert!((nl - 1.0).abs() < 1e-4, "triangle {k}: normal length {nl}");
        let v = |i: usize| [f(o + 12 + 12 * i), f(o + 16 + 12 * i), f(o + 20 + 12 * i)];
        let (p0, p1, p2) = (v(0), v(1), v(2));
        vol += (p0[0] * (p1[1] * p2[2] - p1[2] * p2[1]) - p0[1] * (p1[0] * p2[2] - p1[2] * p2[0]) + p0[2] * (p1[0] * p2[1] - p1[1] * p2[0])) / 6.0;
    }
    let want = solid(&d, 1).mesh().volume() + solid(&d, 3).mesh().volume();
    assert!(close(vol, want, 1e-5), "STL volume {vol} vs {want}");
    // OBJ: one object per solid, named, with vertices and faces in range
    let p = dir.join("part.obj");
    io::save(&d, &p).unwrap();
    let t = std::fs::read_to_string(&p).unwrap();
    let objs: Vec<&str> = t.lines().filter_map(|l| l.strip_prefix("o ")).collect();
    assert_eq!(objs, ["plate", "s3"]);
    let nv = t.lines().filter(|l| l.starts_with("v ")).count();
    let faces: Vec<Vec<usize>> = t.lines().filter_map(|l| l.strip_prefix("f ")).map(|l| l.split(' ').map(|x| x.parse().unwrap()).collect()).collect();
    assert_eq!(faces.len(), tris);
    assert!(faces.iter().all(|f| f.len() == 3 && f.iter().all(|&i| (1..=nv).contains(&i))));
    assert!(nv < 3 * tris, "vertices are shared");
    // through the command language too
    let o = cmd::run(&mut d, &format!("EXPORT {}", dir.join("cmd.stl").display()));
    assert!(o.ok && !o.changed, "{}", o.text);
    assert_eq!(std::fs::read(dir.join("cmd.stl")).unwrap(), b);
    // nothing to export
    let e = io::save(&doc("R 0,0 1,1"), &dir.join("none.stl")).unwrap_err();
    assert!(e.contains("no visible solids"), "{e}");
    assert!(!dir.join("none.stl").exists());
}

#[test]
fn help_documents_working_commands() {
    let dir = out_dir();
    let f = |n: &str| dir.join(n).display().to_string();
    // every form HELP shows, in order, on one drawing
    let script = [
        "L 0,0 10,0 10,10", "PL 0,0 5,0 5,5 c =pp", "PL 0,0 5,0", "C 0,0 5", "C 0,0 3,4", "A 0,0 5 0 90", "A3 0,0 5,5 10,0", "R 20,20 30,30", "PG 0,0 5 6", "PG 0,0 5 6 30",
        "T 0,0 2 \"hi\"", "T 0,0 2 \"hi\" 45", "H 0,0 10,0 10,10 / 2,2 4,2 4,4", "DIM 0,0 10,0", "DIM 0,0 10,0 2", "DIM 0,0 10,0 2 1", "AD #*", "AD #* 3",
        "L @1,1 @0,5", "L 0,0 5<30 @2<90", "C @ 1", "C 0,0 (1+2)*pi/3",
        "BOX 0,0 10,10 5 =bx", "BOX 0,0 10,10 5 2", "CYL 0,0 2 5", "CYL 0,0 2 5 1", "SPH 0,0 2", "SPH 0,0 2 3", "R 0,0 4,4 =pr", "EXT #pr 5", "EXT #pr 5 1", "EXT #pr 5 1 one", "EXT #pr 5 1 each",
        "S box(0,0,0 1,1,1) + cyl(0,0,0 1 2) & sph(0,0,0 2)", "S ext(0 1 0,0 1,0 1,1 / 0.2,0.2 0.4,0.2 0.4,0.4)", "S (box(0,0,0 2,2,2) - sph(1,1,1 1)) | mv(1,1,1) | rz(30) | rz(30 1,1) | rx(10) | ry(10) | rx(5 1,1,1) | sc(2)",
        "S #bx - cyl(5,5,-1 1 9) =sx", "BOX 0,0 3,3 3 =u1", "BOX 1,1 4,4 3 =u2", "UN #u1 #u2", "BOX 1,1 2,2 9 -1 =t1", "SUB #u1 #t1", "BOX 0,0 2,2 2 =i1", "IX #u1 #i1",
        "MZ #u1 5", "RX #u1 30", "RX #u1 30 1,2", "RY #u1 30", "RY #u1 30 1,2",
        "M #1 1,0", "M #1 0,0 1,1", "CP #1 1,0", "CP #1 0,0 1,1", "CP #1 1,0 3", "RO #1 0,0 45", "SC #1 0,0 2", "MI #1 0,0 0,1", "MI #1 0,0 0,1 m", "E #$",
        "O #pp 1", "O #pp 1 100,100", "L 50,0 50,10", "L 45,5 55,5", "TR #$ 54,5", "X #pp", "AR #4 2 2 5 5", "PA #4 0,0 4", "PA #4 0,0 4 180", "CL #4 other",
        "L 0,0 10,0 =fa", "L 0,0 0,10 =fb", "F #fa #fb 1", "F #fa #fb 0 9,0 0,9", "PL 0,0 5,0 5,5 =f1", "F #f1 1", "PL 0,0 5,0 5,5 =f2", "F #f2 1 5,0",
        "CH #fa #fb 1", "CH #fa #fb 1 2", "CH #fa #fb 1 9,0 0,9", "CH #fa #fb 0.5 1 9,0 0,9", "PL 0,0 5,0 5,5 =c1", "CH #c1 1", "CH #c1 0.5 0.5", "CH #c1 0.2 4.5,0", "CH #c1 0.1 0.2 0,0",
        "L 60,0 70,0 =ex", "L 80,-1 80,1", "EX #ex 69,0",
        "LA", "LA walls", "LA walls 3", "LAOFF walls", "LAON walls", "CO 3", "CO 0", "CO #4 3", "CO #4 0",
        "LS", "LS #4", "BB", "BB #4", "INFO", "D 0,0 3,4", "AREA #4", "AREA #bx", "ID 1,1", "INT #*",
        "LS #1", "LS #1-7", "LS #1,5,4", "LS #*", "LS #$", "LS #@other", "LS #bx", "LS #u*", "LS #:S", "N #4 named", "N #named -", "C 0,0 1 =nm",
        "U", "U 2", "REDO", "REDO 2",
    ];
    let mut d = Doc::new();
    for s in script {
        let o = cmd::run(&mut d, s);
        assert!(o.ok, "HELP form fails: {s}: {}", o.text);
    }
    let files = [
        format!("SAVE {}", f("h.rcad")), "SAVE".to_string(), format!("EXPORT {}", f("h.dxf")), format!("EXPORT {}", f("h.svg")), format!("EXPORT {}", f("h.stl")),
        format!("EXPORT {}", f("h.obj")), format!("IMPORT {}", f("h.dxf")), format!("OPEN {}", f("h.rcad")), "NEW".into(), "HELP".into(),
    ];
    for s in &files {
        let o = cmd::run(&mut d, s);
        assert!(o.ok, "HELP form fails: {s}: {}", o.text);
    }
    // each command word HELP names is one the language knows
    let words = [
        "L", "PL", "C", "A", "A3", "R", "PG", "T", "H", "DIM", "AD", "BOX", "CYL", "SPH", "EXT", "S", "UN", "SUB", "IX", "MZ", "RX", "RY", "M", "CP", "RO", "SC", "MI", "E", "O", "TR", "X",
        "AR", "PA", "CL", "LA", "LAON", "LAOFF", "CO", "LS", "BB", "INFO", "D", "AREA", "ID", "INT", "U", "REDO", "NEW", "OPEN", "SAVE", "EXPORT", "IMPORT", "N", "F", "CH", "EX",
    ];
    for w in words {
        assert!(cmd::HELP.contains(&format!("{w} ")) || cmd::HELP.contains(&format!("{w}\n")) || cmd::HELP.contains(&format!("| {w}")), "HELP misses {w}");
        let o = cmd::run_ro(&mut d, w);
        assert!(!o.text.contains("unknown command"), "{w}: {}", o.text);
    }
}

#[test]
fn big_outline_extrudes_quickly() {
    // the fill scanline is n log n: a 100000-sided outline is no problem
    let t = std::time::Instant::now();
    let mut d = doc("PG 0,0 5 100000 =p; EXT #p 2 =e");
    let a = d.get(1).unwrap().shape.area().unwrap();
    assert_close(rustcad_core::geom::hatch_area(&[match &d.get(1).unwrap().shape {
        Shape::Poly { pts, .. } => pts.clone(),
        _ => unreachable!(),
    }]), a, 1e-9);
    assert_close(vol(&mut d, "#e"), a * 2.0, 1e-4);
    assert_close(mvol(&mut d, "#e"), a * 2.0, 1e-9);
    assert!(t.elapsed().as_secs_f64() < 20.0, "took {:?}", t.elapsed());
}

#[test]
fn import_keeps_free_names_and_reports_ids() {
    let dir = out_dir();
    let src = dir.join("import_names.rcad");
    let mut other = Doc::new();
    ok(&mut other, "BOX 0,0 5,5 5 =theirs; C 1,1 1 =dot");
    std::fs::write(&src, io::to_rcad(&other)).unwrap();
    let mut d = Doc::new();
    ok(&mut d, "R 0,0 10,10 =dot");
    let r = ok(&mut d, &format!("IMPORT {}", src.display()));
    assert!(r.starts_with("+2-3"), "{r}");
    assert_eq!(name_of(&d, 2).as_deref(), Some("theirs"));
    // "dot" is taken here, so the imported circle stays unnamed
    assert_eq!(name_of(&d, 3), None);
    assert_eq!(name_of(&d, 1).as_deref(), Some("dot"));
    // one undo step takes the whole import back
    ok(&mut d, "U");
    assert_eq!(d.len(), 1);
}

#[test]
fn undo_and_redo_with_nothing_to_do_are_errors() {
    let mut d = Doc::new();
    assert!(!cmd::run(&mut d, "U").ok);
    assert!(!cmd::run(&mut d, "REDO").ok);
    ok(&mut d, "C 0,0 1");
    assert_eq!(ok(&mut d, "U 5"), "undo 1");
    assert_eq!(ok(&mut d, "REDO 5"), "redo 1");
}

#[test]
fn dim_bbox_includes_the_measured_points() {
    let d = doc("DIM 0,0 100,0 10 3");
    let bb = d.ents().next().unwrap().shape.bbox();
    assert!(bb.min.y <= 0.0 && bb.min.x <= 0.0 && bb.max.x >= 100.0, "{bb:?}");
}

#[test]
fn self_crossing_fill_with_many_edges_has_the_even_odd_area() {
    // a 401-point star polygon {401/200}: every edge crosses many others
    let n = 401;
    let pts: Vec<V2> = (0..n).map(|k| {
        let a = (k * 200 % n) as f64 / n as f64 * std::f64::consts::TAU;
        v2(50.0 * a.cos(), 50.0 * a.sin())
    }).collect();
    let loops = vec![pts.clone()];
    let area = rustcad_core::geom::hatch_area(&loops);
    // brute force: even-odd sampling on a fine grid
    let (g, mut inside) = (600, 0usize);
    for i in 0..g {
        for j in 0..g {
            let p = v2(-50.0 + 100.0 * (i as f64 + 0.5) / g as f64, -50.0 + 100.0 * (j as f64 + 0.5) / g as f64);
            if rustcad_core::geom::point_in_poly(p, &pts) {
                inside += 1;
            }
        }
    }
    let sampled = 10_000.0 * inside as f64 / (g * g) as f64;
    assert!((area - sampled).abs() < 0.02 * sampled, "sweep {area} vs sampled {sampled}");
}

#[test]
fn saved_files_have_no_redundant_layer_lines() {
    let t = io::to_rcad(&doc("C 0,0 1"));
    assert_eq!(t, "// rcad 1\nLA 0 7\nC 0,0 1\n");
    let mut d = doc("LA walls 3; L 0,0 1,0; LA 0; C 0,0 1");
    let t = io::to_rcad(&d);
    let back = io::from_rcad(&t).unwrap();
    assert_eq!(io::to_rcad(&back), t);
    assert_eq!(back.layers[back.cur].name, "0");
    ok(&mut d, "LA walls");
    let back = io::from_rcad(&io::to_rcad(&d)).unwrap();
    assert_eq!(back.layers[back.cur].name, "walls");
}

#[test]
fn solid_expressions_accept_accented_names() {
    let mut d = Doc::new();
    ok(&mut d, "BOX 0,0 1,1 1 =écrou; S #écrou | mv(5,0,0) =copie");
    assert_eq!(d.len(), 2);
}

// ------------------------------------------------- review regressions

#[test]
fn bb_reports_the_z_range_of_solids() {
    let mut d = doc("BOX 0,0 10,10 5 =a");
    assert_eq!(ok(&mut d, "BB #a"), "0,0 10,10 w=10 h=10 z=0..5 d=5");
    assert!(ok(&mut d, "INFO").ends_with(" bb=0,0 10,10 z=0..5"));
    // after a turn about y the pin lies along x, centred on z=0
    ok(&mut d, "CYL 0,0 5 20 =pin; RY #pin 90");
    assert_eq!(ok(&mut d, "BB #pin"), "0,-5 20,5 w=20 h=10 z=-5..5 d=10");
    // a boss on a plate: the top is at 35
    ok(&mut d, "BOX 0,0 120,80 10 =plate; CYL 60,40 15 25 10 =boss; UN #plate #boss");
    assert!(ok(&mut d, "BB #plate").ends_with(" z=0..35 d=35"));
    // the real extent, not the envelope of the parts: the cut-off top is gone
    ok(&mut d, "BOX 200,0 210,10 10 =p; BOX 199,-1 211,11 6 5 =cut; SUB #p #cut");
    assert!(ok(&mut d, "BB #p").ends_with(" z=0..5 d=5"));
    // 2D only: no z
    let mut d = doc("R 0,0 4,2");
    assert_eq!(ok(&mut d, "BB"), "0,0 4,2 w=4 h=2");
    assert!(!ok(&mut d, "INFO").contains("z="));
}

#[test]
fn extrude_makes_nested_outlines_holes() {
    let plate = 100.0 * 60.0 - 2.0 * ngon_area(3.0, CYL_N);
    let mut d = doc("R 0,0 100,60; C 10,10 3; C 90,10 3");
    assert_eq!(ok(&mut d, "EXT #* 10 =p"), "+4");
    assert_close(mvol(&mut d, "#p"), plate * 10.0, 1e-9);
    // separate pegs on request; everything in one even-odd profile with `one`
    assert_eq!(ok(&mut d, "EXT #1-3 10 each"), "+5-7");
    assert_eq!(ok(&mut d, "EXT #1-3 10 one =q"), "+8");
    assert_close(mvol(&mut d, "#q"), plate * 10.0, 1e-9);
    // disjoint outlines stay separate solids; an island in a hole is a solid again
    let mut d = doc("R 0,0 10,10; R 20,0 30,10; R 100,0 200,100 =frame; R 110,10 190,90; R 140,40 160,60 =island; C 50,50 5 =lone");
    assert_eq!(ok(&mut d, "EXT #* 2"), "+7-11");
    let vols: Vec<f64> = (7..=11).map(|id| solid(&d, id).mesh().volume()).collect();
    assert_close(vols[0], 200.0, 1e-9);
    assert_close(vols[1], 200.0, 1e-9);
    assert_close(vols[2], (100.0 * 100.0 - 80.0 * 80.0) * 2.0, 1e-9);
    assert_close(vols[3], 400.0 * 2.0, 1e-9);
    // a circle on its own is still an exact cylinder primitive
    assert!(matches!(solid(&d, 11), Solid::Cyl { .. }));
    // a fill with its own hole, inside a bigger outline: even-odd all the way
    let mut d = doc("R -10,-10 20,20; H 0,0 10,0 10,10 0,10 / 2,2 4,2 4,4 2,4");
    assert_eq!(ok(&mut d, "EXT #* 1"), "+3");
    assert_close(mvol(&mut d, "#3"), 900.0 - 100.0 + 4.0, 1e-9);
    // partly overlapping outlines are not nested (and the reply says so)
    let mut d = doc("R 0,0 10,10; R 5,5 15,15");
    assert_eq!(ok(&mut d, "EXT #* 1"), "+3-4 (#2 crosses #1: separate solids, not holes)");
}

#[test]
fn copy_commands_cap_the_total_and_do_not_overflow() {
    let mut d = doc("C 0,0 1");
    for s in ["AR #1 4294967296 4294967296 1 1", "AR #1 1e20 1e20 1 1", "AR #1 4611686018427387904 4 1 1", "AR #1 0 5 1 1", "AR #1 -3 5 1 1", "AR #1 1 1 5 5", "PA #1 0,0 1"] {
        let e = bad(&mut d, s);
        assert!(e.contains("array") || e.contains("n must"), "{s}: {e}");
    }
    ok(&mut d, "CP #1 3,0 999");
    let t = std::time::Instant::now();
    for s in ["AR #* 100 1000 0 3", "PA #* 0,0 100000", "CP #* 1,0 1001"] {
        assert!(bad(&mut d, s).contains("1000000 objects"), "{s}");
    }
    assert!(t.elapsed().as_secs_f64() < 5.0, "the checks come before any copying");
    // within the limits they work
    assert_eq!(ok(&mut d, "AR #1 2 2 50 50"), "+1001-1003");
}

#[test]
fn many_names_are_quick() {
    // naming used to scan every object per name
    let t = std::time::Instant::now();
    let mut d = doc("C 0,0 1; CP #1 1,0 40000 =k");
    assert_eq!(sel(&mut d, "#k.40000"), vec![40001]);
    let text = io::to_rcad(&d);
    let back = io::from_rcad(&text).unwrap();
    assert_eq!(back.id_by_name("K.39999"), Some(40000));
    assert!(t.elapsed().as_secs_f64() < 20.0, "took {:?}", t.elapsed());
}

#[test]
fn names_follow_undo_redo_and_failed_statements() {
    let mut d = doc("C 0,0 1 =a; C 5,0 1 =b");
    ok(&mut d, "N #a -; N #b a; N #1 b");
    assert_eq!((d.id_by_name("a"), d.id_by_name("B")), (Some(2), Some(1)));
    ok(&mut d, "U 3");
    assert_eq!((d.id_by_name("a"), d.id_by_name("b")), (Some(1), Some(2)));
    ok(&mut d, "REDO 3");
    assert_eq!((d.id_by_name("a"), d.id_by_name("b")), (Some(2), Some(1)));
    // a failing statement and a failed transaction take their names back
    bad(&mut d, "C 9,9 1 =a");
    assert!(!cmd::run_tx(&mut d, "C 1,1 1 =t; N #a z; E #nope", false).ok);
    assert_eq!((d.id_by_name("t"), d.id_by_name("z"), d.id_by_name("a")), (None, None, Some(2)));
    ok(&mut d, "E #a; C 3,3 1 =a");
    assert_eq!(d.id_by_name("a"), Some(3));
    ok(&mut d, "U 2");
    assert_eq!(d.id_by_name("a"), Some(2));
}

#[test]
fn selection_only_commands_take_several_selections() {
    let mut d = doc("L 0,0 10,10; L 0,10 10,0");
    assert_eq!(ok(&mut d, "INT #1 #2"), ok(&mut d, "INT #1,2"));
    assert_eq!(ok(&mut d, "INT #1 #2"), "5,5");
    let mut d = doc("C 0,0 1; C 100,100 1");
    assert_eq!(ok(&mut d, "BB #1 #2"), "-1,-1 101,101 w=102 h=102");
    assert_eq!(ok(&mut d, "LS #1 #2"), ok(&mut d, "LS #1,2"));
    assert!(ok(&mut d, "AREA #1 #2").contains("total="));
    // CL: the last argument is the layer
    assert_eq!(ok(&mut d, "CL #1 #2 walls"), "~1-2");
    assert_eq!(sel(&mut d, "#@walls"), vec![1, 2]);
    let e = bad(&mut d, "CL #1 #2");
    assert!(e.contains("selection, not a layer"), "{e}");
    // a layer really called #2 is quoted
    ok(&mut d, "CL #1 \"#2\"");
    assert!(d.layer_idx("#2").is_some());
    assert_eq!(ok(&mut d, "E #1 #2"), "-1-2");
    assert!(d.is_empty());
    bad(&mut d, "LS #1 junk");
}

#[test]
fn deep_numbers_are_errors_not_crashes() {
    for s in ["(".repeat(100_000) + "1" + &")".repeat(100_000), "-".repeat(1_000_000) + "1", "+".repeat(300_000) + "1", "-(".repeat(100_000) + "1"] {
        assert!(cmd::num(&s).is_err());
        let mut d = Doc::new();
        let o = cmd::run(&mut d, &format!("C 0,0 {s}"));
        assert!(!o.ok && o.text.len() < 1000, "the reply quotes the input cut short");
        let o = cmd::run(&mut d, &format!("S box(0,0,0 1,1,{s})"));
        assert!(!o.ok);
    }
    // ordinary nesting still works
    assert_eq!(cmd::num(&("(".repeat(50) + "2" + &")".repeat(50) + "*--3")).unwrap(), 6.0);
}

#[test]
fn help_documents_the_easy_traps() {
    // | binds to one term; IMPORT reads drawings too; OPEN is not in MCP
    assert!(cmd::HELP.contains("(a - b) | mv(..)"));
    assert!(cmd::HELP.contains("IMPORT f.rcad|.dxf"));
    assert!(cmd::HELP.contains("OPEN f (not MCP)"));
    assert!(cmd::HELP.contains("[each|one]"));
    let mut d = doc("S box(0,0,0 10,10,10) - cyl(5,5,-1 2 12) | mv(100,0,0) =a; S (box(0,0,0 10,10,10) - cyl(5,5,-1 2 12)) | mv(100,0,0) =b");
    assert!(ok(&mut d, "BB #b").starts_with("100,0 110,10"));
    assert!(vol(&mut d, "#b") < 900.0);
    assert!(bad(&mut d, "IMPORT").contains("file.rcad|file.dxf"));
}

#[test]
fn dimension_text_does_not_grow_with_the_offset() {
    let d = doc("BOX 0,0 120,80 10 =plate; CYL 60,40 15 25 10 =boss; UN #plate #boss; AD #plate; DIM 10,10 110,10 -8; DIM 45,40 75,40 50");
    let hs: Vec<f64> = d.ents().filter_map(|e| if let Shape::Dim { h, .. } = e.shape { Some(h) } else { None }).collect();
    assert_eq!(hs.len(), 4);
    assert!(hs.iter().all(|&h| h == 120.0 / 36.0), "{hs:?}");
    // the first dimension of a drawing: drawing size / 36
    let d = doc("R 0,0 72,10; DIM 0,0 36,0 50");
    let Shape::Dim { h, .. } = d.get(2).unwrap().shape else { panic!() };
    assert_eq!(h, 2.0);
}

#[test]
fn points_with_z_say_points_are_2d() {
    let mut d = doc("BOX 0,0 10,10 5 =a");
    for s in ["CYL 0,0,0 5 10", "M #a 0,0,5", "BOX 0,0,0 120,80,10", "L 0,0,0 10,10"] {
        let e = bad(&mut d, s);
        assert!(e.contains("points are 2D") && e.contains("MZ"), "{s}: {e}");
    }
}

#[test]
fn mirror_takes_m_or_move_and_rejects_anything_else() {
    for m in ["m", "M", "move", "m=move"] {
        let mut d = doc("R 0,0 10,10");
        assert_eq!(ok(&mut d, &format!("MI #1 20,0 20,1 {m}")), "~1");
        assert_eq!(d.len(), 1);
    }
    let mut d = doc("R 0,0 10,10");
    assert!(bad(&mut d, "MI #1 20,0 20,1 bogus").contains("bogus"));
    bad(&mut d, "MI #1 20,0 20,1 m x");
    assert_eq!(ok(&mut d, "MI #1 20,0 20,1"), "+2");
}

#[test]
fn a_failed_statement_keeps_the_last_created() {
    let mut d = doc("C 0,0 1 =a; R 0,0 5,5; R 20,0 25,5");
    bad(&mut d, "C 9,9 1 =a");
    assert_eq!(ok(&mut d, "M #$ 1,0"), "~3");
    bad(&mut d, "CP #1 1e16,0");
    assert_eq!(ok(&mut d, "LS #$"), "#3 PL 21,0 26,0 26,5 21,5 c");
    // an empty array is refused, and #$ is still there
    bad(&mut d, "AR #1 1 1 5 5");
    assert_eq!(sel(&mut d, "#$"), vec![3]);
}

#[test]
fn area_totals_keep_areas_and_volumes_apart() {
    let mut d = doc("R 0,0 10,10; BOX 0,0 10,10 5; BOX 20,0 30,10 1");
    let t = ok(&mut d, "AREA #*");
    assert!(t.ends_with("\ntotal a=100 vol=600"), "{t}");
    assert!(ok(&mut d, "AREA #2,3").ends_with("\ntotal=600"));
}

#[test]
fn layer_selector_takes_a_quoted_name() {
    let mut d = doc("LA \"my walls\"; C 0,0 1; LA \"a;b\"; C 5,5 1; LA 0");
    let ls = ok(&mut d, "LS #1");
    assert_eq!(ls, "#1 C 0,0 1 @\"my walls\"");
    // the selector is written the way LS prints the layer
    assert_eq!(sel(&mut d, "#@\"my walls\""), vec![1]);
    assert_eq!(ok(&mut d, "E #@\"a;b\""), "-2");
    assert!(bad(&mut d, "LS #@\"my").contains("unterminated"));
}

#[test]
fn small_unit_booleans_are_not_empty() {
    let mut d = doc("S box(0,0,0 0.0001,0.0001,0.0001); S cyl(0.00005,0.00005,-0.00001 0.00002 0.00012)");
    assert_eq!(ok(&mut d, "SUB #1 #2"), "~1 -2");
    let v = vol(&mut d, "#1");
    assert!(v > 8e-13 && v < 9e-13, "{v}");
    ok(&mut d, "S box(0,0,0 0.0001,0.0001,0.0001); S box(0,0,0 0.00001,0.00001,0.00001)");
    assert_eq!(ok(&mut d, "IX #3 #4"), "~3 -4");
    assert!((vol(&mut d, "#3") - 1e-15).abs() < 1e-19);
    // but nothing is still nothing
    let mut d = doc("BOX 0,0 1,1 1 =a; BOX 5,5 6,6 1 =b; BOX 0,0 1,1 1 =c; BOX -1,-1 2,2 3 -1 =big");
    bad(&mut d, "IX #a #b");
    bad(&mut d, "SUB #c #big");
}

#[test]
fn empty_import_says_so() {
    let p = out_dir().join("empty_import.rcad");
    std::fs::write(&p, "// rcad 1\nLA 0 7\n").unwrap();
    let mut d = doc("C 0,0 1");
    assert_eq!(ok(&mut d, &format!("IMPORT {}", p.display())), "nothing imported");
}

#[test]
fn inward_offset_larger_than_the_shape_is_refused() {
    let mut d = doc("R 0,0 10,10");
    bad(&mut d, "O #1 -6");
    bad(&mut d, "O #1 -5");
    ok(&mut d, "O #1 -4.9");
    assert_close(field(&ok(&mut d, "AREA #2"), "a="), 0.04, 1e-9);
    let mut d = doc("PL 0,0 10,0 5,8 c");
    bad(&mut d, "O #1 -4");
    ok(&mut d, "O #1 2");
}

// ------------------------------------------------ second review round

/// Lengths of the dimensions in a drawing, in order.
fn dim_lens(d: &Doc) -> Vec<f64> {
    d.ents().filter_map(|e| if let Shape::Dim { a, b, .. } = e.shape { Some(a.dist(b)) } else { None }).collect()
}

#[test]
fn autodim_measures_the_geometry_not_labels_or_dims() {
    let mut d = doc("R 0,0 10,8; T 1,9 0.3 \"TITLE\"; AD #*");
    assert_eq!(dim_lens(&d), vec![10.0, 8.0]);
    // again, with the first dimensions selected too: the same sizes
    ok(&mut d, "AD #*");
    assert_eq!(dim_lens(&d), vec![10.0, 8.0, 10.0, 8.0]);
    // a solid by its real extent
    let d = doc("BOX 0,0 120,80 10 =p; BOX -1,-1 30,81 12 -1 =cut; SUB #p #cut; T 0,90 5 \"P\"; AD #*");
    assert_eq!(dim_lens(&d), vec![90.0, 80.0]);
    // with nothing else selected, a dimension is measured itself
    let d = doc("DIM 0,0 10,0 0 1; AD #1");
    assert!(dim_lens(&d)[1] >= 10.0);
}

#[test]
fn list_replies_stay_short() {
    // a plate with 400 drilled holes: the holes are cyl() cuts, not 48-point loops
    let mut d = doc("R 0,0 210,210 =o; C 10,10 3 =h; AR #h 20 20 10 10 =h; EXT #* 3 =plate");
    let full = ok(&mut d, "LS! #plate");
    assert!(full.len() < 20_000 && full.contains(" - cyl(10,10,0 3 3)"), "{}", full.len());
    let cut = ok(&mut d, "LS #plate");
    assert!(cut.len() < 400 && cut.contains("more chars; LS! #402 for all)") && cut.ends_with(" =plate"), "{cut}");
    assert_close(vol(&mut d, "#plate"), 3.0 * (210.0 * 210.0 - 400.0 * ngon_area(3.0, CYL_N)), 1e-6);
    // many objects: at most 500 lines, then where the rest are
    let mut d = doc("C 0,0 1; CP #1 2,0 599");
    let t = ok(&mut d, "LS");
    assert_eq!(t.lines().count(), 501);
    assert!(t.ends_with("\n... (100 more: LS #501-600)"), "{}", t.lines().last().unwrap());
    assert_eq!(ok(&mut d, "LS!").lines().count(), 600);
    // long lines: about 30 KB at most
    let mut d = doc(&format!("T 0,0 1 \"{}\"; CP #1 0,2 99", "x".repeat(500)));
    let t = ok(&mut d, "LS");
    assert!(t.len() < 31_000 && t.contains("more: LS #"), "{}", t.len());
    // intersections: at most 500 points
    let mut d = doc("L 0,0 0,40; CP #1 1,0 29; L -1,0.5 40,0.5; CP #31 0,1 29");
    let t = ok(&mut d, "INT #*");
    assert!(t.ends_with(" ... (400 more; select fewer)"), "{}", &t[t.len() - 60..]);
}

#[test]
fn offset_toward_a_point_never_takes_the_other_side() {
    // the side picked can't be offset that far: an error, not the outside
    for (s, o) in [
        ("R 0,0 10,10", "O #1 6 5,5"),
        ("C 0,0 3", "O #1 5 0,0"),
        ("A 0,0 3 0 90", "O #1 5 0.5,0.5"),
        ("PL 0,0 10,0 10,10", "O #1 20 5,3"),
        ("PG 0,0 10 64", "O #1 11 0,0"),
    ] {
        let mut d = doc(s);
        let e = bad(&mut d, o);
        assert!(e.contains("can't be offset") && e.contains("toward"), "{s}; {o}: {e}");
    }
    // inward past a short edge: the inside outline or an error, never the outside
    let mut d = doc("PL 0,0 10,0 10,9.5 9.5,10 0,10 c");
    let o = cmd::run(&mut d, "O #1 1 5,5");
    if o.ok {
        let bb = ok(&mut d, "BB #2");
        assert!(bb.starts_with("1,1 9,9"), "{bb}");
    } else {
        assert!(o.text.contains("toward 5,5"), "{}", o.text);
    }
    // the side that works, either winding
    let mut d = doc("R 0,0 10,10");
    ok(&mut d, "O #1 6 20,20; O #1 2 5,5");
    assert_eq!(ok(&mut d, "LS #2,3"), "#2 PL -6,-6 16,-6 16,16 -6,16 c\n#3 PL 2,2 8,2 8,8 2,8 c");
    let mut d = doc("PL 0,0 0,10 10,10 10,0 c; O #1 2 5,5; O #1 2 -5,5");
    assert!(ok(&mut d, "BB #2").starts_with("2,2 8,8"));
    assert!(ok(&mut d, "BB #3").starts_with("-2,-2 12,12"));
    let mut d = doc("C 0,0 3; O #1 5 10,0; L 0,0 10,0; O #3 1 5,3; O #3 1 5,-3; PL 0,0 10,0 10,10; O #6 1 5,-3");
    assert_eq!(ok(&mut d, "LS #2,4,5,7"), "#2 C 0,0 8\n#4 L 0,1 10,1\n#5 L 0,-1 10,-1\n#7 PL 0,-1 11,-1 11,10");
}

#[test]
fn extrude_never_makes_a_crossing_outline_a_hole() {
    // a bar across the slot of a U plate: two solids, and the reply says why
    let mut d = doc("PL 0,0 10,0 10,10 7,10 7,3 3,3 3,10 0,10 c; R 1,6 9,8");
    let t = ok(&mut d, "EXT #* 1");
    assert!(t.starts_with("+3-4") && t.contains("#2 crosses #1"), "{t}");
    assert_close(vol(&mut d, "#3"), 72.0, 1e-9);
    assert_close(vol(&mut d, "#4"), 16.0, 1e-9);
    // a many-pointed outline poking out at a single point (not one of every few)
    let mut pts: Vec<String> = (0..130).map(|i| {
        let a = i as f64 / 130.0 * std::f64::consts::TAU;
        format!("{},{}", 5.0 + 3.0 * a.cos(), 5.0 + 3.0 * a.sin())
    }).collect();
    pts[1] = "5,12".into();
    let mut d = doc(&format!("R 0,0 10,10; PL {} c", pts.join(" ")));
    assert!(ok(&mut d, "EXT #* 1").starts_with("+3-4"));
    assert_close(vol(&mut d, "#3"), 100.0, 1e-9);
}

#[test]
fn extrude_holes_add_up_however_they_overlap() {
    // a doubled hole is still one hole, and the reply says the copy was skipped
    let mut d = doc("R 0,0 10,10; C 5,5 3; C 5,5 3");
    let t = ok(&mut d, "EXT #* 1");
    assert_eq!(t, "+4 (#3 repeat other outlines: skipped)");
    assert_close(vol(&mut d, "#4"), 100.0 - ngon_area(3.0, CYL_N), 1e-6);
    // overlapping drills make one slot, not a lens of solid between them
    let mut d = doc("R 0,0 10,10; C 4,5 2; C 6,5 2; EXT #* 10");
    let lens = 2.0 * 4.0 * (0.5f64).acos() - 0.5 * 2.0 * 12f64.sqrt();
    let union = 2.0 * std::f64::consts::PI * 4.0 - lens;
    assert_close(vol(&mut d, "#4"), 10.0 * (100.0 - union), 2e-3);
    // a smaller drill crossing a bigger one: still both holes
    let mut d = doc("R 0,0 10,10; C 4,5 2; C 5.5,5 1.5; EXT #* 1");
    assert!(vol(&mut d, "#4") > 84.7 && vol(&mut d, "#4") < 84.9);
    // an island inside a hole is solid again
    let mut d = doc("R 0,0 20,20; C 10,10 5; C 10,10 2; EXT #* 1");
    assert_eq!(sel(&mut d, "#:S"), vec![4, 5]);
    assert_close(mvol(&mut d, "#:S"), 400.0 - ngon_area(5.0, CYL_N) + ngon_area(2.0, CYL_N), 1e-9);
}

#[test]
fn extrude_nests_in_any_outer_loop_of_a_fill() {
    // a circle in the fill's smaller square is a hole there
    let mut d = doc("H 0,0 10,0 10,10 0,10 / 20,0 25,0 25,5 20,5; C 22.5,2.5 1; EXT #* 1");
    assert_eq!(sel(&mut d, "#:S"), vec![3]);
    assert_close(vol(&mut d, "#3"), 125.0 - ngon_area(1.0, CYL_N), 1e-6);
    // one in the fill's own hole is not cut from the fill: it is solid
    let mut d = doc("H 0,0 10,0 10,10 0,10 / 2,2 8,2 8,8 2,8; C 5,5 1; EXT #* 1");
    assert_eq!(sel(&mut d, "#:S"), vec![3, 4]);
    assert_close(mvol(&mut d, "#:S"), 64.0 + ngon_area(1.0, CYL_N), 1e-9);
}

#[test]
fn subtracting_a_tool_that_misses_says_so() {
    let mut d = doc("BOX 0,0 100,50 5 =p; CYL 500,500 5 10 =far; CYL 50,25 5 10 20 =high; CYL 10,10 2 10 -1 =hit");
    assert_eq!(ok(&mut d, "SUB #p #far,high,hit"), "~1 -2-4 (#2-3 misses #1: nothing removed)");
    assert_eq!(ok(&mut d, "LS #p"), "#1 S box(0,0,0 100,50,5) - cyl(10,10,-1 2 10) =p");
    // a tool that only touches a face removes nothing either
    let mut d = doc("BOX 0,0 10,10 5; BOX 10,0 20,10 5; BOX 2,2 4,4 9");
    assert_eq!(ok(&mut d, "SUB #1 #2,3"), "~1 -2-3 (#2 misses #1: nothing removed)");
}

#[test]
fn extrude_with_two_selections_says_how_to_combine_them() {
    let mut d = doc("R 0,0 10,8 =o; O #o -0.2 =i");
    assert!(bad(&mut d, "EXT #o #i 2.7").contains("combine several as #a,b"));
    assert!(bad(&mut d, "M #o #i 1,0").contains("combine several as #a,b"));
    assert_eq!(ok(&mut d, "EXT #o,i 2.7"), "+3");
}

#[test]
fn arrays_refuse_copies_stacked_on_the_original() {
    let mut d = doc("C 10,0 1 =c");
    for s in ["PA #c 0,0 4 720", "PA #c 0,0 3 -540", "PA #c 0,0 3 0", "AR #c 3 2 5 0", "AR #c 2 1 0 5"] {
        bad(&mut d, s);
    }
    assert_eq!(ok(&mut d, "PA #c 0,0 4 360; PA #c 0,0 3 -180; AR #c 3 1 5 0"), "+2-4\n+5-6\n+7-8");
}

#[test]
fn info_gives_the_extent_bb_gives() {
    for s in ["BOX 0,0 10,10 10; BOX -1,-1 11,11 5 5; SUB #1 #2", "BOX 0,0 10,10 10; BOX 5,-1 11,11 12 -1; SUB #1 #2"] {
        let mut d = doc(s);
        let bb = ok(&mut d, "BB");
        let info = ok(&mut d, "INFO");
        let (xy, z) = (bb.split(" w=").next().unwrap(), bb.split(" z=").nth(1).unwrap().split(' ').next().unwrap());
        assert!(info.contains(&format!("bb={xy}")) && info.ends_with(&format!(" z={z}")), "{bb} / {info}");
    }
}

#[test]
fn area_totals_lengths_too() {
    let mut d = doc("L 0,0 10,0; L 0,0 0,5; C 0,0 1");
    assert!(ok(&mut d, "AREA #1 #2").ends_with("\ntotal=15"));
    assert!(ok(&mut d, "AREA #1 #3").ends_with("\ntotal a=3.1416 len=10"));
}

#[test]
fn a_typed_open_leaves_the_drawing_saved() {
    let p = out_dir().join("open_clean.rcad");
    let mut d = doc(&format!("C 0,0 5; SAVE {}", p.display()));
    ok(&mut d, "NEW; L 0,0 1,1");
    ok(&mut d, &format!("OPEN {}", p.display()));
    assert!(!d.is_dirty());
    assert_eq!(d.len(), 1);
}

#[test]
fn import_with_a_name_renames_whatever_the_file_called_them() {
    let p = out_dir().join("imp_names.rcad");
    std::fs::write(&p, "C 0,0 1\nC 1,0 1 =x.1\nC 2,0 1 =keep\n").unwrap();
    let mut d = Doc::new();
    ok(&mut d, &format!("IMPORT {} =x", p.display()));
    assert_eq!((1..=3).map(|i| name_of(&d, i).unwrap()).collect::<Vec<_>>(), ["x.1", "x.2", "x.3"]);
    // a name held outside the import still blocks it
    let mut d = doc("L 0,0 1,1 =x.2");
    bad(&mut d, &format!("IMPORT {} =x", p.display()));
}

#[test]
fn wide_id_ranges_cost_nothing() {
    let mut d = doc("C 0,0 1; C 1,0 1; C 2,0 1; E #2");
    let t = std::time::Instant::now();
    assert_eq!(sel(&mut d, "#4294967295-1,1-4294967295"), vec![1, 3]);
    assert_eq!(ok(&mut d, "E #1-4294967295,1-4294967295,1-4294967295"), "-1,3");
    assert!(t.elapsed().as_secs_f64() < 1.0, "{:?}", t.elapsed());
}

#[test]
fn a_polyline_of_one_point_is_refused_but_old_files_still_load() {
    let mut d = Doc::new();
    assert!(bad(&mut d, "PL 0,0 0,0").contains("zero-length"));
    bad(&mut d, "PL 1,1 1,1 1,1 c");
    let p = out_dir().join("one_point_pl.rcad");
    std::fs::write(&p, "PL 0,0 0,0\nL 0,0 1,0\n").unwrap();
    let (mut d, _) = io::load(&p).unwrap();
    assert_eq!(d.len(), 2);
    // exploding it leaves nothing: no empty "+" in the reply
    assert_eq!(ok(&mut d, "X #1"), "-1");
}

#[test]
fn help_shows_every_transform_ls_prints() {
    assert!(cmd::HELP.contains("sc(f [x,y,z]) xf("));
    let mut d = doc("S cyl(0,0,0 5 10 7) =c; MI #c 1,0 1,1 m");
    assert!(ok(&mut d, "LS #c").contains("| xf("));
}

#[test]
fn a_round_plate_with_very_many_holes_still_extrudes() {
    // past CIRCLE_CUTS the holes of a disc are loops of its profile, not one cut each
    let mut d = doc("C 0,0 750; C -500,-500 1; AR #2 101 101 10 10");
    assert_eq!(ok(&mut d, "EXT #* 1"), "+10203");
    assert_close(vol(&mut d, "#10203"), ngon_area(750.0, CYL_N) - 10201.0 * ngon_area(1.0, CYL_N), 1e-9);
    // a few stay exact cyl() cuts of the cyl() plate
    let mut d = doc("C 0,0 50; C -20,0 1; AR #2 3 1 20 0; EXT #* 2");
    assert!(ok(&mut d, "LS #$").starts_with("#5 S cyl(0,0,0 50 2) - cyl(-20,0,0 1 2)"));
    assert_close(vol(&mut d, "#5"), 2.0 * (ngon_area(50.0, CYL_N) - 3.0 * ngon_area(1.0, CYL_N)), 1e-9);
    // more overlapping holes than a solid may have terms: the rest are loops too
    let mut d = doc("R -600,-600 600,600; C -500,-500 1; AR #2 101 101 1.5 1.5");
    assert_eq!(ok(&mut d, "EXT #* 1"), "+10203");
}

#[test]
fn extrude_says_when_an_outline_crosses_out_of_another() {
    // a drill on the edge sticks out of the plate's box; a bar meets the slot's sides at its corners
    for s in ["R 0,0 10,10; C 10,5 2", "PL 0,0 10,0 10,10 7,10 7,3 3,3 3,10 0,10 c; PL 1,5 3,5 5,5 5,6 3,6 1,6 c"] {
        let mut d = doc(s);
        assert_eq!(ok(&mut d, "EXT #* 1"), "+3-4 (#2 crosses #1: separate solids, not holes)", "{s}");
    }
    // two the same size overlap just the same; an island crossing a bar in its hole too
    for (s, want) in [
        ("R 0,0 10,10; R 5,5 15,15", "+3-4 (#2 crosses #1: separate solids, not holes)"),
        ("C 0,0 10; C 10,0 10", "+3-4 (#2 crosses #1: separate solids, not holes)"),
        ("R 0,0 10,10; R 2,2 8,8; R 3,3 7,7; R 2,4 8,6", "+5-7 (#4 crosses #3: separate solids, not holes)"),
        // one outline drawn from another corner, or with a vertex mid-edge: not a repeat, but no hole either
        ("R 0,0 10,10; PL 10,10 0,10 0,0 10,0 c", "+3-4 (#2 crosses #1: separate solids, not holes)"),
        ("R 0,0 10,10; PL 0,0 10,0 10,10 0,10 0,5 c", "+3-4 (#2 crosses #1: separate solids, not holes)"),
        // a circle out of a bigger one by 0.002, between the points both are drawn with
        ("C 26.8828,81.2418 7.331241; C 29.3955,79.5599 4.309378", "+3-4 (#2 crosses #1: separate solids, not holes)"),
        ("C 0,0 5; PG 0,0 5.001 100", "+3-4 (#2 crosses #1: separate solids, not holes)"),
    ] {
        let mut d = doc(s);
        assert_eq!(ok(&mut d, "EXT #* 1"), want, "{s}");
    }
    // touching from outside (an edge, a point) or from inside: no note
    for (s, want) in [
        ("C 0,0 10; C 20,0 10", "+3-4"),
        ("C 0,0 10; C 5,0 5", "+3"),
        ("R 0,0 10,10; R 2,2 8,8; R 3,3 7,7; R 3,3 5,5", "+5-6"),
        ("R 0,0 10,10; R 10,2 15,8", "+3-4"),
        ("R 0,0 10,10; C 12,5 2", "+3-4"),
        ("R 0,0 10,10; PL 10,5 13,2 13,8 c", "+3-4"),
        ("R 0,0 10,10; R 0,2 5,8", "+3"),
        ("R 0,0 10,10; C 5,5 5", "+3"),
        ("R 0,0 10,10; PL 5,0 10,5 5,10 0,5 c", "+3"),
        ("R 0,0 10,10; R 2,2 8,8", "+3"),
        ("PL 0,0 10,0 10,10 7,10 7,3 3,3 3,10 0,10 c; R 4,5 6,9", "+3-4"),
        // corners on the circle itself (not on the points it is drawn with): a hole in the exact cyl
        ("C 0,0 5; R -3,-4 3,4", "+3"),
        ("C 1000,1000 5; R 997,996 1003,1004", "+3"),
        ("C 0,0 5; PG 0,0 5 100", "+3"),
    ] {
        let mut d = doc(s);
        assert_eq!(ok(&mut d, "EXT #* 1"), want, "{s}");
    }
}

#[test]
fn the_ls_hint_names_only_the_rest_of_the_selection() {
    // circles and lines interleaved: the rest of #:C is every other id
    let mut d = doc("C 0,0 1; L 0,0 1,1; CP #1,2 2,0 599");
    let t = ok(&mut d, "LS #:C");
    let last = t.lines().last().unwrap();
    assert!(last.len() < 260, "{last}");
    let (head, rest) = last.split_once(": LS ").unwrap();
    assert!(head.starts_with("... (100 more; the next "), "{last}");
    let n: usize = head["... (100 more; the next ".len()..].parse().unwrap();
    let ids = sel(&mut d, rest.trim_end_matches(')'));
    assert_eq!(ids.len(), n);
    assert_eq!(ids, (0..n as u32).map(|k| 1001 + 2 * k).collect::<Vec<_>>());
    // a rest that is short to name is named in full
    let mut d = doc("C 0,0 1; CP #1 2,0 599");
    let t = ok(&mut d, "LS #1-500,510-520,530-540");
    assert!(t.ends_with("\n... (22 more: LS #510-520,530-540)"), "{}", t.lines().last().unwrap());
}

#[test]
fn a_selection_where_a_number_goes_hints_at_combining_only_after_a_selection() {
    let mut d = doc("C 0,0 1 =c");
    for (s, want) in [("C 0,0 #1", "a number"), ("L 0,0 #c", "a point"), ("C #1 2", "a point"), ("PL 0,0 1,1 #1", "a point")] {
        let e = bad(&mut d, s);
        assert!(e.contains(&format!("is a selection where {want} goes")) && !e.contains("combine"), "{s}: {e}");
    }
    assert!(bad(&mut d, "M #c #c 1,0").contains("combine several as #a,b"));
    assert!(bad(&mut d, "EXT #c #c 1").contains("combine several as #a,b"));
    // a stray selection in a count, factor, height or later point is no second selection
    for s in ["CP #c 1,0 #c", "SC #c 0,0 #c", "EXT #c 1 #c", "M #c 1,0 #c", "M #c @#c", "RO #c 0,0 #c"] {
        let e = bad(&mut d, s);
        assert!(!e.contains("combine"), "{s}: {e}");
    }
}

#[test]
fn many_crossing_outlines_keep_extrude_quick_and_its_reply_short() {
    let limit = if cfg!(debug_assertions) { 60.0 } else { 5.0 };
    // five chained overlapping circles: three pairs named, then "and others"
    let mut d = doc("C 0,0 10; C 5,0 10.1; C 10,0 10.2; C 15,0 10.3; C 20,0 10.4");
    assert_eq!(ok(&mut d, "EXT #* 1"), "+6-10 (#1 crosses #2, #1 crosses #3, #1 crosses #4 and others: separate solids, not holes)");
    // 10000 circles that all overlap, each a little bigger than the last: too many to check
    let s: Vec<String> = (0..10_000).map(|i| format!("C {},0 {}", i as f64 * 0.01, 100.0 + i as f64 * 0.001)).collect();
    let mut d = doc(&s.join("; "));
    let t = std::time::Instant::now();
    assert_eq!(ok(&mut d, "EXT #* 1"), "+10001-20000");
    assert!(t.elapsed().as_secs_f64() < limit, "took {:?}", t.elapsed());
    // a grid of overlapping holes, all of them solids
    let mut d = doc("C 0,0 6; C 5,0 6.1; AR #1,2 50 100 10 10");
    let t = std::time::Instant::now();
    assert_eq!(ok(&mut d, "EXT #* 1"), "+10001-20000");
    assert!(t.elapsed().as_secs_f64() < limit, "took {:?}", t.elapsed());
    // thin strips side by side whose boxes all overlap but which never cross: no note
    let s: Vec<String> = (0..3000).map(|i| format!("PL {i},0 {},3000 {}.5,3000 {i}.5,0 c", i + 3000, i + 3000)).collect();
    let mut d = doc(&s.join("; "));
    let t = std::time::Instant::now();
    assert_eq!(ok(&mut d, "EXT #* 1"), "+3001-6000");
    assert!(t.elapsed().as_secs_f64() < limit, "took {:?}", t.elapsed());
    // 70 such strips with a pair of crossing squares after them: the note is still there
    let s: Vec<String> = (0..70).map(|i| format!("PL {},0 {},100 {},100 {},0 c", i as f64 * 0.1, i as f64 * 0.1 + 50.0, i as f64 * 0.1 + 50.05, i as f64 * 0.1 + 0.05)).collect();
    let mut d = doc(&format!("{}; R 60,40 70,50; R 65,45 75,55", s.join("; ")));
    assert_eq!(ok(&mut d, "EXT #* 1"), "+73-144 (#72 crosses #71: separate solids, not holes)");
}

#[test]
fn the_crossing_note_does_not_depend_on_where_the_shapes_sit() {
    // two crossing circles left or right of 64 strips whose boxes all overlap
    let strips: Vec<String> = (0..64).map(|i| format!("PL {i},0 {},3000 {}.5,3000 {i}.5,0 c", i + 3000, i + 3000)).collect();
    for x in [-100.0, 1e6] {
        let mut d = doc(&format!("{}; C {x},0 5; C {x},3 5", strips.join("; ")));
        assert_eq!(ok(&mut d, "EXT #* 1"), "+67-132 (#66 crosses #65: separate solids, not holes)", "{x}");
    }
    // the same pair beside a field of 2500 slots: one reply either side
    let field: Vec<String> = (0..2500).map(|k| {
        let (x, y) = ((k / 50) as f64 * 3.0, (k % 50) as f64 * 6.5);
        format!("PL {x},{y} {},{} {},{} {},{} c", x + 5.0, y + 5.0, x + 5.8, y + 4.2, x + 0.8, y - 0.8)
    }).collect();
    let replies: Vec<String> = [-50.0, 500.0]
        .iter()
        .map(|x| {
            let mut d = doc(&format!("{}; C {x},0 5; C {x},3 5", field.join("; ")));
            ok(&mut d, "EXT #* 1")
        })
        .collect();
    assert_eq!(replies[0], replies[1]);
    assert!(replies[0].starts_with("+2503-5004"), "{}", replies[0]);
}

#[test]
fn shapes_in_each_others_boxes_but_not_inside_keep_extrude_quick() {
    let limit = if cfg!(debug_assertions) { 60.0 } else { 5.0 };
    // nested L brackets, slotted square bands and diagonal strips: every box holds the smaller ones
    let chev: Vec<String> = (0..3000).map(|i| format!("PL {i},{i} 4000,{i} 4000,{i}.5 {i}.5,{i}.5 {i}.5,4000 {i},4000 c")).collect();
    let bands: Vec<String> = (0..3000)
        .map(|i| {
            let (a, b) = (10 + 2 * i, 11 + 2 * i);
            format!("PL -{b},-{b} {b},-{b} {b},{b} 0.5,{b} 0.5,{a} {a},{a} {a},-{a} -{a},-{a} -{a},{a} -0.5,{a} -0.5,{b} -{b},{b} c")
        })
        .collect();
    let diag: Vec<String> = (0..3000).map(|i| format!("PL {},{i} {},{} {}.5,{} {}.5,{i} c", 3 * i, 12010 - i, 12010 - 3 * i, 12010 - i, 12010 - 3 * i, 3 * i)).collect();
    for s in [chev, bands, diag] {
        let mut d = doc(&s.join("; "));
        let t = std::time::Instant::now();
        assert_eq!(ok(&mut d, "EXT #* 1"), "+3001-6000");
        assert!(t.elapsed().as_secs_f64() < limit, "took {:?}", t.elapsed());
    }
}

/// A closed polyline through these points.
fn pl(pts: &[(f64, f64)]) -> String {
    let p: Vec<String> = pts.iter().map(|(x, y)| format!("{x:.6},{y:.6}")).collect();
    format!("PL {} c", p.join(" "))
}

#[test]
fn the_crossing_note_does_not_depend_on_layout_or_order() {
    // two crossing circles, then 290 strips of 40 edges side by side or stacked so that all their boxes overlap
    let strips = |stack: bool| -> Vec<String> {
        (0..290)
            .map(|k| {
                let (x0, y0) = if stack { (0.0, k as f64 * 0.5) } else { (k as f64 * 300.0, 0.0) };
                let mut p: Vec<(f64, f64)> = (0..20).map(|i| (x0 + i as f64 * 10.0, y0 + i as f64 * 10.0)).collect();
                let back: Vec<(f64, f64)> = p.iter().rev().map(|&(x, y)| (x, y + 0.2)).collect();
                p.extend(back);
                pl(&p)
            })
            .collect()
    };
    for stack in [false, true] {
        let mut d = doc(&format!("C -50,0 5; C -44,0 5; {}", strips(stack).join("; ")));
        assert_eq!(ok(&mut d, "EXT #* 1"), "+293-584 (#2 crosses #1: separate solids, not holes)", "{stack}");
    }
    // a chain of six crossing circles drawn left to right, or mirrored: the same pairs are named
    for dir in [1.0, -1.0] {
        let s: Vec<String> = (0..6).map(|i| format!("C {},0 5", dir * i as f64 * 8.0)).collect();
        let mut d = doc(&s.join("; "));
        assert_eq!(ok(&mut d, "EXT #* 1"), "+7-12 (#2 crosses #1, #3 crosses #2, #4 crosses #3 and others: separate solids, not holes)", "{dir}");
    }
}

#[test]
fn long_edges_and_spiky_outlines_keep_extrude_quick() {
    let limit = if cfg!(debug_assertions) { 60.0 } else { 5.0 };
    let timed = |s: &str, want: &str| {
        let mut d = doc(s);
        let t = std::time::Instant::now();
        assert_eq!(ok(&mut d, "EXT #* 1"), want);
        assert!(t.elapsed().as_secs_f64() < limit, "{want}: took {:?}", t.elapsed());
    };
    // a thin comb of 4990 long diagonal teeth, and in its box (not touching it) one of 7490
    // long level teeth, or a plate with as many notches holding the comb as a hole
    let mut comb = vec![(-5.0, 1.0)];
    for k in 0..4990 {
        let c = 1.0 + k as f64 * 0.01;
        comb.extend([(0.0, c), (1000.0, 1000.0 + c), (1000.0, 1000.005 + c), (0.0, c + 0.005)]);
    }
    comb.push((-5.0, 1.0 + 4989.0 * 0.01 + 0.005));
    let teeth = |right: f64| -> Vec<(f64, f64)> {
        let pitch = 900.0 / 7490.0;
        (0..7490)
            .flat_map(|k| {
                let (yb, yt) = (k as f64 * pitch, k as f64 * pitch + pitch * 0.6);
                [(right, yb), (yt + 5.0, yb), (yt + 5.0, yt), (right, yt)]
            })
            .collect()
    };
    let mut level = vec![(1010.0, 0.0)];
    level.extend(teeth(1000.0));
    level.push((1010.0, 899.95));
    timed(&format!("{}; {}", pl(&comb), pl(&level)), "+3-4");
    let mut plate = vec![(-20.0, -20.0), (1020.0, -20.0)];
    plate.extend(teeth(1020.0));
    plate.extend([(1020.0, 1200.0), (-20.0, 1200.0)]);
    timed(&format!("{}; {}", pl(&plate), pl(&comb)), "+3");
    // 1000 nested 16-gons around 20 outlines of 4000 points whose last few spike out of them all
    let ngon = |r: f64, n: usize, c: (f64, f64)| -> Vec<(f64, f64)> { (0..n).map(|i| (c.0 + r * (i as f64 * std::f64::consts::TAU / n as f64).cos(), c.1 + r * (i as f64 * std::f64::consts::TAU / n as f64).sin())).collect() };
    let mut s: Vec<String> = (0..1000).map(|k| pl(&ngon(100.0 - k as f64 * 0.01, 16, (0.0, 0.0)))).collect();
    for m in 0..20 {
        let mut p = ngon(80.0 - m as f64 * 0.25, 4000, (0.0, 0.0));
        for (i, q) in p.iter_mut().enumerate().take(3998).skip(3972) {
            *q = (81.3 + (i % 2) as f64 * 0.01, 81.3);
        }
        s.push(pl(&p));
    }
    timed(&s.join("; "), "+1021-1540");
    // 3000 triangles on one hypotenuse, and 4 sawtooth outlines of 10000 points that touch it
    // at every 157th point and are otherwise just outside it
    let mut s: Vec<String> = (0..3000).map(|k| pl(&[(1.0, 0.0), (0.0, 1.0), (-1.0 - k as f64 * 0.01, -1.0 - k as f64 * 0.013)])).collect();
    for m in 0..4 {
        let (t0, t1) = (0.05 + 0.22 * m as f64, 0.25 + 0.22 * m as f64);
        let mut p: Vec<(f64, f64)> = (0..9999)
            .map(|i| {
                let t = t0 + (t1 - t0) * i as f64 / 9998.0;
                let h = if i % 157 == 0 { 0.0 } else { 0.002 * (1 + i % 3) as f64 };
                (t + h, 1.0 - t + h)
            })
            .collect();
        p.push(((t0 + t1) / 2.0 + 0.3, 1.0 - (t0 + t1) / 2.0 + 0.3));
        s.push(pl(&p));
    }
    timed(&s.join("; "), "+3005-4508");
    // a comb of 10000 slanted teeth, with 299 32-gons in the empty corner of its box,
    // or with 2000 tiny 16-gons inside its teeth
    let mut comb = Vec::new();
    for i in 0..10_000 {
        let x = i as f64 * 0.01;
        comb.extend([(x, 0.0), (x + 50.0, 100.0), (x + 50.005, 100.0), (x + 0.005, 0.0)]);
    }
    comb.extend([(100.0, 0.0), (100.0, -1.0), (0.0, -1.0)]);
    let corner: Vec<String> = (0..1600)
        .map(|k| (0.8 + 0.75 * (k / 40) as f64, 70.0 + 0.75 * (k % 40) as f64))
        .filter(|&(x, y)| x + 0.4 < (y - 0.4) / 2.0 && y < 99.5)
        .take(299)
        .map(|c| pl(&ngon(0.3, 32, c)))
        .collect();
    timed(&format!("{}; {}", pl(&comb), corner.join("; ")), "+301-600");
    let inside: Vec<String> = (0..2000).map(|i| pl(&ngon(0.001, 16, ((i * 5) as f64 * 0.01 + 25.0025, 50.0)))).collect();
    timed(&format!("{}; {}", pl(&comb), inside.join("; ")), "+2002");
}

#[test]
fn outlines_running_close_along_each_other_keep_extrude_quick() {
    let limit = if cfg!(debug_assertions) { 60.0 } else { 5.0 };
    let timed = |s: &str, want: &str| {
        let mut d = doc(s);
        let t = std::time::Instant::now();
        assert_eq!(ok(&mut d, "EXT #* 1"), want);
        assert!(t.elapsed().as_secs_f64() < limit, "{want}: took {:?}", t.elapsed());
    };
    // n points zigzagging across x = 0..100 between y = 0 and 100, raised by dy
    let zig = |n: usize, dy: f64| -> Vec<(f64, f64)> { (0..n).map(|i| (i as f64 * 100.0 / n as f64, dy + if i % 2 == 1 { 100.0 } else { 0.0 })).collect() };
    let strip = |n: usize, dy: f64, th: f64| -> String {
        let mut p = zig(n, dy);
        p.extend(zig(n, dy + th).into_iter().rev());
        pl(&p)
    };
    // 300 thin strips of 166 long edges stacked 0.01 apart: each runs close along all the others
    let s: Vec<String> = (0..300).map(|k| strip(83, k as f64 * 0.01, 0.004)).collect();
    timed(&s.join("; "), "+301-600");
    // a crossing pair listed after 298 of them is still named
    timed(&format!("{}; R 200,0 210,10; R 205,5 215,15", s[..298].join("; ")), "+301-600 (#300 crosses #299: separate solids, not holes)");
    // two such strips of 20000 edges; a band of 20000 edges holding one as a hole
    timed(&format!("{}; {}", strip(10_000, 0.0, 0.004), strip(10_000, 0.02, 0.004)), "+3-4");
    let mut band = zig(10_000, -0.01);
    band.extend(zig(10_000, 0.014).into_iter().rev());
    timed(&format!("{}; {}", pl(&band), strip(10_000, 0.0, 0.004)), "+3");
}

#[test]
fn a_crossing_outline_is_never_a_hole_however_far_the_plate_reaches() {
    // a plate with a serrated left side and a notch at the top, with or without two long
    // arms; a 100-gon inside it but for one vertex poking into the notch
    let plate = |far: f64| -> Vec<(f64, f64)> {
        let mut p = vec![(0.0, 0.0), (10.0, 0.0)];
        if far > 0.0 {
            p.extend([(far, 0.0), (far, 1.0), (10.0, 1.0)]);
        }
        p.extend([(10.0, 10.0), (7.0, 10.0), (7.0, 8.5), (6.0, 8.5), (6.0, 10.0)]);
        if far > 0.0 {
            p.extend([(5.0, 10.0), (5.0, far), (4.0, far), (4.0, 10.0)]);
        }
        p.push((0.0, 10.0));
        p.extend((0..200).map(|i| (if i % 2 == 0 { 0.01 } else { 0.0 }, 10.0 - 10.0 * (i as f64 + 0.5) / 200.0)));
        p
    };
    let blob = |m: usize| -> Vec<(f64, f64)> {
        let a0 = std::f64::consts::PI / 3.0 - std::f64::consts::TAU * (m - 3) as f64 / m as f64;
        let mut p: Vec<(f64, f64)> = (0..m).map(|i| (5.0 + 3.0 * (a0 + std::f64::consts::TAU * i as f64 / m as f64).cos(), 5.0 + 3.0 * (a0 + std::f64::consts::TAU * i as f64 / m as f64).sin())).collect();
        p[m - 3] = (6.5, 9.0);
        p
    };
    for far in [0.0, 500.0, 1000.0, 1e6] {
        for m in [80, 100, 128] {
            let mut d = doc(&format!("{}; {}", pl(&plate(far)), pl(&blob(m))));
            assert_eq!(ok(&mut d, "EXT #* 1"), "+3-4 (#2 crosses #1: separate solids, not holes)", "far {far}, {m}-gon");
        }
    }
}

#[test]
fn a_hole_on_a_slightly_tilted_edge_still_touches_it() {
    // edges within rounding of each other's line touch, however slightly tilted
    for s in [
        "PL 0,-0.00000000005 10,0.00000000005 10,10 0,10 c; R 3,0 7,1",
        "PL 0,-0.0000000005 10,0.0000000005 10,10 0,10 c; R 3,0 7,1",
        "PL 0,-0.000000001 10,0.000000001 10,10 0,10 c; R 3,0 7,1",
        "PL 0,0 10,0 10,10 0,10 c; PL 3,-0.0000000002 7,0.0000000002 7,1 3,1 c",
        "PL 0,0 5,0.0000000001 10,0 10,10 0,10 c; R 3,0 7,1",
        "PL 0,0 10,0 10,10 0,10 c; R 3,0 7,1",
    ] {
        let mut d = doc(s);
        assert_eq!(ok(&mut d, "EXT #* 1"), "+3", "{s}");
        assert_close(vol(&mut d, "#3"), 96.0, 1e-6);
    }
    // a staircase whose vertices carry 1e-13 of noise, with squares touching its steps
    // from inside (holes) and outside (solids of their own)
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut jit = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        ((seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5) * 2e-13
    };
    let heights = [8.0, 20.0, 20.0, 33.0, 12.0, 40.0, 40.0, 25.0];
    let mut stair = vec![(0.0, heights[0])];
    for (i, w) in heights.windows(2).enumerate() {
        if w[0] != w[1] {
            stair.extend([((i + 1) as f64 * 8.0, w[0]), ((i + 1) as f64 * 8.0, w[1])]);
        }
    }
    stair.push((64.0, heights[7]));
    stair.extend((0..=64).map(|k| (64.0 - k as f64, 0.0)));
    let noisy: Vec<(f64, f64)> = stair.iter().map(|&(x, y)| (x + jit(), y + jit())).collect();
    let fmt = |p: &[(f64, f64)]| format!("PL {} c", p.iter().map(|(x, y)| format!("{x:?},{y:?}")).collect::<Vec<_>>().join(" "));
    let mut s = vec![fmt(&noisy)];
    for (i, &h) in heights.iter().enumerate() {
        let x = i as f64 * 8.0 + 2.0;
        s.push(format!("R {x},{} {},{h}", h - 3.0, x + 3.0));
        s.push(format!("R {x},{h} {},{}", x + 3.0, h + 2.0));
    }
    let mut d = doc(&s.join("; "));
    assert_eq!(ok(&mut d, "EXT #* 1"), "+18-26");
}

#[test]
fn the_repeat_note_stays_short() {
    // a plate with 40 holes each drawn twice: the note names a few and says there are others
    let mut s = vec!["R 0,0 200,10".to_string()];
    for k in 0..40 {
        let x = k as f64 * 5.0 + 1.0;
        s.push(format!("R {x},2 {},4", x + 2.0));
        s.push(format!("R {x},2 {},4", x + 2.0));
    }
    let mut d = doc(&s.join("; "));
    assert_eq!(ok(&mut d, "EXT #* 1"), "+82 (#3,5,7 and others repeat other outlines: skipped)");
    assert_close(vol(&mut d, "#82"), 2000.0 - 40.0 * 4.0, 1e-9);
    // a few repeats are all named
    let mut d = doc("R 0,0 10,10; R 2,2 4,4; R 2,2 4,4; R 5,5 6,6; R 5,5 6,6");
    assert_eq!(ok(&mut d, "EXT #* 1"), "+6 (#3,5 repeat other outlines: skipped)");
}

#[test]
fn a_dense_patch_in_a_huge_outline_keeps_extrude_quick() {
    let limit = if cfg!(debug_assertions) { 60.0 } else { 5.0 };
    let timed = |s: &str, want: &str| {
        let mut d = doc(s);
        let t = std::time::Instant::now();
        assert_eq!(ok(&mut d, "EXT #* 1"), want);
        assert!(t.elapsed().as_secs_f64() < limit, "{want}: took {:?}", t.elapsed());
    };
    let ngon = |r: f64, n: usize, c: (f64, f64)| -> Vec<(f64, f64)> { (0..n).map(|i| (c.0 + r * (i as f64 * std::f64::consts::TAU / n as f64).cos(), c.1 + r * (i as f64 * std::f64::consts::TAU / n as f64).sin())).collect() };
    // a 1e6 plate with 10000 teeth 0.02 apart in one corner, and 3000 tiny holes just above them
    let mut plate = vec![(0.0, 0.0)];
    for i in 0..10_000 {
        let x = i as f64 * 0.02;
        plate.extend([(x + 0.005, 0.0), (x + 0.005, 10.0), (x + 0.015, 10.0), (x + 0.015, 0.0)]);
    }
    plate.extend([(1e6, 0.0), (1e6, 1e6), (0.0, 1e6)]);
    let holes: Vec<String> = (0..3000).map(|k| pl(&ngon(0.004, 4, (1.0 + (k % 100) as f64 * 1.98, 20.0 + (k / 100) as f64 * 2.3)))).collect();
    timed(&format!("{}; {}", pl(&plate), holes.join("; ")), "+3002");
    // a 10x10 plate with 5000 teeth down one side and two arms reaching 1e6 away, holding
    // 3600 20-gons
    let mut plate = vec![(0.0, 0.0), (10.0, 0.0), (1e6, 0.0), (1e6, 1.0), (10.0, 1.0), (10.0, 10.0), (5.0, 10.0), (5.0, 1e6), (4.0, 1e6), (4.0, 10.0), (0.0, 10.0)];
    plate.extend((0..5000).map(|i| (if i % 2 == 0 { 0.01 } else { 0.0 }, 10.0 - 10.0 * (i as f64 + 0.5) / 5000.0)));
    let holes: Vec<String> = (0..3600).map(|k| pl(&ngon(4.0 / 60.0, 20, (0.5 + 9.0 * ((k / 60) as f64 + 0.5) / 60.0, 0.5 + 9.0 * ((k % 60) as f64 + 0.5) / 60.0)))).collect();
    timed(&format!("{}; {}", pl(&plate), holes.join("; ")), "+3602");
}

#[test]
fn touching_outlines_far_from_the_origin_still_touch() {
    // a triangle with a vertex on a rotated square's edge 1e8 from the origin, its
    // edge leaving that vertex at half a degree: rounding puts the vertex 2e-9 outside
    let mut d = doc("PL -100000000.0,30000000.0 -99999923.51578127,30000064.421768725 -99999987.93755,30000140.905987453 -100000064.42176872,30000076.484218728 c; PL -99999970.54669221,30000024.808178917 -99999947.79469189,30000044.36416219 -99999962.29514784,30000038.29565516 c");
    assert_eq!(ok(&mut d, "EXT #* 1"), "+3");
    // a 0.1 square 5e6 out and a 10 square 1e8 out, each with a notch hole on an
    // edge: touching there is within the rounding of the coordinates, not of the size
    let mut d = doc("PL 5000000.0,4000000.0 4999999.909464979,4000000.0424665743 4999999.866998404,3999999.9519315534 4999999.957533426,3999999.909464979 c; PL 4999999.981892996,4000000.008493315 4999999.963785992,4000000.01698663 4999999.951046019,3999999.989826123 4999999.969153023,3999999.9813328087 c");
    assert_eq!(ok(&mut d, "EXT #* 1"), "+3");
    let mut d = doc("PL 100000000.0,-100000000.0 100000009.55336489,-99999997.04479793 100000006.59816283,-99999987.49143304 99999997.04479793,-99999990.44663511 c; PL 100000001.91067298,-99999999.40895958 100000003.82134596,-99999998.81791918 100000002.93478534,-99999995.9519097 100000001.02411236,-99999996.54295012 c");
    assert_eq!(ok(&mut d, "EXT #* 1"), "+3");
    // two squares sharing an edge there are two solids side by side, not crossing
    let mut d = doc("PL 100000000.0,-100000000.0 100000009.55336489,-99999997.04479793 100000006.59816283,-99999987.49143304 99999997.04479793,-99999990.44663511 c; PL 100000009.55336489,-99999997.04479793 100000019.10672978,-99999994.08959587 100000016.15152772,-99999984.53623098 100000006.59816283,-99999987.49143304 c");
    assert_eq!(ok(&mut d, "EXT #* 1"), "+3-4");
    // a rotated outline 1e7 out with 20 triangles on its edges, 11 of them holes
    let mut d = doc(&["PL -9999959.734515188,3000055.373333717 -10000040.057974957,3000051.087488808 -10000056.898009518,2999995.8054568595 -10000026.593607876,2999953.5541613353 -9999956.220170757,2999964.190854768 c",
        "PL -10000043.76636646,3000038.913676644 -10000045.043604234,3000031.556477959 -10000043.081887793,3000034.832034798 c",
        "PL -10000051.780850772,3000012.6039338615 -10000053.168595746,3000005.351923699 -10000051.34729363,3000008.6344907177 c",
        "PL -10000022.329468362,2999954.1986707784 -10000012.50111485,2999956.0989638623 -10000017.507228378,2999955.757080287 c",
        "PL -9999957.995451938,3000010.25194585 -9999957.129198004,3000012.64261453 -9999957.698403938,3000014.977957883 c",
        "PL -10000049.216554563,3000021.0219394406 -10000050.923940172,3000013.3620014857 -10000049.21099854,3000016.9302257434 c",
        "PL -10000047.223432992,3000027.564907631 -10000047.714764182,3000024.671088573 -10000046.933519233,3000025.954849706 c",
        "PL -9999970.746242113,3000054.78577743 -9999982.599802418,3000058.055398762 -9999994.038134117,3000053.5429843897 c",
        "PL -10000001.857079053,2999957.2929992327 -9999992.365858419,2999956.5810526735 -9999983.509019986,2999960.0662427656 c",
        "PL -10000035.292836089,2999965.6828833064 -10000031.862913165,2999961.3816197105 -10000033.236285852,2999963.7772533074 c",
        "PL -10000006.041187255,3000052.9025335885 -10000015.364229996,3000056.9775093636 -10000024.200712884,3000051.9335898864 c",
        "PL -10000054.780596571,2999992.853296929 -10000053.234986499,2999990.7469686707 -10000053.973260779,2999991.8248997065 c",
        "PL -10000032.712482454,2999962.0852777427 -10000031.676109802,2999960.4223063085 -10000030.484847585,2999958.8704281677 c",
        "PL -9999958.521022012,3000023.888282052 -9999957.936316337,3000031.6882449808 -9999959.119646154,3000039.4200644926 c",
        "PL -10000051.20002476,3000014.510654545 -10000053.800861334,3000011.910508299 -10000053.91891569,3000008.554055945 c",
        "PL -10000049.322188405,3000020.675167385 -10000050.487939449,3000018.3732135827 -10000051.016064642,3000015.87702594 c",
        "PL -9999957.330152305,2999992.990214386 -9999959.672834441,3000018.526712152 -9999960.53615707,3000005.680043499 c",
        "PL -9999956.890842145,2999981.591960697 -9999951.597196305,2999994.7584048943 -9999954.992301615,3000007.5899682613 c",
        "PL -10000014.220532231,2999955.4243074846 -10000004.556304824,2999952.618723195 -9999995.837727288,2999956.0696538766 c",
        "PL -9999958.424809938,3000021.3919827873 -9999960.644420782,3000047.81950304 -9999961.333509821,3000034.536410134 c",
        "PL -10000047.853857111,2999983.1958313445 -10000039.861651642,2999972.0528614502 -10000041.741938686,2999979.141898171 c"].join("; "));
    assert_eq!(ok(&mut d, "EXT #* 1"), "+22-32");
}

#[test]
fn a_solid_expression_with_nothing_left_is_refused() {
    let mut d = Doc::new();
    // parts that do not meet, or a cut that takes everything, as IX and SUB refuse
    for s in ["S box(0,0,0 1,1,1) & box(5,5,5 6,6,6)", "S box(0,0,0 1,1,1) - box(-1,-1,-1 2,2,2)", "S (box(0,0,0 1,1,1) & box(2,0,0 3,1,1)) + box(0,0,5 1,1,6) & box(0,0,0 1,1,1)"] {
        assert!(bad(&mut d, s).contains("would be empty"), "{s}");
    }
    // what is left may be small, as long as it is there
    assert_eq!(ok(&mut d, "S box(0,0,0 1,1,1) - box(5,5,5 6,6,6)"), "+1");
    assert_eq!(ok(&mut d, "S box(0,0,0 0.001,0.001,0.001) & box(0.0005,0,0 0.002,0.001,0.001)"), "+2");
    assert_close(vol(&mut d, "#2"), 0.0005 * 1e-6, 1e-15);
    ok(&mut d, "S #1 + box(0,0,0 1,1,1) - #2");
}

// ------------------------------------------------- fillet, chamfer, extend

fn shape(d: &Doc, sel_name: &str) -> Shape {
    let id = d.id_by_name(sel_name).unwrap_or_else(|| panic!("no #{sel_name}"));
    d.get(id).unwrap().shape.clone()
}

#[track_caller]
fn assert_line(s: &Shape, a: V2, b: V2) {
    let Shape::Line { a: p, b: q } = s else { panic!("not a line: {s:?}") };
    assert!(p.dist(a) < 1e-9 && q.dist(b) < 1e-9, "{s:?} is not {a:?} {b:?}");
}

#[test]
fn fillet_command_rounds_and_trims_two_lines() {
    let mut d = doc("L -2,0 10,0 =a; L 0,-2 0,10 =b");
    let before = io::to_rcad(&d);
    assert_eq!(ok(&mut d, "F #a #b 2 =r"), "~1-2 +3");
    assert_line(&shape(&d, "a"), v2(2.0, 0.0), v2(10.0, 0.0));
    assert_line(&shape(&d, "b"), v2(0.0, 2.0), v2(0.0, 10.0));
    let Shape::Arc { c, r, a0, a1 } = shape(&d, "r") else { panic!() };
    assert!(c.dist(v2(2.0, 2.0)) < 1e-9 && r == 2.0 && (a0 - 180.0).abs() < 1e-9 && (a1 - 270.0).abs() < 1e-9, "{c:?} {r} {a0} {a1}");
    // one undo step
    let after = io::to_rcad(&d);
    ok(&mut d, "U");
    assert_eq!(io::to_rcad(&d), before);
    ok(&mut d, "REDO");
    assert_eq!(io::to_rcad(&d), after);
    // picks choose the parts to keep; r 0 makes a sharp corner
    let mut d = doc("L -2,0 10,0 =a; L 0,-2 0,10 =b");
    ok(&mut d, "F #a #b 1 -1.5,0 0,5");
    assert_line(&shape(&d, "a"), v2(-2.0, 0.0), v2(-1.0, 0.0));
    let mut d = doc("L 0,0 8,0 =a; L 10,2 10,10 =b");
    assert_eq!(ok(&mut d, "F #a #b 0"), "~1-2");
    assert_line(&shape(&d, "a"), v2(0.0, 0.0), v2(10.0, 0.0));
    assert_line(&shape(&d, "b"), v2(10.0, 0.0), v2(10.0, 10.0));
    assert_eq!(ok(&mut d, "F #a #b 0"), "(already a sharp corner)");
}

#[test]
fn fillet_command_with_arcs_circles_and_polylines() {
    // a line and a circle: the circle stays whole, the arc touches both
    let mut d = doc("L -10,0 10,0 =a; C 0,5 3 =c");
    let circle = shape(&d, "c");
    bad(&mut d, "F #a #c 2");
    assert_eq!(ok(&mut d, "F #a #c 2 8,0 3,5 =r"), "~1 +3");
    assert_eq!(shape(&d, "c"), circle);
    let Shape::Arc { c, r, .. } = shape(&d, "r") else { panic!() };
    assert!((c.dist(v2(0.0, 5.0)) - 5.0).abs() < 1e-9 && (c.y - 2.0).abs() < 1e-9 && r == 2.0, "{c:?}");
    // every corner of an open polyline: runs and arcs in turn, the same length
    let mut d = doc("PL 0,0 10,0 10,10 0,10 0,1 =u");
    assert_eq!(ok(&mut d, "F #u 1"), "~1 +2-7");
    let len: f64 = d.ents().map(|e| e.shape.length()).sum();
    assert_close(len, 39.0 - 6.0 + 3.0 * std::f64::consts::PI / 2.0, 1e-9);
    // one corner of an open polyline
    let mut d = doc("PL 0,0 10,0 10,10 =p");
    assert_eq!(ok(&mut d, "F #p 3 9,1"), "~1 +2-3");
    assert_eq!(d.ents().map(|e| e.shape.kind()).collect::<Vec<_>>(), ["L", "A", "L"]);
}

#[test]
fn chamfer_command_cuts_corners() {
    let mut d = doc("L -2,0 10,0 =a; L 0,-2 0,10 =b");
    assert_eq!(ok(&mut d, "CH #a #b 2 3 =k"), "~1-2 +3");
    assert_line(&shape(&d, "a"), v2(2.0, 0.0), v2(10.0, 0.0));
    assert_line(&shape(&d, "b"), v2(0.0, 3.0), v2(0.0, 10.0));
    assert_line(&shape(&d, "k"), v2(2.0, 0.0), v2(0.0, 3.0));
    // one distance, explicit picks
    let mut d = doc("L -2,0 10,0 =a; L 0,-2 0,10 =b");
    ok(&mut d, "CH #a #b 1 -1.5,0 0,5");
    assert_line(&shape(&d, "a"), v2(-2.0, 0.0), v2(-1.0, 0.0));
    assert_line(&shape(&d, "b"), v2(0.0, 1.0), v2(0.0, 10.0));
    // polylines stay one shape
    let mut d = doc("R 0,0 10,10 =sq");
    assert_eq!(ok(&mut d, "CH #sq 1"), "~1");
    assert_close(d.get(1).unwrap().shape.area().unwrap(), 98.0, 1e-9);
    let mut d = doc("R 0,0 10,10 =sq");
    ok(&mut d, "CH #sq 2 3 9,9");
    assert_close(d.get(1).unwrap().shape.area().unwrap(), 97.0, 1e-9);
    let mut d = doc("R 0,0 10,10 =sq");
    ok(&mut d, "CH #sq 2 9,9");
    assert_close(d.get(1).unwrap().shape.area().unwrap(), 98.0, 1e-9);
}

#[test]
fn extend_command_reaches_the_nearest_edge() {
    let mut d = doc("L 0,0 5,0 =a; L 10,-5 10,5; L 20,-5 20,5");
    assert_eq!(ok(&mut d, "EX #a 4,0"), "~1");
    assert_line(&shape(&d, "a"), v2(0.0, 0.0), v2(10.0, 0.0));
    ok(&mut d, "EX #a 9,0");
    assert_line(&shape(&d, "a"), v2(0.0, 0.0), v2(20.0, 0.0));
    // hidden layers are not edges
    let mut d = doc("L 0,0 5,0 =a; LA hid; L 10,-5 10,5; LA 0; LAOFF hid");
    bad(&mut d, "EX #a 4,0");
    // arcs run on round their circle
    let mut d = doc("A 0,0 5 0 90 =a; L -10,1 -1,1");
    ok(&mut d, "EX #a 0,5");
    let Shape::Arc { a1, .. } = shape(&d, "a") else { panic!() };
    assert!((a1 - (180.0 - 0.2f64.asin().to_degrees())).abs() < 1e-9, "{a1}");
}

#[test]
fn fillet_chamfer_and_extend_refuse_cleanly() {
    let mut d = doc("L 0,0 3,0 =a; L 0,0 0,3 =b; L 0,2 10,2 =p; T 5,5 1 \"x\" =t; C 20,20 1 =c; R 30,30 40,40 =sq");
    for s in [
        "F #a #b 5", "F #a #p 1", "F #a #a 1", "F #a #t 1", "F #a #b -1", "F #a #b 1 1,0", "F #a 1", "F #sq 20", "F #c 1",
        "CH #a #b 5", "CH #a #c 1", "CH #a #b 0 1", "CH #a #b 1 2 1,0", "CH #sq 6",
        "EX #a 1,0", "EX #c 21,20", "EX #t 5,5", "F", "CH #a", "EX #a",
    ] {
        bad(&mut d, s);
    }
    assert!(bad(&mut d, "F #a #b 5").contains("radius too large"));
    assert!(bad(&mut d, "F #a #p 1").contains("parallel"));
}

#[test]
fn fillet_between_far_circles_follows_the_picks() {
    // the only arc is a half turn: the picks say which half
    for (picks, mid) in [("0,5 20,5", v2(10.0, 5.0)), ("0,-5 20,-5", v2(10.0, -5.0))] {
        let mut d = doc("C 0,0 5; C 20,0 5");
        ok(&mut d, &format!("F #1 #2 5 {picks} =r"));
        let Shape::Arc { c, r, a0, a1 } = shape(&d, "r") else { panic!() };
        assert!(c.dist(v2(10.0, 0.0)) < 1e-9 && r == 5.0, "{c:?}");
        let half = (a0 + 90.0).to_radians();
        let m = c + v2(r * half.cos(), r * half.sin());
        assert!(m.dist(mid) < 1e-9 && ((a1 - a0).rem_euclid(360.0) - 180.0).abs() < 1e-9, "{picks}: {a0} {a1}");
    }
}

#[test]
fn fillet_radius_errors_say_what_is_wrong() {
    // too small to tell apart from the shapes' rounding
    for r in ["1e-300", "1e-12"] {
        let mut d = doc("L 0,0 10,0; L 0,0 0,10");
        let e = bad(&mut d, &format!("F #1 #2 {r} 5,0 0,5"));
        assert!(e.contains("radius too small") && !e.contains("too large"), "{e}");
    }
    ok(&mut doc("L 0,0 10,0; L 0,0 0,10"), "F #1 #2 1e-6 5,0 0,5");
    // a polyline cut past its inner vertex is not a radius problem
    let mut d = doc("PL 0,0 10,0 10,10 =p; L 0,5 20,5 =q");
    let e = bad(&mut d, "F #p #q 1 10,8 15,5");
    assert!(e.contains("inner vertex") && !e.contains("radius"), "{e}");
}

#[test]
fn fillet_chamfer_and_extend_undo_and_name_what_they_make() {
    // each is one undo step, and REDO puts back the same drawing
    for (setup, s) in [
        ("L -2,0 10,0 =a; L 0,-2 0,10 =b", "CH #a #b 1 2 =k"),
        ("L 0,0 5,0 =a; L 10,-5 10,5", "EX #a 4,0"),
        ("PL 0,0 10,0 10,10 0,10 =sq", "F #sq 2 =fr"),
        ("PL 0,0 10,0 10,10 0,10 c =sq", "CH #sq 1 2"),
        ("A 0,0 5 0 90 =a; A 10,0 5 90 180 =b", "F #a #b 1"),
    ] {
        let mut d = doc(setup);
        let (before, n) = (io::to_rcad(&d), d.len());
        ok(&mut d, s);
        let after = io::to_rcad(&d);
        assert_ne!(after, before, "{s}");
        ok(&mut d, "U");
        assert_eq!((io::to_rcad(&d), d.len()), (before, n), "{s}");
        ok(&mut d, "REDO");
        assert_eq!(io::to_rcad(&d), after, "{s}");
    }
    // the pieces of a rounded polyline are named name.1.. in path order; #sq keeps its name
    let mut d = doc("PL 0,0 10,0 10,10 0,10 =sq");
    assert_eq!(ok(&mut d, "F #sq 2 =fr"), "~1 +2-5");
    assert_eq!(sel(&mut d, "#fr*"), (2..=5).collect::<Vec<u32>>());
    assert_eq!(name_of(&d, 2).as_deref(), Some("fr.1"));
    assert_eq!(name_of(&d, 1).as_deref(), Some("sq"));
    assert!(matches!(shape(&d, "fr.1"), Shape::Arc { .. }));
    // two arcs rounded into each other: the new arc touches both circles
    let mut d = doc("A 0,0 5 0 90 =a; A 10,0 5 90 180 =b");
    assert_eq!(ok(&mut d, "F #a #b 1 =r"), "~1-2 +3");
    let Shape::Arc { c, r, .. } = shape(&d, "r") else { panic!() };
    assert_close(r, 1.0, 1e-12);
    assert_close(c.dist(v2(0.0, 0.0)), 6.0, 1e-9);
    assert_close(c.dist(v2(10.0, 0.0)), 6.0, 1e-9);
    // nothing to name when nothing is made, and a refused statement changes nothing
    let mut d = doc("L 0,0 8,0 =a; L 10,2 10,10 =b; L 0,0 5,0 =c; L 10,-5 10,5");
    assert!(bad(&mut d, "F #a #b 0 =z").contains("=name"));
    assert!(bad(&mut d, "EX #c 4,0 =z").contains("=name"));
    assert!(bad(&mut d, "F #a #b").contains("usage"));
    assert!(bad(&mut d, "CH #a #b 1 2 3").contains("usage"));
    assert!(bad(&mut d, "F #nope #b 1").contains("nope"));
}

#[test]
fn fillet_keeps_the_picked_parts_or_refuses() {
    // the arc that keeps x=9 and the arc's 300 degree end can't be made
    let mut d = doc("L 0,0 10,0 =a; A 5,5 3 180 300 =b");
    let e = bad(&mut d, "F #a #b 2 9,0 7,3");
    assert!(e.contains("#1 and #2 can't be filleted with 2 on the picked sides"), "{e}");
    // the arc that keeps x=1 cuts the arc at 216.87 degrees: picks past that
    // (225 degrees, the 300 degree end) are refused, not thrown away
    for picks in ["1,0 3,3", "1,0 6.5,2.4"] {
        let e = bad(&mut d, &format!("F #a #b 2 {picks}"));
        assert!(e.ends_with("#1 and #2 can't be filleted with 2 on the picked sides"), "{e}");
    }
    // picking the other parts makes the other arc
    ok(&mut d, "F #a #b 2 1,0 2.1809,3.9739 =r");
    assert_line(&shape(&d, "a"), v2(0.0, 0.0), v2(1.0, 0.0));
    let Shape::Arc { c, .. } = shape(&d, "r") else { panic!() };
    assert!(c.dist(v2(1.0, 2.0)) < 1e-9, "{c:?}");
    let Shape::Arc { a0, a1, .. } = shape(&d, "b") else { panic!() };
    assert!(a0 == 180.0 && (a1 - v2(-4.0, -3.0).ang()).abs() < 1e-9, "{a0} {a1}");
    // a line over a circle: each arc that keeps one pick cuts the other away
    let mut d = doc("A 0,0 5 0 270 =a; L -10,3 10,3 =b");
    let e = bad(&mut d, "F #a #b 1 -4.6985,-1.7101 8,3");
    assert!(e.ends_with("#1 and #2 can't be filleted with 1 on the picked sides"), "{e}");
    ok(&mut d, "F #a #b 1 4.924,0.8682 8,3");
    // a pick between the corner and the touching point still keeps the long part
    let mut d = doc("L -2,0 10,0 =a; L 0,-2 0,10 =b");
    ok(&mut d, "F #a #b 2 1,0 0,1");
    assert_line(&shape(&d, "a"), v2(2.0, 0.0), v2(10.0, 0.0));
    assert_line(&shape(&d, "b"), v2(0.0, 2.0), v2(0.0, 10.0));
    // a half-turn arc runs the way the picks say
    for (second, keep_right) in [("C 5,5 3", true), ("C 5,5 3", false), ("A 5,5 3 180 360", true), ("A 5,5 3 180 360", false)] {
        let mut d = doc(&format!("L 0,0 10,0 =a; {second} =b"));
        let pick = if keep_right { "9,0 5,8" } else { "1,0 5,8" };
        ok(&mut d, &format!("F #a #b 1 {pick} =r"));
        let Shape::Arc { c, a0, a1, .. } = shape(&d, "r") else { panic!() };
        assert!(c.dist(v2(5.0, 1.0)) < 1e-9, "{c:?}");
        if keep_right {
            assert_line(&shape(&d, "a"), v2(5.0, 0.0), v2(10.0, 0.0));
            assert!((a0 - 90.0).abs() < 1e-9 && (a1 - 270.0).abs() < 1e-9, "{second}: {a0} {a1}");
        } else {
            assert_line(&shape(&d, "a"), v2(0.0, 0.0), v2(5.0, 0.0));
            assert!((a0 - 270.0).abs() < 1e-9 && (a1 - 90.0).abs() < 1e-9, "{second}: {a0} {a1}");
        }
    }
}

#[test]
fn closed_outlines_stay_one_outline() {
    // a fillet would split it into loose pieces: refused, with what to do instead
    for (setup, s) in [("R 0,0 100,60 =plate", "F #plate 5"), ("R 0,0 100,60 =plate", "F #plate 5 99,59"), ("PL 0,0 9,0 9,9 c =plate", "F #plate 1")] {
        let mut d = doc(setup);
        let e = bad(&mut d, s);
        assert!(e.contains("closed polyline") && e.contains("explode it with X"), "{e}");
    }
    // a chamfer keeps one closed polyline with the same name, and it extrudes
    let mut d = doc("R 0,0 100,60 =plate");
    assert_eq!(ok(&mut d, "CH #plate 5"), "~1");
    let Shape::Poly { pts, closed: true } = shape(&d, "plate") else { panic!() };
    assert_eq!(pts.len(), 8);
    assert_eq!(ok(&mut d, "EXT #plate 10"), "+2");
    assert_close(vol(&mut d, "#2"), (6000.0 - 4.0 * 12.5) * 10.0, 1e-6);
    // an open polyline keeps its name on what remains of it
    let mut d = doc("PL 0,0 10,0 10,10 =p");
    assert_eq!(ok(&mut d, "F #p 2"), "~1 +2-3");
    assert_eq!(d.id_by_name("p"), Some(1));
    assert!(matches!(shape(&d, "p"), Shape::Line { .. }));
}

#[test]
fn fillet_and_chamfer_without_picks_say_why() {
    for (setup, s, want) in [
        ("L 0,0 10,0; T 3,3 1 \"t\"", "F #1 #2 1", "text can't be filleted"),
        ("L 0,0 10,0; T 3,3 1 \"t\"", "CH #1 #2 1", "text can't be chamfered"),
        ("L 0,0 10,0; BOX 3,3 5,5 1", "CH #1 #2 1", "solids can't be chamfered"),
        ("L 0,0 10,0; PL 0,0 0,5 5,5 c", "F #1 #2 1", "a closed polyline has no free end"),
        ("L 0,0 10,0; DIM 0,0 5,0", "F #2 #1 1", "dimensions can't be filleted"),
        ("L 0,0 10,0; C 5,5 3", "F #1 #2 1", "a circle needs pick points"),
        ("L 0,0 10,0; C 5,5 3", "CH #1 #2 1", "only lines and polyline ends can be chamfered"),
        ("C 0,0 3; T 3,3 1 \"t\"", "F #1 #2 1", "text can't be filleted"),
    ] {
        let mut d = doc(setup);
        let e = bad(&mut d, s);
        assert!(e.contains(want), "{s}: {e}");
        if !want.contains("circle") {
            assert!(!e.contains("circle"), "{s}: {e}");
        }
    }
}

#[test]
fn edits_of_one_object_refuse_a_selection_of_several() {
    let mut d = doc("L 0,0 10,0 =a; L 0,5 10,5 =b; L 12,-5 12,10 =c");
    for s in ["EX #1-2 9,5", "EX #a,b 9,5", "F #1-2 2", "F #a,b 2", "F #a #b,c 1", "CH #1-2 1", "CH #a #2-3 1", "TR #1-3 11,0", "TR #* 11,0"] {
        let e = bad(&mut d, s);
        assert!(e.contains("select one object for each"), "{s}: {e}");
    }
    // one object, given any way, still works
    ok(&mut d, "EX #b 9,5");
    assert_line(&shape(&d, "b"), v2(0.0, 5.0), v2(12.0, 5.0));
    ok(&mut d, "TR #c* 12,8");
}

#[test]
fn readme_shows_the_command_language_as_help_does() {
    let readme = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../README.md")).unwrap();
    let start = readme.find("## Command language\n\n```\n").expect("command language section") + "## Command language\n\n```\n".len();
    let end = start + readme[start..].find("\n```").unwrap();
    assert_eq!(&readme[start..end], cmd::HELP);
}
