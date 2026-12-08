//! Randomised robustness tests: malformed commands and DXF files must never
//! crash, every drawing must survive save+load unchanged, undo must walk
//! back to an empty drawing, and transactions must be all-or-nothing.
//! Deterministic (fixed seeds), a few seconds.

use rustcad_core::solid::Solid;
use rustcad_core::{cmd, dxf, io, Doc, Entity, Layer, Shape, V2};
use std::panic::{catch_unwind, AssertUnwindSafe};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a>(&mut self, v: &[&'a str]) -> &'a str {
        v[self.below(v.len())]
    }
}

const CMDS: &[&str] = &[
    "L", "PL", "C", "A", "A3", "R", "PG", "T", "M", "CP", "RO", "SC", "MI", "E", "O", "TR", "X", "AR", "PA", "CL", "LA", "LAON", "LAOFF", "LS", "BB", "INFO", "D", "AREA",
    "ID", "INT", "U", "REDO", "HELP", "NEW", "Q", "", "l", "pl c", "H", "H 0,0 9,0 9,9 0,9 /", "CO", "CO #*", "X #*",
    "DIM", "AD", "BOX", "CYL", "SPH", "EXT", "S", "UN", "SUB", "IX", "MZ", "RX", "RY", "N", "dim", "box", "F", "CH", "EX", "f", "ch", "ex",
];
/// Whole statements for the newer commands; picked often, and mostly run
/// as written so that they get past argument checking.
const FULL: &[&str] = &[
    "DIM 0,0 10,0", "DIM 0,0 0,10 -2 1 =d", "DIM 3,3 9,7 0", "AD #*", "AD #* 3 =ad", "AD #:S",
    "BOX 0,0 6,4 3 =b", "BOX 1,1 3,3 5 -1", "BOX 0,0 2,2 -2", "CYL 5,5 2 4 =pin", "CYL 2,2 1 -3 1", "SPH 4,4 2 1 =ball", "SPH 0,0 1",
    "EXT #1 4", "EXT #* 2 1 one", "EXT #11 3 =slab", "EXT #2 -2", "EXT #:PL 1",
    "S box(0,0,0 4,4,4) - cyl(2,2,-1 1 6)", "S box(0,0,0 2,2,2) | rz(30) | mv(1,1,1) =t", "S #b + #pin", "S (box(0,0,0 1,1,1) & sph(0,0,0 1)) | rx(45 0,0,0)",
    "S ext(0 2 0,0 4,0 4,4 / 1,1 2,1 2,2) | sc(2)", "S #$ | ry(30)", "S cyl(0,0,0 1 1 7) + sph(0,0,1 1 8)",
    "UN #:S", "UN #b #pin", "SUB #b #pin", "SUB #:S #ball", "IX #b #ball", "IX #:S", "UN #b #t", "SUB #b #t", "IX #b #pin", "SUB #slab #pin", "UN #:S #b",
    "MZ #:S 2", "MZ #b -1", "RX #:S 90", "RY #b 45 1,1", "RX #pin 30 2,2",
    "N #1 wall", "N #$ -", "N #2 Wall", "N #3 b", "N #* -", "N #$ pin", "X #:DIM", "E #wall", "LS #:S", "AREA #:S", "BB #:DIM", "M #:S 5,0", "RO #:DIM 0,0 90", "MI #:S 0,0 0,1",
    "MI #:DIM 0,0 1,1 m", "SC #:S 0,0 2", "CP #:S 10,0 2", "LS #d*", "E #:DIM", "RO #:S 3,3 45", "MI #b 0,0 1,0 m", "CP #pin 1,1",
    "EXT #* 2", "EXT #* 2 each", "EXT #1-3 1", "AR #$ 3 2 5 5", "AR #1 1 1 5 5", "PA #$ 0,0 3", "PA #1 0,0 4 90", "BB #b #pin", "INT #1 #2", "AREA #*", "CL #1 #2 walls",
    "CL #1 #2", "E #1 #2", "X #1 #2", "LS #$ #1", "MI #1 0,0 1,0 move", "MI #1 0,0 1,0 bogus", "LA \"my layer\"", "LS #@\"my layer\"", "CL #2 \"my layer\"",
    "F #3 #7 1", "F #3 #7 0", "F #3 #7 1 14,0 1,9", "F #7 #3 0.5 9,1 -4,0", "F #3 #2 1 14,0 5,8", "F #3 #2 1 9,0 5,8", "F #4 #3 1", "F #3 #4 0.5 -4,0 0,4", "F #2 #4 1 8,5 -4,0",
    "F #5 0.5", "F #5 1 3,4", "F #1 1", "F #9 1 30,5", "F #1-3 1", "F #* 1", "F #3 #6 1", "F #3 #b 1", "F #3 #d 1 0,0 1,1", "fillet #3 #7 2 =r",
    "CH #3 #7 1", "CH #3 #7 1 2", "CH #3 #7 1 2 14,0 1,9", "CH #3 #7 0.5 14,0 1,9", "CH #1 1", "CH #1 1 2 10,10", "CH #5 0.5 0.5 3,4", "CH #9 1", "CH #3 #4 1", "chamfer #3 #7 1 =k",
    "EX #7 1,9", "EX #5 6,0", "EX #5 0,0", "EX #4 4,0", "EX #3 15,0", "EX #3-7 1,9", "EX #2 8,5", "EX #6 1,1", "EX #b 40,0", "extend #7 0,10",
];
const NUMS: &[&str] = &[
    "0", "1", "-1", "2.5", "10", "-10", "100", "360", "-360", "90", "1e9", "1e-9", "1e308", "-1e308", "1/0", "0/0", "pi", "2*pi", "3+4*2", "(1", "1)", "--1", "1e", ".", "-0",
    "100000", "99999999999", "7", "45", "0.0001",
];
const SELS: &[&str] = &[
    "#1", "#2", "#1-3", "#*", "#$", "#@0", "#@walls", "#0", "#99999", "#3-1", "#1,2,2", "#", "#a", "#-1", "#1-99999999", //
    "#wall", "#b", "#pin", "#ball", "#d", "#d.1", "#ad.2", "#w*", "#*x", "#:S", "#:DIM", "#:pl", "#:", "#WALL", "#a.b", "#t", "#slab", "#b,pin", "#ad*",
];
const JUNK: &[&str] = &[
    "\"hi\"", "\"\"", "\"a;b\"", "\"\\n\"", "\"unterminated", ";", "//c", "c", "close", "walls", "\"my layer\"", "#sel", "@", "<", ",", "1,", ",1", "@<", "∞", "é", //
    "=a", "=b", "=wall", "=1x", "=", "=a.b", "=Wall", "one", "m", "-", "each", "move", "m=move", "0,0,5", "#@\"my layer\"", "box(0,0,0 1,1,1)", "cyl(0,0,0 1 1)", "|", "rz(45)", "+", "&", "sph(", "ext(0 1 0,0 1,0)",
];
const NAMES: &[&str] = &["a", "b", "pin", "wall", "Wall", "x.y", "_q", "d", "ad", "é", "t", "n234567890123456789012345678901234567890123456789012345678901234"];

fn token(r: &mut Rng) -> String {
    match r.below(10) {
        0..=3 => format!("{},{}", r.pick(NUMS), r.pick(NUMS)),
        4 => format!("@{},{}", r.pick(NUMS), r.pick(NUMS)),
        5 => format!("{}<{}", r.pick(NUMS), r.pick(NUMS)),
        6 => r.pick(SELS).to_string(),
        7 => r.pick(JUNK).to_string(),
        _ => r.pick(NUMS).to_string(),
    }
}

fn statement(r: &mut Rng) -> String {
    let full = r.below(3) == 0;
    let mut s = if full { r.pick(FULL) } else { r.pick(CMDS) }.to_string();
    let extra = if full && r.below(4) != 0 { 0 } else { r.below(7) };
    for _ in 0..extra {
        s.push(' ');
        s.push_str(&token(r));
    }
    if r.below(6) == 0 {
        s.push_str(" =");
        s.push_str(r.pick(NAMES));
    }
    s
}

/// Rough cost of meshing the drawing's solids (primitives, facets, profile points).
fn solid_cost(d: &Doc) -> usize {
    fn walk(s: &Solid) -> usize {
        match s {
            Solid::Box { .. } => 1,
            Solid::Cyl { n, .. } => 1 + *n as usize / 32,
            Solid::Sph { n, .. } => 1 + (*n as usize / 16).pow(2),
            Solid::Ext { loops, .. } => 1 + loops.iter().map(Vec::len).sum::<usize>() / 16,
            Solid::Bool { a, b, .. } => walk(a) + walk(b),
            Solid::Xf { s, .. } => walk(s),
        }
    }
    d.ents().map(|e| if let Shape::Solid(s) = &e.shape { walk(s) } else { 0 }).sum()
}

/// Points in closed outlines a following EXT could turn into a solid.
fn profile_points(d: &Doc) -> usize {
    d.ents()
        .map(|e| match &e.shape {
            Shape::Poly { pts, closed: true } => pts.len(),
            Shape::Hatch { loops } => loops.iter().map(Vec::len).sum(),
            _ => 0,
        })
        .max()
        .unwrap_or(0)
}

const BUDGET: usize = 24;

/// Statements that mesh solids, or make solids from big outlines, are
/// skipped once the drawing is too big for that to stay fast.
fn too_costly(d: &Doc, src: &str) -> bool {
    let heads: Vec<String> = cmd::split_statements(src).iter().filter_map(|s| s.split_whitespace().next().map(str::to_ascii_uppercase)).collect();
    let meshes = heads.iter().any(|h| matches!(h.as_str(), "UN" | "SUB" | "IX" | "AREA" | "S" | "EXT" | "UNION" | "SUBTRACT" | "INTERSECT" | "SOLID" | "EXTRUDE"));
    let copies = heads.iter().any(|h| matches!(h.as_str(), "CP" | "AR" | "PA" | "COPY" | "ARRAY" | "PARRAY"));
    (meshes && (solid_cost(d) > BUDGET || profile_points(d) > 2000)) || (copies && d.len() > 5000)
}

#[derive(Debug, PartialEq)]
struct Snap {
    ents: Vec<Entity>,
    layers: Vec<Layer>,
    cur: usize,
    color: u8,
    text: String,
}

fn snap(d: &Doc) -> Snap {
    Snap { ents: d.ents().cloned().collect(), layers: d.layers.clone(), cur: d.cur, color: d.color, text: io::to_rcad(d) }
}

fn check_doc(d: &Doc, seed: u64, src: &str, dxf_too: bool) {
    for e in d.ents() {
        let bb = e.shape.bbox();
        assert!(bb.is_empty() || (bb.min.x.is_finite() && bb.min.y.is_finite() && bb.max.x.is_finite() && bb.max.y.is_finite()), "seed {seed}: non-finite geometry after {src:?}: {:?}", e.shape);
        assert!(e.shape.is_valid(), "seed {seed}: invalid shape kept after {src:?}: {:?}", e.shape);
    }
    // names stay unique (ignoring case)
    let mut names: Vec<String> = d.ents().filter_map(|e| e.name.as_deref().map(rustcad_core::doc::fold_name)).collect();
    let n = names.len();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), n, "seed {seed}: duplicate names after {src:?}");
    // the name index agrees with the objects
    for e in d.ents() {
        if let Some(nm) = &e.name {
            assert_eq!(d.id_by_name(nm), Some(e.id), "seed {seed}: index lost #{} '{nm}' after {src:?}", e.id);
        }
    }
    for nm in NAMES {
        if !names.contains(&rustcad_core::doc::fold_name(nm)) {
            assert_eq!(d.id_by_name(nm), None, "seed {seed}: index keeps a stale '{nm}' after {src:?}");
        }
    }
    // save -> load reproduces the drawing exactly, names included
    let text = io::to_rcad(d);
    let back = io::from_rcad(&text).unwrap_or_else(|e| panic!("seed {seed}: saved file does not load after {src:?}: {e}\n{text}"));
    assert_eq!(io::to_rcad(&back), text, "seed {seed}: round trip changed the drawing after {src:?}");
    let names_of = |d: &Doc| d.ents().map(|e| e.name.clone()).collect::<Vec<_>>();
    assert_eq!(names_of(&back), names_of(d), "seed {seed}: names changed on reload after {src:?}");
    if dxf_too {
        // DXF export always parses back
        let dx = dxf::write(d);
        assert!(catch_unwind(|| dxf::read(&dx)).map(|r| r.is_ok()).unwrap_or(false), "seed {seed}: DXF export unreadable after {src:?}");
    }
}

#[test]
fn random_commands_never_crash_and_files_round_trip() {
    // FUZZ_SCALE=10 cargo test --release --test fuzz  runs ten times as many cases
    let scale: u64 = std::env::var("FUZZ_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    let mut ok_by_head = std::collections::BTreeMap::new();
    let mut named = 0;
    for seed in 1..=300 * scale {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut d = Doc::new();
        // some real geometry so edits have something to act on
        let o = cmd::run(&mut d, "R 0,0 10,10; C 5,5 3; L -5,0 15,0; A 0,0 4 10 200; PL 0,0 3,4 6,0; T 1,1 2 \"x\"; LA walls 3; L 0,10 10,0; CO 4; H 0,0 8,0 8,8 0,8 / 2,2 4,2 4,4; CO 0; PL 20,0 30,0 30,5 c");
        assert!(o.ok, "{}", o.text);
        if seed % 2 == 0 {
            let o = cmd::run(&mut d, "BOX 40,0 50,10 5 =b; CYL 45,5 2 8 -1 =pin; DIM 0,0 10,0 -3 =d");
            assert!(o.ok, "{}", o.text);
        }
        let base = d.len();
        for step in 0..40 {
            let src = statement(&mut r);
            if too_costly(&d, &src) {
                continue;
            }
            let last_new = d.last_new.clone();
            let res = catch_unwind(AssertUnwindSafe(|| cmd::run(&mut d, &src)));
            let out = res.unwrap_or_else(|_| panic!("seed {seed}: panic on {src:?}"));
            // a statement that fails changes nothing, #$ included
            if !out.ok && cmd::split_statements(&src).iter().filter(|s| !s.trim().is_empty()).count() == 1 {
                assert_eq!(d.last_new, last_new, "seed {seed}: failed {src:?} moved #$");
            }
            if out.ok {
                let head = src.split_whitespace().next().unwrap_or("").to_ascii_uppercase();
                *ok_by_head.entry(head).or_insert(0usize) += 1;
                if src.contains(" =") {
                    named += 1;
                }
            }
            while solid_cost(&d) > BUDGET && d.undo() {}
            if d.len() > 50_000 {
                break;
            }
            check_doc(&d, seed, &src, step % 4 == 0 || solid_cost(&d) == 0);
        }
        // undo walks back past the seed geometry without crashing
        let mut steps = 0;
        while d.undo() {
            steps += 1;
            assert!(steps < 10_000);
        }
        assert!(d.len() <= base, "seed {seed}: undo left {} objects", d.len());
    }
    // the generator really reaches the 3D, dimension and name commands
    if std::env::var("FUZZ_STATS").is_ok() {
        eprintln!("named={named} {ok_by_head:?}");
    }
    for h in ["DIM", "AD", "BOX", "CYL", "SPH", "EXT", "S", "UN", "SUB", "IX", "MZ", "RX", "RY", "N", "X", "E", "MI", "SC", "F", "CH", "EX"] {
        assert!(ok_by_head.get(h).copied().unwrap_or(0) >= 3, "{h} rarely succeeds: {ok_by_head:?}");
    }
    assert!(named >= 20, "few =name statements succeed: {named}");
}

/// `run_ro` never changes anything; a failing or dry `run_tx` changes
/// nothing; a successful one is exactly one undo step.
#[test]
fn transactions_are_all_or_nothing() {
    let scale: u64 = std::env::var("FUZZ_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    let (mut applied, mut failed) = (0, 0);
    for seed in 1..=200 * scale {
        let mut r = Rng(seed.wrapping_mul(0xA24B_AED4_963E_E407) | 1);
        let mut d = Doc::new();
        let o = cmd::run(&mut d, "R 0,0 10,10 =room; C 5,5 3; L -5,0 15,0; LA walls 3; PL 0,0 3,4 6,0 c; LA 0; BOX 20,0 30,10 4 =b; DIM 0,0 10,0 -2");
        assert!(o.ok, "{}", o.text);
        for _ in 0..25 {
            let n = 1 + r.below(3);
            let src = (0..n).map(|_| statement(&mut r)).collect::<Vec<_>>().join("; ");
            if too_costly(&d, &src) {
                continue;
            }
            let before = snap(&d);
            let (lp, ln, cu, cr) = (d.last_pt, d.last_new.clone(), d.can_undo(), d.can_redo());
            let same_extras = |d: &Doc| d.last_pt == lp && d.last_new == ln && d.can_undo() == cu && d.can_redo() == cr;
            match r.below(4) {
                0 => {
                    let out = catch_unwind(AssertUnwindSafe(|| cmd::run_ro(&mut d, &src))).unwrap_or_else(|_| panic!("seed {seed}: panic in run_ro {src:?}"));
                    assert!(!out.changed);
                    assert_eq!(snap(&d), before, "seed {seed}: run_ro changed the drawing: {src:?}");
                    assert!(same_extras(&d), "seed {seed}: run_ro changed state: {src:?}");
                }
                k => {
                    let dry = k == 1;
                    let out = catch_unwind(AssertUnwindSafe(|| cmd::run_tx(&mut d, &src, dry))).unwrap_or_else(|_| panic!("seed {seed}: panic in run_tx {src:?}"));
                    if !out.ok || dry {
                        failed += 1;
                        assert!(!out.changed);
                        assert_eq!(snap(&d), before, "seed {seed}: failed/dry run_tx changed the drawing: {src:?}\n{}", out.text);
                        assert!(same_extras(&d), "seed {seed}: failed/dry run_tx changed state: {src:?}");
                    } else if out.changed {
                        applied += 1;
                        let after = snap(&d);
                        assert_ne!(after, before, "seed {seed}: run_tx says changed but nothing did: {src:?}");
                        assert!(d.undo(), "seed {seed}: no undo step after {src:?}");
                        assert_eq!(snap(&d), before, "seed {seed}: one undo did not restore the state before {src:?}");
                        assert!(d.redo());
                        assert_eq!(snap(&d), after, "seed {seed}: redo did not reapply {src:?}");
                    } else {
                        assert_eq!(snap(&d).text, before.text, "seed {seed}: run_tx changed the drawing but says it did not: {src:?}");
                        assert_eq!(d.can_redo(), cr, "seed {seed}: no-op run_tx lost the redo history: {src:?}");
                    }
                }
            }
            while solid_cost(&d) > BUDGET && d.undo() {}
            check_doc(&d, seed, &src, false);
        }
    }
    assert!(applied > 50 && failed > 50, "too few interesting cases: applied={applied} failed={failed}");
}

#[test]
fn malformed_dxf_never_crashes() {
    let mut d = Doc::new();
    cmd::run(&mut d, "LA a 1; R 0,0 10,10; C 5,5 3; A 0,0 4 10 200; T 1,1 2 \"x\"; PL 0,0 3,4 6,0 c");
    let good = dxf::write(&d);
    let extra = "0\nSPLINE\n8\n0\n71\n3\n40\n0\n40\n0\n40\n1\n10\n0\n20\n0\n10\n1\n20\n1\n0\nMTEXT\n8\n0\n10\n0\n20\n0\n40\n1\n1\n\\S1^;\\P{\\f\n0\nINSERT\n2\nNOPE\n10\n0\n20\n0\n70\n1000000\n71\n1000000\n0\nTEXT\n1\n%%\\U+\n72\n9\n11\n1\n";
    let good = good.replace("0\nENDSEC\n0\nEOF", &format!("{extra}0\nENDSEC\n0\nEOF"));
    let lines: Vec<&str> = good.lines().collect();
    let scale: u64 = std::env::var("FUZZ_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    for seed in 1..=3000 * scale {
        let mut r = Rng(seed.wrapping_mul(0xD1B5_4A32_D192_ED03) | 1);
        let mut v: Vec<String> = lines.iter().map(|s| s.to_string()).collect();
        for _ in 0..1 + r.below(6) {
            if v.is_empty() {
                break;
            }
            let i = r.below(v.len());
            match r.below(6) {
                0 => v.truncate(i),
                1 => v[i] = r.pick(NUMS).to_string(),
                2 => v[i] = r.pick(&["0", "8", "10", "40", "70", "LINE", "ARC", "SPLINE", "BLOCK", "INSERT", "ENDBLK", "SECTION", "EOF", "", "-1", "nan", "inf"]).to_string(),
                3 => {
                    v.remove(i);
                }
                4 => {
                    let j = r.below(v.len());
                    v.swap(i, j);
                }
                _ => v.insert(i, r.pick(JUNK).to_string()),
            }
        }
        let src = v.join("\n");
        let res = catch_unwind(|| dxf::read(&src));
        assert!(res.is_ok(), "seed {seed}: DXF reader panicked");
        if let Ok(Ok((doc, _))) = res {
            let text = io::to_rcad(&doc);
            assert!(io::from_rcad(&text).is_ok(), "seed {seed}: imported DXF saves to a file that does not load:\n{text}");
        }
    }
    // random bytes, both decodings
    for seed in 1..=500u64 {
        let mut r = Rng(seed | 1);
        let bytes: Vec<u8> = (0..r.below(400)).map(|_| r.next() as u8).collect();
        let s = io::decode(&bytes);
        assert!(catch_unwind(|| dxf::read(&s)).is_ok());
    }
}

#[test]
fn point_parsing_is_total() {
    // every token the generator makes either parses to a finite point or errors
    let mut r = Rng(7);
    for _ in 0..20_000 {
        let t = token(&mut r);
        if let Ok(p) = cmd::parse_pt(&t, V2::default()) {
            assert!(p.x.is_finite() && p.y.is_finite(), "{t} -> {p:?}");
        }
    }
}

/// A random arithmetic expression, its value computed the same way the
/// parser does, and how deeply it nests (each sign or bracket is a level).
fn expr(r: &mut Rng, budget: &mut usize) -> (String, f64, usize) {
    const LEAVES: &[(&str, f64)] = &[("1", 1.0), ("2", 2.0), ("7", 7.0), ("2.5", 2.5), ("1e-3", 1e-3), ("0", 0.0), ("pi", std::f64::consts::PI)];
    let leaf = |r: &mut Rng| {
        let (s, v) = LEAVES[r.below(LEAVES.len())];
        (s.to_string(), v, 1)
    };
    if *budget == 0 {
        return leaf(r);
    }
    *budget -= 1;
    match r.below(6) {
        0 => leaf(r),
        1 => {
            let (s, v, d) = expr(r, budget);
            (format!("-{s}"), -v, d + 1)
        }
        2 => {
            let (s, v, d) = expr(r, budget);
            (format!("({s})"), v, d + 1)
        }
        3 => {
            // a long run of signs or brackets
            let k = r.below(400);
            let (s, v, d) = expr(r, budget);
            if r.below(2) == 0 {
                (format!("{}{s}", "-".repeat(k)), if k % 2 == 1 { -v } else { v }, d + k)
            } else {
                (format!("{}{s}{}", "(".repeat(k), ")".repeat(k)), v, d + k)
            }
        }
        _ => {
            let (a, va, da) = expr(r, budget);
            let (b, vb, db) = expr(r, budget);
            let (op, v) = match r.below(4) {
                0 => ('+', va + vb),
                1 => ('-', va - vb),
                2 => ('*', va * vb),
                _ => ('/', va / vb),
            };
            // bracketed as a whole, so a sign in front applies to all of it
            (format!("(({a}){op}({b}))"), v, da.max(db) + 2)
        }
    }
}

#[test]
fn numbers_parse_exactly_or_fail_without_crashing() {
    // test threads have small stacks: deep input must still be an error, not an abort
    let scale: u64 = std::env::var("FUZZ_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    let (mut deep, mut fine) = (0, 0);
    for seed in 1..=3000 * scale {
        let mut r = Rng(seed.wrapping_mul(0x8CB9_2BA7_2F3D_8DD7) | 1);
        let (s, v, depth) = expr(&mut r, &mut 12);
        let want = (depth <= 200 && v.is_finite()).then_some(v);
        let got = catch_unwind(|| cmd::num(&s)).unwrap_or_else(|_| panic!("seed {seed}: num panicked on {s:?}"));
        match (got, want) {
            (Ok(g), Some(w)) => {
                assert!(g == w || (g.is_nan() && w.is_nan()), "seed {seed}: {s:?} = {g}, expected {w}");
                fine += 1;
            }
            (Err(e), None) => {
                assert!(e.len() < 300, "seed {seed}: the error quotes the input cut short");
                deep += usize::from(depth > 200);
            }
            (g, w) => panic!("seed {seed}: {s:?} (depth {depth}) gave {g:?}, expected {w:?}"),
        }
        // the same number as a command argument
        let mut d = Doc::new();
        let o = catch_unwind(AssertUnwindSafe(|| cmd::run(&mut d, &format!("C 0,0 {s}")))).unwrap_or_else(|_| panic!("seed {seed}: C panicked"));
        assert_eq!(o.ok, want.is_some_and(|w| w > 0.0), "seed {seed}: C 0,0 {s}: {}", o.text);
        assert!(o.text.len() < 1000);
    }
    assert!(deep > 100 && fine > 100, "too few interesting cases: deep={deep} fine={fine}");
}

/// Corners x0, y0, x1, y1.
type Rect = (i64, i64, i64, i64);

/// Outlines nested inside one another, none touching: (corners, depth).
fn nested_rects(r: &mut Rng, (x0, y0, x1, y1): Rect, depth: usize, out: &mut Vec<(Rect, usize)>) {
    out.push(((x0, y0, x1, y1), depth));
    if depth == 3 || x1 - x0 < 40 || y1 - y0 < 40 {
        return;
    }
    // up to three children side by side, each in its own slot, clear of the edges
    let k = r.below(4) as i64;
    let w = (x1 - x0) / k.max(1);
    for i in 0..k {
        let (sx0, sx1) = (x0 + i * w, x0 + (i + 1) * w);
        let (m, top) = (2 + r.below(4) as i64, r.below(3) as i64);
        nested_rects(r, (sx0 + m, y0 + m, sx1 - m, y1 - m - top), depth + 1, out);
    }
}

#[test]
fn extrude_nests_outlines_even_odd() {
    let scale: u64 = std::env::var("FUZZ_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    for seed in 1..=60 * scale {
        let mut r = Rng(seed.wrapping_mul(0x94D0_49BB_1331_11EB) | 1);
        let mut rects = Vec::new();
        let n = 1 + r.below(3) as i64;
        for i in 0..n {
            nested_rects(&mut r, (i * 1000, 0, i * 1000 + 900, 600), 0, &mut rects);
        }
        // shuffled, so selection order says nothing about nesting
        for i in (1..rects.len()).rev() {
            rects.swap(i, r.below(i + 1));
        }
        let src: Vec<String> = rects.iter().map(|((a, b, c, e), _)| format!("R {a},{b} {c},{e}")).collect();
        let area: i64 = rects.iter().map(|((a, b, c, e), dp)| (c - a) * (e - b) * if dp % 2 == 0 { 1 } else { -1 }).sum();
        let roots = rects.iter().filter(|(_, dp)| dp % 2 == 0).count();
        let solids = |d: &Doc| d.ents().filter_map(|e| if let Shape::Solid(s) = &e.shape { Some(s.mesh().volume()) } else { None }).collect::<Vec<_>>();
        for (mode, count) in [("", roots), (" one", 1), (" each", rects.len())] {
            let mut d = Doc::new();
            assert!(cmd::run(&mut d, &src.join("; ")).ok);
            let o = cmd::run(&mut d, &format!("EXT #* 2{mode}"));
            assert!(o.ok, "seed {seed}{mode}: {}", o.text);
            let vols = solids(&d);
            assert_eq!(vols.len(), count, "seed {seed}{mode}: {src:?}");
            assert!(vols.iter().all(|&v| v > 0.0), "seed {seed}{mode}");
            if mode != " each" {
                let total: f64 = vols.iter().sum();
                assert!((total - 2.0 * area as f64).abs() <= 1e-9 * total.abs().max(1.0), "seed {seed}{mode}: {total} vs {}", 2 * area);
            }
        }
    }
}
