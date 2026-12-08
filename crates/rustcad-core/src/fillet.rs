//! Fillet, chamfer and extend: corner and boundary edits of 2D lines, arcs,
//! circles and polylines. The functions return new shapes and leave their
//! inputs alone; the command layer decides what replaces what.
//!
//! Work is done relative to a point of the geometry, so a corner far from
//! the origin is as exact as one at it.

use crate::fmt;
use crate::geom::{in_sweep, isect, norm_deg, polar, sweep, v2, Piece, Shape, V2};
use std::f64::consts::FRAC_PI_2;

/// Two shapes joined at a corner by [`fillet`] or [`chamfer`].
#[derive(Clone, Debug, PartialEq)]
pub struct Corner {
    /// The first shape, trimmed or extended to the corner (a circle is kept whole).
    pub a: Shape,
    /// The second shape, trimmed or extended to the corner.
    pub b: Shape,
    /// The new fillet arc or chamfer line; None for a sharp corner (radius or distances 0).
    pub join: Option<Shape>,
}

/// Sine of the angle below which two lines count as parallel.
const PARALLEL: f64 = 1e-9;

/// Why a shape can't be cut or lengthened to a corner because it is too short.
const USED_UP: &str = "would be used up";

/// The infinite curve a piece lies on.
#[derive(Clone, Copy, Debug)]
enum Carrier {
    /// Through `p` along the unit direction `u`.
    Line { p: V2, u: V2 },
    Circle { c: V2, r: f64 },
}

impl Carrier {
    fn shift(self, o: V2) -> Carrier {
        match self {
            Carrier::Line { p, u } => Carrier::Line { p: p - o, u },
            Carrier::Circle { c, r } => Carrier::Circle { c: c - o, r },
        }
    }

    /// +1 when `q` is left of the line or outside the circle, -1 on the
    /// other side, 0 when it is on the curve.
    fn side(self, q: V2) -> f64 {
        let (v, scale) = match self {
            Carrier::Line { p, u } => (u.cross(q - p), (q - p).len()),
            Carrier::Circle { c, r } => ((q - c).len() - r, r),
        };
        if v.abs() <= 1e-9 * scale {
            0.0
        } else {
            v.signum()
        }
    }

    /// The curve moved by `d` to the left (lines) or outward (circles);
    /// None when a circle would shrink to nothing.
    fn offset(self, d: f64) -> Option<Carrier> {
        match self {
            Carrier::Line { p, u } => Some(Carrier::Line { p: p + u.perp() * d, u }),
            Carrier::Circle { c, r } => (r + d > 1e-12 * r).then_some(Carrier::Circle { c, r: r + d }),
        }
    }

    /// The point of the curve closest to `q`.
    fn foot(self, q: V2) -> Option<V2> {
        match self {
            Carrier::Line { p, u } => Some(p + u * (q - p).dot(u)),
            Carrier::Circle { c, r } => {
                let v = q - c;
                let l = v.len();
                (l > 1e-12 * r).then(|| c + v * (r / l))
            }
        }
    }
}

/// Where two carriers cross (a touching pair gives one point).
fn meet(m: Carrier, n: Carrier) -> Vec<V2> {
    match (m, n) {
        (Carrier::Line { p, u }, Carrier::Line { p: q, u: w }) => {
            let den = u.cross(w);
            if den.abs() <= PARALLEL {
                return vec![];
            }
            vec![p + u * ((q - p).cross(w) / den)]
        }
        (Carrier::Line { p, u }, Carrier::Circle { c, r }) | (Carrier::Circle { c, r }, Carrier::Line { p, u }) => {
            let f = p + u * (c - p).dot(u);
            let disc = r * r - (f - c).dot(f - c);
            let tol = 1e-12 * r * r;
            if disc < -tol {
                vec![]
            } else if disc <= tol {
                vec![f]
            } else {
                let s = disc.sqrt();
                vec![f - u * s, f + u * s]
            }
        }
        (Carrier::Circle { c: c1, r: r1 }, Carrier::Circle { c: c2, r: r2 }) => {
            let e = c2 - c1;
            let d = e.len();
            if d <= 1e-12 * (r1 + r2) {
                return vec![];
            }
            let a = (r1 * r1 - r2 * r2 + d * d) / (2.0 * d);
            let h2 = r1 * r1 - a * a;
            let tol = 1e-12 * r1.max(r2).powi(2);
            let u = e * (1.0 / d);
            let m = c1 + u * a;
            if h2 < -tol {
                vec![]
            } else if h2 <= tol {
                vec![m]
            } else {
                let h = h2.sqrt();
                vec![m + u.perp() * h, m - u.perp() * h]
            }
        }
    }
}

fn shift_piece(p: Piece, o: V2) -> Piece {
    match p {
        Piece::Seg(a, b) => Piece::Seg(a - o, b - o),
        Piece::Arc { c, r, a0, a1, full } => Piece::Arc { c: c - o, r, a0, a1, full },
    }
}

/// Consecutive repeated points dropped (and, when closed, a last point
/// repeating the first), with the tolerance `poly_segs` uses.
fn clean(pts: &[V2], closed: bool) -> Vec<V2> {
    let mut v: Vec<V2> = Vec::with_capacity(pts.len());
    for p in pts {
        if v.last().is_none_or(|q| q.dist(*p) > 1e-12) {
            v.push(*p);
        }
    }
    if closed {
        while v.len() > 1 && v[0].dist(v[v.len() - 1]) <= 1e-12 {
            v.pop();
        }
    }
    v
}

/// What one shape brings to a corner.
#[derive(Clone, Debug)]
enum Part {
    Line { a: V2, b: V2 },
    Arc { c: V2, r: f64, a0: f64, a1: f64 },
    Circle { c: V2, r: f64 },
    /// Segment `s` (from `pts[s]` to `pts[s + 1]`) of an open polyline
    /// without repeated points; it is the first or the last segment.
    End { pts: Vec<V2>, s: usize },
}

fn cant(s: &Shape, what: &str) -> String {
    let k = match s {
        Shape::Text { .. } => "text",
        Shape::Hatch { .. } => "fills",
        Shape::Dim { .. } => "dimensions",
        Shape::Solid(_) => "solids",
        Shape::Circle { .. } => "circles",
        _ => "closed polylines",
    };
    format!("{k} can't be {what}")
}

impl Part {
    fn of(s: &Shape, pick: V2, what: &str) -> Result<Part, String> {
        match s {
            Shape::Line { a, b } if a.dist(*b) > 1e-12 => Ok(Part::Line { a: *a, b: *b }),
            Shape::Line { .. } => Err("the line has no length".into()),
            Shape::Arc { c, r, a0, a1 } => Ok(Part::Arc { c: *c, r: *r, a0: *a0, a1: *a1 }),
            Shape::Circle { c, r } => Ok(Part::Circle { c: *c, r: *r }),
            Shape::Poly { closed: true, .. } => Err(format!("a closed polyline has no free end ({})", if what == "filleted" { "explode it with X first" } else { "give it alone to work on its corners" })),
            Shape::Poly { pts, .. } => {
                let pts = clean(pts, false);
                if pts.len() < 2 {
                    return Err("the polyline has no length".into());
                }
                let n = pts.len() - 1;
                let d = |i: usize| Piece::Seg(pts[i], pts[i + 1]).nearest(pick).dist(pick);
                let s = (0..n).min_by(|&i, &j| d(i).total_cmp(&d(j))).unwrap_or(0);
                if s != 0 && s + 1 != n {
                    return Err(format!("only the first or last segment of an open polyline can be {what} with another shape"));
                }
                Ok(Part::End { pts, s })
            }
            _ => Err(cant(s, what)),
        }
    }

    fn piece(&self) -> Piece {
        match self {
            Part::Line { a, b } => Piece::Seg(*a, *b),
            Part::Arc { c, r, a0, a1 } => Piece::Arc { c: *c, r: *r, a0: *a0, a1: *a1, full: false },
            Part::Circle { c, r } => Piece::Arc { c: *c, r: *r, a0: 0.0, a1: 360.0, full: true },
            Part::End { pts, s } => Piece::Seg(pts[*s], pts[*s + 1]),
        }
    }

    fn carrier(&self) -> Carrier {
        match self {
            Part::Line { a, b } => Carrier::Line { p: *a, u: (*b - *a).norm() },
            Part::End { pts, s } => Carrier::Line { p: pts[*s], u: (pts[*s + 1] - pts[*s]).norm() },
            Part::Arc { c, r, .. } | Part::Circle { c, r } => Carrier::Circle { c: *c, r: *r },
        }
    }

    fn is_line(&self) -> bool {
        matches!(self, Part::Line { .. } | Part::End { .. })
    }

    /// The shape cut or lengthened so that it ends at `t` (relative to `o`)
    /// and runs on from there in the direction `k`.
    fn rebuild(&self, t: V2, o: V2, k: V2) -> Result<Shape, &'static str> {
        // a line part keeps more than a sliver of its length
        let keeps = |p: V2, q: V2, d: V2| (q - p).dot(d) > 1e-9 * d.dot(d);
        let tw = t + o;
        match self {
            Part::Line { a, b } => {
                let d = *b - *a;
                if k.dot(d) > 0.0 {
                    keeps(tw, *b, d).then_some(Shape::Line { a: tw, b: *b }).ok_or(USED_UP)
                } else {
                    keeps(*a, tw, d).then_some(Shape::Line { a: *a, b: tw }).ok_or(USED_UP)
                }
            }
            Part::End { pts, s } => {
                let (p, q) = (pts[*s], pts[*s + 1]);
                let d = q - p;
                let inner = "would be cut at an inner vertex (pick its first or last segment)";
                if k.dot(d) > 0.0 {
                    if *s != 0 {
                        return Err(inner);
                    }
                    if !keeps(tw, q, d) {
                        return Err(USED_UP);
                    }
                    let mut v = vec![tw];
                    v.extend_from_slice(&pts[1..]);
                    Ok(Shape::Poly { pts: v, closed: false })
                } else {
                    if *s + 2 != pts.len() {
                        return Err(inner);
                    }
                    if !keeps(p, tw, d) {
                        return Err(USED_UP);
                    }
                    let mut v = pts[..=*s].to_vec();
                    v.push(tw);
                    Ok(Shape::Poly { pts: v, closed: false })
                }
            }
            Part::Arc { c, r, a0, a1 } => {
                let v = t - (*c - o);
                let phi = v.ang();
                let inside = in_sweep(phi, *a0, *a1, 0.0);
                // outside the arc, `t` lies `back` degrees before its start
                // and `fwd` degrees after its end: the nearer end moves
                let (back, fwd) = (norm_deg(a0 - phi), norm_deg(phi - a1));
                if k.dot(v.perp()) > 0.0 {
                    // the arc runs on counterclockwise from t: t is its new start
                    let ok = if inside { norm_deg(a1 - phi) > 1e-9 } else { back <= fwd };
                    ok.then_some(Shape::Arc { c: *c, r: *r, a0: phi, a1: *a1 }).ok_or(USED_UP)
                } else {
                    let ok = if inside { norm_deg(phi - a0) > 1e-9 } else { fwd <= back };
                    ok.then_some(Shape::Arc { c: *c, r: *r, a0: *a0, a1: phi }).ok_or(USED_UP)
                }
            }
            Part::Circle { c, r } => Ok(Shape::Circle { c: *c, r: *r }),
        }
    }

    /// Whether the pick `q` (relative to `o`) is on the part kept when the
    /// shape ends at `t` and runs on from there in the direction `k`: for a
    /// line ahead of the corner, for an arc within its swept angle. A
    /// line's corner is `t`, or when the curves cross behind `t` (`cross`)
    /// the nearest such crossing, so a pick between the crossing and `t`
    /// still keeps the long part. A circle is kept whole, so it keeps every
    /// pick. A pick within `eps` of the kept part counts as on it.
    fn keeps_pick(&self, t: V2, o: V2, k: V2, q: V2, cross: &[V2], eps: f64) -> bool {
        let ahead = |x: V2, q: V2| (q - x).dot(k) >= -eps;
        match self {
            Part::Line { .. } | Part::End { .. } => {
                let behind = cross.iter().copied().filter(|x| ahead(*x, t)).min_by(|x, y| x.dist(t).total_cmp(&y.dist(t)));
                ahead(t, q) || behind.is_some_and(|x| ahead(x, q))
            }
            Part::Arc { c, r, a0, a1 } => {
                let c = *c - o;
                let (v, w) = (t - c, q - c);
                if w.len() <= 1e-12 * v.len() {
                    return true;
                }
                let (phi, psi) = (v.ang(), w.ang());
                let tol = (eps / v.len()).to_degrees() + 1e-9;
                let ccw = k.dot(v.perp()) > 0.0;
                let (d, span) = if ccw { (norm_deg(psi - phi), norm_deg(a1 - phi)) } else { (norm_deg(phi - psi), norm_deg(phi - a0)) };
                if d <= span + tol || d >= 360.0 - tol {
                    return true;
                }
                // a pick off the arc's sweep is kept when the kept arc is as near
                // it as the whole arc is (it keeps the arc's end nearest the pick)
                let (b0, b1) = if ccw { (phi, *a1) } else { (*a0, phi) };
                let kept = Piece::Arc { c, r: *r, a0: b0, a1: b1, full: false };
                let whole = Piece::Arc { c, r: *r, a0: *a0, a1: *a1, full: false };
                kept.nearest(q).dist(q) <= whole.nearest(q).dist(q) + eps
            }
            Part::Circle { .. } => true,
        }
    }
}

/// The direction in which a curve through the corner `x` runs toward the pick `q`.
fn toward(c: Carrier, x: V2, q: V2) -> Option<V2> {
    let (s, dir) = match c {
        Carrier::Line { u, .. } => ((q - x).dot(u), u),
        Carrier::Circle { c, .. } => ((x - c).cross(q - c), (x - c).perp().norm()),
    };
    (s != 0.0 && s.is_finite()).then(|| dir * s.signum())
}

fn signs(s: f64) -> &'static [f64] {
    if s > 0.0 {
        &[1.0]
    } else if s < 0.0 {
        &[-1.0]
    } else {
        &[1.0, -1.0]
    }
}

/// The shorter arc of the circle (`c`, `r`) from `ta` to `tb` as
/// (a0, a1, ka, kb): `ka` and `kb` are the directions in which the joined
/// shapes run on from `ta` and `tb`, away from the arc.
fn round(c: V2, ta: V2, tb: V2) -> Option<(f64, f64, V2, V2)> {
    rounds(c, ta, tb).first().copied()
}

/// Half a turn give or take this many degrees counts as half a turn.
const HALF_TURN: f64 = 1e-7;

/// As [`round`], but when `ta` and `tb` are half a turn apart both arcs
/// are as short, so both come back.
fn rounds(c: V2, ta: V2, tb: V2) -> Vec<(f64, f64, V2, V2)> {
    let (va, vb) = (ta - c, tb - c);
    let (al, be) = (va.ang(), vb.ang());
    let s = norm_deg(be - al);
    if !(1e-9..=360.0 - 1e-9).contains(&s) {
        return vec![];
    }
    let way = |dir: f64| if dir > 0.0 { (al, be, va.perp().norm() * -1.0, vb.perp().norm()) } else { (be, al, va.perp().norm(), vb.perp().norm() * -1.0) };
    if (s - 180.0).abs() <= HALF_TURN {
        vec![way(1.0), way(-1.0)]
    } else {
        vec![way(if s < 180.0 { 1.0 } else { -1.0 })]
    }
}

/// The best of several candidate corners. Candidates that keep fewer of
/// the picks are passed over; of the rest, the valid one with the lowest
/// score (how far its corner points are from the picks, then a tie
/// breaker) wins. A corner that throws a pick away is never returned:
/// when the best ones all do, the picked sides are refused. When none of
/// them is valid, the nearest one's error is returned, and it says so if
/// a candidate that throws a pick away would have worked.
#[derive(Default)]
struct Best {
    /// Fewest picks missed so far, and of the candidates that miss that
    /// many the nearest valid one and the nearest error.
    misses: u32,
    ok: Option<((f64, f64), Corner)>,
    err: Option<((f64, f64), String)>,
    /// A candidate that misses more picks is valid.
    other_ok: bool,
}

impl Best {
    fn offer(&mut self, misses: u32, score: (f64, f64), res: Result<Corner, String>) {
        let first = self.ok.is_none() && self.err.is_none();
        if first || misses < self.misses {
            self.other_ok |= self.ok.is_some();
            self.misses = misses;
            self.ok = None;
            self.err = None;
        } else if misses > self.misses {
            self.other_ok |= res.is_ok();
            return;
        }
        match res {
            Ok(c) => {
                if self.ok.as_ref().is_none_or(|(s, _)| score < *s) {
                    self.ok = Some((score, c));
                }
            }
            Err(e) => {
                if self.err.as_ref().is_none_or(|(s, _)| score < *s) {
                    self.err = Some((score, e));
                }
            }
        }
    }

    /// `none` is the error when there was no candidate, `sides` what to say
    /// when only candidates that throw a pick away work.
    fn finish(self, none: String, sides: &str) -> Result<Corner, String> {
        match (self.ok, self.err) {
            (Some(_), _) if self.misses > 0 => Err(sides.to_string()),
            (Some((_, c)), _) => Ok(c),
            (None, Some((_, e))) if self.other_ok => Err(format!("{sides} ({})", e.split_once(": ").map_or(e.as_str(), |(_, why)| why))),
            (None, Some((_, e))) => Err(e),
            (None, None) => Err(none),
        }
    }
}

/// Both parts rebuilt to the corner points `ta`, `tb` (relative to `o`).
fn join_at(pa: &Part, pb: &Part, (ta, ka): (V2, V2), (tb, kb): (V2, V2), o: V2, join: Option<Shape>, why: &str) -> Result<Corner, String> {
    let say = |which: &str, m: &str| if m == USED_UP { format!("{why}: the {which} shape {m}") } else { format!("the {which} shape {m}") };
    let a = pa.rebuild(ta, o, ka).map_err(|m| say("first", m))?;
    let b = pb.rebuild(tb, o, kb).map_err(|m| say("second", m))?;
    Ok(Corner { a, b, join })
}

/// The parts of two shapes, a local origin on the first, and the picks
/// moved onto the shapes, relative to that origin.
fn setup(a: &Shape, pick_a: V2, b: &Shape, pick_b: V2, what: &str) -> Result<(Part, Part, V2, V2, V2), String> {
    if ![pick_a, pick_b].iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
        return Err("pick points must be finite".into());
    }
    let pa = Part::of(a, pick_a, what)?;
    let pb = Part::of(b, pick_b, what)?;
    let o = pa.piece().nearest(pick_a);
    let qa = shift_piece(pa.piece(), o).nearest(pick_a - o);
    let qb = shift_piece(pb.piece(), o).nearest(pick_b - o);
    if let (Carrier::Line { u, .. }, Carrier::Line { u: w, .. }) = (pa.carrier(), pb.carrier()) {
        if u.cross(w).abs() <= PARALLEL {
            return Err("the lines are parallel".into());
        }
    }
    Ok((pa, pb, o, qa, qb))
}

/// Round the corner between two shapes with an arc of radius `r`.
///
/// Each shape is a line, an arc, a circle or the first or last segment of
/// an open polyline; `pick_a` and `pick_b` are points on (or near) the part
/// of each shape to keep. The arc lies on the side of each shape where the
/// other shape's pick is, and touches both, and it keeps the part of each
/// shape the pick is on; of several such arcs the one nearest the picks
/// wins. When no arc keeps the picked parts the fillet is refused rather
/// than keeping other parts. Lines, arcs and polyline ends are trimmed or
/// extended to the arc; a circle is kept whole. `r = 0` trims or extends
/// both to their crossing nearest the picks, a sharp corner.
///
/// Errors: shapes that can't be filleted, parallel lines, a radius too
/// small to tell from the shapes' rounding, a radius with no touching arc,
/// one that would use a shape up, or picks no arc keeps.
pub fn fillet(a: &Shape, pick_a: V2, b: &Shape, pick_b: V2, r: f64) -> Result<Corner, String> {
    if !(r.is_finite() && r >= 0.0) {
        return Err("the radius must be 0 or more".into());
    }
    let (pa, pb, o, qa, qb) = setup(a, pick_a, b, pick_b, "filleted")?;
    let (ca, cb) = (pa.carrier().shift(o), pb.carrier().shift(o));
    let mut best = Best::default();
    let sides = format!("can't be filleted with {} on the picked sides", fmt::n(r));
    let reach = |p: Piece| match shift_piece(p, o) {
        Piece::Seg(a, b) => a.len().max(b.len()),
        Piece::Arc { c, r, .. } => c.len() + r,
    };
    let (size, far) = (reach(pa.piece()).max(reach(pb.piece())), o.x.abs().max(o.y.abs()));
    if r == 0.0 {
        // each shape is kept from the crossing toward its pick; an arc can
        // be kept either way round from there, so both ways are tried, the
        // short way first. A result that no longer holds both picks is not
        // a way to keep the picked sides
        let tol = 1e-9 * size + 1e-12 * far;
        let kept = |was: &Shape, now: &Shape, q: V2| now.dist_to(q) <= was.dist_to(q) + tol;
        let ways = |c: Carrier, k: V2| match c {
            Carrier::Line { .. } => vec![k],
            Carrier::Circle { .. } => vec![k, -k],
        };
        for x in meet(ca, cb) {
            let (Some(ka), Some(kb)) = (toward(ca, x, qa), toward(cb, x, qb)) else {
                best.offer(0, (x.dist(qa) + x.dist(qb), 0.0), Err("pick each shape away from the corner".into()));
                continue;
            };
            for ka in ways(ca, ka) {
                for kb in ways(cb, kb) {
                    let res = join_at(&pa, &pb, (x, ka), (x, kb), o, None, "the corner is out of reach")
                        .and_then(|c| if kept(a, &c.a, pick_a) && kept(b, &c.b, pick_b) { Ok(c) } else { Err(sides.clone()) });
                    best.offer(0, (x.dist(qa) + x.dist(qb), 0.0), res);
                }
            }
        }
        return best.finish("the shapes don't meet, even extended".into(), &sides);
    }
    let least = 1e-10 * size.max(far);
    if r < least {
        let why = if far > size { "this far from 0,0" } else { "for shapes this size" };
        return Err(format!("radius too small: {why} it must be at least {}", fmt::qty(least)));
    }
    let (ra, rb) = (pick_a - o, pick_b - o);
    let cross = meet(ca, cb);
    let eps = 1e-9 * size + 1e-12 * far;
    for &sa in signs(ca.side(qb)) {
        for &sb in signs(cb.side(qa)) {
            let (Some(oa), Some(ob)) = (ca.offset(sa * r), cb.offset(sb * r)) else {
                continue;
            };
            for c in meet(oa, ob) {
                let (Some(ta), Some(tb)) = (ca.foot(c), cb.foot(c)) else {
                    continue;
                };
                for (a0, a1, ka, kb) in rounds(c, ta, tb) {
                    let arc = Shape::Arc { c: c + o, r, a0, a1 };
                    let misses = u32::from(!pa.keeps_pick(ta, o, ka, ra, &cross, eps)) + u32::from(!pb.keeps_pick(tb, o, kb, rb, &cross, eps));
                    // the two arcs of a half turn tie: the one through the picks' side wins
                    let mid = c + polar(r, a0 + 0.5 * sweep(a0, a1));
                    best.offer(misses, (ta.dist(qa) + tb.dist(qb), mid.dist(qa) + mid.dist(qb)), join_at(&pa, &pb, (ta, ka), (tb, kb), o, Some(arc), "radius too large"));
                }
            }
        }
    }
    best.finish(format!("radius too large: no arc of radius {} touches both", fmt::n(r)), &sides)
}

/// Cut the corner between two lines (or open polyline end segments) with
/// a straight line that starts `d1` along the first from their crossing
/// and ends `d2` along the second.
///
/// `pick_a` and `pick_b` choose the part of each line to keep, the side of
/// the crossing they are on. Both lines are trimmed or extended to the
/// chamfer; `d1 = d2 = 0` makes a sharp corner and no chamfer line.
pub fn chamfer(a: &Shape, pick_a: V2, b: &Shape, pick_b: V2, d1: f64, d2: f64) -> Result<Corner, String> {
    if !(d1.is_finite() && d2.is_finite() && d1 >= 0.0 && d2 >= 0.0) {
        return Err("chamfer distances must be 0 or more".into());
    }
    if (d1 == 0.0) != (d2 == 0.0) {
        return Err("chamfer distances must both be more than 0 (or both 0 for a sharp corner)".into());
    }
    let (pa, pb, o, qa, qb) = setup(a, pick_a, b, pick_b, "chamfered")?;
    if !(pa.is_line() && pb.is_line()) {
        return Err("only lines and polyline ends can be chamfered".into());
    }
    let (ca, cb) = (pa.carrier().shift(o), pb.carrier().shift(o));
    let x = *meet(ca, cb).first().ok_or("the lines are parallel")?;
    let (Some(ka), Some(kb)) = (toward(ca, x, qa), toward(cb, x, qb)) else {
        return Err("pick each line away from the corner".into());
    };
    let (ta, tb) = (x + ka * d1, x + kb * d2);
    let join = (d1 > 0.0).then(|| Shape::Line { a: ta + o, b: tb + o });
    join_at(&pa, &pb, (ta, ka), (tb, kb), o, join, "distance too large")
}

/// A pick point for [`fillet`] or [`chamfer`] when none is given: the end
/// of a line or arc farther from `other` (so the part toward the corner is
/// the one cut), or a point of an open polyline's end segment nearer
/// `other`. None for shapes without free ends.
pub fn default_pick(s: &Shape, other: &Shape) -> Option<V2> {
    let far = |p: V2, q: V2| if other.dist_to(p) >= other.dist_to(q) { p } else { q };
    match s {
        Shape::Line { a, b } => Some(far(*a, *b)),
        Shape::Arc { c, r, a0, a1 } => Some(far(*c + polar(*r, *a0), *c + polar(*r, *a1))),
        Shape::Poly { pts, closed: false } => {
            let pts = clean(pts, false);
            match pts.len() {
                0 | 1 => None,
                2 => Some(far(pts[0], pts[1])),
                n => {
                    let (end, inner) = if other.dist_to(pts[0]) <= other.dist_to(pts[n - 1]) { (pts[0], pts[1]) } else { (pts[n - 1], pts[n - 2]) };
                    Some(end.lerp(inner, 0.75))
                }
            }
        }
        _ => None,
    }
}

/// Why [`default_pick`] found no pick for one of two shapes: the reason
/// the shape can't be filleted or chamfered at all, else that a circle
/// needs pick points.
pub fn no_default_picks(a: &Shape, b: &Shape, chamfered: bool) -> String {
    let what = if chamfered { "chamfered" } else { "filleted" };
    let circle = |s: &Shape| matches!(s, Shape::Circle { .. });
    for s in [a, b] {
        if !circle(s) && default_pick(s, s).is_none() {
            if let Err(e) = Part::of(s, V2::default(), what) {
                return e;
            }
        }
    }
    if chamfered {
        "only lines and polyline ends can be chamfered".into()
    } else {
        "a circle needs pick points".into()
    }
}

// ------------------------------------------------------ polyline corners

/// A corner of a polyline without repeated points.
#[derive(Clone, Copy, Debug)]
struct Bend {
    v: V2,
    /// Unit directions to the previous and next vertex, and their distances.
    ua: V2,
    ub: V2,
    la: f64,
    lb: f64,
    /// Half the angle between `ua` and `ub`, in radians.
    half: f64,
}

impl Bend {
    fn straight(&self) -> bool {
        self.half >= FRAC_PI_2 - 1e-9
    }
}

/// The vertices with neighbours on both sides (every vertex when closed).
fn bends(pts: &[V2], closed: bool) -> Vec<Option<Bend>> {
    let n = pts.len();
    (0..n)
        .map(|i| {
            if !closed && (i == 0 || i + 1 == n) {
                return None;
            }
            let v = pts[i];
            let (pa, pb) = (pts[(i + n - 1) % n], pts[(i + 1) % n]);
            let (ua, ub) = ((pa - v).norm(), (pb - v).norm());
            let half = 0.5 * ua.cross(ub).abs().atan2(ua.dot(ub));
            Some(Bend { v, ua, ub, la: pa.dist(v), lb: pb.dist(v), half })
        })
        .collect()
}

/// The corners to work on: the one nearest `pick`, or every one.
fn chosen(bs: &[Option<Bend>], pick: Option<V2>) -> Result<Vec<bool>, String> {
    let real: Vec<usize> = (0..bs.len()).filter(|&i| bs[i].is_some_and(|b| !b.straight())).collect();
    let mut out = vec![false; bs.len()];
    match pick {
        Some(p) => {
            let near = |i: &usize| bs[*i].map_or(f64::INFINITY, |b| b.v.dist(p));
            let i = real.iter().copied().min_by(|i, j| near(i).total_cmp(&near(j))).ok_or("the polyline has no corner")?;
            out[i] = true;
        }
        None => {
            if real.is_empty() {
                return Err("the polyline has no corner".into());
            }
            for i in real {
                out[i] = true;
            }
        }
    }
    for b in bs.iter().zip(&out).filter(|(_, c)| **c).filter_map(|(b, _)| b.as_ref()) {
        if b.half < 1e-9 {
            return Err(format!("the polyline folds back on itself at {}", fmt::pt(b.v, 4)));
        }
    }
    Ok(out)
}

/// The polyline points a polyline corner edit works on: no repeats, at
/// least three of them, all finite.
fn corner_pts(pts: &[V2], closed: bool) -> Result<Vec<V2>, String> {
    let v = clean(pts, closed);
    if v.len() < 3 {
        return Err("the polyline has no corner".into());
    }
    Ok(v)
}

/// Each segment (from vertex i to i + 1) must hold what the corners at its
/// two ends take of it: `take(i)` is (taken toward the previous vertex,
/// taken toward the next one).
fn fits(pts: &[V2], closed: bool, take: impl Fn(usize) -> (f64, f64), why: &str) -> Result<(), String> {
    let n = pts.len();
    let segs = if closed { n } else { n - 1 };
    for i in 0..segs {
        let j = (i + 1) % n;
        let len = pts[i].dist(pts[j]);
        if take(i).1 + take(j).0 > len * (1.0 + 1e-9) {
            return Err(format!("{why} for the segment {} to {}", fmt::pt(pts[i], 4), fmt::pt(pts[j], 4)));
        }
    }
    Ok(())
}

/// Collects the straight runs and arcs of a filleted polyline in path order.
struct Runs {
    out: Vec<Shape>,
    run: Vec<V2>,
    eps: f64,
}

impl Runs {
    fn push(&mut self, p: V2) {
        match self.run.last() {
            Some(q) if q.dist(p) <= self.eps => {}
            _ => self.run.push(p),
        }
    }

    fn close_run(&mut self) {
        let run = std::mem::take(&mut self.run);
        match run.len() {
            0 | 1 => {}
            2 => self.out.push(Shape::Line { a: run[0], b: run[1] }),
            _ => self.out.push(Shape::Poly { pts: run, closed: false }),
        }
    }
}

/// Round corners of a polyline with arcs of radius `r`: the corner nearest
/// `pick`, or with no pick every corner (vertices whose segments are in
/// line are left alone).
///
/// A polyline can't hold arcs, so the result is its straight runs (a line
/// for a single segment, else an open polyline) and the new arcs, in path
/// order. For an open polyline that is runs and arcs taking turns from its
/// first point to its last; a closed one becomes one open path starting
/// just after the first rounded corner, and that corner's arc comes last.
/// Repeated points are dropped. Errors when a segment is too short for the
/// arcs at its two ends.
pub fn fillet_poly(pts: &[V2], closed: bool, r: f64, pick: Option<V2>) -> Result<Vec<Shape>, String> {
    if !(r.is_finite() && r > 0.0) {
        return Err("the radius must be more than 0".into());
    }
    let pts = corner_pts(pts, closed)?;
    let n = pts.len();
    let bs = bends(&pts, closed);
    let on = chosen(&bs, pick)?;
    let dist = |i: usize| match bs[i] {
        Some(b) if on[i] => r / b.half.tan(),
        _ => 0.0,
    };
    fits(&pts, closed, |i| (dist(i), dist(i)), "radius too large")?;
    let corner = |i: usize| -> (V2, V2, Shape) {
        let b = bs[i].unwrap();
        let d = dist(i).min(b.la).min(b.lb);
        let (ta, tb) = (b.ua * d, b.ub * d);
        let c = (b.ua + b.ub).norm() * (r / b.half.sin());
        let (a0, a1, _, _) = round(c, ta, tb).unwrap_or(((ta - c).ang(), (tb - c).ang(), V2::default(), V2::default()));
        (b.v + ta, b.v + tb, Shape::Arc { c: b.v + c, r, a0, a1 })
    };
    let longest = (0..n).map(|i| pts[i].dist(pts[(i + 1) % n])).fold(0.0, f64::max);
    let mut runs = Runs { out: Vec::new(), run: Vec::new(), eps: 1e-9 * longest };
    if closed {
        let first = (0..n).find(|&i| on[i]).unwrap_or(0);
        let (_, tb, last_arc) = corner(first);
        runs.push(tb);
        for k in 1..=n {
            let i = (first + k) % n;
            if !on[i] {
                runs.push(pts[i]);
                continue;
            }
            let (ta, tb, arc) = corner(i);
            runs.push(ta);
            runs.close_run();
            if i != first {
                runs.out.push(arc);
                runs.push(tb);
            }
        }
        runs.out.push(last_arc);
    } else {
        runs.push(pts[0]);
        for i in 1..n - 1 {
            if !on[i] {
                runs.push(pts[i]);
                continue;
            }
            let (ta, tb, arc) = corner(i);
            runs.push(ta);
            runs.close_run();
            runs.out.push(arc);
            runs.push(tb);
        }
        runs.push(pts[n - 1]);
        runs.close_run();
    }
    Ok(runs.out)
}

/// Cut corners of a polyline: the corner nearest `pick`, or with no pick
/// every corner. Each corner vertex is replaced by two points, `d1` back
/// along the segment before it and `d2` on along the segment after it (in
/// the polyline's point order). The polyline stays one shape and keeps
/// being closed or open. Repeated points are dropped.
pub fn chamfer_poly(pts: &[V2], closed: bool, d1: f64, d2: f64, pick: Option<V2>) -> Result<Shape, String> {
    if !(d1.is_finite() && d2.is_finite() && d1 > 0.0 && d2 > 0.0) {
        return Err("chamfer distances must be more than 0".into());
    }
    let pts = corner_pts(pts, closed)?;
    let n = pts.len();
    let bs = bends(&pts, closed);
    let on = chosen(&bs, pick)?;
    fits(&pts, closed, |i| if on[i] { (d1, d2) } else { (0.0, 0.0) }, "distance too large")?;
    let longest = (0..n).map(|i| pts[i].dist(pts[(i + 1) % n])).fold(0.0, f64::max);
    let eps = 1e-9 * longest;
    let mut out: Vec<V2> = Vec::with_capacity(n + 8);
    let mut push = |p: V2| {
        if out.last().is_none_or(|q| q.dist(p) > eps) {
            out.push(p);
        }
    };
    for ((b, &c), &p) in bs.iter().zip(&on).zip(&pts) {
        match b {
            Some(b) if c => {
                push(b.v + b.ua * d1.min(b.la));
                push(b.v + b.ub * d2.min(b.lb));
            }
            _ => push(p),
        }
    }
    if closed && out.len() > 1 && out[0].dist(out[out.len() - 1]) <= eps {
        out.pop();
    }
    Ok(Shape::Poly { pts: out, closed })
}

// ---------------------------------------------------------------- extend

/// The nearest distance beyond `eps` at which the ray from `e` along the
/// unit `w` meets a boundary piece.
fn ray_hit(e: V2, w: V2, eps: f64, bounds: &[Piece]) -> Option<f64> {
    let mut best: Option<f64> = None;
    let mut take = |s: f64| {
        if s > eps && s.is_finite() && best.is_none_or(|b| s < b) {
            best = Some(s);
        }
    };
    for b in bounds {
        match shift_piece(*b, e) {
            Piece::Seg(p, q) => {
                let d = q - p;
                let den = w.cross(d);
                if den.abs() <= 1e-12 * d.len() {
                    continue;
                }
                let t = p.cross(w) / den;
                if (-1e-9..=1.0 + 1e-9).contains(&t) {
                    take(p.cross(d) / den);
                }
            }
            Piece::Arc { c, r, a0, a1, full } => {
                let m = c.dot(w);
                let disc = r * r - (c - w * m).dot(c - w * m);
                if disc < -1e-12 * r * r {
                    continue;
                }
                let h = disc.max(0.0).sqrt();
                for s in [m - h, m + h] {
                    if full || in_sweep((w * s - c).ang(), a0, a1, 1e-6) {
                        take(s);
                    }
                }
            }
        }
    }
    best
}

/// Lengthen a line, an arc or an open polyline at the end nearer `pick`
/// until it meets the nearest boundary piece, the way TR shortens one.
///
/// A line or polyline end runs straight on; an arc runs on around its
/// circle (but not onto itself). A boundary the end already touches is
/// passed over for the next one. Boundaries are whole pieces: a line
/// isn't extended to meet a boundary's extension.
pub fn extend(target: &Shape, bounds: &[Piece], pick: V2) -> Result<Shape, String> {
    let none = || "no edge to extend to".to_string();
    match target {
        Shape::Line { a, b } => {
            let len = a.dist(*b);
            if len <= 1e-12 {
                return Err("the line has no length".into());
            }
            let at_a = pick.dist(*a) < pick.dist(*b);
            let (e, f) = if at_a { (*a, *b) } else { (*b, *a) };
            let w = (e - f).norm();
            let s = ray_hit(e, w, 1e-9 * len, bounds).ok_or_else(none)?;
            let p = e + w * s;
            Ok(if at_a { Shape::Line { a: p, b: *b } } else { Shape::Line { a: *a, b: p } })
        }
        Shape::Poly { pts, closed: false } => {
            let n = pts.len();
            if n < 2 {
                return Err("the polyline has no length".into());
            }
            let at_start = pick.dist(pts[0]) < pick.dist(pts[n - 1]);
            let (ei, e) = if at_start { (0, pts[0]) } else { (n - 1, pts[n - 1]) };
            let f = if at_start { pts.iter().find(|p| p.dist(e) > 1e-12) } else { pts.iter().rev().find(|p| p.dist(e) > 1e-12) };
            let f = *f.ok_or("the polyline has no length")?;
            let w = (e - f).norm();
            let s = ray_hit(e, w, 1e-9 * e.dist(f), bounds).ok_or_else(none)?;
            let mut v = pts.clone();
            v[ei] = e + w * s;
            Ok(Shape::Poly { pts: v, closed: false })
        }
        Shape::Arc { c, r, a0, a1 } => {
            let sw = sweep(*a0, *a1);
            let (p0, p1) = (*c + polar(*r, *a0), *c + polar(*r, *a1));
            let at_start = pick.dist(p0) < pick.dist(p1);
            let full = Piece::Arc { c: v2(0.0, 0.0), r: *r, a0: 0.0, a1: 360.0, full: true };
            let mut pts = Vec::new();
            let mut best: Option<(f64, f64)> = None;
            for b in bounds {
                pts.clear();
                isect(&full, &shift_piece(*b, *c), &mut pts);
                for p in &pts {
                    let phi = p.ang();
                    let gap = if at_start { norm_deg(a0 - phi) } else { norm_deg(phi - a1) };
                    if gap > 1e-7 && sw + gap < 360.0 - 1e-7 && best.is_none_or(|(g, _)| gap < g) {
                        best = Some((gap, phi));
                    }
                }
            }
            let (_, phi) = best.ok_or_else(none)?;
            Ok(if at_start { Shape::Arc { c: *c, r: *r, a0: phi, a1: *a1 } } else { Shape::Arc { c: *c, r: *r, a0: *a0, a1: phi } })
        }
        Shape::Circle { .. } | Shape::Poly { closed: true, .. } => Err("a closed shape has no end to extend".into()),
        _ => Err(cant(target, "extended")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::{polar, Affine};

    const FAR: V2 = v2(1e7, -1e7);

    fn l(ax: f64, ay: f64, bx: f64, by: f64) -> Shape {
        Shape::Line { a: v2(ax, ay), b: v2(bx, by) }
    }

    fn arc(c: V2, r: f64, a0: f64, a1: f64) -> Shape {
        Shape::Arc { c, r, a0, a1 }
    }

    fn moved(s: &Shape, o: V2) -> Shape {
        s.transform(&Affine::translate(o))
    }

    /// Positions agree to `tol`, angles to 1e-6 degrees.
    fn same(a: &Shape, b: &Shape, tol: f64) -> bool {
        let ang = |x: f64, y: f64| {
            let d = norm_deg(x - y);
            d.min(360.0 - d) < 1e-6
        };
        match (a, b) {
            (Shape::Line { a: p, b: q }, Shape::Line { a: s, b: t }) => p.dist(*s) <= tol && q.dist(*t) <= tol,
            (Shape::Arc { c, r, a0, a1 }, Shape::Arc { c: d, r: s, a0: b0, a1: b1 }) => c.dist(*d) <= tol && (r - s).abs() <= tol && ang(*a0, *b0) && ang(*a1, *b1),
            (Shape::Circle { c, r }, Shape::Circle { c: d, r: s }) => c.dist(*d) <= tol && (r - s).abs() <= tol,
            (Shape::Poly { pts: p, closed: x }, Shape::Poly { pts: q, closed: y }) => x == y && p.len() == q.len() && p.iter().zip(q).all(|(s, t)| s.dist(*t) <= tol),
            _ => false,
        }
    }

    #[track_caller]
    fn assert_same(a: &Shape, b: &Shape, tol: f64) {
        assert!(same(a, b, tol), "{a:?}\n  vs\n{b:?}");
    }

    /// Tolerance for positions around `p`: 1e-9 of the radius plus a few
    /// units in the last place of the coordinates.
    fn tol(r: f64, p: V2) -> f64 {
        1e-9 * r + 8.0 * f64::EPSILON * (p.x.abs() + p.y.abs())
    }

    /// The free ends of a shape, each with the unit direction pointing
    /// into the shape and how far that direction can be off because the
    /// coordinates are rounded: a straight piece's direction comes from two
    /// stored points, so a short piece far from the origin can't point
    /// closer than a few units in the last place over its length. An arc's
    /// direction comes from its stored angle and is exact.
    fn ends(s: &Shape) -> Vec<(V2, V2, f64)> {
        let slack = |p: V2, q: V2| 4.0 * f64::EPSILON * (p.x.abs() + p.y.abs() + q.x.abs() + q.y.abs()) / p.dist(q);
        let straight = |p: V2, q: V2| (p, (q - p).norm(), slack(p, q));
        match s {
            Shape::Line { a, b } => vec![straight(*a, *b), straight(*b, *a)],
            Shape::Arc { c, r, a0, a1 } => vec![(*c + polar(*r, *a0), polar(1.0, a0 + 90.0), 0.0), (*c + polar(*r, *a1), polar(1.0, a1 - 90.0), 0.0)],
            Shape::Poly { pts, closed: false } => {
                let n = pts.len();
                vec![straight(pts[0], pts[1]), straight(pts[n - 1], pts[n - 2])]
            }
            _ => vec![],
        }
    }

    /// The arc `j` meets `s` at one of its ends and the two run on smoothly:
    /// tangent (sine of the angle within 1e-9, plus what rounding the
    /// stored coordinates allows) and in opposite directions.
    #[track_caller]
    fn assert_smooth(j: &Shape, s: &Shape, tol: f64) {
        let Shape::Arc { c, r, .. } = j else { panic!("not an arc: {j:?}") };
        if let Shape::Circle { c: k, r: rk } = s {
            let off = |p: V2| ((p - *k).len() - rk).abs();
            let (p, d, _) = ends(j).into_iter().min_by(|x, y| off(x.0).total_cmp(&off(y.0))).unwrap();
            assert!(off(p) <= tol, "{j:?} doesn't touch {s:?}");
            // the circle's radius at the touching point comes from two stored points
            let slack = 4.0 * f64::EPSILON * (p.x.abs() + p.y.abs() + k.x.abs() + k.y.abs()) / rk;
            assert!(d.dot((p - *k).norm()).abs() <= 1e-9 + slack, "{j:?} crosses {s:?} ({})", d.dot((p - *k).norm()));
            assert!(((*c - *k).len() - (rk + r)).abs() <= tol || ((*c - *k).len() - (rk - r).abs()).abs() <= tol);
            return;
        }
        for (p, d, _) in ends(j) {
            for (q, e, slack) in ends(s) {
                if p.dist(q) <= tol {
                    assert!(d.cross(e).abs() <= 1e-9 + slack, "not tangent: {j:?} and {s:?} ({})", d.cross(e));
                    assert!(d.dot(e) < 0.0, "{j:?} folds back onto {s:?}");
                    return;
                }
            }
        }
        panic!("{j:?} and {s:?} don't meet");
    }

    #[track_caller]
    fn assert_fillet(k: &Corner, r: f64, tol: f64) {
        let j = k.join.as_ref().expect("a fillet arc");
        assert!(matches!(j, Shape::Arc { r: jr, .. } if *jr == r), "{j:?}");
        assert!(j.is_valid() && k.a.is_valid() && k.b.is_valid());
        assert_smooth(j, &k.a, tol);
        assert_smooth(j, &k.b, tol);
    }

    /// Distance from a point to the infinite line through a shape's line.
    fn line_dist(s: &Shape, p: V2) -> f64 {
        let Shape::Line { a, b } = s else { panic!() };
        (*b - *a).norm().cross(p - *a).abs()
    }

    /// One end of the arc `j` runs along the line `s` as given, before any
    /// trimming: its radius there is square to the line within 1e-9.
    #[track_caller]
    fn assert_along(j: &Shape, s: &Shape) {
        let (Shape::Arc { a0, a1, .. }, Shape::Line { a, b }) = (j, s) else { panic!("{j:?} {s:?}") };
        let u = (*b - *a).norm();
        let off = [*a0, *a1].map(|t| polar(1.0, t).dot(u).abs()).into_iter().fold(f64::INFINITY, f64::min);
        assert!(off <= 1e-9, "{j:?} leaves {s:?} at {off}");
    }

    fn centre(s: &Shape) -> V2 {
        match s {
            Shape::Arc { c, .. } | Shape::Circle { c, .. } => *c,
            _ => panic!("{s:?}"),
        }
    }

    // ------------------------------------------------------------ fillet

    #[test]
    fn fillet_two_crossing_lines() {
        let (a, b) = (l(-2.0, 0.0, 10.0, 0.0), l(0.0, -2.0, 0.0, 10.0));
        let k = fillet(&a, v2(5.0, 0.0), &b, v2(0.0, 5.0), 2.0).unwrap();
        assert_same(&k.a, &l(2.0, 0.0, 10.0, 0.0), 1e-12);
        assert_same(&k.b, &l(0.0, 2.0, 0.0, 10.0), 1e-12);
        assert_same(k.join.as_ref().unwrap(), &arc(v2(2.0, 2.0), 2.0, 180.0, 270.0), 1e-12);
        assert_fillet(&k, 2.0, 1e-12);
        // picking the short ends keeps them instead
        let k = fillet(&a, v2(-1.5, 0.0), &b, v2(0.0, 5.0), 1.0).unwrap();
        assert_same(&k.a, &l(-2.0, 0.0, -1.0, 0.0), 1e-12);
        assert_same(&k.b, &l(0.0, 1.0, 0.0, 10.0), 1e-12);
        assert_same(k.join.as_ref().unwrap(), &arc(v2(-1.0, 1.0), 1.0, 270.0, 0.0), 1e-12);
        assert_fillet(&k, 1.0, 1e-12);
        // a pick between the corner and the tangent point still keeps the long part
        let k = fillet(&a, v2(1.0, 0.0), &b, v2(0.0, 1.0), 2.0).unwrap();
        assert_same(&k.a, &l(2.0, 0.0, 10.0, 0.0), 1e-12);
    }

    #[test]
    fn fillet_extends_lines_that_stop_short_and_keeps_direction() {
        let k = fillet(&l(10.0, 0.0, 5.0, 0.0), v2(8.0, 0.0), &l(0.0, 5.0, 0.0, 10.0), v2(0.0, 8.0), 2.0).unwrap();
        assert_same(&k.a, &l(10.0, 0.0, 2.0, 0.0), 1e-12);
        assert_same(&k.b, &l(0.0, 2.0, 0.0, 10.0), 1e-12);
        assert_fillet(&k, 2.0, 1e-12);
    }

    #[test]
    fn fillet_at_many_angles_is_tangent() {
        for deg in [5.0, 10.0, 30.0, 60.0, 90.0, 120.0, 150.0, 170.0, 179.0, 200.0, 300.0] {
            for o in [v2(0.0, 0.0), FAR] {
                let a = moved(&l(0.0, 0.0, 100.0, 0.0), o);
                let e = polar(100.0, deg);
                let b = moved(&l(0.0, 0.0, e.x, e.y), o);
                let r = 0.5;
                let k = fillet(&a, o + v2(90.0, 0.0), &b, o + e * 0.9, r).unwrap_or_else(|m| panic!("{deg}: {m}"));
                assert_fillet(&k, r, tol(r, o));
                let c = centre(k.join.as_ref().unwrap());
                assert!((line_dist(&a, c) - r).abs() <= tol(r, o) && (line_dist(&b, c) - r).abs() <= tol(r, o), "{deg}");
                // the tangent point is r / tan(half the angle) from the corner
                let half = f64::to_radians(if deg > 180.0 { 360.0 - deg } else { deg }) / 2.0;
                let Shape::Line { a: ta, .. } = k.a else { panic!() };
                assert!(((ta - o).len() - r / half.tan()).abs() <= tol(r, o) * 10.0, "{deg}: {ta:?}");
            }
        }
    }

    /// A fixed-seed xorshift: the same cases on every run.
    struct Rng(u64);

    impl Rng {
        fn f(&mut self, lo: f64, hi: f64) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            lo + (hi - lo) * (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    #[test]
    fn random_line_corners_are_tangent_or_refused_for_size() {
        let mut g = Rng(0x9e37_79b9_7f4a_7c15);
        let mut made = 0;
        for k in 0..4000 {
            let o = if k % 2 == 0 { v2(0.0, 0.0) } else { FAR };
            let x = o + v2(g.f(-100.0, 100.0), g.f(-100.0, 100.0));
            let (aa, turn) = (g.f(0.0, 360.0), g.f(2.0, 178.0) * if g.f(0.0, 1.0) < 0.5 { 1.0 } else { -1.0 });
            let (la, lb, r) = (g.f(1.0, 50.0), g.f(1.0, 50.0), g.f(0.01, 5.0));
            let (ea, eb) = (x + polar(la, aa), x + polar(lb, aa + turn));
            let (a, b) = (Shape::Line { a: x, b: ea }, Shape::Line { a: eb, b: x });
            let d = r / (turn.abs().to_radians() / 2.0).tan();
            let res = fillet(&a, x.lerp(ea, 0.9), &b, x.lerp(eb, 0.9), r);
            if d < la * (1.0 - 1e-6) && d < lb * (1.0 - 1e-6) {
                let k = res.unwrap_or_else(|e| panic!("{a:?} {b:?} r={r}: {e}"));
                assert_fillet(&k, r, tol(r.max(la).max(lb), o));
                assert_along(k.join.as_ref().unwrap(), &a);
                assert_along(k.join.as_ref().unwrap(), &b);
                let c = centre(k.join.as_ref().unwrap());
                assert!((line_dist(&a, c) - r).abs() <= tol(la, o) && (line_dist(&b, c) - r).abs() <= tol(lb, o));
                made += 1;
            } else if d > la * (1.0 + 1e-6) || d > lb * (1.0 + 1e-6) {
                assert!(res.unwrap_err().contains("radius too large"));
            }
        }
        assert!(made > 1000, "{made}");
    }

    #[test]
    fn random_line_and_circle_fillets_are_tangent() {
        let mut g = Rng(0x2545_f491_4f6c_dd1d);
        let mut made = 0;
        for k in 0..4000 {
            let o = if k % 2 == 0 { v2(0.0, 0.0) } else { FAR };
            let c = o + v2(g.f(-20.0, 20.0), g.f(-20.0, 20.0));
            let big = g.f(0.5, 10.0);
            let (p, q) = (o + v2(g.f(-30.0, 30.0), g.f(-30.0, 30.0)), o + v2(g.f(-30.0, 30.0), g.f(-30.0, 30.0)));
            if p.dist(q) < 1.0 {
                continue;
            }
            let line = Shape::Line { a: p, b: q };
            let circle = Shape::Circle { c, r: big };
            let pick_c = c + polar(big, g.f(0.0, 360.0));
            let r = g.f(0.05, 4.0);
            let Ok(k) = fillet(&line, p.lerp(q, g.f(0.0, 1.0)), &circle, pick_c, r) else { continue };
            let t = tol(30.0, o);
            assert_fillet(&k, r, t);
            assert_along(k.join.as_ref().unwrap(), &line);
            let fc = centre(k.join.as_ref().unwrap());
            assert!((line_dist(&line, fc) - r).abs() <= t);
            let dc = fc.dist(c);
            assert!((dc - (big + r)).abs() <= t || (dc - (big - r)).abs() <= t, "{dc} {big} {r}");
            assert_eq!(k.b, circle);
            made += 1;
        }
        assert!(made > 1000, "{made}");
    }

    #[test]
    fn fillet_refuses_what_it_cannot_do() {
        let (a, b) = (l(0.0, 0.0, 3.0, 0.0), l(0.0, 0.0, 0.0, 3.0));
        let e = fillet(&a, v2(2.0, 0.0), &b, v2(0.0, 2.0), 5.0).unwrap_err();
        assert!(e.contains("radius too large") && e.contains("used up"), "{e}");
        // parallel lines, either way round
        assert!(fillet(&l(0.0, 0.0, 10.0, 0.0), v2(5.0, 0.0), &l(0.0, 2.0, 10.0, 2.0), v2(5.0, 2.0), 1.0).unwrap_err().contains("parallel"));
        assert!(fillet(&l(0.0, 0.0, 10.0, 0.0), v2(5.0, 0.0), &l(10.0, 2.0, 0.0, 2.0), v2(5.0, 2.0), 1.0).unwrap_err().contains("parallel"));
        // collinear too
        assert!(fillet(&l(0.0, 0.0, 10.0, 0.0), v2(5.0, 0.0), &l(20.0, 0.0, 30.0, 0.0), v2(25.0, 0.0), 1.0).unwrap_err().contains("parallel"));
        for r in [-1.0, f64::NAN, f64::INFINITY] {
            assert!(fillet(&a, v2(2.0, 0.0), &b, v2(0.0, 2.0), r).is_err());
        }
        assert!(fillet(&a, v2(f64::NAN, 0.0), &b, v2(0.0, 2.0), 1.0).is_err());
        let t = Shape::Text { p: v2(0.0, 0.0), h: 1.0, rot: 0.0, s: "x".into() };
        assert_eq!(fillet(&t, v2(0.0, 0.0), &b, v2(0.0, 2.0), 1.0).unwrap_err(), "text can't be filleted");
        // two circles too far apart for the radius
        let (c1, c2) = (Shape::Circle { c: v2(-10.0, 0.0), r: 1.0 }, Shape::Circle { c: v2(10.0, 0.0), r: 1.0 });
        assert!(fillet(&c1, v2(-10.0, 1.0), &c2, v2(10.0, 1.0), 2.0).unwrap_err().contains("no arc of radius 2"));
        // inside a circle smaller than the radius
        let c = Shape::Circle { c: v2(0.0, 0.0), r: 1.0 };
        assert!(fillet(&l(-5.0, 0.0, 5.0, 0.0), v2(0.5, 0.0), &c, v2(0.0, 1.0), 2.0).is_err());
    }

    #[test]
    fn fillet_keeps_the_picked_parts_or_refuses() {
        for o in [v2(0.0, 0.0), FAR] {
            let t = tol(10.0, o);
            let line = moved(&l(0.0, 0.0, 10.0, 0.0), o);
            // keeping x=9 and the 300 degree end needs an arc that would use the arc up
            let a = moved(&arc(v2(5.0, 5.0), 3.0, 180.0, 300.0), o);
            let e = fillet(&line, o + v2(9.0, 0.0), &a, o + v2(7.0, 3.0), 2.0).unwrap_err();
            assert_eq!(e, "can't be filleted with 2 on the picked sides (the second shape would be used up)");
            let k = fillet(&line, o + v2(1.0, 0.0), &a, o + v2(5.0, 5.0) + polar(3.0, 200.0), 2.0).unwrap();
            assert_same(&k.a, &moved(&l(0.0, 0.0, 1.0, 0.0), o), t);
            assert_same(&k.b, &moved(&arc(v2(5.0, 5.0), 3.0, 180.0, v2(-4.0, -3.0).ang()), o), t);
            assert_fillet(&k, 2.0, t);
            // the arc that keeps x=1 cuts the arc at 216.87 degrees, so a pick past
            // that is refused rather than thrown away, and so is the 300 degree end
            for q in [v2(3.0, 3.0), v2(6.5, 2.4)] {
                let e = fillet(&line, o + v2(1.0, 0.0), &a, o + q, 2.0).unwrap_err();
                assert_eq!(e, "can't be filleted with 2 on the picked sides", "{q:?}");
            }
            // a line above a circle: the arc that keeps 8,3 cuts the circle's
            // 200 degree part away, the one that keeps that cuts the line's
            let (c, m) = (moved(&arc(v2(0.0, 0.0), 5.0, 0.0, 270.0), o), moved(&l(-10.0, 3.0, 10.0, 3.0), o));
            let e = fillet(&c, o + polar(5.0, 200.0), &m, o + v2(8.0, 3.0), 1.0).unwrap_err();
            assert_eq!(e, "can't be filleted with 1 on the picked sides");
            assert!(fillet(&c, o + polar(5.0, 10.0), &m, o + v2(8.0, 3.0), 1.0).is_ok());
            // a half-turn arc goes round the side the picks keep
            for b in [Shape::Circle { c: o + v2(5.0, 5.0), r: 3.0 }, moved(&arc(v2(5.0, 5.0), 3.0, 180.0, 360.0), o)] {
                let k = fillet(&line, o + v2(9.0, 0.0), &b, o + v2(5.0, 8.0), 1.0).unwrap();
                assert_same(&k.a, &moved(&l(5.0, 0.0, 10.0, 0.0), o), t);
                assert_same(k.join.as_ref().unwrap(), &moved(&arc(v2(5.0, 1.0), 1.0, 90.0, 270.0), o), t);
                assert_fillet(&k, 1.0, t);
                let k = fillet(&line, o + v2(1.0, 0.0), &b, o + v2(5.0, 8.0), 1.0).unwrap();
                assert_same(&k.a, &moved(&l(0.0, 0.0, 5.0, 0.0), o), t);
                assert_same(k.join.as_ref().unwrap(), &moved(&arc(v2(5.0, 1.0), 1.0, 270.0, 90.0), o), t);
                assert_fillet(&k, 1.0, t);
            }
        }
    }

    #[test]
    fn fillet_line_and_arc_outside() {
        for o in [v2(0.0, 0.0), FAR] {
            let a = moved(&l(-10.0, 0.0, 10.0, 0.0), o);
            let b = moved(&arc(v2(0.0, 5.0), 3.0, 180.0, 360.0), o);
            let k = fillet(&a, o + v2(8.0, 0.0), &b, o + v2(0.0, 5.0) + polar(3.0, 340.0), 2.0).unwrap();
            let t = tol(3.0, o);
            assert_same(&k.a, &moved(&l(4.0, 0.0, 10.0, 0.0), o), t);
            let phi = v2(2.4, -1.8).ang();
            assert_same(&k.b, &moved(&arc(v2(0.0, 5.0), 3.0, phi, 360.0), o), t);
            let j = k.join.as_ref().unwrap();
            assert!(centre(j).dist(o + v2(4.0, 2.0)) <= t);
            assert_fillet(&k, 2.0, t);
            assert!((centre(j).dist(o + v2(0.0, 5.0)) - 5.0).abs() <= t);
            // the same fillet with the shapes given the other way round
            let k2 = fillet(&b, o + v2(0.0, 5.0) + polar(3.0, 340.0), &a, o + v2(8.0, 0.0), 2.0).unwrap();
            assert_same(&k2.a, &k.b, t);
            assert_same(&k2.b, &k.a, t);
            assert_same(k2.join.as_ref().unwrap(), j, t);
        }
    }

    #[test]
    fn fillet_line_and_arc_inside() {
        for o in [v2(0.0, 0.0), FAR] {
            let a = moved(&l(-10.0, 2.0, 10.0, 2.0), o);
            let b = moved(&arc(v2(0.0, 0.0), 5.0, 0.0, 180.0), o);
            let k = fillet(&a, o + v2(1.0, 2.0), &b, o + polar(5.0, 60.0), 1.0).unwrap();
            let t = tol(5.0, o);
            assert_fillet(&k, 1.0, t);
            let c = centre(k.join.as_ref().unwrap());
            assert!((c.dist(o) - 4.0).abs() <= t && (c.y - o.y - 3.0).abs() <= t && c.x > o.x, "{c:?}");
            // the line keeps its left part, the arc the part with the pick
            let Shape::Line { a: la, b: lb } = k.a else { panic!() };
            assert!(la.dist(o + v2(-10.0, 2.0)) <= t && (lb.x - o.x - 7f64.sqrt()).abs() <= t);
            let Shape::Arc { a0, a1, .. } = k.b else { panic!() };
            assert!(a0 > 40.0 && a0 < 60.0 && a1 == 180.0, "{a0} {a1}");
        }
    }

    #[test]
    fn fillet_two_circles_keeps_them_whole() {
        for o in [v2(0.0, 0.0), FAR] {
            let (a, b) = (Shape::Circle { c: o + v2(-3.0, 0.0), r: 2.0 }, Shape::Circle { c: o + v2(3.0, 0.0), r: 2.0 });
            let k = fillet(&a, o + v2(-3.0, 2.0), &b, o + v2(3.0, 2.0), 2.0).unwrap();
            assert_eq!((&k.a, &k.b), (&a, &b));
            let t = tol(2.0, o);
            assert_fillet(&k, 2.0, t);
            assert!(centre(k.join.as_ref().unwrap()).dist(o + v2(0.0, 7f64.sqrt())) <= t);
            // picks underneath give the arc underneath
            let k = fillet(&a, o + v2(-3.0, -2.0), &b, o + v2(3.0, -2.0), 2.0).unwrap();
            assert!(centre(k.join.as_ref().unwrap()).dist(o + v2(0.0, -(7f64.sqrt()))) <= t);
            // circles too far apart touch one arc, a half turn: the picks choose its side
            let (a, b) = (Shape::Circle { c: o, r: 5.0 }, Shape::Circle { c: o + v2(20.0, 0.0), r: 5.0 });
            for (y, mid) in [(5.0, 90.0), (-5.0, 270.0)] {
                let k = fillet(&a, o + v2(0.0, y), &b, o + v2(20.0, y), 5.0).unwrap();
                assert_fillet(&k, 5.0, tol(20.0, o));
                let Some(Shape::Arc { c, a0, a1, .. }) = k.join else { panic!() };
                assert!(c.dist(o + v2(10.0, 0.0)) <= tol(20.0, o) && (norm_deg(a0 + 0.5 * sweep(a0, a1)) - mid).abs() < 1e-6, "{y}: {a0} {a1}");
            }
        }
    }

    #[test]
    fn sharp_corners_keep_both_picks_or_refuse() {
        let arc = |c: V2, r: f64, a0: f64, a1: f64| Shape::Arc { c, r, a0, a1 };
        let cases = [
            (arc(v2(0.0, 0.0), 5.0, 300.0, 270.0), v2(4.0, -3.0), l(-4.0, -8.0, -4.0, 8.0), v2(-4.0, -7.0)),
            (l(-8.0, 7.0, 10.0, 3.0), v2(-1.145127, 5.476695), arc(v2(8.0, 8.0), 6.0, 300.0, 270.0), v2(13.780317, 6.391295)),
            (arc(v2(0.0, -3.0), 8.0, 0.0, 210.0), v2(7.956955, -2.171229), arc(v2(-7.0, -6.0), 1.0, 150.0, 30.0), v2(-6.00766, -6.123537)),
        ];
        for o in [v2(0.0, 0.0), FAR] {
            for (i, (a, qa, b, qb)) in cases.iter().enumerate() {
                let (a, b, qa, qb) = (moved(a, o), moved(b, o), *qa + o, *qb + o);
                let res = fillet(&a, qa, &b, qb, 0.0);
                // the arc kept the long way round, 300 to 216.87, holds both picks
                assert!(i != 0 || res.is_ok(), "{res:?}");
                match res {
                    Ok(c) => {
                        assert!(c.a.dist_to(qa) <= a.dist_to(qa) + 1e-6, "first pick lost: {:?}", c.a);
                        assert!(c.b.dist_to(qb) <= b.dist_to(qb) + 1e-6, "second pick lost: {:?}", c.b);
                    }
                    Err(e) => assert!(e.starts_with("can't be filleted with 0 on the picked sides"), "{e}"),
                }
            }
        }
    }

    #[test]
    fn fillet_radius_limits_say_what_is_wrong() {
        for o in [v2(0.0, 0.0), FAR] {
            let (a, b) = (moved(&l(0.0, 0.0, 10.0, 0.0), o), moved(&l(0.0, 0.0, 0.0, 10.0), o));
            let (pa, pb) = (o + v2(5.0, 0.0), o + v2(0.0, 5.0));
            for r in [1e-300, 1e-12, 1e-10] {
                let e = fillet(&a, pa, &b, pb, r).unwrap_err();
                assert!(e.starts_with("radius too small: "), "{r}: {e}");
            }
            // the least radius grows with the size of the shapes and their distance from 0,0
            let least = 1e-10 * o.x.abs().max(11.2);
            assert!(fillet(&a, pa, &b, pb, least * 2.0).is_ok());
            assert!(fillet(&a, pa, &b, pb, 0.01).is_ok());
            // a corner past an inner vertex is not a radius problem
            let p = moved(&Shape::Poly { pts: vec![v2(0.0, 0.0), v2(10.0, 0.0), v2(10.0, 10.0)], closed: false }, o);
            let e = fillet(&p, o + v2(10.0, 8.0), &moved(&l(0.0, 5.0, 20.0, 5.0), o), o + v2(15.0, 5.0), 1.0).unwrap_err();
            assert_eq!(e, "the first shape would be cut at an inner vertex (pick its first or last segment)");
        }
    }

    #[test]
    fn fillet_two_arcs_trims_both() {
        for o in [v2(0.0, 0.0), FAR] {
            let a = moved(&arc(v2(-3.0, 0.0), 2.0, 0.0, 180.0), o);
            let b = moved(&arc(v2(3.0, 0.0), 2.0, 0.0, 180.0), o);
            let k = fillet(&a, o + v2(-3.0, 0.0) + polar(2.0, 150.0), &b, o + v2(3.0, 0.0) + polar(2.0, 30.0), 2.0).unwrap();
            let t = tol(2.0, o);
            assert_fillet(&k, 2.0, t);
            let phi = v2(3.0, 7f64.sqrt()).ang();
            assert_same(&k.a, &moved(&arc(v2(-3.0, 0.0), 2.0, phi, 180.0), o), t);
            assert_same(&k.b, &moved(&arc(v2(3.0, 0.0), 2.0, 0.0, 180.0 - phi), o), t);
        }
    }

    #[test]
    fn fillet_inside_a_big_arc_around_a_small_circle() {
        for o in [v2(0.0, 0.0), FAR] {
            let a = moved(&arc(v2(0.0, 0.0), 10.0, 0.0, 180.0), o);
            let b = Shape::Circle { c: o + v2(5.0, 5.0), r: 1.0 };
            let k = fillet(&a, o + polar(10.0, 20.0), &b, o + v2(6.0, 5.0), 1.5).unwrap();
            let t = tol(10.0, o);
            assert_fillet(&k, 1.5, t);
            let c = centre(k.join.as_ref().unwrap());
            assert!((c.dist(o) - 8.5).abs() <= t && (c.dist(o + v2(5.0, 5.0)) - 2.5).abs() <= t);
            assert_eq!(k.b, b);
        }
    }

    #[test]
    fn fillet_polyline_end_with_a_line() {
        let p = Shape::Poly { pts: vec![v2(10.0, 10.0), v2(10.0, 2.0), v2(2.0, 2.0)], closed: false };
        let k = fillet(&p, v2(5.0, 2.0), &l(0.0, 0.0, 0.0, 10.0), v2(0.0, 8.0), 1.0).unwrap();
        assert_same(&k.a, &Shape::Poly { pts: vec![v2(10.0, 10.0), v2(10.0, 2.0), v2(1.0, 2.0)], closed: false }, 1e-12);
        assert_same(&k.b, &l(0.0, 3.0, 0.0, 10.0), 1e-12);
        assert_fillet(&k, 1.0, 1e-12);
        // the first segment works the same way, and repeated points don't matter
        let p = Shape::Poly { pts: vec![v2(2.0, 2.0), v2(2.0, 2.0), v2(10.0, 2.0), v2(10.0, 10.0)], closed: false };
        let k = fillet(&p, v2(5.0, 2.0), &l(0.0, 0.0, 0.0, 10.0), v2(0.0, 8.0), 1.0).unwrap();
        assert_same(&k.a, &Shape::Poly { pts: vec![v2(1.0, 2.0), v2(10.0, 2.0), v2(10.0, 10.0)], closed: false }, 1e-12);
        // a middle segment, a corner past the inner vertex, a closed polyline
        let p = Shape::Poly { pts: vec![v2(0.0, 0.0), v2(10.0, 0.0), v2(10.0, 10.0), v2(0.0, 10.0)], closed: false };
        assert!(fillet(&p, v2(10.0, 5.0), &l(20.0, 0.0, 20.0, 10.0), v2(20.0, 5.0), 1.0).unwrap_err().contains("first or last segment"));
        let p = Shape::Poly { pts: vec![v2(0.0, 0.0), v2(10.0, 0.0), v2(10.0, 10.0)], closed: false };
        assert!(fillet(&p, v2(5.0, 0.0), &l(15.0, -5.0, 15.0, 5.0), v2(15.0, 3.0), 1.0).unwrap_err().contains("inner vertex"));
        let p = Shape::Poly { pts: vec![v2(0.0, 0.0), v2(10.0, 0.0), v2(10.0, 10.0)], closed: true };
        assert!(fillet(&p, v2(5.0, 0.0), &l(15.0, -5.0, 15.0, 5.0), v2(15.0, 3.0), 1.0).unwrap_err().contains("closed polyline"));
    }

    #[test]
    fn radius_0_makes_a_sharp_corner() {
        let k = fillet(&l(0.0, 0.0, 8.0, 0.0), v2(1.0, 0.0), &l(10.0, 2.0, 10.0, 10.0), v2(10.0, 9.0), 0.0).unwrap();
        assert_eq!(k, Corner { a: l(0.0, 0.0, 10.0, 0.0), b: l(10.0, 0.0, 10.0, 10.0), join: None });
        // a line and an arc: the arc is extended round to the nearer crossing
        let a = arc(v2(0.0, 3.0), 5.0, 0.0, 180.0);
        let k = fillet(&l(-10.0, 0.0, 10.0, 0.0), v2(8.0, 0.0), &a, v2(5.0, 3.0), 0.0).unwrap();
        assert_same(&k.a, &l(4.0, 0.0, 10.0, 0.0), 1e-12);
        assert_same(&k.b, &arc(v2(0.0, 3.0), 5.0, v2(4.0, -3.0).ang(), 180.0), 1e-12);
        assert!(k.join.is_none());
        assert!(fillet(&l(0.0, 0.0, 1.0, 0.0), v2(1.0, 0.0), &Shape::Circle { c: v2(0.0, 10.0), r: 1.0 }, v2(0.0, 9.0), 0.0).unwrap_err().contains("don't meet"));
    }

    #[test]
    fn default_picks_keep_the_long_parts() {
        let (a, b) = (l(-2.0, 0.0, 10.0, 0.0), l(0.0, 10.0, 0.0, -2.0));
        let (pa, pb) = (default_pick(&a, &b).unwrap(), default_pick(&b, &a).unwrap());
        assert_eq!((pa, pb), (v2(10.0, 0.0), v2(0.0, 10.0)));
        let k = fillet(&a, pa, &b, pb, 1.0).unwrap();
        assert_same(&k.a, &l(1.0, 0.0, 10.0, 0.0), 1e-12);
        assert_same(&k.b, &l(0.0, 10.0, 0.0, 1.0), 1e-12);
        let p = Shape::Poly { pts: vec![v2(10.0, 10.0), v2(10.0, 2.0), v2(2.0, 2.0)], closed: false };
        let q = default_pick(&p, &l(0.0, 0.0, 0.0, 10.0)).unwrap();
        assert!(q.dist(v2(8.0, 2.0)) < 1e-12);
        assert!(default_pick(&Shape::Circle { c: v2(0.0, 0.0), r: 1.0 }, &a).is_none());
    }

    // ----------------------------------------------------------- chamfer

    #[test]
    fn chamfer_two_lines() {
        for o in [v2(0.0, 0.0), FAR] {
            let (a, b) = (moved(&l(-2.0, 0.0, 10.0, 0.0), o), moved(&l(0.0, -2.0, 0.0, 10.0), o));
            let k = chamfer(&a, o + v2(5.0, 0.0), &b, o + v2(0.0, 5.0), 2.0, 3.0).unwrap();
            let t = tol(1.0, o);
            assert_same(&k.a, &moved(&l(2.0, 0.0, 10.0, 0.0), o), t);
            assert_same(&k.b, &moved(&l(0.0, 3.0, 0.0, 10.0), o), t);
            assert_same(k.join.as_ref().unwrap(), &moved(&l(2.0, 0.0, 0.0, 3.0), o), t);
            // the new line ends exactly where the trimmed lines do
            let Shape::Line { a: ja, b: jb } = k.join.unwrap() else { panic!() };
            let (Shape::Line { a: ka, .. }, Shape::Line { a: kb, .. }) = (k.a, k.b) else { panic!() };
            assert_eq!((ja, jb), (ka, kb));
        }
        let (a, b) = (l(-2.0, 0.0, 10.0, 0.0), l(0.0, -2.0, 0.0, 10.0));
        let k = chamfer(&a, v2(5.0, 0.0), &b, v2(0.0, 5.0), 0.0, 0.0).unwrap();
        assert_eq!(k, Corner { a: l(0.0, 0.0, 10.0, 0.0), b: l(0.0, 0.0, 0.0, 10.0), join: None });
        assert!(chamfer(&a, v2(5.0, 0.0), &b, v2(0.0, 5.0), 0.0, 1.0).unwrap_err().contains("both"));
        assert!(chamfer(&a, v2(5.0, 0.0), &b, v2(0.0, 5.0), 11.0, 1.0).unwrap_err().contains("distance too large"));
        assert!(chamfer(&a, v2(5.0, 0.0), &b, v2(0.0, 5.0), -1.0, 1.0).is_err());
        assert!(chamfer(&a, v2(5.0, 0.0), &l(0.0, 1.0, 10.0, 1.0), v2(5.0, 1.0), 1.0, 1.0).unwrap_err().contains("parallel"));
        assert!(chamfer(&a, v2(5.0, 0.0), &arc(v2(0.0, 0.0), 1.0, 0.0, 90.0), v2(0.0, 1.0), 1.0, 1.0).unwrap_err().contains("only lines"));
        assert!(chamfer(&a, v2(0.0, 0.0), &b, v2(0.0, 5.0), 1.0, 1.0).unwrap_err().contains("away from the corner"));
    }

    // -------------------------------------------------- polyline corners

    fn square(o: V2) -> Vec<V2> {
        [v2(0.0, 0.0), v2(10.0, 0.0), v2(10.0, 10.0), v2(0.0, 10.0)].iter().map(|p| *p + o).collect()
    }

    #[test]
    fn chamfer_polyline_corners() {
        for o in [v2(0.0, 0.0), FAR] {
            let s = chamfer_poly(&square(o), true, 2.0, 3.0, Some(o + v2(9.0, 9.0))).unwrap();
            let want: Vec<V2> = [v2(0.0, 0.0), v2(10.0, 0.0), v2(10.0, 8.0), v2(7.0, 10.0), v2(0.0, 10.0)].iter().map(|p| *p + o).collect();
            assert_same(&s, &Shape::Poly { pts: want, closed: true }, tol(1.0, o));
            assert!((s.area().unwrap() - 97.0).abs() < 1e-6, "{:?}", s.area());
            let s = chamfer_poly(&square(o), true, 1.0, 1.0, None).unwrap();
            assert!((s.area().unwrap() - 98.0).abs() < 1e-6);
            let Shape::Poly { pts, closed: true } = s else { panic!() };
            assert_eq!(pts.len(), 8);
        }
        // distances that fill a whole segment leave no repeated point
        let s = chamfer_poly(&[v2(0.0, 0.0), v2(4.0, 0.0), v2(4.0, 4.0)], false, 4.0, 4.0, None).unwrap();
        assert_eq!(s, Shape::Poly { pts: vec![v2(0.0, 0.0), v2(4.0, 4.0)], closed: false });
        assert!(chamfer_poly(&square(v2(0.0, 0.0)), true, 6.0, 6.0, None).unwrap_err().contains("distance too large"));
        assert!(chamfer_poly(&square(v2(0.0, 0.0)), true, 0.0, 1.0, None).is_err());
        assert!(chamfer_poly(&[v2(0.0, 0.0), v2(5.0, 0.0), v2(9.0, 0.0)], false, 1.0, 1.0, None).unwrap_err().contains("no corner"));
    }

    /// Consecutive pieces meet, and each arc runs on smoothly into its neighbours.
    #[track_caller]
    fn assert_path(parts: &[Shape], closed: bool, tol: f64) {
        let n = parts.len();
        let links = if closed { n } else { n - 1 };
        for i in 0..links {
            let (p, q) = (&parts[i], &parts[(i + 1) % n]);
            match (p, q) {
                (Shape::Arc { .. }, _) => assert_smooth(p, q, tol),
                (_, Shape::Arc { .. }) => assert_smooth(q, p, tol),
                _ => panic!("two straight runs in a row: {p:?} {q:?}"),
            }
        }
    }

    #[test]
    fn fillet_polyline_corners() {
        for o in [v2(0.0, 0.0), FAR] {
            let t = tol(10.0, o);
            // every corner of a closed square
            let parts = fillet_poly(&square(o), true, 2.0, None).unwrap();
            assert_eq!(parts.iter().map(Shape::kind).collect::<Vec<_>>(), ["L", "A", "L", "A", "L", "A", "L", "A"]);
            assert_path(&parts, true, t);
            let len: f64 = parts.iter().map(Shape::length).sum();
            assert!((len - (24.0 + 4.0 * std::f64::consts::PI)).abs() < 1e-6, "{len}");
            // one corner: the rest stays one open polyline, then the arc
            let parts = fillet_poly(&square(o), true, 2.0, Some(o + v2(9.0, 11.0))).unwrap();
            let want: Vec<V2> = [v2(8.0, 10.0), v2(0.0, 10.0), v2(0.0, 0.0), v2(10.0, 0.0), v2(10.0, 8.0)].iter().map(|p| *p + o).collect();
            assert_same(&parts[0], &Shape::Poly { pts: want, closed: false }, t);
            assert_same(&parts[1], &moved(&arc(v2(8.0, 8.0), 2.0, 0.0, 90.0), o), t);
            assert_path(&parts, true, t);
            // an open polyline keeps its ends
            let pts: Vec<V2> = [v2(0.0, 0.0), v2(10.0, 0.0), v2(10.0, 10.0), v2(20.0, 20.0)].iter().map(|p| *p + o).collect();
            let parts = fillet_poly(&pts, false, 1.0, None).unwrap();
            assert_eq!(parts.len(), 5);
            assert_path(&parts, false, t);
            assert_eq!(ends(&parts[0])[0].0, pts[0]);
            assert_eq!(ends(&parts[4])[1].0, pts[3]);
        }
    }

    #[test]
    fn fillet_polyline_limits() {
        let open = [v2(0.0, 0.0), v2(3.0, 0.0), v2(3.0, 3.0)];
        assert!(fillet_poly(&open, false, 5.0, None).unwrap_err().contains("radius too large"));
        // a radius that takes both whole segments leaves just the arc
        let parts = fillet_poly(&open, false, 3.0, None).unwrap();
        assert_eq!(parts.len(), 1);
        assert_same(&parts[0], &arc(v2(0.0, 3.0), 3.0, 270.0, 0.0), 1e-12);
        // two corners sharing a short segment must fit on it together
        let z = [v2(0.0, 0.0), v2(10.0, 0.0), v2(10.0, 3.0), v2(20.0, 3.0)];
        assert!(fillet_poly(&z, false, 2.0, None).unwrap_err().contains("radius too large for the segment 10,0 to 10,3"));
        assert_eq!(fillet_poly(&z, false, 2.0, Some(v2(10.0, 0.0))).unwrap().len(), 3);
        // straight vertices are not corners; a spike can't be rounded
        let parts = fillet_poly(&[v2(0.0, 0.0), v2(5.0, 0.0), v2(10.0, 0.0), v2(10.0, 10.0)], false, 1.0, None).unwrap();
        assert_same(&parts[0], &Shape::Poly { pts: vec![v2(0.0, 0.0), v2(5.0, 0.0), v2(9.0, 0.0)], closed: false }, 1e-12);
        assert!(fillet_poly(&[v2(0.0, 0.0), v2(10.0, 0.0), v2(0.0, 0.0)], false, 1.0, None).unwrap_err().contains("folds back"));
        assert!(fillet_poly(&[v2(0.0, 0.0), v2(10.0, 0.0)], false, 1.0, None).unwrap_err().contains("no corner"));
        assert!(fillet_poly(&open, false, 0.0, None).is_err());
    }

    // ------------------------------------------------------------ extend

    fn seg(ax: f64, ay: f64, bx: f64, by: f64) -> Piece {
        Piece::Seg(v2(ax, ay), v2(bx, by))
    }

    #[test]
    fn extend_a_line() {
        let bounds = [seg(10.0, -5.0, 10.0, 5.0), seg(20.0, -5.0, 20.0, 5.0)];
        assert_eq!(extend(&l(0.0, 0.0, 5.0, 0.0), &bounds, v2(4.0, 0.0)).unwrap(), l(0.0, 0.0, 10.0, 0.0));
        assert_eq!(extend(&l(0.0, 0.0, 5.0, 0.0), &bounds, v2(1.0, 0.0)).unwrap_err(), "no edge to extend to");
        let more = [bounds[0], bounds[1], seg(-3.0, -1.0, -3.0, 1.0)];
        assert_eq!(extend(&l(0.0, 0.0, 5.0, 0.0), &more, v2(1.0, 0.0)).unwrap(), l(-3.0, 0.0, 5.0, 0.0));
        // an end already on a boundary goes on to the next one
        assert_eq!(extend(&l(0.0, 0.0, 10.0, 0.0), &bounds, v2(9.0, 0.0)).unwrap(), l(0.0, 0.0, 20.0, 0.0));
        // boundaries are not extended themselves
        assert!(extend(&l(0.0, 0.0, 5.0, 0.0), &[seg(10.0, 1.0, 10.0, 5.0)], v2(4.0, 0.0)).is_err());
        // circles and arcs
        let ring = Piece::Arc { c: v2(20.0, 0.0), r: 5.0, a0: 0.0, a1: 360.0, full: true };
        assert_eq!(extend(&l(0.0, 0.0, 5.0, 0.0), &[ring], v2(4.0, 0.0)).unwrap(), l(0.0, 0.0, 15.0, 0.0));
        let low = Piece::Arc { c: v2(20.0, 0.0), r: 5.0, a0: 200.0, a1: 340.0, full: false };
        assert!(extend(&l(0.0, 0.0, 5.0, 0.0), &[low], v2(4.0, 0.0)).is_err());
        let right = Piece::Arc { c: v2(20.0, 0.0), r: 5.0, a0: 270.0, a1: 90.0, full: false };
        assert_eq!(extend(&l(0.0, 0.0, 5.0, 0.0), &[right], v2(4.0, 0.0)).unwrap(), l(0.0, 0.0, 25.0, 0.0));
        // far from the origin the new end lies on the boundary
        let (o, w) = (FAR, v2(3.0, 1.0).norm());
        let s = extend(&l(o.x, o.y, o.x + w.x, o.y + w.y), &[Piece::Seg(o + v2(7.3, -5.0), o + v2(7.3, 5.0))], o + w).unwrap();
        let Shape::Line { b, .. } = s else { panic!() };
        assert!((b.x - (o.x + 7.3)).abs() <= tol(1.0, o) && (b - o).norm().cross(w).abs() <= 1e-9, "{b:?}");
    }

    #[test]
    fn extend_an_arc_and_a_polyline() {
        let bound = [seg(-10.0, 1.0, -1.0, 1.0)];
        let a = arc(v2(0.0, 0.0), 5.0, 0.0, 90.0);
        let s = extend(&a, &bound, v2(0.0, 5.0)).unwrap();
        let phi = 180.0 - (0.2f64).asin().to_degrees();
        assert_same(&s, &arc(v2(0.0, 0.0), 5.0, 0.0, phi), 1e-12);
        // the start runs back clockwise to the same crossing
        let s = extend(&a, &bound, v2(5.0, 0.0)).unwrap();
        assert_same(&s, &arc(v2(0.0, 0.0), 5.0, phi, 90.0), 1e-12);
        // an arc grows into its gap, but not onto itself
        let wide = arc(v2(0.0, 0.0), 5.0, 200.0, 160.0);
        assert_same(&extend(&wide, &[seg(-10.0, 0.0, -1.0, 0.0)], polar(5.0, 160.0)).unwrap(), &arc(v2(0.0, 0.0), 5.0, 200.0, 180.0), 1e-12);
        assert!(extend(&wide, &[seg(0.0, 1.0, 0.0, 10.0)], polar(5.0, 160.0)).is_err());
        assert!(extend(&wide, &[seg(0.0, 1.0, 0.0, 10.0)], polar(5.0, 200.0)).is_err());
        // far from the origin
        let o = FAR;
        let s = extend(&moved(&a, o), &[Piece::Seg(o + v2(-10.0, 1.0), o + v2(-1.0, 1.0))], o + v2(0.0, 5.0)).unwrap();
        assert_same(&s, &moved(&arc(v2(0.0, 0.0), 5.0, 0.0, phi), o), tol(5.0, o));
        // polyline ends
        let p = Shape::Poly { pts: vec![v2(0.0, 0.0), v2(5.0, 0.0), v2(5.0, 5.0)], closed: false };
        let bounds = [seg(0.0, 8.0, 10.0, 8.0), seg(-4.0, -1.0, -4.0, 1.0)];
        assert_eq!(extend(&p, &bounds, v2(5.0, 4.0)).unwrap(), Shape::Poly { pts: vec![v2(0.0, 0.0), v2(5.0, 0.0), v2(5.0, 8.0)], closed: false });
        assert_eq!(extend(&p, &bounds, v2(1.0, 0.0)).unwrap(), Shape::Poly { pts: vec![v2(-4.0, 0.0), v2(5.0, 0.0), v2(5.0, 5.0)], closed: false });
        // closed shapes have no end, other kinds can't be extended
        assert!(extend(&Shape::Circle { c: v2(0.0, 0.0), r: 1.0 }, &bounds, v2(1.0, 0.0)).unwrap_err().contains("no end"));
        assert!(extend(&Shape::Poly { pts: square(v2(0.0, 0.0)), closed: true }, &bounds, v2(1.0, 0.0)).unwrap_err().contains("no end"));
        let t = Shape::Text { p: v2(0.0, 0.0), h: 1.0, rot: 0.0, s: "x".into() };
        assert_eq!(extend(&t, &bounds, v2(0.0, 0.0)).unwrap_err(), "text can't be extended");
    }
}
