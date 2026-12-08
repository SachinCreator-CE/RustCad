//! Object snaps, picking and box selection.

use crate::doc::{Doc, Entity};
use crate::geom::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapKind {
    End,
    Mid,
    Center,
    Quad,
    Int,
    Near,
}

#[derive(Clone, Copy, Debug)]
pub struct Snap {
    pub p: V2,
    pub kind: SnapKind,
}

pub fn shape_points(s: &Shape, out: &mut Vec<(V2, SnapKind)>) {
    use SnapKind::*;
    match s {
        Shape::Line { a, b } => {
            out.push((*a, End));
            out.push((*b, End));
            out.push((a.lerp(*b, 0.5), Mid));
        }
        Shape::Circle { c, r } => {
            out.push((*c, Center));
            for k in 0..4 {
                out.push((*c + polar(*r, 90.0 * k as f64), Quad));
            }
        }
        Shape::Arc { c, r, a0, a1 } => {
            let sw = sweep(*a0, *a1);
            out.push((*c + polar(*r, *a0), End));
            out.push((*c + polar(*r, a0 + sw), End));
            out.push((*c + polar(*r, a0 + sw / 2.0), Mid));
            out.push((*c, Center));
            for k in 0..4 {
                let a = 90.0 * k as f64;
                if in_sweep(a, *a0, *a1, 1e-9) {
                    out.push((*c + polar(*r, a), Quad));
                }
            }
        }
        Shape::Poly { pts, closed } => {
            out.extend(pts.iter().map(|p| (*p, End)));
            out.extend(poly_segs(pts, *closed).iter().map(|(a, b)| (a.lerp(*b, 0.5), Mid)));
        }
        Shape::Text { p, .. } => out.push((*p, End)),
        Shape::Hatch { loops } => {
            for l in loops {
                out.extend(l.iter().map(|p| (*p, End)));
                out.extend(poly_segs(l, true).iter().map(|(a, b)| (a.lerp(*b, 0.5), Mid)));
            }
        }
        Shape::Dim { a, b, .. } => {
            out.push((*a, End));
            out.push((*b, End));
        }
        Shape::Solid(_) => {
            for part in s.flat().unwrap_or_default() {
                shape_points(&part, out);
            }
        }
    }
}

/// Drawn boxes in x-sorted bands. Each band stores its entries in y order.
pub(crate) struct SnapIndex {
    entries: Vec<(BBox, u32)>,
    bands: Vec<BBox>,
    band_size: usize,
}

impl SnapIndex {
    fn build(doc: &Doc) -> Self {
        let mut entries: Vec<_> = doc.ents().map(|e| (e.shape.draw_bbox(), e.id)).filter(|(b, _)| !b.is_empty()).collect();
        entries.sort_unstable_by(|a, b| a.0.min.x.total_cmp(&b.0.min.x));
        let band_size = entries.len().isqrt().max(1);
        let mut bands = Vec::new();
        for band in entries.chunks_mut(band_size) {
            let mut bounds = BBox::empty();
            for (b, _) in band.iter() {
                bounds.union(b);
            }
            bands.push(bounds);
            band.sort_unstable_by(|a, b| a.0.min.y.total_cmp(&b.0.min.y));
        }
        Self { entries, bands, band_size }
    }
}

/// Entities whose drawn box (everything a shape can snap to) is within `tol`.
/// A dimension's box holds its measured points too, past the extension-line
/// gap; a solid's holds the outlines of parts cut away from it.
fn candidates<'a>(doc: &'a Doc, cur: V2, tol: f64, skip: &[u32]) -> Vec<&'a Entity> {
    let index = doc.snap_index.get_or_init(|| SnapIndex::build(doc));
    let mut found = Vec::new();
    for (bounds, band) in index.bands.iter().zip(index.entries.chunks(index.band_size)) {
        if bounds.min.x - tol > cur.x {
            break;
        }
        if !bounds.expand(tol).contains(cur) {
            continue;
        }
        for &(b, id) in band {
            if b.min.y - tol > cur.y {
                break;
            }
            if b.expand(tol).contains(cur) && !skip.contains(&id) {
                if let Some(e) = doc.get(id).filter(|e| doc.visible(e)) {
                    found.push(e);
                }
            }
        }
    }
    // Equal distances and the intersection limit depend on document order.
    found.sort_unstable_by_key(|e| e.id);
    found
}

/// Best object snap within `tol` of the cursor.
pub fn find(doc: &Doc, cur: V2, tol: f64, skip: &[u32]) -> Option<Snap> {
    let cands = candidates(doc, cur, tol, skip);
    snap_candidates(&cands, cur, tol)
}

fn snap_candidates(cands: &[&Entity], cur: V2, tol: f64) -> Option<Snap> {
    let mut best: Option<(f64, Snap)> = None;
    let consider = |p: V2, kind: SnapKind, best: &mut Option<(f64, Snap)>| {
        let d = p.dist(cur);
        if d <= tol && best.as_ref().is_none_or(|(bd, _)| d < *bd) {
            *best = Some((d, Snap { p, kind }));
        }
    };
    let mut pts = Vec::new();
    for e in cands {
        pts.clear();
        shape_points(&e.shape, &mut pts);
        for &(p, k) in &pts {
            consider(p, k, &mut best);
        }
    }
    // Intersections among nearby entities (only pieces near the cursor).
    let window = BBox::of(cur, cur).expand(tol);
    let near: Vec<Piece> = cands
        .iter()
        .take(64)
        .flat_map(|e| e.shape.piece_vec())
        .filter(|p| p.bbox().overlaps(&window))
        .collect();
    let mut xs = Vec::new();
    for i in 0..near.len() {
        for j in i + 1..near.len() {
            xs.clear();
            isect(&near[i], &near[j], &mut xs);
            for x in &xs {
                consider(*x, SnapKind::Int, &mut best);
            }
        }
    }
    if let Some((_, s)) = best {
        return Some(s);
    }
    for e in cands {
        if let Some(q) = e.shape.nearest(cur) {
            consider(q, SnapKind::Near, &mut best);
        }
    }
    best.map(|(_, s)| s)
}

/// Nearest visible entity within `tol`.
pub fn pick(doc: &Doc, p: V2, tol: f64) -> Option<u32> {
    pick_candidates(&candidates(doc, p, tol, &[]), p, tol)
}

fn pick_candidates(cands: &[&Entity], p: V2, tol: f64) -> Option<u32> {
    cands.iter()
        .map(|e| (e.shape.dist_to(p), e.id))
        .filter(|(d, _)| *d <= tol)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, id)| id)
}

/// Window selection (fully inside) or crossing selection (touching).
pub fn box_select(doc: &Doc, b: BBox, crossing: bool) -> Vec<u32> {
    let edges: Vec<Piece> = {
        let c = b.corners();
        (0..4).map(|i| Piece::Seg(c[i], c[(i + 1) % 4])).collect()
    };
    let mut out = Vec::new();
    let mut xs = Vec::new();
    for e in doc.ents() {
        if !doc.visible(e) {
            continue;
        }
        let eb = e.shape.draw_bbox();
        if b.contains_box(&eb) {
            out.push(e.id);
            continue;
        }
        if !crossing || !b.overlaps(&eb) {
            continue;
        }
        if matches!(e.shape, Shape::Text { .. }) {
            out.push(e.id);
            continue;
        }
        let hit = e.shape.piece_vec().iter().any(|p| {
            edges.iter().any(|ed| {
                xs.clear();
                isect(p, ed, &mut xs);
                !xs.is_empty()
            }) || matches!(p, Piece::Seg(a, _) if b.contains(*a))
        });
        if hit {
            out.push(e.id);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd;

    fn doc(src: &str) -> Doc {
        let mut d = Doc::new();
        let out = cmd::run(&mut d, src);
        assert!(out.ok, "{}", out.text);
        d
    }

    fn snap_at(d: &Doc, x: f64, y: f64) -> Option<(V2, SnapKind)> {
        find(d, v2(x, y), 1.0, &[]).map(|s| (s.p, s.kind))
    }

    #[test]
    fn index_tracks_edits_history_and_visibility() {
        let mut d = doc("L 0,0 2,0; L 0,0 2,0");
        let old = v2(0., 0.);
        let moved = v2(20., 0.);
        assert_eq!(pick(&d, old, 0.), Some(1));
        d.begin();
        d.set_shape(1, Shape::Line { a: moved, b: moved + v2(2., 0.) });
        assert_eq!(pick(&d, old, 0.), Some(2));
        assert_eq!(pick(&d, moved, 0.), Some(1));
        d.rollback();
        assert_eq!(pick(&d, moved, 0.), None);
        assert_eq!(pick(&d, old, 0.), Some(1));
        d.begin();
        d.remove(1);
        d.commit();
        assert_eq!(pick(&d, old, 0.), Some(2));
        assert!(d.undo());
        assert_eq!(pick(&d, old, 0.), Some(1));
        assert!(d.redo());
        assert_eq!(pick(&d, old, 0.), Some(2));
        d.layers[0].on = false;
        assert_eq!(pick(&d, old, 0.), None);
        d.layers[0].on = true;
        assert_eq!(pick(&d, old, 0.), Some(2));
        assert!(find(&d, old, 0., &[2]).is_none());
    }

    #[test]
    fn large_drawing_cursor_queries() {
        use std::time::Instant;
        let mut d = Doc::new();
        let hidden = d.ensure_layer("hidden", None);
        d.layers[hidden].on = false;
        for i in 0..20_000 {
            let p = v2(f64::from(i % 200) * 10., f64::from(i / 200) * 10.);
            let shape = match i % 4 {
                0 => Shape::Circle { c: p, r: 3. },
                1 => Shape::Arc { c: p, r: 4., a0: 20., a1: 260. },
                2 => Shape::Poly { pts: vec![p, p + v2(4., 1.), p + v2(1., 5.)], closed: true },
                _ => Shape::Line { a: p, b: p + v2(11., 4.) },
            };
            d.add_on(if i % 7 == 0 { hidden } else { 0 }, shape);
        }
        let mut seed = 42u64;
        let mut random = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let points: Vec<_> = (0..1000).map(|_| v2(random() * 2000., random() * 1000.)).collect();
        let start = Instant::now();
        std::hint::black_box(pick(&d, points[0], 4.));
        let cold = start.elapsed();
        let start = Instant::now();
        let picks: Vec<_> = points.iter().map(|&p| pick(&d, p, 4.)).collect();
        let pick_time = start.elapsed();
        let start = Instant::now();
        let snaps: Vec<_> = points.iter().map(|&p| find(&d, p, 4., &[2, 17]).map(|s| (s.p, s.kind))).collect();
        eprintln!("first indexed pick {cold:?}, 1000 picks {pick_time:?}, 1000 snaps {:?}", start.elapsed());
        assert!(picks.iter().any(Option::is_some) && snaps.iter().any(Option::is_some));
        // Original full scan in document order, with visibility and exclusions.
        let scan = |p: V2, skip: &[u32]| -> Vec<_> {
            d.ents().filter(|e| d.visible(e) && !skip.contains(&e.id) && e.shape.draw_bbox().expand(4.).contains(p)).collect()
        };
        let start = Instant::now();
        let expected: Vec<_> = points.iter().map(|&p| pick_candidates(&scan(p, &[]), p, 4.)).collect();
        let scan_time = start.elapsed();
        let start = Instant::now();
        let expected_snaps: Vec<_> = points.iter().map(|&p| snap_candidates(&scan(p, &[2, 17]), p, 4.).map(|s| (s.p, s.kind))).collect();
        eprintln!("1000 scan picks {scan_time:?}, 1000 scan snaps {:?}", start.elapsed());
        assert_eq!(picks, expected);
        assert_eq!(snaps, expected_snaps);
    }

    #[test]
    fn dimension_snaps_to_its_measured_points() {
        let d = doc("DIM 0,0 100,0 10 3");
        assert_eq!(snap_at(&d, 0.4, 0.3), Some((v2(0.0, 0.0), SnapKind::End)));
        assert_eq!(snap_at(&d, 99.5, -0.5), Some((v2(100.0, 0.0), SnapKind::End)));
        // the dimension line itself can still be picked and snapped to
        let (p, k) = snap_at(&d, 50.0, 10.3).unwrap();
        assert_eq!(k, SnapKind::Near);
        assert!(p.dist(v2(50.0, 10.0)) < 1e-9, "{p:?}");
        assert!(pick(&d, v2(50.0, 10.3), 0.5).is_some());
    }

    #[test]
    fn solid_snaps_to_its_plan_outlines() {
        let d = doc("S box(0,0,0 100,60,20) - cyl(25,30,-10 10 40)");
        assert_eq!(snap_at(&d, 99.6, 59.6), Some((v2(100.0, 60.0), SnapKind::End)));
        assert_eq!(snap_at(&d, 50.3, 0.2), Some((v2(50.0, 0.0), SnapKind::Mid)));
        assert_eq!(snap_at(&d, 25.2, 30.2), Some((v2(25.0, 30.0), SnapKind::Center)));
        assert_eq!(snap_at(&d, 35.2, 30.0), Some((v2(35.0, 30.0), SnapKind::Quad)));
        assert!(pick(&d, v2(50.0, 0.2), 0.5).is_some());
        assert_eq!(box_select(&d, BBox::of(v2(-1.0, -1.0), v2(101.0, 61.0)), false).len(), 1);
    }

    #[test]
    fn cut_away_outline_outside_the_material_snaps_and_picks() {
        // the hole's circle reaches x=120, past the 100-wide box it notches
        let d = doc("S box(0,0,0 100,60,20) - cyl(100,30,-10 20 40)");
        assert_eq!(snap_at(&d, 119.8, 30.0), Some((v2(120.0, 30.0), SnapKind::Quad)));
        let (p, k) = snap_at(&d, 110.0, 47.6).unwrap();
        assert_eq!(k, SnapKind::Near);
        assert!((p.dist(v2(100.0, 30.0)) - 20.0).abs() < 0.1, "{p:?}");
        assert!(pick(&d, v2(110.0, 47.3), 0.5).is_some());
        assert!(pick(&d, v2(80.2, 30.0), 0.5).is_some());
        // a window round the material alone does not hold everything drawn
        assert!(box_select(&d, BBox::of(v2(-1.0, -1.0), v2(101.0, 61.0)), false).is_empty());
        assert_eq!(box_select(&d, BBox::of(v2(-1.0, -1.0), v2(121.0, 61.0)), false), vec![1]);
    }
}
