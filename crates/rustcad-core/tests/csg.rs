//! Property tests for the 3D kernel: random primitives under random
//! transforms, combined with booleans, must keep volume identities, give
//! closed meshes, read back from their text exactly, and stay fast on many
//! holes. Deterministic (fixed seeds).

use rustcad_core::fmt;
use rustcad_core::geom::{Affine, V2};
use rustcad_core::solid::{self, m_rot, parse, v3, Mesh, Op, Solid, V3};
use rustcad_core::v2;
use std::collections::HashMap;
use std::time::Instant;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn f(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.f()
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn pt(&mut self, r: f64) -> V3 {
        v3(self.range(-r, r), self.range(-r, r), self.range(-r, r))
    }
}

fn star(r: &mut Rng, c: V2, rmin: f64, rmax: f64, k: usize) -> Vec<V2> {
    let mut a: Vec<f64> = (0..k).map(|_| r.range(0.0, 360.0)).collect();
    a.sort_by(f64::total_cmp);
    a.dedup_by(|x, y| (*x - *y).abs() < 2.0);
    a.iter().map(|d| c + rustcad_core::geom::polar(r.range(rmin, rmax), *d)).collect()
}

fn prim(r: &mut Rng) -> Solid {
    match r.below(4) {
        0 => {
            let a = r.pt(30.0);
            let s = v3(r.range(2.0, 40.0), r.range(2.0, 40.0), r.range(2.0, 40.0));
            Solid::Box { a, b: a + s }
        }
        1 => Solid::Cyl { c: r.pt(30.0), r: r.range(2.0, 20.0), h: r.range(2.0, 40.0), n: 3 + r.below(62) as u32 },
        2 => Solid::Sph { c: r.pt(30.0), r: r.range(2.0, 20.0), n: 4 + r.below(28) as u32 },
        _ => {
            let c = r.pt(30.0).xy();
            let k = 3 + r.below(10) as usize;
            let mut loops = vec![star(r, c, 8.0, 20.0, k)];
            if loops[0].len() < 3 {
                loops[0] = vec![c, c + v2(10.0, 0.0), c + v2(0.0, 10.0)];
            }
            if r.below(2) == 0 && loops[0].len() >= 5 {
                let k = 3 + r.below(6) as usize;
                loops.push(star(r, c, 1.0, 4.0, k));
                if loops[1].len() < 3 {
                    loops.pop();
                }
            }
            Solid::Ext { loops, z0: r.range(-30.0, 30.0), h: r.range(2.0, 40.0) }
        }
    }
}

fn transformed(r: &mut Rng, s: Solid) -> Solid {
    let mut s = s;
    for _ in 0..r.below(3) {
        s = match r.below(6) {
            0 => s.transform3(&m_rot(['x', 'y', 'z'][r.below(3) as usize], r.range(-180.0, 180.0), r.pt(20.0))),
            1 => s.transform2(&Affine::rotate_about(r.pt(20.0).xy(), r.range(-180.0, 180.0))),
            2 => s.transform2(&Affine::mirror(r.pt(20.0).xy(), r.pt(20.0).xy())),
            3 => s.transform2(&Affine::scale_about(r.pt(20.0).xy(), r.range(0.5, 2.0))),
            4 => s.transform2(&Affine::scale_xy(r.range(0.5, 2.0), r.range(0.5, 2.0))),
            _ => s.transform2(&Affine::translate(r.pt(10.0).xy())).move_z(r.range(-10.0, 10.0)),
        };
    }
    s
}

fn rand_solid(r: &mut Rng) -> Solid {
    let p = prim(r);
    let s = transformed(r, p);
    assert!(s.is_valid(), "{}", s.expr(4));
    s
}

fn b(op: Op, a: &Solid, c: &Solid) -> Solid {
    Solid::Bool { op, a: Box::new(a.clone()), b: Box::new(c.clone()) }
}

fn vol(s: &Solid) -> f64 {
    let v = s.mesh().volume();
    assert!(v.is_finite(), "non-finite volume for {}", s.expr(6));
    v
}

// ------------------------------------------------------------- closure

#[test]
fn densely_spaced_extrusion_edges_form_a_closed_comb() {
    let mut ring = vec![v2(-5., 1.)];
    for i in 0..32 {
        let y = 1. + f64::from(i) / 64.;
        ring.extend([v2(0., y), v2(1000., 1000. + y), v2(1000., 1000. + y + 1./128.), v2(0., y + 1./128.)]);
    }
    let top = ring.last().unwrap().y;
    ring.push(v2(-5., top));
    let mesh = Solid::Ext { loops: vec![ring], z0: 0., h: 1. }.mesh();
    let (_, unbalanced, nonmanifold) = closure(&mesh, false);
    assert_eq!((unbalanced, nonmanifold), (0, 0));
    let expected = 5. * (top - 1.) + 32. * 1000. / 128.;
    assert!((mesh.volume() - expected).abs() < 1e-8);
}

/// Edge balance after welding and cutting edges at vertices that lie on
/// them: (edge pieces, unbalanced pieces, pieces not shared by exactly two
/// triangles). A closed, consistently oriented mesh has no unbalanced pieces.
fn closure(m: &Mesh, tsplit: bool) -> (usize, usize, usize) {
    let (n, bad, nm, _) = closure_detail(m, tsplit);
    (n, bad, nm)
}

fn closure_detail(m: &Mesh, tsplit: bool) -> (usize, usize, usize, Vec<(V3, V3, i32)>) {
    let bb = m.bbox();
    if bb.is_empty() {
        return (0, 0, 0, Vec::new());
    }
    // the kernel welds within 1e-9 of the largest coordinate (at least 1)
    let scale = [bb.min.x, bb.min.y, bb.min.z, bb.max.x, bb.max.y, bb.max.z].iter().fold(1.0f64, |m, v| m.max(v.abs()));
    let tol = if tsplit { 1e-9 } else { 0.5e-9 } * scale;
    // weld within tol on a hash grid
    let mut grid: HashMap<(i64, i64, i64), Vec<usize>> = HashMap::new();
    let mut verts: Vec<V3> = Vec::new();
    let mut weld = |p: V3| -> usize {
        let k = ((p.x / tol).floor() as i64, (p.y / tol).floor() as i64, (p.z / tol).floor() as i64);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(v) = grid.get(&(k.0 + dx, k.1 + dy, k.2 + dz)) {
                        for &i in v {
                            if (verts[i] - p).len() <= tol {
                                return i;
                            }
                        }
                    }
                }
            }
        }
        verts.push(p);
        grid.entry(k).or_default().push(verts.len() - 1);
        verts.len() - 1
    };
    let tris: Vec<[usize; 3]> = m.tris.iter().map(|t| [weld(t[0]), weld(t[1]), weld(t[2])]).collect();
    let mut by_x: Vec<usize> = (0..verts.len()).collect();
    by_x.sort_by(|a, b| verts[*a].x.total_cmp(&verts[*b].x));
    let xs: Vec<f64> = by_x.iter().map(|i| verts[*i].x).collect();
    let mut net: HashMap<(usize, usize), (i32, u32)> = HashMap::new();
    for t in &tris {
        for e in 0..3 {
            let (i, j) = (t[e], t[(e + 1) % 3]);
            if i == j {
                continue;
            }
            let (p, q) = (verts[i], verts[j]);
            let d = q - p;
            let l2 = d.dot(d);
            let mut cuts: Vec<(f64, usize)> = vec![(0.0, i), (1.0, j)];
            if tsplit {
                let lo = xs.partition_point(|x| *x < p.x.min(q.x) - tol);
                let hi = xs.partition_point(|x| *x <= p.x.max(q.x) + tol);
                for &k in &by_x[lo..hi] {
                    if k == i || k == j {
                        continue;
                    }
                    let s = (verts[k] - p).dot(d) / l2;
                    if s <= 0.0 || s >= 1.0 {
                        continue;
                    }
                    if (p + d * s - verts[k]).len() <= tol {
                        cuts.push((s, k));
                    }
                }
                cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
            }
            for w in cuts.windows(2) {
                let (u, v) = (w[0].1, w[1].1);
                if u == v {
                    continue;
                }
                let e = net.entry((u.min(v), u.max(v))).or_default();
                e.0 += if u < v { 1 } else { -1 };
                e.1 += 1;
            }
        }
    }
    let bad = net.values().filter(|e| e.0 != 0).count();
    let nonman = net.values().filter(|e| e.1 != 2).count();
    let list = net.iter().filter(|e| e.1 .0 != 0).map(|(k, e)| (verts[k.0], verts[k.1], e.0)).collect();
    (net.len(), bad, nonman, list)
}

// ------------------------------------------------------------- tests

#[test]
fn random_booleans_keep_volume_identities_and_close() {
    let mut r = Rng(0x9e37_79b9_7f4a_7c15);
    let cases = 250;
    let (mut fails, mut open_meshes, mut pieces, mut bad_pieces, mut nonman_meshes) = (Vec::new(), 0, 0, 0, 0);
    let t0 = Instant::now();
    for case in 0..cases {
        let a = rand_solid(&mut r);
        // half the time make B overlap A for sure by centring it on A
        let mut c = rand_solid(&mut r);
        if r.below(2) == 0 {
            let (ba, bc) = (a.bbox3(), c.bbox3());
            let d = (ba.min + ba.max) * 0.5 - (bc.min + bc.max) * 0.5 + r.pt(5.0);
            c = c.transform2(&Affine::translate(d.xy())).move_z(d.z);
        }
        let (va, vc) = (vol(&a), vol(&c));
        assert!(va > 0.0 && vc > 0.0, "case {case}: {va} {vc}");
        let (vu, vi, vs) = (vol(&b(Op::Union, &a, &c)), vol(&b(Op::Inter, &a, &c)), vol(&b(Op::Sub, &a, &c)));
        let tol = 1e-6 * (va + vc);
        let ok = vu >= -tol && vi >= -tol && vs >= -tol && (vu + vi - va - vc).abs() <= tol && (vs - (va - vi)).abs() <= tol && vu + tol >= va.max(vc) && vi <= va.min(vc) + tol;
        if !ok {
            fails.push(format!("case {case}: A={} B={} vA={va} vB={vc} u={vu} i={vi} s={vs}", a.expr(9), c.expr(9)));
        }
        for op in [Op::Union, Op::Inter, Op::Sub] {
            let m = b(op, &a, &c).mesh();
            let (n, bad, nm) = closure(&m, true);
            pieces += n;
            bad_pieces += bad;
            if bad > 0 {
                open_meshes += 1;
                if open_meshes <= 3 {
                    eprintln!("open mesh case {case} {op:?}: {bad}/{n} edge pieces unbalanced; A={} B={}", a.expr(fmt::EXACT), c.expr(fmt::EXACT));
                    for e in closure_detail(&m, true).3.iter().take(5) {
                        eprintln!("  {:?} -> {:?} net {}", e.0, e.1, e.2);
                    }
                }
            }
            if nm > 0 {
                // only extrusions of self-touching profiles have edges where
                // two parts meet along a line; booleans must add none of their own
                nonman_meshes += 1;
                assert!(closure(&a.mesh(), true).2 + closure(&c.mesh(), true).2 > 0, "case {case} {op:?}: {nm} non-manifold edges from manifold inputs");
            }
        }
    }
    eprintln!(
        "random booleans: {cases} pairs in {:.2?}; identity failures {}; open meshes {open_meshes}/{} ({bad_pieces}/{pieces} edge pieces unbalanced); meshes with non-manifold edges {nonman_meshes}",
        t0.elapsed(),
        fails.len(),
        3 * cases
    );
    assert!(fails.is_empty(), "{} volume identity failures:\n{}", fails.len(), fails.join("\n"));
    assert_eq!(open_meshes, 0, "meshes must be closed after T-junction splitting");
}

#[test]
fn primitives_are_closed_and_oriented() {
    let mut r = Rng(12345);
    for _ in 0..200 {
        let s = rand_solid(&mut r);
        let m = s.mesh();
        assert!(m.volume() > 0.0, "{}", s.expr(6));
        let (n, bad, _) = closure(&m, true);
        assert_eq!(bad, 0, "{} open: {bad}/{n}", s.expr(9));
    }
}

#[test]
fn meshes_have_no_t_junctions_or_degenerate_triangles() {
    // after the kernel's own clean-up, edges match without any splitting
    let mut r = Rng(777);
    let (mut raw_bad, mut total, mut degen) = (0, 0, 0);
    for _ in 0..120 {
        let a = rand_solid(&mut r);
        let c = rand_solid(&mut r);
        for op in [Op::Union, Op::Inter, Op::Sub] {
            let m = b(op, &a, &c).mesh();
            let (n, bad, _) = closure(&m, false);
            raw_bad += bad;
            total += n;
            degen += m.tris.iter().filter(|t| (t[1] - t[0]).cross(t[2] - t[0]).len() <= 1e-12).count();
        }
    }
    eprintln!("without T-junction splitting: {raw_bad}/{total} edges unbalanced; {degen} zero-area triangles");
    assert_eq!(raw_bad, 0);
    assert_eq!(degen, 0);
}

#[test]
fn text_round_trips_and_remeshes_identically() {
    let mut r = Rng(4242);
    let none = |s: &str| -> Result<Solid, String> { Err(format!("no {s}")) };
    for _ in 0..200 {
        let a = rand_solid(&mut r);
        let c = rand_solid(&mut r);
        let ops = [Op::Union, Op::Sub, Op::Inter];
        let s = b(ops[r.below(3) as usize], &a, &b(ops[r.below(3) as usize], &c, &rand_solid(&mut r)));
        for x in [&a, &c, &s] {
            let t = x.expr(fmt::EXACT);
            let back = parse(&t, &none).unwrap_or_else(|e| panic!("{t}: {e}"));
            assert_eq!(&back, x, "{t}");
            assert_eq!(back.expr(fmt::EXACT), t);
            assert_eq!(back.mesh().volume().to_bits(), x.mesh().volume().to_bits(), "{t}");
        }
    }
}

#[test]
fn coplanar_and_identical_operands() {
    let p = |s: &str| parse(s, &|r| Err(format!("no {r}"))).unwrap();
    let v = |s: &str| {
        let m = p(s).mesh();
        let (n, bad, _) = closure(&m, true);
        assert_eq!(bad, 0, "{s}: {bad}/{n} open");
        m.volume()
    };
    let near = |a: f64, b: f64| (a - b).abs() <= 1e-6 * b.abs().max(1.0);
    let shapes = ["box(0,0,0 10,20,30)", "cyl(1,2,3 7 9)", "sph(1,2,3 5)", "ext(0 5 0,0 10,0 10,10 5,4 0,10 / 2,2 3,2 3,3)", "(box(0,0,0 10,10,10) - cyl(5,5,-1 3 12)) | rx(33) | rz(17)"];
    for s in shapes {
        let va = v(s);
        assert!(near(v(&format!("{s} + ({s})")), va), "{s} u itself");
        assert!(near(v(&format!("{s} & ({s})")), va), "{s} n itself");
        assert!(v(&format!("{s} - ({s})")).abs() <= 1e-6 * va, "{s} - itself");
        assert_eq!(p(&format!("{s} - ({s})")).mesh().tris.len(), 0, "{s} - itself leaves no triangles");
    }
    // touching boxes: face, edge, corner
    assert!(near(v("box(0,0,0 10,10,10) + box(10,0,0 20,10,10)"), 2000.0));
    assert!(near(v("box(0,0,0 10,10,10) + box(10,2,3 20,7,8)"), 1250.0));
    assert!(v("box(0,0,0 10,10,10) & box(10,0,0 20,10,10)").abs() < 1e-9);
    assert!(near(v("box(0,0,0 10,10,10) - box(10,0,0 20,10,10)"), 1000.0));
    assert!(near(v("box(0,0,0 10,10,10) + box(10,10,0 20,20,10)"), 2000.0));
    assert!(near(v("box(0,0,0 10,10,10) + box(10,10,10 20,20,20)"), 2000.0));
    // shared faces, flush holes and pockets
    assert!(near(v("box(0,0,0 10,10,10) - box(0,0,0 5,10,10)"), 500.0));
    assert!(near(v("box(0,0,0 10,10,10) + box(0,0,0 5,10,10)"), 1000.0));
    assert!(near(v("box(0,0,0 10,10,10) & box(0,0,0 5,10,10)"), 500.0));
    assert!(near(v("box(0,0,0 10,10,10) - box(2,2,5 8,8,10)"), 1000.0 - 180.0));
    let cyl = p("cyl(5,5,0 3 10)").mesh().volume();
    assert!(near(v("box(0,0,0 10,10,10) - cyl(5,5,0 3 10)"), 1000.0 - cyl));
    assert!(near(v("box(0,0,0 10,10,10) + cyl(5,5,10 3 10)"), 1000.0 + cyl));
    // stacked unions that share faces in a row
    assert!(near(v("box(0,0,0 1,1,1) + box(1,0,0 2,1,1) + box(2,0,0 3,1,1) + box(0,1,0 3,2,1)"), 6.0));
}

fn plate(holes: usize, n: u32) -> Solid {
    let mut s = Solid::Box { a: v3(0.0, 0.0, 0.0), b: v3(400.0, 300.0, 10.0) };
    let cols = (holes as f64).sqrt().ceil() as usize;
    for k in 0..holes {
        let (i, j) = (k % cols, k / cols);
        let c = v3(20.0 + 360.0 * (i as f64 + 0.5) / cols as f64, 20.0 + 260.0 * (j as f64 + 0.5) / cols as f64, -1.0);
        s = Solid::Bool { op: Op::Sub, a: Box::new(s), b: Box::new(Solid::Cyl { c, r: 4.0, h: 12.0, n }) };
    }
    s
}

#[test]
fn many_holes_are_fast_and_exact() {
    for (holes, n, limit) in [(50usize, 48u32, 1.0f64), (200, 24, 3.0)] {
        let s = plate(holes, n);
        assert!(s.is_valid());
        let t0 = Instant::now();
        let m = s.mesh();
        let dt = t0.elapsed().as_secs_f64();
        let one = Solid::Cyl { c: v3(0.0, 0.0, 0.0), r: 4.0, h: 10.0, n }.mesh().volume();
        let want = 400.0 * 300.0 * 10.0 - holes as f64 * one;
        let got = m.volume();
        let (_, bad, _) = closure(&m, true);
        eprintln!("plate - {holes} holes of {n} facets: {dt:.3}s, {} triangles, volume {got} (want {want}), {bad} open edges", m.tris.len());
        assert!((got - want).abs() < 1e-6 * want, "{got} vs {want}");
        assert_eq!(bad, 0);
        let limit = if cfg!(debug_assertions) { limit * 30.0 } else { limit };
        assert!(dt < limit, "{holes} holes took {dt:.3}s");
    }
}

#[test]
fn deep_trees_do_not_overflow() {
    // a long mixed chain, in a test thread's small stack
    let mut s = Solid::Box { a: v3(0.0, 0.0, 0.0), b: v3(1000.0, 10.0, 10.0) };
    for k in 0..399 {
        let x = 1.0 + 2.5 * k as f64;
        s = Solid::Bool { op: if k % 3 == 2 { Op::Union } else { Op::Sub }, a: Box::new(s), b: Box::new(Solid::Box { a: v3(x, -1.0, 5.0), b: v3(x + 1.0, 11.0, 15.0) }) };
    }
    assert!(s.is_valid());
    let t0 = Instant::now();
    let m = s.mesh();
    let t = s.expr(fmt::EXACT);
    let back = parse(&t, &|r| Err(format!("no {r}"))).unwrap();
    assert_eq!(back, s);
    eprintln!("399-term chain: {:.3}s, {} triangles", t0.elapsed().as_secs_f64(), m.tris.len());
    // 266 slots of 1x10x5 cut, 133 blocks of 1x12x10 added, each of which
    // already shares 1x10x5 with the bar
    let want = 1000.0 * 100.0 - 266.0 * 50.0 + 133.0 * (120.0 - 50.0);
    assert!((m.volume() - want).abs() < 1e-6 * want, "{} vs {want}", m.volume());
    assert_eq!(closure(&m, true).1, 0);
    // nested brackets deeper than the reader allows are refused, not a crash
    let mut e = String::from("box(0,0,0 1,1,1)");
    for _ in 0..200 {
        e = format!("box(0,0,0 1,1,1) - ({e})");
    }
    assert!(parse(&e, &|r| Err(format!("no {r}"))).is_err());
    // and so is a tree nested deeper than the limit, built directly
    let unit = || Solid::Box { a: v3(0.0, 0.0, 0.0), b: v3(1.0, 1.0, 1.0) };
    let mut n = unit();
    for _ in 0..450 {
        n = Solid::Bool { op: Op::Union, a: Box::new(unit()), b: Box::new(n) };
    }
    assert!(!n.is_valid(), "nesting deeper than the limit is refused");
    assert!(n.complexity_error().is_some_and(|e| e.contains("nested")), "{:?}", n.complexity_error());
}

/// `box - cyl - cyl ...` with `holes` holes on a square grid, as text.
fn perforated(holes: usize) -> String {
    let cols = (holes as f64).sqrt().ceil() as usize;
    let mut e = format!("box(0,0,0 {},{},5)", 10 * cols + 10, 10 * cols + 10);
    for k in 0..holes {
        e.push_str(&format!(" - cyl({},{},-1 3 7)", 10 + 10 * (k % cols), 10 + 10 * (k / cols)));
    }
    e
}

#[test]
fn long_chains_have_no_low_term_limit() {
    let none = |s: &str| -> Result<Solid, String> { Err(format!("no {s}")) };
    // a 20x20 perforated plate: 401 terms in one chain
    let s = parse(&perforated(400), &none).unwrap_or_else(|e| panic!("400 holes refused: {e}"));
    let t0 = Instant::now();
    let m = s.mesh();
    let dt = t0.elapsed().as_secs_f64();
    let one = parse("cyl(0,0,0 3 5)", &none).unwrap().mesh().volume();
    let want = 210.0 * 210.0 * 5.0 - 400.0 * one;
    eprintln!("plate - 400 holes: {dt:.3}s, {} triangles, volume {}", m.tris.len(), m.volume());
    assert!((m.volume() - want).abs() < 1e-6 * want, "{} vs {want}", m.volume());
    assert_eq!(closure(&m, true).1, 0);
    let limit = if cfg!(debug_assertions) { 60.0 } else { 2.0 };
    assert!(dt < limit, "400 holes took {dt:.3}s");
    // up to MAX_TERMS operands: read, checked, copied, compared, written and
    // dropped without recursing down the chain, in a small stack
    let at_limit = perforated(solid::MAX_TERMS - 1);
    let over = perforated(solid::MAX_TERMS);
    let worker = std::thread::Builder::new().stack_size(256 * 1024).spawn(move || {
        let s = parse(&at_limit, &none).unwrap_or_else(|e| panic!("{} terms refused: {e}", solid::MAX_TERMS));
        assert!(s.is_valid() && s.complexity_error().is_none());
        let c = s.clone();
        assert!(c == s);
        assert_eq!(s.expr(fmt::EXACT), at_limit);
        assert!(s.bbox3().max.x > 999.0);
        let moved = s.transform2(&Affine::rotate_about(v2(0.0, 0.0), 90.0)).move_z(1.0).transform3(&m_rot('x', 10.0, v3(0.0, 0.0, 0.0)));
        assert!(moved.is_valid());
        // one operand more (as a command could build) is sound geometry
        // but too long to keep, and says so rather than "degenerate"
        let long = Solid::Bool { op: Op::Sub, a: Box::new(s.clone()), b: Box::new(parse("cyl(5,5,-1 1 7)", &none).unwrap()) };
        assert!(long.is_valid());
        let why = long.complexity_error().unwrap_or_default();
        assert!(why.contains("terms") && why.contains(&solid::MAX_TERMS.to_string()), "{why}");
        drop((s, c, moved, long));
        let e = parse(&over, &none).unwrap_err();
        assert!(e.contains("too many terms") && e.contains(&solid::MAX_TERMS.to_string()), "{e}");
    });
    worker.unwrap().join().expect("long chains overflowed a small stack");
}

#[test]
fn long_unions_of_curved_parts_stay_small_and_fast() {
    // overlapping spheres in a row: each adds only a thin band of surface
    let none = |s: &str| -> Result<Solid, String> { Err(format!("no {s}")) };
    let ball = |i: usize| format!("sph({i},{:.4},0 5)", 5.0 * (i as f64 / 10.0).sin());
    let row = |r: std::ops::Range<usize>| r.map(ball).collect::<Vec<_>>().join(" + ");
    let s = parse(&row(0..100), &none).unwrap();
    let t0 = Instant::now();
    let m = s.mesh();
    let dt = t0.elapsed().as_secs_f64();
    let one = parse("sph(0,0,0 5)", &none).unwrap().mesh().tris.len();
    eprintln!("100 overlapping spheres: {dt:.3}s, {} triangles ({one} in one sphere)", m.tris.len());
    assert_eq!(closure(&m, true).1, 0);
    // (cut pieces left as they were, this was over 700 spheres' worth)
    assert!(m.tris.len() < 80 * one, "{} triangles for 100 spheres", m.tris.len());
    // the pieces of a facet that is kept in part are joined again: two
    // spheres take little more than one, and each further one adds a band
    let two = parse("sph(0,0,0 5) + sph(1,0,0 5)", &none).unwrap().mesh();
    let three = parse("sph(0,0,0 5) + sph(1,0,0 5) + sph(2,0,0 5)", &none).unwrap().mesh();
    eprintln!("2 spheres: {} triangles, 3: {}", two.tris.len(), three.tris.len());
    assert!(two.tris.len() < one * 3 / 2 && three.tris.len() - two.tris.len() < one / 2, "{} {}", two.tris.len(), three.tris.len());
    assert_eq!(closure(&two, true).1 + closure(&three, true).1, 0);
    let row_x = |n: usize| (0..n).map(|i| format!("sph({i},0,0 5)")).collect::<Vec<_>>().join(" + ");
    let straight = parse(&row_x(100), &none).unwrap().mesh();
    assert!(straight.tris.len() < 30 * one, "{} triangles for 100 spheres in a line", straight.tris.len());
    // grouped differently, the same union measures the same
    let halves = parse(&format!("{} + ({})", row(0..50), row(50..100)), &none).unwrap().mesh().volume();
    assert!((halves - m.volume()).abs() < 1e-9 * m.volume(), "{halves} vs {}", m.volume());
    let limit = if cfg!(debug_assertions) { 60.0 } else { 2.0 };
    assert!(dt < limit, "100 spheres took {dt:.3}s");
}

#[test]
fn degenerate_and_extreme_inputs() {
    let none = |s: &str| -> Result<Solid, String> { Err(format!("no {s}")) };
    for s in [
        "box(0,0,0 1e-13,1,1)",
        "box(0,0,0 nan,1,1)",
        "box(0,0,0 1e300,1,1)",
        "box(1e20,0,0 1e20+1,1,1)",
        "cyl(0,0,0 1e-20 5)",
        "cyl(0,0,0 1 1e300)",
        "sph(0,0,0 0)",
        "ext(0 1 0,0 1,0 2,0)",
        "ext(0 1 0,0 1,1 1,1 0,0)",
        "box(0,0,0 1,1,1) | xf(0 0 0 0 0 0 0 0 0 0 0 0)",
        "box(0,0,0 1,1,1) | xf(1e14 0 0 0 0 1e14 0 0 0 0 1e14 0)",
        "box(0,0,0 1,1,1) | sc(0)",
        "box(0,0,0 1,1,1) | sc(1e-30)",
        "cyl(0,0,0 1 1 2000)",
        "sph(0,0,0 1 3)",
    ] {
        assert!(parse(s, &none).is_err(), "{s} should be refused");
    }
    // accepted extremes mesh without panics or NaN
    let ok = [
        "box(0,0,0 1e-6,1e-6,1e-6) - box(0,0,0 0.5e-6,1e-6,1e-6)",
        "box(1e8,1e8,1e8 1e8+100,1e8+100,1e8+100) - cyl(1e8+50,1e8+50,1e8-1 10 102)",
        "box(-1e8,-1e8,-1e8 1e8,1e8,1e8) - sph(0,0,0 1e7)",
        "cyl(0,0,0 1 1 1024) + sph(0,0,0 1 512)",
        "ext(0 1 0,0 10,0 10,10 0,10 / 0,0 10,0 10,10 0,10)",
        "box(0,0,0 1,1,1) - box(0.5,0.5,0.5 0.5000001,0.5000001,0.5000001)",
        "box(0,0,0 10,10,10) - box(0,0,0 10,10,10.000000001)",
        "box(0,0,0 1,1,1) | xf(1 0 0 0 0 1 0 0 0 0 1e-6 0)",
    ];
    // far from the origin the same part measures the same
    let near = parse("box(0,0,0 100,100,100) - cyl(50,50,-1 10 102)", &none).unwrap().mesh().volume();
    for o in [1e3, 1e6, 1e8] {
        let far = parse(&format!("(box(0,0,0 100,100,100) - cyl(50,50,-1 10 102)) | mv({o},{o},{o})"), &none).unwrap().mesh().volume();
        assert!((far - near).abs() < 1e-5 * near, "at {o}: {far} vs {near}");
    }
    for s in ok {
        match parse(s, &none) {
            Ok(x) => {
                let m = x.mesh();
                let v = m.volume();
                assert!(v.is_finite() && v >= -1e-9 * x.bbox3().size().x.powi(3).max(1.0), "{s}: {v}");
                assert!(m.tris.iter().flatten().all(|p| p.x.is_finite() && p.y.is_finite() && p.z.is_finite()), "{s}");
                eprintln!("{s}: volume {v}, {} triangles", m.tris.len());
                assert_eq!(closure(&m, false).1, 0, "{s} open");
            }
            Err(e) => eprintln!("{s}: refused ({e})"),
        }
    }
}

#[test]
fn stl_and_obj_writers() {
    let p = |s: &str| parse(s, &|r| Err(format!("no {r}"))).unwrap();
    let a = p("box(0,0,0 10,10,10) - cyl(5,5,-1 3 12)").mesh();
    let c = p("sph(30,0,0 4)").mesh();
    let n = a.tris.len() + c.tris.len();
    let stl = solid::to_stl(&[p("box(0,0,0 10,10,10) - cyl(5,5,-1 3 12)").mesh(), p("sph(30,0,0 4)").mesh()]);
    assert_eq!(stl.len(), 84 + 50 * n);
    assert!(!stl[..80].starts_with(b"solid"), "binary STL header must not start with 'solid'");
    assert_eq!(u32::from_le_bytes(stl[80..84].try_into().unwrap()) as usize, n);
    let f = |o: usize| f32::from_le_bytes(stl[o..o + 4].try_into().unwrap()) as f64;
    let mut vol = 0.0;
    for (k, t) in a.tris.iter().chain(&c.tris).enumerate() {
        let o = 84 + 50 * k;
        let nrm = v3(f(o), f(o + 4), f(o + 8));
        assert!((nrm.len() - 1.0).abs() < 1e-5, "normal {k} not unit: {nrm:?}");
        let vs: Vec<V3> = (0..3).map(|i| v3(f(o + 12 + 12 * i), f(o + 16 + 12 * i), f(o + 20 + 12 * i))).collect();
        for i in 0..3 {
            assert!((vs[i] - t[i]).len() < 1e-4);
        }
        let geo = (vs[1] - vs[0]).cross(vs[2] - vs[0]).norm();
        assert!(geo.dot(nrm) > 0.99, "normal {k} disagrees with winding");
        assert_eq!(&stl[o + 48..o + 50], &[0, 0]);
        vol += vs[0].dot(vs[1].cross(vs[2])) / 6.0;
    }
    assert!((vol - (a.volume() + c.volume())).abs() < 1e-3);

    let obj = solid::to_obj(&[("plate".into(), a), ("ball".into(), c)]);
    let (mut nv, mut objs) = (0usize, Vec::new());
    let mut verts: Vec<V3> = Vec::new();
    let mut ovol = 0.0;
    for line in obj.lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        match w.first() {
            Some(&"o") => objs.push(w[1].to_string()),
            Some(&"v") => {
                nv += 1;
                verts.push(v3(w[1].parse().unwrap(), w[2].parse().unwrap(), w[3].parse().unwrap()));
            }
            Some(&"f") => {
                let ix: Vec<usize> = w[1..].iter().map(|s| s.parse().unwrap()).collect();
                assert_eq!(ix.len(), 3);
                assert!(ix.iter().all(|i| *i >= 1 && *i <= nv), "face indices must be 1-based and refer to earlier vertices: {line}");
                let t: Vec<V3> = ix.iter().map(|i| verts[i - 1]).collect();
                ovol += t[0].dot(t[1].cross(t[2])) / 6.0;
            }
            _ => {}
        }
    }
    assert_eq!(objs, ["plate", "ball"]);
    let want = p("box(0,0,0 10,10,10) - cyl(5,5,-1 3 12)").mesh().volume() + p("sph(30,0,0 4)").mesh().volume();
    assert!((ovol - want).abs() < 1e-3 * want, "{ovol} vs {want}");
    // names with spaces must stay one token
    let obj = solid::to_obj(&[("my part".into(), p("box(0,0,0 1,1,1)").mesh())]);
    let oline = obj.lines().find(|l| l.starts_with("o ")).unwrap();
    assert_eq!(oline.split_whitespace().count(), 2, "{oline}");
}

#[test]
fn finely_faceted_booleans_stay_fast_and_closed() {
    let p = |s: &str| parse(s, &|r| Err(format!("no {r}"))).unwrap();
    // spheres of 512 facets are 131k polygons each; coincident poles and
    // nearly tangent fans are the hard part
    for (e, limit) in [
        ("sph(0,0,0 1 512) - sph(0.3,0.1,0.05 1 512)", 3.0),
        ("sph(0,0,0 1 512) + (sph(0,0,0 1 512) | rz(0.3))", 5.0),
        ("cyl(0,0,0 1 1 1024) + sph(0,0,0 1 512)", 3.0),
    ] {
        let t0 = Instant::now();
        let m = p(e).mesh();
        let mut dt = t0.elapsed().as_secs_f64();
        let limit = if cfg!(debug_assertions) { limit * 30.0 } else { limit };
        if dt >= limit {
            // a busy machine can slow one run down; a slow algorithm is slow every time
            let t0 = Instant::now();
            drop(p(e).mesh());
            dt = dt.min(t0.elapsed().as_secs_f64());
        }
        let (n, bad, nm) = closure(&m, false);
        let degen = m.tris.iter().filter(|t| (t[1] - t[0]).cross(t[2] - t[0]).len() <= 1e-12).count();
        eprintln!("{e}: {dt:.3}s, {} triangles, {bad}/{n} open edges, {nm} non-manifold, {degen} zero-area", m.tris.len());
        assert_eq!(bad, 0, "{e}");
        assert!(dt < limit, "{e} took {dt:.3}s");
    }
    let (a, c) = ("sph(0,0,0 1 256)", "sph(0.3,0.1,0.05 1 256)");
    let v = |s: String| p(&s).mesh().volume();
    let (va, vc) = (v(a.into()), v(c.into()));
    let (vu, vi, vs) = (v(format!("{a} + {c}")), v(format!("{a} & {c}")), v(format!("{a} - {c}")));
    assert!((vu + vi - va - vc).abs() < 1e-9 * (va + vc), "{vu} {vi} {va} {vc}");
    assert!((vs - (va - vi)).abs() < 1e-9 * va);
}

#[test]
fn crossing_and_touching_profiles_extrude_closed() {
    let p = |s: &str| parse(s, &|r| Err(format!("no {r}"))).unwrap();
    for (e, want) in [
        // bow tie: two triangles meeting at a point
        ("ext(0 1 0,0 10,10 10,0 0,10)", 50.0),
        // hole crossing the outline: even-odd keeps the lens-free parts
        ("ext(0 2 0,0 10,0 10,10 0,10 / 5,2 15,2 15,8 5,8)", 2.0 * (100.0 - 30.0 + 60.0 - 30.0)),
        // hole touching the outline along an edge
        ("ext(0 1 0,0 10,0 10,10 0,10 / 0,2 4,2 4,8 0,8)", 76.0),
        // a loop running over itself
        ("ext(0 1 0,0 10,0 10,10 0,10 0,0 10,0 10,10 0,10)", 0.0),
    ] {
        match parse(e, &|r| Err(format!("no {r}"))) {
            Ok(_) => {
                let m = p(e).mesh();
                let (n, bad, _) = closure(&m, false);
                assert_eq!(bad, 0, "{e}: {bad}/{n} open");
                assert!((m.volume() - want).abs() < 1e-9 * want.max(1.0), "{e}: {} vs {want}", m.volume());
            }
            Err(_) => assert_eq!(want, 0.0, "{e} refused"),
        }
    }
}

#[test]
fn turned_and_mirrored_facets_follow_the_solid() {
    let none = |s: &str| -> Result<Solid, String> { Err(format!("no {s}")) };
    let p = |s: &str| parse(s, &none).unwrap_or_else(|e| panic!("{s}: {e}"));
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9 * b.abs().max(1.0);
    // a triangular prism turned 60 degrees points to -x, like the same profile as ext
    for e in ["cyl(0,0,0 10 5 3) | rz(60)", "ext(0 5 10,0 -5,8.660254037844386 -5,-8.660254037844386) | rz(60)"] {
        let bb = p(e).mesh().bbox();
        assert!(near(bb.min.x, -10.0) && near(bb.max.x, 5.0), "{e}: x {} .. {}", bb.min.x, bb.max.x);
    }
    // mirrored about the y axis too
    let m = p("cyl(0,0,0 10 5 3)").transform2(&Affine::mirror(v2(0.0, 0.0), v2(0.0, 1.0)));
    let bb = m.mesh().bbox();
    assert!(near(bb.min.x, -10.0) && near(bb.max.x, 5.0), "mirrored: x {} .. {}", bb.min.x, bb.max.x);
    assert!(m.mesh().volume() > 0.0 && closure(&m.mesh(), true).1 == 0, "mirroring keeps the mesh closed and outward");
    // a hex prism less itself turned 30 degrees leaves its six tips
    let hex = p("cyl(0,0,0 10 5 6)").mesh().volume();
    let tips = p("cyl(0,0,0 10 5 6) - (cyl(0,0,0 10 5 6) | rz(30))").mesh();
    // the overlap is a dodecagon of inradius 10 cos 30
    let ri: f64 = 10.0 * 30f64.to_radians().cos();
    let dodecagon = 12.0 * ri * ri * 15f64.to_radians().tan() * 5.0;
    assert!(near(tips.volume(), hex - dodecagon), "{} vs {}", tips.volume(), hex - dodecagon);
    assert_eq!(closure(&tips, true).1, 0);
    // a coarse sphere turned in the plan agrees with the same turn as a matrix
    let a = p("sph(0,0,0 10 4) - (sph(0,0,0 10 4) | rz(45))").mesh().volume();
    let b = p("sph(0,0,0 10 4) - (sph(0,0,0 10 4) | xf(0.7071067811865476 -0.7071067811865476 0 0 0.7071067811865476 0.7071067811865476 0 0 0 0 1 0))").mesh().volume();
    assert!(a > 100.0 && near(a, b), "{a} vs {b}");
    // turns that map the facets onto themselves keep the plain form, others
    // read back exactly, and turning back gives the plain form again
    assert!(matches!(p("cyl(1,2,3 10 5) | rz(15)"), Solid::Cyl { .. }));
    assert!(matches!(p("sph(1,2,3 10) | rz(90 5,5)"), Solid::Sph { .. }));
    assert!(matches!(p("cyl(0,0,0 10 5 3) | rz(240)"), Solid::Cyl { .. }));
    for e in ["cyl(1,2,3 10 5 7) | rz(10)", "sph(1,2,3 10 6) | rz(10 4,4)"] {
        let s = p(e);
        assert!(matches!(s, Solid::Xf { .. }), "{e}");
        let t = s.expr(fmt::EXACT);
        assert_eq!(p(&t), s, "{t}");
        let back = s.transform2(&Affine::rotate_about(v2(4.0, 4.0), -10.0));
        assert!(matches!(back, Solid::Cyl { .. } | Solid::Sph { .. }), "{e} turned back: {}", back.expr(6));
    }
    // a turned sphere or cylinder keeps a tight box
    let bb = p("sph(0,0,0 10) | rz(10)").bbox3();
    assert!(near(bb.max.x, 10.0) && near(bb.max.y, 10.0) && near(bb.min.z, -10.0), "{bb:?}");
    let bb = p("cyl(0,0,0 10 5) | rz(10)").bbox3();
    assert!(near(bb.max.x, 10.0) && near(bb.max.y, 10.0) && near(bb.max.z, 5.0), "{bb:?}");
}

#[test]
fn far_reaching_tools_mesh_closed_and_count_toward_the_limits() {
    let none = |s: &str| -> Result<Solid, String> { Err(format!("no {s}")) };
    // a through tool's length does not change the cut
    let cut = |l: f64| parse(&format!("box(0,0,0 100,100,100) - (cyl(50,50,-{l} 10 {}) | rx(30 0,50,50))", 2.0 * l), &none).unwrap().mesh();
    let v0 = cut(1e3).volume();
    // the tolerance is relative to every part, the tool included (1e-10 of
    // it): exact while that is far below the part, and still closed and
    // within it when the tool is a million times the part's size
    for (l, tol) in [(1e6, 1e-9), (1e7, 1e-9), (1e8, 1e-5)] {
        let m = cut(l);
        let (n, bad, _) = closure(&m, true);
        eprintln!("tool reaching {l}: volume {} ({v0} at 1e3), {bad}/{n} open", m.volume());
        assert_eq!(bad, 0, "tool reaching {l}: {bad}/{n} open");
        assert!((m.volume() - v0).abs() < tol * v0, "tool reaching {l}: {} vs {v0}", m.volume());
    }
    let m = parse("box(0,0,0 1,1,1) - (box(0.25,0.25,-1e6 0.75,0.75,1e6) | rx(30 0,0.5,0.5))", &none).unwrap().mesh();
    let short = parse("box(0,0,0 1,1,1) - (box(0.25,0.25,-10 0.75,0.75,10) | rx(30 0,0.5,0.5))", &none).unwrap().mesh();
    assert_eq!(closure(&m, true).1, 0);
    assert!((m.volume() - short.volume()).abs() < 1e-6, "{} vs {}", m.volume(), short.volume());
    // tools beyond the coordinate limit are refused like any other part
    for e in [
        "cyl(0,0,-1e12 1 2e12)",
        "box(0,0,0 10,10,10) - cyl(5,5,-1e12 1 2e12)",
        "box(0,0,0 1,1,1) & (cyl(0.5,0.5,-1e12 0.25 2e12) | rx(30 0,0.5,0.5))",
        "box(0,0,0 1,1,1) - (box(0.25,0.25,-1e13 0.75,0.75,1e13) | rx(30 0,0.5,0.5))",
    ] {
        assert!(parse(e, &none).is_err(), "{e} should be refused");
    }
}

#[test]
fn distant_unit_triangle_extrudes() {
    let mut d = rustcad_core::Doc::new();
    let result = rustcad_core::cmd::run(&mut d, "PL 100000000,100000000 100000001,100000000 100000001,100000001 c; PL 0,0 1,0 0,1 c; EXT #* 1");
    assert!(result.ok, "{}", result.text);
    let volumes: Vec<_> = d.ents().filter_map(|e| match &e.shape {
        rustcad_core::Shape::Solid(s) => Some(s.mesh().volume()),
        _ => None,
    }).collect();
    assert_eq!(volumes, [0.5, 0.5]);
}

#[test]
fn narrow_extruded_arms_keep_their_volume() {
    let outline = [(0.,0.), (1e6,0.), (1e6,0.001), (10.,0.001), (10.,10.), (5.001,10.), (5.001,1e6), (5.,1e6), (5.,10.), (0.,10.)];
    let ring = outline.map(|(x,y)| v2(x,y)).to_vec();
    let solid = Solid::Ext { loops: vec![ring], z0: 0., h: 1. };
    let expected = 100. + 2. * (1e6 - 10.) * 0.001;
    for s in [solid.clone(), solid.transform3(&m_rot('x', 90., V3::default()))] {
        let mesh = s.mesh();
        assert!((mesh.volume() - expected).abs() < 1e-5, "{}", mesh.volume());
        assert_eq!(exact_edges(&mesh), (0, 0));
    }
}

#[test]
fn many_sided_profile_meshes_quickly() {
    // every band of the fill is a long chord, and every vertex is new to
    // the weld: both searches must stay near n log n, in debug builds too
    let n = 100_000;
    let ring: Vec<V2> = (0..n).map(|k| rustcad_core::geom::polar(5., 360. * f64::from(k) / f64::from(n))).collect();
    let want = 2. * 0.5 * f64::from(n) * 25. * (std::f64::consts::TAU / f64::from(n)).sin();
    let t0 = Instant::now();
    let mesh = Solid::Ext { loops: vec![ring], z0: 0., h: 2. }.mesh();
    let dt = t0.elapsed().as_secs_f64();
    assert!((mesh.volume() - want).abs() < 1e-9 * want, "{} vs {want}", mesh.volume());
    assert_eq!(exact_edges(&mesh), (0, 0));
    let limit = if cfg!(debug_assertions) { 8.0 } else { 1.0 };
    assert!(dt < limit, "took {dt:.3}s");
}

#[test]
fn toothed_plate_with_long_arms_meshes_exactly_and_quickly() {
    // a 10 by 10 plate with 1e6-long arms 0.001 wide, one leaving it along
    // its bottom edge past a slanted cut, a left side of 20000 teeth 0.01
    // deep and a 100-sided hole of radius 3
    let mut outer: Vec<V2> = [(0., 0.), (5., 0.), (1e6, 0.), (1e6, 0.001), (5., 0.001), (10., 0.), (10., 10.), (5.001, 10.), (5.001, 1e6), (5., 1e6), (5., 10.), (0., 10.)].map(|(x, y)| v2(x, y)).to_vec();
    outer.extend((0..20000).map(|k| v2(if k % 2 == 0 { 0.01 } else { 0. }, 10. - 0.00025 - 0.0005 * f64::from(k))));
    let hole: Vec<V2> = (0..100).map(|k| v2(5., 5.) + rustcad_core::geom::polar(3., 3.6 * f64::from(k))).collect();
    // plate less the triangle past the cut (5 by 0.001), the teeth (half
    // of 0.01 by 9.99975 of the side) and the hole, plus both arms beyond it
    let want = 100. - 0.5 * 5. * 0.001 - 0.5 * 0.01 * 9.99975 - 450. * (std::f64::consts::TAU / 100.).sin() + 2. * (1e6 - 10.) * 0.001;
    let t0 = Instant::now();
    let mesh = Solid::Ext { loops: vec![outer, hole], z0: 0., h: 1. }.mesh();
    let dt = t0.elapsed().as_secs_f64();
    assert!((mesh.volume() - want).abs() < 1e-6, "{} vs {want}", mesh.volume());
    // the bottom arm meets the plate only at the corners (10,0) and
    // (10,0.001), so each edge rising from them is shared by four triangles
    assert_eq!(exact_edges(&mesh), (0, 2));
    let limit = if cfg!(debug_assertions) { 30.0 } else { 3.0 };
    assert!(dt < limit, "took {dt:.3}s");
}

#[test]
fn transforms_count_toward_the_smallest_feature() {
    let none = |s: &str| -> Result<Solid, String> { Err(format!("no {s}")) };
    // squashed to 1e-11 of the model by a matrix: as thin as a primitive that is refused
    for e in [
        "box(0,0,0.5 1,1,0.50000000001)",
        "box(0,0,0 1,1,1) - (box(0,0,0 1,1,1) | xf(1 0 0 0 0 1 0 0 0 0 1e-11 0.5))",
        "sph(0,0,0 1) | xf(1e-9 0 0 0 0 1 0 0 0 0 1 0) + box(-1,-1,-1 1,1,0)",
        "(box(0,0,0 1,1,1) | xf(1e-5 0 0 0 0 1 0 0 0 0 1 0)) | xf(1e-5 0 0 0 0 1 0 0 0 0 1 0)",
    ] {
        assert!(parse(e, &none).is_err(), "{e} should be refused");
    }
    // a matrix that squashes along a slanted direction counts too
    let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
    let slant = format!("box(0,0,0 1,1,1) | xf({} {} 0 0 {} {} 0 0 0 0 1 0)", c * c + 1e-11 * s * s, c * s - 1e-11 * c * s, c * s - 1e-11 * c * s, s * s + 1e-11 * c * c);
    assert!(parse(&slant, &none).is_err(), "{slant} should be refused");
    // thin but within the limit: accepted, and the cut is exact and closed
    // (two boxes: the slab's two faces are added, its four side strips go)
    for (k, e) in [(1e-3, "box(0,0,0 1,1,1) - (box(0,0,0 1,1,1) | xf(1 0 0 0 0 1 0 0 0 0 1e-3 0.5))"), (1e-6, "box(0,0,0 1,1,1) - (box(0,0,0 1,1,1) | xf(1 0 0 0 0 1 0 0 0 0 1e-6 0.5))")] {
        let m = parse(e, &none).unwrap_or_else(|x| panic!("{e}: {x}")).mesh();
        assert!((m.volume() - (1.0 - k)).abs() < 1e-9 && (m.area() - (8.0 - 4.0 * k)).abs() < 1e-9, "{e}: {} {}", m.volume(), m.area());
        assert_eq!(closure(&m, true).1, 0, "{e}");
    }
    // turns and shears that do not squash are untouched
    assert!(parse("box(0,0,0 1e-6,1,1) | rx(37) | xf(1 3 0 0 0 1 0 0 0 0 1 0)", &none).is_ok());
}

#[test]
fn obj_keeps_the_vertices_of_small_models_apart() {
    let none = |s: &str| -> Result<Solid, String> { Err(format!("no {s}")) };
    for (e, vol) in [("sph(0,0,0 0.000002 16)", None), ("box(0,0,0 0.0000015,0.0000015,0.0000015)", Some(0.0000015f64.powi(3)))] {
        let m = parse(e, &none).unwrap().mesh();
        let want = m.volume();
        let obj = solid::to_obj(&[("p".into(), m)]);
        let vs: Vec<&str> = obj.lines().filter(|l| l.starts_with("v ")).collect();
        let distinct: std::collections::HashSet<&&str> = vs.iter().collect();
        assert_eq!(distinct.len(), vs.len(), "{e}: vertices printed alike");
        let pts: Vec<V3> = vs.iter().map(|l| {
            let w: Vec<f64> = l[2..].split(' ').map(|x| x.parse().unwrap()).collect();
            v3(w[0], w[1], w[2])
        }).collect();
        let (mut got, mut flat) = (0.0, 0);
        for l in obj.lines().filter(|l| l.starts_with("f ")) {
            let t: Vec<V3> = l[2..].split(' ').map(|x| pts[x.parse::<usize>().unwrap() - 1]).collect();
            got += t[0].dot(t[1].cross(t[2])) / 6.0;
            flat += usize::from((t[1] - t[0]).cross(t[2] - t[0]).len() == 0.0);
        }
        assert_eq!(flat, 0, "{e}: faces with no area");
        assert!((got - want).abs() < 1e-6 * want, "{e}: {got} vs {want}");
        if let Some(v) = vol {
            assert!((got - v).abs() < 1e-6 * v, "{e}: {got} vs {v}");
        }
    }
    // ordinary models stay short: no float noise past 1e-12 of their size
    let obj = solid::to_obj(&[("p".into(), parse("box(0,0,0 100,60,10) | rz(30)", &none).unwrap().mesh())]);
    assert!(obj.lines().filter(|l| l.starts_with("v ")).all(|l| l.split(' ').skip(1).all(|x| x.split('.').nth(1).is_none_or(|d| d.len() <= 10))), "{obj}");
}

/// Edges counted on exact vertex values: (edges not matched by one running
/// the other way, edges not shared by exactly two triangles).
fn exact_edges(m: &Mesh) -> (usize, usize) {
    let k = |p: V3| [(p.x + 0.0).to_bits(), (p.y + 0.0).to_bits(), (p.z + 0.0).to_bits()];
    let mut net: HashMap<([u64; 3], [u64; 3]), (i32, u32)> = HashMap::new();
    for t in &m.tris {
        for i in 0..3 {
            let (a, b) = (k(t[i]), k(t[(i + 1) % 3]));
            let e = net.entry(if a < b { (a, b) } else { (b, a) }).or_default();
            e.0 += if a < b { 1 } else { -1 };
            e.1 += 1;
        }
    }
    (net.values().filter(|e| e.0 != 0).count(), net.values().filter(|e| e.1 != 2).count())
}

#[test]
fn faces_a_rounding_error_apart_are_shared() {
    let p = |s: &str| parse(s, &|r| Err(format!("no {r}"))).unwrap_or_else(|e| panic!("{s}: {e}"));
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9 * b.abs().max(1.0);
    // one face a single rounding step short of its neighbour's (as turning a
    // part and turning it back leaves it): one solid, no wall inside it
    for (e, vol, area, nonman) in [
        ("box(0,1,0 2,1.9999999999999998,3) + box(1,2,0 3,3,3)", 12.0, 38.0, 0),
        ("box(0,1,0 2,1.9999999999999998,3) + box(1,2,0 3,3,3) & box(0,2,1 3,4,3)", 4.0, 16.0, 0),
        ("box(1,2,0 4,5,3) + (box(1,0,0 2,2,2) | rz(30 0.3,0.7) | rz(-30 0.3,0.7)) - box(1,2,1 4,3,2)", 28.0, 72.0, 1),
        ("(box(0,1,0 2,2,3) | rz(90 0.3,0.7) | rz(-90 0.3,0.7)) + box(1,2,0 3,3,3) & box(0,2,1 3,4,3)", 4.0, 16.0, 0),
        // the two parts left meet along one edge only
        ("box(0,1,0 3,1.9999999999998659,2) + box(0,2,1 3,3,3) - box(0,0,1 3,2,4)", 9.0, 36.0, 1),
    ] {
        let m = p(e).mesh();
        let (open, nm) = exact_edges(&m);
        assert!(near(m.volume(), vol) && near(m.area(), area), "{e}: vol {} area {}, want {vol} {area}", m.volume(), m.area());
        assert_eq!((open, nm), (0, nonman), "{e}: open and non-manifold edges");
    }
    // random chains of grid boxes, some corners moved by up to 1e-12, give
    // what the exact chain gives
    let mut r = Rng(0x1234_5678_9abc_def1);
    for case in 0..400 {
        let (mut exact, mut moved) = (String::new(), String::new());
        for i in 0..2 + r.below(4) {
            let mut c = [0.0f64; 6];
            for d in 0..3 {
                c[d] = r.below(4) as f64;
                c[d + 3] = c[d] + 1.0 + r.below(3) as f64;
            }
            let mut cj = c;
            for v in &mut cj {
                if r.below(2) == 0 {
                    *v += 1e-12 * r.range(-1.0, 1.0);
                }
            }
            let bx = |c: &[f64; 6]| format!("box({},{},{} {},{},{})", c[0], c[1], c[2], c[3], c[4], c[5]);
            if i > 0 {
                let op = [" + ", " - ", " & "][r.below(3) as usize];
                exact.push_str(op);
                moved.push_str(op);
            }
            exact.push_str(&bx(&c));
            moved.push_str(&format!("({})", bx(&cj)));
        }
        let (me, mm) = (p(&exact).mesh(), p(&moved).mesh());
        assert!((me.volume() - mm.volume()).abs() < 1e-9 * me.volume().max(1.0) && (me.area() - mm.area()).abs() < 1e-9 * me.area().max(1.0), "case {case}: {moved}: {} {} vs exact {} {}", mm.volume(), mm.area(), me.volume(), me.area());
        assert_eq!(exact_edges(&mm).0, 0, "case {case}: {moved} open");
    }
}

#[test]
fn parts_far_from_the_origin_mesh_like_at_it() {
    let p = |s: &str| parse(s, &|r| Err(format!("no {r}"))).unwrap_or_else(|e| panic!("{s}: {e}"));
    let near = |a: f64, b: f64| (a - b).abs() < 1e-7 * b.abs().max(1.0);
    let moved = |s: &Solid, o: f64| s.transform2(&Affine::translate(v2(o, 0.7 * o))).move_z(0.3 * o);
    // a plate with a hole and a pin: the tolerance follows the part's size,
    // not its distance from the origin, so the pin's facets stay apart
    let plate = |o: f64| p(&format!("box({o},{o},0 {},{},20) - cyl({},{},-5 12 30) + cyl({},{},0 5 40)", o + 100.0, o + 60.0, o + 50.0, o + 30.0, o + 20.0, o + 20.0));
    let m0 = plate(0.0).mesh();
    for o in [1e7, 5e7, 1e8, 2e8] {
        let m = plate(o).mesh();
        assert_eq!(exact_edges(&m), (0, 0), "plate at {o}: open and non-manifold edges");
        assert_eq!(m.tris.len(), m0.tris.len(), "plate at {o}");
        assert!(near(m.volume(), m0.volume()) && near(m.area(), m0.area()), "plate at {o}: {} {} vs {} {}", m.volume(), m.area(), m0.volume(), m0.area());
    }
    // a profile with a corner 5e-4 off another edge keeps it apart far away too
    let prof = p("ext(-1.83 26.29 26.85810617615213,-2.261047374005549 4.113491248216667,-14.837073643260614 8.27083398113251533,-12.53900351006088343 5.556015390640578,-18.21958164435511 19.274324033967481,-11.354963179710545 22.619290894060818,-13.840611390507894 24.827041929637449,-10.485324153521066)");
    let m0 = prof.mesh();
    for o in [1e6, 1e7, 1e8] {
        let m = moved(&prof, o).mesh();
        assert_eq!(m.tris.len(), m0.tris.len(), "profile at {o}");
        assert!(near(m.volume(), m0.volume()) && near(m.area(), m0.area()), "profile at {o}: {} {} vs {} {}", m.volume(), m.area(), m0.volume(), m0.area());
    }
    // random booleans of turned primitives: same measures, closed, and no
    // edge shared by more than two triangles that is not so at the origin
    let mut r = Rng(0x9e37_79b9_7f4a_7c15);
    for case in 0..300 {
        let (a, c) = (rand_solid(&mut r), rand_solid(&mut r));
        let s = b([Op::Union, Op::Sub, Op::Inter][r.below(3) as usize], &a, &c);
        let m0 = s.mesh();
        let nm0 = exact_edges(&m0).1;
        for o in [1e7, 1e8] {
            let t = moved(&s, o);
            if !t.is_valid() {
                continue;
            }
            let m = t.mesh();
            let (open, nm) = exact_edges(&m);
            assert!(open == 0 && nm <= nm0, "case {case} at {o}: {open} open, {nm} non-manifold ({nm0} at the origin): {}", s.expr(fmt::EXACT));
            let tol = 1e-6 * m0.area().max(1.0);
            assert!((m.volume() - m0.volume()).abs() < tol * 10.0 && (m.area() - m0.area()).abs() < tol, "case {case} at {o}: {} {} vs {} {}: {}", m.volume(), m.area(), m0.volume(), m0.area(), s.expr(fmt::EXACT));
        }
    }
}

#[test]
fn slender_turned_cylinders_keep_their_facets() {
    // facets 2.5e-4 apart on a part 1e6 long: still 1e-8 of its size
    let (r, h, n) = (0.02, 1e6, 512u32);
    let want = 0.5 * f64::from(n) * r * r * (std::f64::consts::TAU / f64::from(n)).sin() * h;
    let c = parse(&format!("cyl(0,0,0 {r} {h} {n})"), &|s| Err(format!("no {s}"))).unwrap();
    for s in [c.clone(), c.transform3(&m_rot('x', 90., V3::default())), c.transform3(&m_rot('y', 30., v3(1., 2., 3.)))] {
        assert!(s.is_valid());
        let mesh = s.mesh();
        // turned, its corners round off by 1e-10 against a 0.02 radius
        assert!((mesh.volume() - want).abs() < 1e-7 * want, "{} vs {want}", mesh.volume());
        assert_eq!(exact_edges(&mesh), (0, 0));
    }
}
