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
        "AR", "PA", "CL", "LA", "LAON", "LAOFF", "CO", "LS", "BB", "INFO", "D", "AREA", "ID", "INT", "U", "REDO", "NEW", "OPEN", "SAVE", "EXPORT", "IMPORT", "N",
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
    // partly overlapping outlines are not nested
    let mut d = doc("R 0,0 10,10; R 5,5 15,15");
    assert_eq!(ok(&mut d, "EXT #* 1"), "+3-4");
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
