//! PNG rendering (pure Rust, tiny-skia, no GPU) so an AI agent can look at
//! a drawing: the 2D plan with real text, and shaded orthographic and
//! isometric views of solids, optionally with overall dimensions.

use crate::doc::Doc;
use crate::geom::*;
use crate::solid::{v3, Mesh, B3, V3};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// Four views when there are solids, else the plan.
    Auto,
    Plan,
    Iso,
    /// Top, isometric, front and right.
    Four,
}

impl View {
    pub fn parse(s: &str) -> Option<View> {
        Some(match s.to_ascii_lowercase().as_str() {
            "" | "auto" => View::Auto,
            "plan" | "top" | "2d" => View::Plan,
            "iso" | "3d" => View::Iso,
            "four" | "4" | "views" | "4view" => View::Four,
            _ => return None,
        })
    }
}

/// Auto view, no dimensions.
pub fn to_png(doc: &Doc, w: u32, h: u32) -> Result<Vec<u8>, String> {
    render(doc, w, h, View::Auto, false)
}

pub fn render(doc: &Doc, w: u32, h: u32, view: View, dims: bool) -> Result<Vec<u8>, String> {
    render_pixmap(doc, w, h, view, dims)?.encode_png().map_err(|e| e.to_string())
}

fn render_pixmap(doc: &Doc, w: u32, h: u32, view: View, dims: bool) -> Result<Pixmap, String> {
    let mut pm = Pixmap::new(w.clamp(16, 8192), h.clamp(16, 8192)).ok_or("bad image size")?;
    pm.fill(Color::WHITE);
    let solids: Vec<Body> = doc
        .ents()
        .filter(|e| doc.visible(e))
        .filter_map(|e| match &e.shape {
            Shape::Solid(s) => {
                let mesh = s.mesh();
                let edges = edge_pieces(&mesh);
                Some(Body { mesh, rgb: solid_rgb(doc.color_of(e)), edges })
            }
            _ => None,
        })
        .collect();
    let view = match view {
        View::Auto if solids.is_empty() => View::Plan,
        View::Auto => View::Four,
        v => v,
    };
    let (wf, hf) = (pm.width() as f32, pm.height() as f32);
    let full = Cell { x: 0.0, y: 0.0, w: wf, h: hf };
    match view {
        View::Plan | View::Auto => {
            let sc = fit(doc, &solids, &TOP, full, true, dims, 0.0);
            draw_cell(&mut pm, doc, &solids, &TOP, full, true, None, dims, sc);
        }
        View::Iso => {
            let sc = fit(doc, &solids, &ISO, full, false, false, 0.0);
            draw_cell(&mut pm, doc, &solids, &ISO, full, false, None, false, sc);
        }
        View::Four => {
            let (cw, ch) = (wf / 2.0, hf / 2.0);
            // the iso view has no dims
            let cells = [
                (TOP, Cell { x: 0.0, y: 0.0, w: cw, h: ch }, true, "Top", dims),
                (FRONT, Cell { x: 0.0, y: ch, w: cw, h: ch }, false, "Front", dims),
                (RIGHT, Cell { x: cw, y: ch, w: cw, h: ch }, false, "Right", dims),
                (ISO, Cell { x: cw, y: 0.0, w: cw, h: ch }, false, "Iso", false),
            ];
            // one label size for the sheet: the smallest band any cell keeps
            // (0 when the cells are too small for a legible label); every
            // cell keeps a band of just that size
            let lk = cells.iter().map(|(cam, c, d2, _, dm)| cell_layout(doc, &solids, cam, *c, *d2, *dm, 1.0).label / LABEL).fold(1.0, f32::min);
            // one scale for the three orthographic views, like a drawing sheet
            let sc = cells[..3].iter().map(|(cam, c, d2, _, dm)| fit(doc, &solids, cam, *c, *d2, *dm, lk)).fold(f32::INFINITY, f32::min);
            for (i, (cam, c, d2, label, dm)) in cells.iter().enumerate() {
                let sc = if i < 3 { sc } else { fit(doc, &solids, cam, *c, *d2, *dm, lk) };
                draw_cell(&mut pm, doc, &solids, cam, *c, *d2, (lk > 0.0).then_some((*label, lk)), *dm, sc);
            }
            let mut p = paint([200, 200, 200], 255);
            p.anti_alias = false;
            pm.fill_rect(Rect::from_xywh(cw, 0.0, 1.0, hf).unwrap(), &p, Transform::identity(), None);
            pm.fill_rect(Rect::from_xywh(0.0, ch, wf, 1.0).unwrap(), &p, Transform::identity(), None);
        }
    }
    Ok(pm)
}

fn solid_rgb(aci: u8) -> [u8; 3] {
    let (r, g, b) = crate::aci::rgb(aci, false);
    let lum = (0.3 * r as f32 + 0.59 * g as f32 + 0.11 * b as f32) / 255.0;
    if !(0.12..=0.9).contains(&lum) {
        [160, 170, 185]
    } else {
        [r, g, b]
    }
}

fn paint(c: [u8; 3], a: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c[0], c[1], c[2], a);
    p.anti_alias = true;
    p
}

// ------------------------------------------------------------ cameras

#[derive(Clone, Copy)]
struct Cam {
    r: V3,
    u: V3,
    /// View direction, from the eye into the scene.
    f: V3,
}

const TOP: Cam = Cam { r: v3(1.0, 0.0, 0.0), u: v3(0.0, 1.0, 0.0), f: v3(0.0, 0.0, -1.0) };
const FRONT: Cam = Cam { r: v3(1.0, 0.0, 0.0), u: v3(0.0, 0.0, 1.0), f: v3(0.0, 1.0, 0.0) };
const RIGHT: Cam = Cam { r: v3(0.0, 1.0, 0.0), u: v3(0.0, 0.0, 1.0), f: v3(-1.0, 0.0, 0.0) };
const ISO: Cam = Cam {
    r: v3(std::f64::consts::FRAC_1_SQRT_2, std::f64::consts::FRAC_1_SQRT_2, 0.0),
    u: v3(-0.408_248_290_463_863, 0.408_248_290_463_863, 0.816_496_580_927_726),
    f: v3(-0.577_350_269_189_626, 0.577_350_269_189_626, -0.577_350_269_189_626),
};

#[derive(Clone, Copy)]
struct Cell {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

const PAD: f32 = 18.0;
const LABEL: f32 = 18.0;
/// Room the overall dimensions take, right of and below the content.
const DIM_EXTRA: f32 = 46.0;
/// Smallest share of each cell side the content keeps: margins give way first.
const MIN_SHARE: f32 = 0.3;
/// Smallest size, relative to full, overall dimensions are drawn at;
/// below it their text is not legible, so they are left out.
const DIM_MIN: f32 = 0.65;
/// Smallest padding, relative to full, kept next to dims.
const DIM_PAD_MIN: f32 = 0.25;
/// Smallest label band, relative to full: its 8 px text is the least that
/// stays legible. A cell too small for it has no label.
const LABEL_MIN: f32 = 8.0 / 13.0;

/// Margins of one cell: the padding, the label band above the content (0
/// when the cell has no label), and the size of the overall dimensions (0
/// when there are none). Full size in ordinary cells. In small ones they
/// shrink so the content always fits and keeps at least `MIN_SHARE` of each
/// side; the label keeps a legible size, and dims go when they cannot fit.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    pad: f32,
    label: f32,
    dim: f32,
}

impl Layout {
    fn new(c: Cell, dims: bool, labelled: bool) -> Layout {
        let (rw, rh) = (c.w * (1.0 - MIN_SHARE), c.h * (1.0 - MIN_SHARE));
        let lb = if labelled { LABEL } else { 0.0 };
        if dims {
            // everything at one scale while the dims stay legible
            let k = (rw / (2.0 * PAD + DIM_EXTRA)).min(rh / (2.0 * PAD + lb + DIM_EXTRA)).min(1.0);
            if k >= DIM_MIN {
                return Layout { pad: PAD * k, label: lb * k, dim: k };
            }
            // dims at their smallest, padding and label band shrink further;
            // a label that no longer fits takes precedence over the dims
            let e = DIM_EXTRA * DIM_MIN;
            let (pad, label) = Layout::margins(rw - e, rh - e, lb);
            if pad >= PAD * DIM_PAD_MIN && (label > 0.0 || lb == 0.0) {
                return Layout { pad, label, dim: DIM_MIN };
            }
        }
        let (pad, label) = Layout::margins(rw, rh, lb);
        Layout { pad, label, dim: 0.0 }
    }

    /// Padding and label band that fit in `w` x `h` (what the margins may
    /// take): both at one scale while the label stays legible, then the
    /// label at its smallest and the padding shrinks alone; the label goes
    /// when even that does not fit.
    fn margins(w: f32, h: f32, lb: f32) -> (f32, f32) {
        let k = (w / (2.0 * PAD)).min(h / (2.0 * PAD + lb)).clamp(0.0, 1.0);
        if lb == 0.0 || k >= LABEL_MIN {
            return (PAD * k, lb * k);
        }
        let label = lb * LABEL_MIN;
        let label = if label <= h { label } else { 0.0 };
        (PAD * (w / (2.0 * PAD)).min((h - label) / (2.0 * PAD)).clamp(0.0, 1.0), label)
    }

    /// Room for the dims, right of and below the content.
    fn extra(&self) -> f32 {
        DIM_EXTRA * self.dim
    }

    /// Width and height left for the content: always positive.
    fn room(&self, c: Cell) -> (f32, f32) {
        (c.w - 2.0 * self.pad - self.extra(), c.h - 2.0 * self.pad - self.label - self.extra())
    }
}

/// Projected bounds of what the cell shows.
fn bounds(doc: &Doc, solids: &[Body], cam: &Cam, d2: bool) -> BBox {
    bounds_of(doc, solids, cam, d2, true)
}

/// Bounds of the geometry alone: what overall dimensions measure.
fn bounds_of(doc: &Doc, solids: &[Body], cam: &Cam, d2: bool, notes: bool) -> BBox {
    let mut bb = BBox::empty();
    for m in solids.iter().map(|b| &b.mesh) {
        for t in &m.tris {
            for p in t {
                bb.add(v2(p.dot(cam.r), p.dot(cam.u)));
            }
        }
    }
    if d2 {
        for e in doc.ents().filter(|e| doc.visible(e) && !matches!(e.shape, Shape::Solid(_))) {
            if notes || !matches!(e.shape, Shape::Text { .. } | Shape::Dim { .. }) {
                bb.union(&e.shape.bbox());
            }
        }
    }
    bb
}

/// Whether the cell gets overall dimensions: asked for, and there is
/// geometry to measure, and the plan does not carry its own DIMs.
fn draws_dims(doc: &Doc, solids: &[Body], cam: &Cam, d2: bool, dims: bool) -> bool {
    dims && !(d2 && doc.ents().any(|e| doc.visible(e) && matches!(e.shape, Shape::Dim { .. })))
        && !bounds_of(doc, solids, cam, d2, false).is_empty()
}

/// The margins of a cell: room is kept only for what it really draws. `lk`
/// is the size of its label relative to full (0: no label); the label band
/// is never taller than that.
#[allow(clippy::too_many_arguments)]
fn cell_layout(doc: &Doc, solids: &[Body], cam: &Cam, c: Cell, d2: bool, dims: bool, lk: f32) -> Layout {
    let lay = Layout::new(c, draws_dims(doc, solids, cam, d2, dims), lk > 0.0);
    Layout { label: lay.label.min(LABEL * lk), ..lay }
}

/// Largest scale (px per unit) that fits the content in the cell. The
/// layout always leaves positive room, so this fits at any cell size.
fn fit(doc: &Doc, solids: &[Body], cam: &Cam, c: Cell, d2: bool, dims: bool, lk: f32) -> f32 {
    let bb = bounds(doc, solids, cam, d2);
    if bb.is_empty() {
        return f32::INFINITY;
    }
    let (aw, ah) = cell_layout(doc, solids, cam, c, d2, dims, lk).room(c);
    let sz = bb.size();
    let s = (aw as f64 / sz.x.max(1e-9)).min(ah as f64 / sz.y.max(1e-9));
    if s.is_finite() && s > 0.0 {
        s as f32
    } else {
        1.0 // non-finite bounds: nothing sensible to fit
    }
}

/// Draw one view into cell `c` at scale `sc`. `label` is the cell's name and
/// its size relative to full (one size for every cell of a sheet, and at
/// most what the cell's label band holds).
#[allow(clippy::too_many_arguments)]
fn draw_cell(pm: &mut Pixmap, doc: &Doc, solids: &[Body], cam: &Cam, c: Cell, d2: bool, label: Option<(&str, f32)>, dims: bool, sc: f32) {
    let lay = cell_layout(doc, solids, cam, c, d2, dims, label.map_or(0.0, |(_, k)| k));
    let lk = label.map_or(1.0, |(_, k)| k);
    if let Some((l, k)) = label {
        draw_text(pm, l, (c.x + 8.0 * k, c.y + 16.0 * k), 13.0 * k, 0.0, &paint([110, 110, 120], 255));
    }
    let bb = bounds(doc, solids, cam, d2);
    if bb.is_empty() || !sc.is_finite() {
        // the placeholder sits in the content room, at the label size or
        // smaller: never across the neighbouring cells
        let s = "(empty)";
        let (aw, ah) = lay.room(c);
        let px = (13.0 * lk).min(13.0 * aw * 0.95 / text_width(s, 13.0).max(1.0)).min(ah);
        let at = (c.x + (c.w - text_width(s, px)) / 2.0, c.y + (c.h + lay.label) / 2.0 + px * 0.35);
        draw_text(pm, s, at, px, 0.0, &paint([150, 150, 150], 255));
        return;
    }
    let sc = sc as f64;
    let extra = lay.extra() as f64 / 2.0;
    let ctr = bb.center();
    let (cx, cy) = (c.x as f64 + c.w as f64 / 2.0 - extra, c.y as f64 + (c.h as f64 + lay.label as f64) / 2.0 - extra * 0.3);
    let map = move |p: V2| -> (f32, f32) { ((cx + (p.x - ctr.x) * sc) as f32, (cy - (p.y - ctr.y) * sc) as f32) };

    // ---- solids: supersampled z-buffer, flat shading, depth-tested edges
    if !solids.is_empty() {
        let img = raster(c, cam, &map, solids, sc);
        let (ox, oy) = (c.x.floor() as i32, c.y.floor() as i32);
        pm.draw_pixmap(ox, oy, img.as_ref(), &tiny_skia::PixmapPaint::default(), Transform::identity(), None);
    }

    // ---- 2D drawing (plan views)
    if d2 {
        let stroke = Stroke { width: 1.5, line_cap: LineCap::Round, ..Stroke::default() };
        for e in doc.ents().filter(|e| doc.visible(e) && !matches!(e.shape, Shape::Solid(_))) {
            let (r, g, b) = crate::aci::rgb(doc.color_of(e), false);
            let flat = e.shape.flat();
            let parts: &[Shape] = match &flat {
                Some(v) => v,
                None => std::slice::from_ref(&e.shape),
            };
            for s in parts {
                draw_2d(pm, s, &map, sc, [r, g, b], &stroke);
            }
        }
    }

    // ---- overall dimensions of the geometry this view shows (the layout
    // has them only when `draws_dims`). They measure the geometry alone but
    // sit beyond everything drawn, notes included, in the room the layout
    // keeps there, with extension lines back to the geometry.
    if lay.dim > 0.0 {
        let gb = bounds_of(doc, solids, cam, d2, false);
        let (lo, hi) = (map(gb.min), map(gb.max));
        let (blo, bhi) = (map(bb.min), map(bb.max));
        let dimc = paint([200, 40, 40], 255);
        let (k, off) = (lay.dim, 22.0 * lay.dim);
        let (y, x) = (blo.1.max(lo.1) + off, bhi.0.max(hi.0) + off);
        dim_px(pm, (lo.0, y), (hi.0, y), (lo.0, lo.1), (hi.0, lo.1), &crate::fmt::num(gb.size().x, 2), k, &dimc);
        dim_px(pm, (x, lo.1), (x, hi.1), (hi.0, lo.1), (hi.0, hi.1), &crate::fmt::num(gb.size().y, 2), k, &dimc);
    }
}

/// A solid ready to draw: its mesh, colour and outline candidates.
struct Body {
    mesh: Mesh,
    rgb: [u8; 3],
    edges: Vec<Piece>,
}

/// One piece of mesh edge, with the normals of the faces that meet there.
struct Piece {
    a: V3,
    b: V3,
    n1: V3,
    /// `None` when not exactly two faces meet (an open or non-manifold edge).
    n2: Option<V3>,
    /// The surface folds here by more than 20°: always outlined.
    fold: bool,
}

/// Every distinct edge piece of a mesh. Boolean results have T-junctions
/// (a long edge meets several short ones), so each triangle edge is first
/// cut at the mesh vertices lying on it, and the pieces are matched up.
fn edge_pieces(m: &Mesh) -> Vec<Piece> {
    use std::collections::HashMap;
    if m.tris.is_empty() {
        return vec![];
    }
    let q = (m.bbox().size().len() * 1e-7).max(1e-12);
    let key = |p: V3| [(p.x / q).round() as i64, (p.y / q).round() as i64, (p.z / q).round() as i64];
    let normals: Vec<V3> = m.tris.iter().map(|t| (t[1] - t[0]).cross(t[2] - t[0]).norm()).collect();
    let tol = q * 10.0;
    let split = m.tris.len() <= 20_000;
    let coord = |v: V3, axis: usize| [v.x, v.y, v.z][axis];
    let mut verts = Vec::new();
    let mut axes: [Vec<usize>; 3] = Default::default();
    if split {
        verts.extend(m.tris.iter().flatten().copied());
        verts.sort_by(|a, b| a.x.total_cmp(&b.x));
        verts.dedup_by(|a, b| key(*a) == key(*b));
        for (axis, order) in axes.iter_mut().enumerate() {
            order.extend(0..verts.len());
            if axis != 0 {
                order.sort_unstable_by(|&i, &j| coord(verts[i], axis).total_cmp(&coord(verts[j], axis)));
            }
        }
    }
    let mut hits = Vec::new();
    type Key = ([i64; 3], [i64; 3]);
    // Only the first two face normals can affect an edge's outline.
    let mut owners: HashMap<Key, (V3, V3, [usize; 2], usize)> = HashMap::new();
    for (i, t) in m.tris.iter().enumerate() {
        for e in 0..3 {
            let (a, b) = (t[e], t[(e + 1) % 3]);
            let d = b - a;
            let mut pts = vec![a, b];
            let l2 = d.dot(d);
            if split && l2 > 0.0 {
                // Use the narrowest coordinate interval. A short list already
                // costs less to scan than another pair of binary searches.
                let mut candidates = &axes[0][..];
                for (axis, order) in axes.iter().enumerate() {
                    let (u, v) = (coord(a, axis), coord(b, axis));
                    let lo = order.partition_point(|&i| coord(verts[i], axis) < u.min(v) - tol);
                    let hi = order.partition_point(|&i| coord(verts[i], axis) <= u.max(v) + tol);
                    if hi - lo <= candidates.len() {
                        candidates = &order[lo..hi];
                    }
                    if candidates.len() <= 32 {
                        break;
                    }
                }
                hits.clear();
                for &id in candidates {
                    let v = verts[id];
                    let s = (v - a).dot(d) / l2;
                    if s > 1e-9 && s < 1.0 - 1e-9 && ((a + d * s) - v).len() <= tol {
                        hits.push(id);
                    }
                }
                // Preserve insertion order when two vertices project to the same point.
                hits.sort_unstable();
                pts.extend(hits.iter().map(|&id| verts[id]));
                pts.sort_by(|p, r| (*p - a).dot(d).total_cmp(&(*r - a).dot(d)));
            }
            for w in pts.windows(2) {
                let (ka, kb) = (key(w[0]), key(w[1]));
                if ka == kb {
                    continue;
                }
                let k = if ka < kb { (ka, kb) } else { (kb, ka) };
                let (_, _, faces, count) = owners.entry(k).or_insert((w[0], w[1], [i; 2], 0));
                if *count == 1 {
                    faces[1] = i;
                }
                *count += 1;
            }
        }
    }
    let cos = 20f64.to_radians().cos();
    let mut out: Vec<Piece> = owners
        .into_values()
        .map(|(a, b, faces, count)| {
            let n1 = normals[faces[0]];
            let n2 = if count == 2 { Some(normals[faces[1]]) } else { None };
            let fold = match n2 {
                Some(n2) => n1.dot(n2) < cos,
                None => true,
            };
            Piece { a, b, n1, n2, fold }
        })
        .collect();
    // HashMap order is random: sort so renders are reproducible
    out.sort_by(|p, r| p.a.x.total_cmp(&r.a.x).then(p.a.y.total_cmp(&r.a.y)).then(p.a.z.total_cmp(&r.a.z)).then(p.b.x.total_cmp(&r.b.x)));
    out
}

/// Render the solids of one cell into an anti-aliased, transparent pixmap
/// the size of the cell: a z-buffer at `ss`× resolution, flat-shaded faces,
/// then fold and silhouette edges drawn only where they are not hidden.
fn raster(c: Cell, cam: &Cam, map: &dyn Fn(V2) -> (f32, f32), solids: &[Body], px_per: f64) -> Pixmap {
    let (cw, ch) = ((c.w.floor() as usize).max(1), (c.h.floor() as usize).max(1));
    let ss: usize = if cw * ch > 1_500_000 { 2 } else { 3 };
    let (bw, bh) = (cw * ss, ch * ss);
    let (ox, oy) = (c.x.floor(), c.y.floor());
    let sf = ss as f32;
    let mut scene = B3::empty();
    for b in solids {
        scene.union(&b.mesh.bbox());
    }
    // depth is kept relative to the middle of the scene, worked out in f64:
    // an absolute f32 depth runs out of precision far from the origin (0.5
    // units at 5e6) and lets hidden faces show through
    let zref = if scene.is_empty() { 0.0 } else { ((scene.min + scene.max) * 0.5).dot(cam.f) };
    let to_px = |p: V3| -> (f32, f32, f32) {
        let (x, y) = map(v2(p.dot(cam.r), p.dot(cam.u)));
        ((x - ox) * sf, (y - oy) * sf, (p.dot(cam.f) - zref) as f32)
    };
    let mut z = vec![f32::INFINITY; bw * bh];
    // per subpixel: the face it shows (an index into `faces`, `NONE` for
    // the background), with the `INK` bit set where an edge is drawn. The
    // face is kept under the ink: edges are tested against the plane of
    // the face in front of them, not against a nearby subpixel's depth.
    const NONE: u32 = 0x7fff_ffff;
    const INK: u32 = 0x8000_0000;
    let mut face = vec![NONE; bw * bh];
    // each face's shade and how its depth changes per subpixel across x, y
    let mut faces: Vec<([u8; 3], f32, f32)> = Vec::new();
    let spx = px_per * sf as f64; // subpixels per model unit
    let light = (cam.u * 0.9 - cam.f - cam.r * 0.35).norm();
    let edge_fn = |a: (f32, f32), b: (f32, f32), p: (f32, f32)| (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);

    for body in solids {
        for t in &body.mesh.tris {
            let n = (t[1] - t[0]).cross(t[2] - t[0]).norm();
            let nf = n.dot(cam.f);
            if nf >= -1e-9 {
                continue; // facing away
            }
            let k = 0.38 + 0.62 * n.dot(light).max(0.0);
            let shade = body.rgb.map(|v| (v as f64 * k).round().min(255.0) as u8);
            let p = t.map(to_px);
            let (p0, p1, p2) = ((p[0].0, p[0].1), (p[1].0, p[1].1), (p[2].0, p[2].1));
            let area = edge_fn(p0, p1, p2);
            if area.abs() < 1e-9 {
                continue;
            }
            let x0 = p0.0.min(p1.0).min(p2.0).floor().max(0.0) as usize;
            let x1 = (p0.0.max(p1.0).max(p2.0).ceil() as isize).min(bw as isize - 1);
            let y0 = p0.1.min(p1.1).min(p2.1).floor().max(0.0) as usize;
            let y1 = (p0.1.max(p1.1).max(p2.1).ceil() as isize).min(bh as isize - 1);
            if x1 < 0 || y1 < 0 {
                continue;
            }
            // on the plane, depth moves -(n.r dr + n.u du)/n.f; screen x
            // grows with r and y with -u, both by `spx` per unit (capped
            // where the face is all but edge-on)
            let g = |v: f64| ((v / nf).clamp(-1e4, 1e4) / spx) as f32;
            let fi = faces.len() as u32;
            faces.push((shade, g(-n.dot(cam.r)), g(n.dot(cam.u))));
            // a hair of slack (about 1/50 px from each edge) closes cracks
            // between neighbouring triangles; weights are normalised to 0..1
            let lens = [(p1.0 - p2.0).hypot(p1.1 - p2.1), (p2.0 - p0.0).hypot(p2.1 - p0.1), (p0.0 - p1.0).hypot(p0.1 - p1.1)];
            let sl = lens.map(|l| -0.02 * l / area.abs());
            for y in y0..=y1 as usize {
                for x in x0..=x1 as usize {
                    let s = (x as f32 + 0.5, y as f32 + 0.5);
                    let (w0, w1, w2) = (edge_fn(p1, p2, s) / area, edge_fn(p2, p0, s) / area, edge_fn(p0, p1, s) / area);
                    if w0 < sl[0] || w1 < sl[1] || w2 < sl[2] {
                        continue;
                    }
                    let d = w0 * p[0].2 + w1 * p[1].2 + w2 * p[2].2;
                    let i = y * bw + x;
                    if d < z[i] {
                        z[i] = d;
                        face[i] = fi;
                    }
                }
            }
        }
    }

    // edges: folds always, smooth surfaces only along their silhouette. An
    // edge shows where it is no deeper than the plane of the face in front,
    // taken at the edge itself: exact on the faces that own it, whatever
    // their slope, so the tolerance only covers rounding (f32 depth across
    // the scene) and a few subpixels of depth. Being in subpixels, it gets
    // finer with resolution: walls a few subpixels thick hide what is behind.
    let extent = solids.iter().map(|b| b.mesh.bbox().size().len()).fold(0.0, f64::max) as f32;
    let bias = extent * 1e-6 + 3.0 / spx as f32;
    let ink = [34u8, 36, 44];
    let r = sf * 0.55;
    let (lo, hi) = ((-r - 1.0, -r - 1.0), (bw as f32 + r + 1.0, bh as f32 + r + 1.0));
    for body in solids {
        for e in &body.edges {
            let (fa, fb) = (e.n1.dot(cam.f), e.n2.map(|n| n.dot(cam.f)));
            let show = match fb {
                // a fold between two back faces is never visible
                Some(fb) => (e.fold && (fa < 0.0 || fb < 0.0)) || (fa < 0.0) != (fb < 0.0),
                None => true,
            };
            if !show {
                continue;
            }
            let (a, b) = (to_px(e.a), to_px(e.b));
            // only the part that can touch the buffer: the work stays bounded
            // by the image size whatever the scale
            let Some((t0, t1)) = clip_segment((a.0, a.1), (b.0, b.1), lo, hi) else { continue };
            let at = |t: f32| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, a.2 + (b.2 - a.2) * t);
            let (a, b) = (at(t0), at(t1));
            // a capsule of radius r: every subpixel whose centre lies within r
            // of the segment, so the line weight is the same all along it
            let (ex, ey) = (b.0 - a.0, b.1 - a.1);
            let l2 = ex * ex + ey * ey;
            let y0 = (a.1.min(b.1) - r).floor().max(0.0) as usize;
            let y1 = ((a.1.max(b.1) + r).ceil() as isize).min(bh as isize - 1);
            for py in y0 as isize..=y1 {
                let qy = py as f32 + 0.5;
                // the stretch of segment within r of this row, widened by r
                let (ta, tb) = if ey.abs() < 1e-6 {
                    (0.0, 1.0)
                } else {
                    let (u, v) = ((qy - r - a.1) / ey, (qy + r - a.1) / ey);
                    (u.min(v).clamp(0.0, 1.0), u.max(v).clamp(0.0, 1.0))
                };
                let (xa, xb) = (a.0 + ex * ta, a.0 + ex * tb);
                let x0 = (xa.min(xb) - r).floor().max(0.0) as usize;
                let x1 = ((xa.max(xb) + r).ceil() as isize).min(bw as isize - 1);
                for px in x0 as isize..=x1 {
                    let qx = px as f32 + 0.5;
                    let t = if l2 > 0.0 { (((qx - a.0) * ex + (qy - a.1) * ey) / l2).clamp(0.0, 1.0) } else { 0.0 };
                    let (dx, dy) = (qx - a.0 - ex * t, qy - a.1 - ey * t);
                    if dx * dx + dy * dy > r * r {
                        continue;
                    }
                    let i = py as usize * bw + px as usize;
                    // depth of the face in front, moved from this subpixel
                    // to the nearest point of the edge along its plane
                    let front = match faces.get((face[i] & !INK) as usize) {
                        Some(&(_, gx, gy)) => z[i] - gx * dx - gy * dy,
                        None => f32::INFINITY,
                    };
                    if a.2 + (b.2 - a.2) * t <= front + bias {
                        face[i] |= INK;
                    }
                }
            }
        }
    }

    // box-filter down to the cell size (premultiplied alpha)
    let mut out = Pixmap::new(cw as u32, ch as u32).expect("cell size is positive");
    let n = (ss * ss) as u32;
    let px = out.pixels_mut();
    for y in 0..ch {
        for x in 0..cw {
            let (mut r, mut g, mut b, mut k) = (0u32, 0u32, 0u32, 0u32);
            for sy in 0..ss {
                let row = (y * ss + sy) * bw + x * ss;
                for sx in 0..ss {
                    let f = face[row + sx];
                    let c = if f & INK != 0 { Some(ink) } else { faces.get(f as usize).map(|v| v.0) };
                    if let Some(c) = c {
                        r += c[0] as u32;
                        g += c[1] as u32;
                        b += c[2] as u32;
                        k += 1;
                    }
                }
            }
            if k > 0 {
                let a = (k * 255 + n / 2) / n;
                let f = |v: u32| ((v + n / 2) / n).min(a) as u8;
                if let Some(c) = tiny_skia::PremultipliedColorU8::from_rgba(f(r), f(g), f(b), a as u8) {
                    px[y * cw + x] = c;
                }
            }
        }
    }
    out
}

/// Liang-Barsky: the parameter range `[t0, t1]` of segment a→b that lies
/// inside the rectangle lo..hi, or `None` when none of it does.
fn clip_segment(a: (f32, f32), b: (f32, f32), lo: (f32, f32), hi: (f32, f32)) -> Option<(f32, f32)> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (p, q) in [(-dx, a.0 - lo.0), (dx, hi.0 - a.0), (-dy, a.1 - lo.1), (dy, hi.1 - a.1)] {
        if !(p.is_finite() && q.is_finite()) {
            return None;
        }
        if p == 0.0 {
            if q < 0.0 {
                return None; // parallel to this side and outside it
            }
        } else if p < 0.0 {
            t0 = t0.max(q / p);
        } else {
            t1 = t1.min(q / p);
        }
    }
    (t0 <= t1).then_some((t0, t1))
}

fn draw_2d(pm: &mut Pixmap, s: &Shape, map: &dyn Fn(V2) -> (f32, f32), px_per: f64, col: [u8; 3], stroke: &Stroke) {
    let p = paint(col, 255);
    match s {
        Shape::Hatch { loops } => {
            let mut pb = PathBuilder::new();
            for l in loops {
                for (i, q) in l.iter().enumerate() {
                    let (x, y) = map(*q);
                    if i == 0 {
                        pb.move_to(x, y)
                    } else {
                        pb.line_to(x, y)
                    }
                }
                pb.close();
            }
            if let Some(path) = pb.finish() {
                pm.fill_path(&path, &p, FillRule::EvenOdd, Transform::identity(), None);
            }
        }
        Shape::Text { p: at, h, rot, s: text } => {
            let hp = (*h * px_per) as f32;
            if hp >= 1.5 {
                draw_text(pm, text, map(*at), hp * 1.42, *rot as f32, &p);
            }
        }
        _ => {
            for pl in s.polylines(0.4 / px_per) {
                let mut pb = PathBuilder::new();
                for (i, q) in pl.iter().enumerate() {
                    let (x, y) = map(*q);
                    if i == 0 {
                        pb.move_to(x, y)
                    } else {
                        pb.line_to(x, y)
                    }
                }
                if let Some(path) = pb.finish() {
                    pm.stroke_path(&path, &p, stroke, Transform::identity(), None);
                }
            }
        }
    }
}

/// A dimension in pixels: line a..b with ticks, extension lines from the
/// object points, and the label centred beside it; `k` scales the ticks
/// and text (1 = full size).
#[allow(clippy::too_many_arguments)]
fn dim_px(pm: &mut Pixmap, a: (f32, f32), b: (f32, f32), oa: (f32, f32), ob: (f32, f32), label: &str, k: f32, p: &Paint) {
    let st = Stroke { width: 1.0, ..Stroke::default() };
    let line = |pm: &mut Pixmap, x: (f32, f32), y: (f32, f32)| {
        let mut pb = PathBuilder::new();
        pb.move_to(x.0, x.1);
        pb.line_to(y.0, y.1);
        if let Some(path) = pb.finish() {
            pm.stroke_path(&path, p, &st, Transform::identity(), None);
        }
    };
    line(pm, a, b);
    line(pm, oa, a);
    line(pm, ob, b);
    let (t, fs) = (4.0 * k, 12.0 * k);
    for q in [a, b] {
        line(pm, (q.0 - t, q.1 + t), (q.0 + t, q.1 - t));
    }
    let w = text_width(label, fs);
    if (b.1 - a.1).abs() > (b.0 - a.0).abs() {
        // reads bottom to top, left of the line
        draw_text(pm, label, (a.0 - t, (a.1 + b.1) / 2.0 + w / 2.0), fs, 90.0, p);
    } else {
        draw_text(pm, label, ((a.0 + b.0) / 2.0 - w / 2.0, a.1 - t), fs, 0.0, p);
    }
}

// --------------------------------------------------------------- text

fn font() -> Option<FontRef<'static>> {
    FontRef::new(epaint_default_fonts::UBUNTU_LIGHT).ok()
}

/// How one character is set.
enum Glyph {
    Draw(GlyphId),
    /// Blank, a half-em wide.
    Gap,
    /// Nothing at all, no advance.
    Skip,
}

/// How `ch` is set. A character the font lacks shows as the font's
/// missing-glyph box (.notdef), like most renderers do, so the text is still
/// seen; whitespace and control characters it lacks just take space, and
/// formatting characters and combining marks it lacks take none.
fn glyph(cm: &skrifa::charmap::Charmap, ch: char) -> Glyph {
    if crate::geom::ignorable(ch) {
        return Glyph::Skip;
    }
    match cm.map(ch) {
        Some(g) => Glyph::Draw(g),
        None if crate::geom::combining(ch) => Glyph::Skip,
        None if ch.is_whitespace() || ch.is_control() => Glyph::Gap,
        None => Glyph::Draw(GlyphId::NOTDEF),
    }
}

pub fn text_width(s: &str, px: f32) -> f32 {
    let Some(f) = font() else { return px * 0.5 * s.chars().filter(|&ch| !crate::geom::ignorable(ch)).count() as f32 };
    let cm = f.charmap();
    let gm = f.glyph_metrics(Size::new(px), LocationRef::default());
    let adv = |ch: char| match glyph(&cm, ch) {
        Glyph::Draw(g) => gm.advance_width(g).unwrap_or(px * 0.5),
        Glyph::Gap => px * 0.5,
        Glyph::Skip => 0.0,
    };
    s.lines().map(|l| l.chars().map(adv).sum::<f32>()).fold(0.0, f32::max)
}

struct Pen<'a> {
    pb: &'a mut PathBuilder,
    t: [f32; 6],
}

impl Pen<'_> {
    fn xy(&self, x: f32, y: f32) -> (f32, f32) {
        (self.t[0] * x + self.t[1] * y + self.t[4], self.t[2] * x + self.t[3] * y + self.t[5])
    }
}

impl OutlinePen for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let (a, b) = self.xy(x, y);
        self.pb.move_to(a, b);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (a, b) = self.xy(x, y);
        self.pb.line_to(a, b);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (a, b) = self.xy(cx0, cy0);
        let (c, d) = self.xy(x, y);
        self.pb.quad_to(a, b, c, d);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (a, b) = self.xy(cx0, cy0);
        let (c, d) = self.xy(cx1, cy1);
        let (e, f) = self.xy(x, y);
        self.pb.cubic_to(a, b, c, d, e, f);
    }
    fn close(&mut self) {
        self.pb.close();
    }
}

/// Draw text with its first baseline starting at `at` (pixels), `px` em
/// size, rotated `rot` degrees counter-clockwise.
pub fn draw_text(pm: &mut Pixmap, s: &str, at: (f32, f32), px: f32, rot: f32, p: &Paint) {
    let Some(f) = font() else { return };
    let cm = f.charmap();
    let outlines = f.outline_glyphs();
    let gm = f.glyph_metrics(Size::new(px), LocationRef::default());
    let (sn, cs) = rot.to_radians().sin_cos();
    let mut pb = PathBuilder::new();
    let pitch = px / 1.42 * TEXT_LINE_PITCH as f32;
    for (k, line) in s.lines().enumerate() {
        let mut pen_x = 0.0f32;
        let base_y = k as f32 * pitch;
        for ch in line.chars() {
            let g = match glyph(&cm, ch) {
                Glyph::Draw(g) => g,
                Glyph::Gap => {
                    pen_x += px * 0.5;
                    continue;
                }
                Glyph::Skip => continue,
            };
            if let Some(o) = outlines.get(g) {
                // glyph point (gx, gy) is y-up; it sits at (pen_x + gx, gy - base_y)
                // in the text frame, which turns CCW by `rot` on a y-down screen
                let t = [cs, -sn, -sn, -cs, at.0 + cs * pen_x + sn * base_y, at.1 - sn * pen_x + cs * base_y];
                let mut pen = Pen { pb: &mut pb, t };
                let _ = o.draw(DrawSettings::unhinted(Size::new(px), LocationRef::default()), &mut pen);
            }
            pen_x += gm.advance_width(g).unwrap_or(px * 0.5);
        }
    }
    if let Some(path) = pb.finish() {
        pm.fill_path(&path, p, FillRule::Winding, Transform::identity(), None);
    }
}

pub use tiny_skia;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn junctions_preserve_shared_and_nonmanifold_edges() {
        let (a, mid, b) = (v3(0., 0., 0.), v3(3., 0., 0.), v3(6., 0., 0.));
        let mut tris = vec![
            [a, b, v3(0., 1., 0.)],
            [mid, a, v3(0., -1., 0.)],
            [b, mid, v3(6., -1., 0.)],
            [mid, b, v3(6., 0., 1.)],
        ];
        // Crowd the x interval so the edge query also uses the y index.
        for i in 2..80 {
            let y = f64::from(i);
            tris.push([v3(1., y, 0.), v3(2., y, 0.), v3(1., y, 1.)]);
        }
        let edges = edge_pieces(&Mesh { tris });
        let find = |p, q| edges.iter().find(|e| (e.a == p && e.b == q) || (e.a == q && e.b == p));
        assert!(find(a, b).is_none());
        let shared = find(a, mid).unwrap();
        assert!(shared.n2.is_some() && !shared.fold);
        let triple = find(mid, b).unwrap();
        assert!(triple.n2.is_none() && triple.fold);
    }

    fn doc(src: &str) -> Doc {
        let mut d = Doc::new();
        let out = crate::cmd::run(&mut d, src);
        assert!(out.ok, "{}", out.text);
        d
    }

    fn bodies(d: &Doc) -> Vec<Body> {
        d.ents()
            .filter_map(|e| match &e.shape {
                Shape::Solid(s) => {
                    let mesh = s.mesh();
                    let edges = edge_pieces(&mesh);
                    Some(Body { mesh, rgb: [160, 170, 185], edges })
                }
                _ => None,
            })
            .collect()
    }

    fn rgb(pm: &Pixmap, x: u32, y: u32) -> [u8; 3] {
        let p = pm.pixel(x, y).unwrap();
        [p.red(), p.green(), p.blue()]
    }

    fn is_white(c: [u8; 3]) -> bool {
        c.iter().all(|&v| v >= 250)
    }

    #[test]
    fn layout_keeps_full_margins_in_ordinary_cells() {
        // 800x600 and 400x300 four views, 1600x1200 plan: exactly as before
        for (w, h) in [(400.0, 300.0), (200.0, 150.0), (1600.0, 1200.0)] {
            let c = Cell { x: 0.0, y: 0.0, w, h };
            assert_eq!(Layout::new(c, true, true), Layout { pad: PAD, label: LABEL, dim: 1.0 });
            assert_eq!(Layout::new(c, false, true), Layout { pad: PAD, label: LABEL, dim: 0.0 });
            // a single view has no label, so no band for one
            assert_eq!(Layout::new(c, true, false), Layout { pad: PAD, label: 0.0, dim: 1.0 });
            assert_eq!(Layout::new(c, false, false), Layout { pad: PAD, label: 0.0, dim: 0.0 });
        }
    }

    #[test]
    fn layout_always_leaves_room_for_the_content() {
        for w in (8..400).step_by(3) {
            for h in (8..300).step_by(5) {
                for (dims, labelled) in [(false, false), (true, false), (false, true), (true, true)] {
                    let c = Cell { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
                    let lay = Layout::new(c, dims, labelled);
                    let (aw, ah) = lay.room(c);
                    assert!(aw >= c.w * MIN_SHARE - 1e-3 && ah >= c.h * MIN_SHARE - 1e-3, "{w}x{h} {dims}: {lay:?}");
                    assert!(lay.dim == 0.0 || lay.dim >= DIM_MIN, "{w}x{h}: {lay:?}");
                    // a label is legible (its band holds 8 px text) or absent
                    assert!(lay.label == 0.0 || lay.label >= LABEL * LABEL_MIN - 1e-3, "{w}x{h}: {lay:?}");
                    assert!(labelled || lay.label == 0.0);
                }
            }
        }
    }

    #[test]
    fn tiny_images_still_fit_the_model() {
        // a four view with dims at 200x150 used to fall back to 1 px/unit,
        // painting the orthographic cells solid grey
        for (w, h) in [(200, 150), (160, 120), (64, 48)] {
            for src in ["BOX 0,0 1000,600 100", "BOX 0,0 1,0.6 0.1"] {
                let pm = render_pixmap(&doc(src), w, h, View::Four, true).unwrap();
                let (cw, ch) = (w / 2, h / 2);
                // the Top cell: the part sits inside, with white around it
                let border = (0..cw - 1).map(|x| rgb(&pm, x, 1)).chain((0..ch - 1).map(|y| rgb(&pm, 0, y)));
                assert!(border.clone().all(is_white), "{src} at {w}x{h}: Top cell overflows");
                assert!(!is_white(rgb(&pm, cw / 2 - 1, ch / 2 + 1)) || !is_white(rgb(&pm, cw / 2 - 3, ch / 2)), "{src} at {w}x{h}: no part in Top");
                let white = (0..cw - 1).flat_map(|x| (0..ch - 1).map(move |y| (x, y))).filter(|&(x, y)| is_white(rgb(&pm, x, y))).count();
                assert!(white * 3 > ((cw - 1) * (ch - 1)) as usize, "{src} at {w}x{h}: Top cell mostly filled");
            }
        }
        // a 64x48 plan used to scale 1:1 and show nothing
        let pm = render_pixmap(&doc("RECT 0,0 1000,600"), 64, 48, View::Plan, false).unwrap();
        let ink = (0..64).flat_map(|x| (0..48).map(move |y| (x, y))).filter(|&(x, y)| !is_white(rgb(&pm, x, y))).count();
        assert!(ink > 40, "plan at 64x48 is blank");
        assert!((0..64).all(|x| is_white(rgb(&pm, x, 0)) && is_white(rgb(&pm, x, 47))), "plan at 64x48 overflows");
    }

    #[test]
    fn edge_work_is_bounded_by_the_image() {
        // even at a scale that puts the model far outside the cell (what the
        // old 1 px/unit fallback did), drawing the edges must stay quick
        let d = doc("BOX 0,0 1e8,1e8 1e8");
        let solids = bodies(&d);
        let mut pm = Pixmap::new(80, 60).unwrap();
        let t = std::time::Instant::now();
        for cam in [TOP, FRONT, ISO] {
            draw_cell(&mut pm, &d, &solids, &cam, Cell { x: 0.0, y: 0.0, w: 80.0, h: 60.0 }, false, None, false, 1.0);
        }
        assert!(t.elapsed().as_secs_f64() < 2.0, "took {:?}", t.elapsed());
    }

    #[test]
    fn clip_segment_keeps_the_inside_part() {
        let (lo, hi) = ((0.0, 0.0), (10.0, 10.0));
        assert_eq!(clip_segment((-10.0, 5.0), (20.0, 5.0), lo, hi), Some((1.0 / 3.0, 2.0 / 3.0)));
        assert_eq!(clip_segment((2.0, 2.0), (3.0, 3.0), lo, hi), Some((0.0, 1.0)));
        assert_eq!(clip_segment((-5.0, -1.0), (20.0, -1.0), lo, hi), None);
        assert_eq!(clip_segment((-5.0, 20.0), (20.0, 12.0), lo, hi), None);
        assert_eq!(clip_segment((f32::NAN, 0.0), (1.0, 1.0), lo, hi), None);
    }

    #[test]
    fn hidden_faces_stay_hidden_far_from_the_origin() {
        // a plate in front of a box: at 1e8 an absolute f32 depth (8-unit
        // steps) let the box show through the plate in the Front view
        let scene = |o: f64| {
            let src = format!("BOX {o}+2,{o}+3 {o}+8,{o}+6 4 =back; CO 1; BOX {o},{o} {o}+10,{o}+2 6 =front");
            render_pixmap(&doc(&src), 800, 600, View::Four, false).unwrap()
        };
        let (near, far) = (scene(0.0), scene(1e8));
        let mut differ = 0;
        let mut grey = 0;
        for y in 300..600 {
            for x in 0..400 {
                let (a, b) = (rgb(&near, x, y), rgb(&far, x, y));
                if (0..3).any(|i| a[i].abs_diff(b[i]) > 40) {
                    differ += 1;
                }
                // the box is grey, the plate red: no grey well inside the plate
                if b[1] > 60 && b[0].abs_diff(b[1]) < 30 && !is_white(b) && (40..360).contains(&x) && (360..560).contains(&y) {
                    grey += 1;
                }
            }
        }
        assert_eq!(grey, 0, "back box shows through the plate");
        assert!(differ < 200, "{differ} pixels of the Front view change with the offset");
    }

    #[test]
    fn straight_edges_have_uniform_weight() {
        // a long horizontal outline swept across a whole pixel in 1/300 px
        // steps, its length changing too: every column in its middle must
        // look the same (stamped disks drifted in and out of the outer
        // subpixel row, leaving lighter stretches)
        let d = doc("BOX 0,0 40,10 5");
        let solids = bodies(&d);
        let c = Cell { x: 0.0, y: 0.0, w: 320.0, h: 110.0 };
        for k in 0..300 {
            let (sc, y0) = (7.3 + k as f64 * 0.00113, 95.0 + k as f64 / 300.0);
            let map = move |p: V2| -> (f32, f32) { ((10.0 + p.x * sc) as f32, (y0 - p.y * sc) as f32) };
            let img = raster(c, &TOP, &map, &solids, sc);
            let (xa, xb) = ((10.0 + 3.0 * sc) as u32, (10.0 + 37.0 * sc) as u32);
            for ey in [y0, y0 - 10.0 * sc] {
                for y in (ey as u32 - 3)..=(ey as u32 + 3) {
                    let first = img.pixel(xa, y).unwrap();
                    for x in xa..xb {
                        let p = img.pixel(x, y).unwrap();
                        let d = [p.red().abs_diff(first.red()), p.alpha().abs_diff(first.alpha())];
                        assert!(d.iter().all(|&v| v <= 2), "k={k}: row {y} varies at x={x}: {p:?} vs {first:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn missing_glyphs_show_as_boxes() {
        let ink = |s: &str| {
            let mut pm = Pixmap::new(200, 60).unwrap();
            pm.fill(Color::WHITE);
            draw_text(&mut pm, s, (10.0, 40.0), 30.0, 0.0, &paint([0, 0, 0], 255));
            pm.pixels().iter().filter(|p| p.red() < 200).count()
        };
        // CJK and symbols Ubuntu Light lacks used to leave no mark at all
        for s in ["中文", "✓", "→", "∅"] {
            assert!(ink(s) > 20, "{s:?} draws nothing");
        }
        // whitespace and control characters still take space without a box
        assert_eq!(ink("\t \u{3000}"), 0);
        assert!(text_width("中文", 30.0) > 20.0);
        // U+3000 is whitespace the font lacks: it keeps the half-em advance
        let f = font().unwrap();
        assert!(f.charmap().map('\u{3000}').is_none());
        let gap = text_width("a\u{3000}b", 30.0) - text_width("a", 30.0) - text_width("b", 30.0);
        assert!((gap - 15.0).abs() < 1e-3, "{gap}");
    }

    /// Pixels of `s` drawn at 30 px, as a sorted list of inked positions.
    fn text_ink(s: &str) -> Vec<(u32, u32)> {
        let mut pm = Pixmap::new(300, 60).unwrap();
        pm.fill(Color::WHITE);
        draw_text(&mut pm, s, (10.0, 40.0), 30.0, 0.0, &paint([0, 0, 0], 255));
        (0..60).flat_map(|y| (0..300).map(move |x| (x, y))).filter(|&(x, y)| pm.pixel(x, y).unwrap().red() < 200).collect()
    }

    #[test]
    fn formatting_characters_draw_nothing_and_take_no_space() {
        // zero-width space, variation selector 16, BOM, joiners, soft hyphen:
        // each used to draw a missing-glyph box
        for s in ["\u{200B}", "\u{FE0F}", "\u{FEFF}", "\u{200D}\u{200C}\u{2060}", "\u{00AD}", "\u{E0041}"] {
            assert!(text_ink(s).is_empty(), "{s:?} draws something");
            assert_eq!(text_width(s, 30.0), 0.0, "{s:?} takes space");
        }
        assert_eq!(text_ink("a\u{200B}b"), text_ink("ab"));
        assert_eq!(text_width("a\u{200B}b", 30.0), text_width("ab", 30.0));
        // an emoji written with VS16: one box (the font lacks the symbol), not two
        assert_eq!(text_ink("OK\u{2714}\u{FE0F}"), text_ink("OK\u{2714}"));
        assert_eq!(text_ink("\u{FEFF}ab"), text_ink("ab"));
        // a combining mark the font lacks is left out, not boxed
        let f = font().unwrap();
        assert!(f.charmap().map('\u{20DD}').is_none());
        assert_eq!(text_ink("e\u{20DD}x"), text_ink("ex"));
        assert_eq!(text_width("e\u{20DD}", 30.0), text_width("e", 30.0));
    }

    fn ink_rows(pm: &Pixmap, x0: u32, x1: u32, y0: u32, y1: u32) -> Vec<u32> {
        (y0..y1).filter(|&y| (x0..x1).any(|x| !is_white(rgb(pm, x, y)))).collect()
    }

    /// Ink bounds (x0, y0, x1, y1), inclusive.
    fn ink_box(pm: &Pixmap) -> (u32, u32, u32, u32) {
        let (w, h) = (pm.width(), pm.height());
        let ink: Vec<(u32, u32)> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|&(x, y)| !is_white(rgb(pm, x, y))).collect();
        assert!(!ink.is_empty());
        let xs = ink.iter().map(|p| p.0);
        let ys = ink.iter().map(|p| p.1);
        (xs.clone().min().unwrap(), ys.clone().min().unwrap(), xs.max().unwrap(), ys.max().unwrap())
    }

    #[test]
    fn overall_dims_clear_the_notes_and_measure_the_geometry() {
        // green notes beside and below the outline: the red dims used to be
        // drawn right through them, at a fixed offset from the geometry
        let d = doc("R 0,0 100,60; CO 3; T 80,25 8 \"LABEL\"; T 10,-12 8 \"BELOW\"");
        let pm = render_pixmap(&d, 400, 300, View::Plan, true).unwrap();
        let is_red = |c: [u8; 3]| c[0] > 150 && c[1] < 140 && c[2] < 140 && c[0] - c[1].max(c[2]) > 60;
        let is_green = |c: [u8; 3]| c[1] > 120 && c[0] < 120 && c[2] < 120;
        let (w, h) = (400u32, 300u32);
        let at = |x: u32, y: u32| rgb(&pm, x, y);
        let red: Vec<(u32, u32)> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|&(x, y)| is_red(at(x, y))).collect();
        assert!(red.len() > 100, "no dims drawn");
        let near_note = |&(x, y): &(u32, u32)| {
            (x.saturating_sub(2)..(x + 3).min(w)).any(|i| (y.saturating_sub(2)..(y + 3).min(h)).any(|j| is_green(at(i, j))))
        };
        let clash = red.iter().filter(|p| near_note(p)).count();
        assert_eq!(clash, 0, "dims drawn over the notes");
        // the horizontal dim still spans the outline (black), not the notes
        let black: Vec<u32> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|&(x, y)| at(x, y).iter().all(|&v| v < 90)).map(|p| p.0).collect();
        let (bx0, bx1) = (*black.iter().min().unwrap(), *black.iter().max().unwrap());
        let low = red.iter().map(|p| p.1).max().unwrap();
        let row: Vec<u32> = red.iter().filter(|p| p.1 + 6 >= low).map(|p| p.0).collect();
        let (rx0, rx1) = (*row.iter().min().unwrap(), *row.iter().max().unwrap());
        assert!(rx0.abs_diff(bx0) <= 6 && rx1.abs_diff(bx1) <= 6, "dim spans {rx0}..{rx1}, outline {bx0}..{bx1}");
    }

    #[test]
    fn thin_walls_hide_the_edges_behind_them() {
        // a pocket under a 2-unit skin of a 1000-unit plate: the depth bias
        // (0.15% of the model size) let its edges show on the top face
        let plain = render_pixmap(&doc("BOX 0,0 1000,1000 50"), 800, 600, View::Iso, false).unwrap();
        let hidden = render_pixmap(&doc("BOX 0,0 1000,1000 50 =p; BOX 300,300 700,700 49 -1 =k; SUB #p #k"), 800, 600, View::Iso, false).unwrap();
        let differ = |a: &Pixmap, b: &Pixmap| {
            (0..600).flat_map(|y| (0..800).map(move |x| (x, y))).filter(|&(x, y)| (0..3).any(|i| rgb(a, x, y)[i].abs_diff(rgb(b, x, y)[i]) > 40)).count()
        };
        assert_eq!(differ(&plain, &hidden), 0, "hidden pocket edges drawn");
        // an open pocket still shows its edges
        let open = render_pixmap(&doc("BOX 0,0 1000,1000 50 =p; BOX 300,300 700,700 60 10 =k; SUB #p #k"), 800, 600, View::Iso, false).unwrap();
        assert!(differ(&plain, &open) > 500);
    }

    #[test]
    fn four_view_labels_share_one_legible_size() {
        let part = "BOX 0,0 100,60 20 =plate; CYL 50,30 12 30 -5 =hole; SUB #plate #hole; CYL 20,20 5 40 =pin; UN #plate #pin";
        // with dims at 200x150 the Iso label (no dims in its cell) was drawn
        // about 1.6x larger than the others
        let pm = render_pixmap(&doc(part), 200, 150, View::Four, true).unwrap();
        // rows of label ink, relative to the cell's top
        let rows = |x0: u32, y0: u32| ink_rows(&pm, x0 + 1, x0 + 30, y0 + 1, y0 + 14).iter().map(|y| y - y0).collect::<Vec<u32>>();
        let (iso, front) = (rows(100, 0), rows(0, 75));
        let span = |r: &[u32]| (r[0], r[r.len() - 1]);
        // "Iso" and "Front" have no descenders: the same rows when equal in size
        assert_eq!(span(&iso), span(&front), "Iso {iso:?} vs Front {front:?}");
        assert_eq!(rows(0, 0)[0], iso[0], "Top and Iso cap heights differ");
        // and the Iso cell keeps a band only that tall, not its own full one
        // (17.5 px for 8 px text): the part gets the room (30 rows, not 24)
        let part_rows = ink_rows(&pm, 101, 199, 14, 74);
        assert!(part_rows.len() >= 28, "Iso part only {} rows high", part_rows.len());
        // at 64x48 the 8 px label used to overflow its band onto the part:
        // a blank row must part the label from the content
        let pm = render_pixmap(&doc("BOX 0,0 100,60 20"), 64, 48, View::Four, false).unwrap();
        let r = ink_rows(&pm, 0, 31, 0, 23);
        assert!(r.windows(2).any(|w| w[1] > w[0] + 1), "label touches the part: {r:?}");
    }

    #[test]
    fn empty_placeholder_stays_in_its_cell() {
        // at 64x48 a fixed 13 px "(empty)" ran across the dividers
        for src in ["NEW", "R 0,0 100,60"] {
            let pm = render_pixmap(&doc(src), 64, 48, View::Four, false).unwrap();
            // either side of the dividers (column 32, row 24) stays white
            for y in (0..48).filter(|&y| y != 24) {
                assert!(is_white(rgb(&pm, 31, y)) && is_white(rgb(&pm, 33, y)), "{src}: ink by the divider at row {y}");
            }
            for x in (0..64).filter(|&x| x != 32) {
                assert!(is_white(rgb(&pm, x, 23)) && is_white(rgb(&pm, x, 25)), "{src}: ink by the divider at column {x}");
            }
            // still there, in the lower part of each empty cell
            assert!(!ink_rows(&pm, 33, 64, 12, 23).is_empty(), "{src}: no placeholder in Iso");
        }
    }

    #[test]
    fn single_views_are_centred() {
        // no label band is kept for a view that has no label: the content
        // used to sit a band's half below the middle
        for (src, view) in [("R 0,0 100,60", View::Plan), ("BOX 0,0 100,60 20", View::Iso), ("R 0,0 60,100", View::Plan)] {
            for (w, h) in [(400, 300), (64, 48)] {
                let pm = render_pixmap(&doc(src), w, h, view, false).unwrap();
                let (x0, y0, x1, y1) = ink_box(&pm);
                assert!(y0.abs_diff(h - 1 - y1) <= 1, "{src} {view:?} {w}x{h}: top {y0}, bottom {}", h - 1 - y1);
                assert!(x0.abs_diff(w - 1 - x1) <= 1, "{src} {view:?} {w}x{h}: left {x0}, right {}", w - 1 - x1);
            }
        }
    }

    #[test]
    fn no_room_is_kept_for_dims_that_are_not_drawn() {
        // the plan's own DIMs, or nothing but notes: no overall dims, so
        // --dims must not shrink and shift the drawing
        for src in ["R 0,0 100,60; DIM 0,0 100,0 -10", "T 0,0 5 \"hello\""] {
            for view in [View::Plan, View::Four] {
                let a = render_pixmap(&doc(src), 400, 300, view, true).unwrap();
                let b = render_pixmap(&doc(src), 400, 300, view, false).unwrap();
                assert!(a.data() == b.data(), "{src} {view:?}: --dims changes the drawing");
            }
        }
        // while real overall dims still get their room: drawn in red, with
        // the outline (black) made smaller to leave space for them
        let a = render_pixmap(&doc("R 0,0 100,60"), 400, 300, View::Plan, true).unwrap();
        let b = render_pixmap(&doc("R 0,0 100,60"), 400, 300, View::Plan, false).unwrap();
        let px = |pm: &Pixmap, f: &dyn Fn([u8; 3]) -> bool| (0..300).flat_map(|y| (0..400).map(move |x| (x, y))).filter(|&(x, y)| f(rgb(pm, x, y))).map(|p| p.0).collect::<Vec<u32>>();
        let red = |c: [u8; 3]| c[0] > 150 && c[1] < 120 && c[2] < 120;
        let black = |c: [u8; 3]| c.iter().all(|&v| v < 90);
        assert!(px(&a, &red).len() > 100 && px(&b, &red).is_empty());
        let width = |v: Vec<u32>| v.iter().max().unwrap() - v.iter().min().unwrap();
        assert!(width(px(&a, &black)) + 20 < width(px(&b, &black)));
    }
}

