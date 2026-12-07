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

/// Entities whose drawn box (everything a shape can snap to) is within `tol`.
/// A dimension's box holds its measured points too, past the extension-line
/// gap; a solid's holds the outlines of parts cut away from it.
fn candidates<'a>(doc: &'a Doc, cur: V2, tol: f64, skip: &[u32]) -> Vec<&'a Entity> {
    doc.ents()
        .filter(|e| doc.visible(e) && !skip.contains(&e.id) && e.shape.draw_bbox().expand(tol).contains(cur))
        .collect()
}

/// Best object snap within `tol` of the cursor.
pub fn find(doc: &Doc, cur: V2, tol: f64, skip: &[u32]) -> Option<Snap> {
    let cands = candidates(doc, cur, tol, skip);
    let mut best: Option<(f64, Snap)> = None;
    let consider = |p: V2, kind: SnapKind, best: &mut Option<(f64, Snap)>| {
        let d = p.dist(cur);
        if d <= tol && best.as_ref().is_none_or(|(bd, _)| d < *bd) {
            *best = Some((d, Snap { p, kind }));
        }
    };
    let mut pts = Vec::new();
    for e in &cands {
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
    for e in &cands {
        if let Some(q) = e.shape.nearest(cur) {
            consider(q, SnapKind::Near, &mut best);
        }
    }
    best.map(|(_, s)| s)
}

/// Nearest visible entity within `tol`.
pub fn pick(doc: &Doc, p: V2, tol: f64) -> Option<u32> {
    candidates(doc, p, tol, &[])
        .into_iter()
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
