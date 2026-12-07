//! 2D geometry kernel: vectors, boxes, affine transforms, shapes,
//! intersections, offset and trim.

use std::ops::{Add, Mul, Neg, Sub};

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct V2 {
    pub x: f64,
    pub y: f64,
}

pub const fn v2(x: f64, y: f64) -> V2 {
    V2 { x, y }
}

impl Add for V2 {
    type Output = V2;
    fn add(self, o: V2) -> V2 {
        v2(self.x + o.x, self.y + o.y)
    }
}
impl Sub for V2 {
    type Output = V2;
    fn sub(self, o: V2) -> V2 {
        v2(self.x - o.x, self.y - o.y)
    }
}
impl Mul<f64> for V2 {
    type Output = V2;
    fn mul(self, k: f64) -> V2 {
        v2(self.x * k, self.y * k)
    }
}
impl Neg for V2 {
    type Output = V2;
    fn neg(self) -> V2 {
        v2(-self.x, -self.y)
    }
}

impl V2 {
    pub fn len(self) -> f64 {
        self.x.hypot(self.y)
    }
    pub fn dot(self, o: V2) -> f64 {
        self.x * o.x + self.y * o.y
    }
    pub fn cross(self, o: V2) -> f64 {
        self.x * o.y - self.y * o.x
    }
    pub fn norm(self) -> V2 {
        let l = self.len();
        if l < 1e-15 {
            V2::default()
        } else {
            self * (1.0 / l)
        }
    }
    /// Left-hand normal (rotated +90°).
    pub fn perp(self) -> V2 {
        v2(-self.y, self.x)
    }
    /// Angle in degrees, normalized to [0, 360).
    pub fn ang(self) -> f64 {
        norm_deg(self.y.atan2(self.x).to_degrees())
    }
    pub fn dist(self, o: V2) -> f64 {
        (self - o).len()
    }
    pub fn lerp(self, o: V2, t: f64) -> V2 {
        self + (o - self) * t
    }
}

pub fn polar(r: f64, deg: f64) -> V2 {
    let a = deg.to_radians();
    v2(r * a.cos(), r * a.sin())
}

/// Distance between text lines, in text heights (AutoCAD MTEXT default 5/3).
pub const TEXT_LINE_PITCH: f64 = 5.0 / 3.0;

/// Font size of drawn text in text heights: previews draw Ubuntu Light at
/// this em, whose capitals stand about one text height tall.
pub const TEXT_EM: f64 = 1.42;

/// Ubuntu Light advance widths in thousandths of an em, for ' '..='~'.
const ADVANCE: [u16; 95] = [
    228, 274, 392, 653, 564, 831, 648, 240, 310, 310, 472, 564, 246, 282, 246, 359, // ' '..'/'
    564, 564, 564, 564, 564, 564, 564, 564, 564, 564, 246, 246, 564, 564, 564, 380, // '0'..'?'
    940, 641, 630, 609, 702, 555, 520, 658, 692, 248, 487, 599, 502, 865, 709, 774, // '@'..'O'
    592, 774, 618, 517, 548, 680, 624, 921, 608, 569, 560, 310, 359, 310, 564, 490, // 'P'..'_'
    376, 509, 583, 460, 583, 548, 376, 573, 569, 237, 237, 495, 255, 863, 569, 582, // '`'..'o'
    583, 583, 374, 428, 387, 569, 480, 775, 499, 474, 455, 319, 262, 319, 564, // 'p'..'~'
];

/// Advance of one character in ems (other characters take a typical digit's width).
fn advance(c: char) -> f64 {
    match c {
        ' '..='~' => ADVANCE[c as usize - ' ' as usize] as f64 / 1000.0,
        _ => 0.564,
    }
}

/// Width of the widest line of `s` at text height `h`, as the previews draw it.
pub fn text_width(s: &str, h: f64) -> f64 {
    s.lines().map(|l| l.chars().map(advance).sum::<f64>()).fold(0.0, f64::max) * TEXT_EM * h
}

pub fn norm_deg(a: f64) -> f64 {
    let r = a.rem_euclid(360.0);
    if r >= 360.0 - 1e-10 {
        0.0
    } else {
        r
    }
}

/// CCW sweep from a0 to a1 in degrees, in (0, 360].
pub fn sweep(a0: f64, a1: f64) -> f64 {
    let s = norm_deg(a1 - a0);
    if s < 1e-10 {
        360.0
    } else {
        s
    }
}

pub fn in_sweep(a: f64, a0: f64, a1: f64, eps: f64) -> bool {
    let s = sweep(a0, a1);
    let d = norm_deg(a - a0);
    d <= s + eps || d >= 360.0 - eps
}

// ---------------------------------------------------------------- BBox

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BBox {
    pub min: V2,
    pub max: V2,
}

impl Default for BBox {
    fn default() -> Self {
        Self::empty()
    }
}

impl BBox {
    pub fn empty() -> BBox {
        BBox {
            min: v2(f64::INFINITY, f64::INFINITY),
            max: v2(f64::NEG_INFINITY, f64::NEG_INFINITY),
        }
    }
    pub fn of(a: V2, b: V2) -> BBox {
        let mut bb = BBox::empty();
        bb.add(a);
        bb.add(b);
        bb
    }
    pub fn add(&mut self, p: V2) {
        self.min.x = self.min.x.min(p.x);
        self.min.y = self.min.y.min(p.y);
        self.max.x = self.max.x.max(p.x);
        self.max.y = self.max.y.max(p.y);
    }
    pub fn union(&mut self, o: &BBox) {
        if !o.is_empty() {
            self.add(o.min);
            self.add(o.max);
        }
    }
    pub fn is_empty(&self) -> bool {
        self.min.x > self.max.x
    }
    pub fn center(&self) -> V2 {
        self.min.lerp(self.max, 0.5)
    }
    pub fn size(&self) -> V2 {
        self.max - self.min
    }
    pub fn expand(self, d: f64) -> BBox {
        BBox {
            min: self.min - v2(d, d),
            max: self.max + v2(d, d),
        }
    }
    pub fn contains(&self, p: V2) -> bool {
        p.x >= self.min.x && p.x <= self.max.x && p.y >= self.min.y && p.y <= self.max.y
    }
    pub fn contains_box(&self, o: &BBox) -> bool {
        !o.is_empty() && self.contains(o.min) && self.contains(o.max)
    }
    pub fn overlaps(&self, o: &BBox) -> bool {
        !(o.min.x > self.max.x || o.max.x < self.min.x || o.min.y > self.max.y || o.max.y < self.min.y)
    }
    pub fn corners(&self) -> [V2; 4] {
        [
            self.min,
            v2(self.max.x, self.min.y),
            self.max,
            v2(self.min.x, self.max.y),
        ]
    }
}

// -------------------------------------------------------------- Affine

/// p' = [a b; c d] p + t
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub tx: f64,
    pub ty: f64,
}

impl Affine {
    pub const ID: Affine = Affine { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 };

    pub fn translate(v: V2) -> Affine {
        Affine { tx: v.x, ty: v.y, ..Affine::ID }
    }
    pub fn rotate(deg: f64) -> Affine {
        let (s, c) = deg.to_radians().sin_cos();
        Affine { a: c, b: -s, c: s, d: c, tx: 0.0, ty: 0.0 }
    }
    pub fn scale_xy(sx: f64, sy: f64) -> Affine {
        Affine { a: sx, d: sy, ..Affine::ID }
    }
    pub fn rotate_about(c: V2, deg: f64) -> Affine {
        Affine::translate(-c).then(&Affine::rotate(deg)).then(&Affine::translate(c))
    }
    pub fn scale_about(c: V2, f: f64) -> Affine {
        Affine::translate(-c).then(&Affine::scale_xy(f, f)).then(&Affine::translate(c))
    }
    /// Reflection across the line through p1 and p2.
    pub fn mirror(p1: V2, p2: V2) -> Affine {
        let u = (p2 - p1).norm();
        let r = Affine {
            a: 2.0 * u.x * u.x - 1.0,
            b: 2.0 * u.x * u.y,
            c: 2.0 * u.x * u.y,
            d: 2.0 * u.y * u.y - 1.0,
            tx: 0.0,
            ty: 0.0,
        };
        Affine::translate(-p1).then(&r).then(&Affine::translate(p1))
    }
    /// Apply `self` first, then `o`.
    pub fn then(&self, o: &Affine) -> Affine {
        let s = self;
        Affine {
            a: o.a * s.a + o.b * s.c,
            b: o.a * s.b + o.b * s.d,
            c: o.c * s.a + o.d * s.c,
            d: o.c * s.b + o.d * s.d,
            tx: o.a * s.tx + o.b * s.ty + o.tx,
            ty: o.c * s.tx + o.d * s.ty + o.ty,
        }
    }
    pub fn apply(&self, p: V2) -> V2 {
        v2(self.a * p.x + self.b * p.y + self.tx, self.c * p.x + self.d * p.y + self.ty)
    }
    pub fn det(&self) -> f64 {
        self.a * self.d - self.b * self.c
    }
    /// If this is a similarity, returns (scale, rotation deg, reflected).
    pub fn similarity(&self) -> Option<(f64, f64, bool)> {
        let det = self.det();
        if det.abs() < 1e-18 {
            return None;
        }
        let s = det.abs().sqrt();
        let tol = 1e-9 * s.max(1.0);
        let th = self.c.atan2(self.a).to_degrees();
        if det > 0.0 && (self.a - self.d).abs() < tol && (self.b + self.c).abs() < tol {
            Some((s, th, false))
        } else if det < 0.0 && (self.a + self.d).abs() < tol && (self.b - self.c).abs() < tol {
            Some((s, th, true))
        } else {
            None
        }
    }
}

// --------------------------------------------------------------- Shape

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Line { a: V2, b: V2 },
    Circle { c: V2, r: f64 },
    /// CCW from a0 to a1, degrees.
    Arc { c: V2, r: f64, a0: f64, a1: f64 },
    Poly { pts: Vec<V2>, closed: bool },
    /// Baseline-left insertion point, height, rotation in degrees.
    Text { p: V2, h: f64, rot: f64, s: String },
    /// Solid fill bounded by closed loops (even-odd: a loop inside another is a hole).
    Hatch { loops: Vec<Vec<V2>> },
    /// Aligned dimension of a..b; its line sits `off` to the left of a->b, text height h.
    Dim { a: V2, b: V2, off: f64, h: f64 },
    /// 3D solid; the 2D drawing shows its top-view outlines.
    Solid(Box<crate::solid::Solid>),
}

/// Primitive curve piece used for intersection, snapping and picking.
#[derive(Clone, Copy, Debug)]
pub enum Piece {
    Seg(V2, V2),
    Arc { c: V2, r: f64, a0: f64, a1: f64, full: bool },
}

const ANG_EPS: f64 = 1e-6;

impl Piece {
    pub fn nearest(&self, p: V2) -> V2 {
        match *self {
            Piece::Seg(a, b) => {
                let d = b - a;
                let l2 = d.dot(d);
                if l2 < 1e-24 {
                    a
                } else {
                    a + d * ((p - a).dot(d) / l2).clamp(0.0, 1.0)
                }
            }
            Piece::Arc { c, r, a0, a1, full } => {
                let v = p - c;
                let ang = if v.len() < 1e-15 { a0 } else { v.ang() };
                if full || in_sweep(ang, a0, a1, 0.0) {
                    c + polar(r, ang)
                } else {
                    let s = c + polar(r, a0);
                    let e = c + polar(r, a1);
                    if s.dist(p) <= e.dist(p) {
                        s
                    } else {
                        e
                    }
                }
            }
        }
    }
    pub fn bbox(&self) -> BBox {
        match *self {
            Piece::Seg(a, b) => BBox::of(a, b),
            Piece::Arc { c, r, a0, a1, full } => arc_bbox(c, r, a0, a1, full),
        }
    }
    fn on_arc(&self, p: V2) -> bool {
        match *self {
            Piece::Arc { c, a0, a1, full, .. } => full || in_sweep((p - c).ang(), a0, a1, ANG_EPS),
            _ => true,
        }
    }
}

fn arc_bbox(c: V2, r: f64, a0: f64, a1: f64, full: bool) -> BBox {
    if full {
        return BBox::of(c - v2(r, r), c + v2(r, r));
    }
    let mut bb = BBox::of(c + polar(r, a0), c + polar(r, a0 + sweep(a0, a1)));
    for k in 0..4 {
        let a = 90.0 * k as f64;
        if in_sweep(a, a0, a1, 0.0) {
            bb.add(c + polar(r, a));
        }
    }
    bb
}

pub fn poly_segs(pts: &[V2], closed: bool) -> Vec<(V2, V2)> {
    let mut v = Vec::with_capacity(pts.len());
    let n = pts.len();
    if n < 2 {
        return v;
    }
    for i in 0..n - 1 {
        if pts[i].dist(pts[i + 1]) > 1e-12 {
            v.push((pts[i], pts[i + 1]));
        }
    }
    if closed && pts[n - 1].dist(pts[0]) > 1e-12 {
        v.push((pts[n - 1], pts[0]));
    }
    v
}

/// Number of segments needed to draw an arc within `tol` of the true curve.
pub fn arc_steps(r: f64, sweep_deg: f64, tol: f64) -> usize {
    let step = if r <= tol { 30.0 } else { (2.0 * (1.0 - tol / r).acos()).to_degrees() };
    ((sweep_deg / step.clamp(0.5, 15.0)).ceil() as usize).clamp(2, 2880)
}

pub fn arc_points(c: V2, r: f64, a0: f64, sw: f64, n: usize) -> Vec<V2> {
    (0..=n).map(|k| c + polar(r, a0 + sw * k as f64 / n as f64)).collect()
}

impl Shape {
    pub fn kind(&self) -> &'static str {
        match self {
            Shape::Line { .. } => "L",
            Shape::Circle { .. } => "C",
            Shape::Arc { .. } => "A",
            Shape::Poly { .. } => "PL",
            Shape::Text { .. } => "T",
            Shape::Hatch { .. } => "H",
            Shape::Dim { .. } => "DIM",
            Shape::Solid(_) => "S",
        }
    }

    /// The plain 2D parts of compound shapes (dimension lines and text,
    /// a solid's outlines); None for simple shapes.
    pub fn flat(&self) -> Option<Vec<Shape>> {
        match self {
            Shape::Dim { a, b, off, h } => Some(dim_parts(*a, *b, *off, *h)),
            Shape::Solid(s) => Some(s.plan()),
            _ => None,
        }
    }

    pub fn pieces(&self, out: &mut Vec<Piece>) {
        match self {
            Shape::Line { a, b } => out.push(Piece::Seg(*a, *b)),
            Shape::Circle { c, r } => out.push(Piece::Arc { c: *c, r: *r, a0: 0.0, a1: 360.0, full: true }),
            Shape::Arc { c, r, a0, a1 } => out.push(Piece::Arc { c: *c, r: *r, a0: *a0, a1: *a1, full: false }),
            Shape::Poly { pts, closed } => {
                for (a, b) in poly_segs(pts, *closed) {
                    out.push(Piece::Seg(a, b))
                }
            }
            Shape::Text { .. } => {}
            Shape::Hatch { loops } => {
                for l in loops {
                    for (a, b) in poly_segs(l, true) {
                        out.push(Piece::Seg(a, b))
                    }
                }
            }
            Shape::Dim { .. } | Shape::Solid(_) => {
                for part in self.flat().unwrap_or_default() {
                    part.pieces(out);
                }
            }
        }
    }

    pub fn piece_vec(&self) -> Vec<Piece> {
        let mut v = Vec::new();
        self.pieces(&mut v);
        v
    }

    /// Finite, non-degenerate geometry that the command language can express.
    /// Every edit and import is checked against this, so a saved file always loads.
    pub fn is_valid(&self) -> bool {
        let f = |p: &V2| p.x.is_finite() && p.y.is_finite() && p.x.abs() < 1e15 && p.y.abs() < 1e15;
        let len = |r: f64| r.is_finite() && r > 1e-12 && r < 1e15;
        match self {
            Shape::Line { a, b } => f(a) && f(b) && a.dist(*b) >= 1e-12,
            Shape::Circle { c, r } => f(c) && len(*r),
            Shape::Arc { c, r, a0, a1 } => f(c) && len(*r) && a0.is_finite() && a1.is_finite() && (a0 - a1).abs() >= 1e-9,
            Shape::Poly { pts, .. } => pts.len() >= 2 && pts.iter().all(f),
            Shape::Text { p, h, rot, s } => f(p) && len(*h) && rot.is_finite() && !s.trim().is_empty(),
            Shape::Hatch { loops } => !loops.is_empty() && loops.iter().all(|l| l.len() >= 3 && l.iter().all(f)) && hatch_area(loops) > 1e-18,
            Shape::Dim { a, b, off, h } => f(a) && f(b) && a.dist(*b) >= 1e-12 && off.is_finite() && off.abs() < 1e15 && len(*h),
            Shape::Solid(s) => s.is_valid() && solid_save_error(s).is_none(),
        }
    }

    /// Text box corners (bottom-left, CCW), as wide as the previews draw the
    /// widest line. `p` is the first line's baseline start; further lines go
    /// down by `TEXT_LINE_PITCH * h`.
    pub fn text_corners(&self) -> Option<[V2; 4]> {
        if let Shape::Text { p, h, rot, s } = self {
            let rows = s.lines().count().max(1);
            let w = text_width(s, *h).max(advance(' ') * TEXT_EM * h);
            let dir = polar(1.0, *rot);
            let up = polar(1.0, rot + 90.0);
            let lo = *p - up * (TEXT_LINE_PITCH * h * (rows - 1) as f64);
            Some([lo, lo + dir * w, *p + dir * w + up * *h, *p + up * *h])
        } else {
            None
        }
    }

    pub fn bbox(&self) -> BBox {
        match self {
            Shape::Line { a, b } => BBox::of(*a, *b),
            Shape::Circle { c, r } => arc_bbox(*c, *r, 0.0, 360.0, true),
            Shape::Arc { c, r, a0, a1 } => arc_bbox(*c, *r, *a0, *a1, false),
            Shape::Poly { pts, .. } => {
                let mut bb = BBox::empty();
                for p in pts {
                    bb.add(*p);
                }
                bb
            }
            Shape::Hatch { loops } => {
                let mut bb = BBox::empty();
                for p in loops.iter().flatten() {
                    bb.add(*p);
                }
                bb
            }
            Shape::Text { .. } => {
                let mut bb = BBox::empty();
                for p in self.text_corners().unwrap() {
                    bb.add(p);
                }
                bb
            }
            Shape::Dim { a, b, .. } => {
                // the measured points too: extension lines stop short of them
                let mut bb = BBox::empty();
                bb.add(*a);
                bb.add(*b);
                for part in self.flat().unwrap_or_default() {
                    bb.union(&part.bbox());
                }
                bb
            }
            Shape::Solid(s) => s.bbox3().to_2d(),
        }
    }

    /// Box around everything drawn for the shape. Same as `bbox` except for
    /// solids, whose plan also shows the outlines of parts that were cut
    /// away (a subtracted cylinder's whole circle), outside the material.
    pub fn draw_bbox(&self) -> BBox {
        let mut bb = self.bbox();
        if let Shape::Solid(_) = self {
            for part in self.flat().unwrap_or_default() {
                bb.union(&part.bbox());
            }
        }
        bb
    }

    /// Closest point on the curve(s). Text returns its nearest box point.
    pub fn nearest(&self, p: V2) -> Option<V2> {
        let pieces = match self.text_corners() {
            Some(c) => (0..4).map(|i| Piece::Seg(c[i], c[(i + 1) % 4])).collect(),
            None => self.piece_vec(),
        };
        pieces
            .iter()
            .map(|pc| pc.nearest(p))
            .min_by(|a, b| a.dist(p).total_cmp(&b.dist(p)))
    }

    pub fn dist_to(&self, p: V2) -> f64 {
        if let Some(parts) = self.flat() {
            return parts.iter().map(|s| s.dist_to(p)).fold(f64::INFINITY, f64::min);
        }
        if let Some(c) = self.text_corners() {
            if point_in_poly(p, &c) {
                return 0.0;
            }
        }
        if let Shape::Hatch { loops } = self {
            if loops.iter().filter(|l| point_in_poly(p, l)).count() % 2 == 1 {
                return 0.0;
            }
        }
        self.nearest(p).map_or(f64::INFINITY, |q| q.dist(p))
    }

    pub fn transform(&self, t: &Affine) -> Shape {
        match self {
            Shape::Line { a, b } => Shape::Line { a: t.apply(*a), b: t.apply(*b) },
            Shape::Hatch { loops } => Shape::Hatch { loops: loops.iter().map(|l| l.iter().map(|p| t.apply(*p)).collect()).collect() },
            Shape::Poly { pts, closed } => Shape::Poly { pts: pts.iter().map(|p| t.apply(*p)).collect(), closed: *closed },
            Shape::Circle { c, r } => match t.similarity() {
                Some((s, _, _)) => Shape::Circle { c: t.apply(*c), r: r * s },
                None => {
                    let mut pts = arc_points(*c, *r, 0.0, 360.0, 72);
                    pts.pop();
                    Shape::Poly { pts: pts.into_iter().map(|p| t.apply(p)).collect(), closed: true }
                }
            },
            Shape::Arc { c, r, a0, a1 } => match t.similarity() {
                Some((s, th, refl)) => {
                    let (b0, b1) = if refl { (th - a1, th - a0) } else { (a0 + th, a1 + th) };
                    Shape::Arc { c: t.apply(*c), r: r * s, a0: norm_deg(b0), a1: norm_deg(b1) }
                }
                None => {
                    let sw = sweep(*a0, *a1);
                    let pts = arc_points(*c, *r, *a0, sw, arc_steps(*r, sw, r * 1e-3));
                    Shape::Poly { pts: pts.into_iter().map(|p| t.apply(p)).collect(), closed: false }
                }
            },
            Shape::Dim { a, b, off, h } => {
                let (sc, refl) = match t.similarity() {
                    Some((s, _, r)) => (s, r),
                    None => (t.det().abs().sqrt(), t.det() < 0.0),
                };
                Shape::Dim { a: t.apply(*a), b: t.apply(*b), off: if refl { -off * sc } else { off * sc }, h: h * sc }
            }
            Shape::Solid(s) => Shape::Solid(Box::new(s.transform2(t))),
            Shape::Text { p, h, rot, s } => {
                let (sc, th, refl) = t.similarity().unwrap_or((t.det().abs().sqrt(), 0.0, true));
                // Mirrored text stays readable (rot kept), so moving only its
                // start would leave the box on the wrong side of the mirror:
                // centre the readable box on the mirror image of the old one.
                let np = match self.text_corners() {
                    Some(k) if refl => {
                        let c = (k[0] + k[2]) * 0.5;
                        t.apply(c) - (c - *p) * sc
                    }
                    _ => t.apply(*p),
                };
                Shape::Text {
                    p: np,
                    h: h * sc,
                    rot: if refl { *rot } else { norm_deg(rot + th) },
                    s: s.clone(),
                }
            }
        }
    }

    /// Flatten curves into polylines with max deviation `tol`. Text yields nothing.
    pub fn polylines(&self, tol: f64) -> Vec<Vec<V2>> {
        match self {
            Shape::Line { a, b } => vec![vec![*a, *b]],
            Shape::Circle { c, r } => vec![arc_points(*c, *r, 0.0, 360.0, arc_steps(*r, 360.0, tol))],
            Shape::Arc { c, r, a0, a1 } => {
                let sw = sweep(*a0, *a1);
                vec![arc_points(*c, *r, *a0, sw, arc_steps(*r, sw, tol))]
            }
            Shape::Poly { pts, closed } => {
                let mut v = pts.clone();
                if *closed && pts.len() > 2 {
                    v.push(pts[0]);
                }
                vec![v]
            }
            Shape::Text { .. } => vec![],
            Shape::Dim { .. } | Shape::Solid(_) => self.flat().unwrap_or_default().iter().flat_map(|s| s.polylines(tol)).collect(),
            Shape::Hatch { loops } => loops
                .iter()
                .map(|l| {
                    let mut v = l.clone();
                    v.push(l[0]);
                    v
                })
                .collect(),
        }
    }

    pub fn length(&self) -> f64 {
        match self {
            Shape::Line { a, b } => a.dist(*b),
            Shape::Circle { r, .. } => std::f64::consts::TAU * r,
            Shape::Arc { r, a0, a1, .. } => sweep(*a0, *a1).to_radians() * r,
            Shape::Poly { pts, closed } => poly_segs(pts, *closed).iter().map(|(a, b)| a.dist(*b)).sum(),
            Shape::Text { .. } | Shape::Solid(_) => 0.0,
            Shape::Dim { a, b, .. } => a.dist(*b),
            Shape::Hatch { loops } => loops.iter().map(|l| poly_segs(l, true).iter().map(|(a, b)| a.dist(*b)).sum::<f64>()).sum(),
        }
    }

    /// Enclosed area for closed shapes.
    pub fn area(&self) -> Option<f64> {
        match self {
            Shape::Circle { r, .. } => Some(std::f64::consts::PI * r * r),
            Shape::Poly { pts, closed: true } => {
                let n = pts.len();
                let s: f64 = (0..n).map(|i| pts[i].cross(pts[(i + 1) % n])).sum();
                Some(s.abs() / 2.0)
            }
            Shape::Hatch { loops } => Some(hatch_area(loops)),
            _ => None,
        }
    }
}

/// Why a solid could not be saved, if it couldn't: its expression (the .rcad
/// text) must read back to the very same text. Booleans built from solids
/// that are themselves booleans nest one level deeper each time, and the
/// expression reader stops at a fixed depth and term count.
pub fn solid_save_error(s: &crate::solid::Solid) -> Option<String> {
    let text = s.expr(crate::fmt::EXACT);
    match crate::solid::parse(&text, &|r| Err(format!("unexpected reference {r}"))) {
        Ok(back) if back.expr(crate::fmt::EXACT) == text => None,
        Ok(_) => Some("its expression does not read back the same".into()),
        Err(e) => Some(e),
    }
}

/// Lines and label of an aligned dimension: extension lines, the dimension
/// line with architectural ticks, and the measured length above it, upright.
pub fn dim_parts(a: V2, b: V2, off: f64, h: f64) -> Vec<Shape> {
    let d = b - a;
    let l = d.len();
    if l < 1e-12 {
        return vec![];
    }
    let u = d * (1.0 / l);
    let n = u.perp();
    let (a2, b2) = (a + n * off, b + n * off);
    let s = if off >= 0.0 { 1.0 } else { -1.0 };
    let (gap, over) = (h * 0.4, h * 0.6);
    let mut v = Vec::with_capacity(6);
    if off.abs() > gap {
        v.push(Shape::Line { a: a + n * (s * gap), b: a2 + n * (s * over) });
        v.push(Shape::Line { a: b + n * (s * gap), b: b2 + n * (s * over) });
    }
    v.push(Shape::Line { a: a2, b: b2 });
    let t = (u + n).norm() * (h * 0.5);
    v.push(Shape::Line { a: a2 - t, b: a2 + t });
    v.push(Shape::Line { a: b2 - t, b: b2 + t });
    let label = crate::fmt::num(l, 2);
    let (ru, rn) = if u.x < -1e-9 || (u.x.abs() <= 1e-9 && u.y < 0.0) { (-u, -n) } else { (u, n) };
    let w = text_width(&label, h);
    let p = a2.lerp(b2, 0.5) + rn * (h * 0.35) - ru * (w / 2.0);
    v.push(Shape::Text { p, h, rot: ru.ang(), s: label });
    v
}

/// Most times the edges of one hatch may cross each other. Every crossing
/// costs a few trapezoids, so this bounds the time and memory a fill takes;
/// hatches over it are refused (see `hatch_error`).
pub const MAX_HATCH_CROSSINGS: usize = 250_000;

/// Most sweep steps (edges handled per row of the sweep, plus crossings)
/// one hatch may take: rows full of edges cost as much as crossings do.
pub const MAX_HATCH_WORK: usize = 40_000_000;

/// Split an even-odd filled region into horizontal trapezoids
/// `[bottom-left, bottom-right, top-right, top-left]`, each with left <= right
/// at both ends and none of zero width. Used to draw fills where only convex
/// shapes can be filled and to export them as DXF SOLIDs. A hatch too
/// complex to fill (`hatch_error`) yields none.
pub fn trapezoids(loops: &[Vec<V2>]) -> Vec<[V2; 4]> {
    let mut out = Vec::new();
    if sweep_trapezoids(loops, |q| out.push(q)).is_err() {
        out.clear();
    }
    out
}

/// Filled (even-odd) area of a hatch; 0 when it is too complex to fill
/// (`hatch_error`), so such a hatch is never valid.
pub fn hatch_area(loops: &[Vec<V2>]) -> f64 {
    let mut a = 0.0;
    let ok = sweep_trapezoids(loops, |q| a += 0.5 * ((q[1].x - q[0].x) + (q[2].x - q[3].x)) * (q[3].y - q[0].y));
    if ok.is_ok() {
        a
    } else {
        0.0
    }
}

/// Why a hatch boundary is too complex to fill, if it is: its edges cross
/// more than `MAX_HATCH_CROSSINGS` times, or the sweep would take more than
/// `MAX_HATCH_WORK` steps.
pub fn hatch_error(loops: &[Vec<V2>]) -> Option<String> {
    sweep_trapezoids(loops, |_| {}).err()
}

/// Order-preserving map of a height to an integer, for the event queue.
fn y_key(y: f64) -> u64 {
    let b = y.to_bits();
    if b >> 63 == 1 {
        !b
    } else {
        b | 1 << 63
    }
}

fn y_unkey(k: u64) -> f64 {
    f64::from_bits(if k >> 63 == 1 { k & !(1 << 63) } else { !k })
}

/// The sweep behind `trapezoids` and `hatch_area`. It runs upward through
/// rows between consecutive vertex heights, keeping the edges that span the
/// row in left-to-right order. Within a row two neighbours whose order at
/// the row's top is the other way round cross: they swap at their crossing
/// (lowest first), and only then do the edges next to them become
/// neighbours and get checked. The order is never re-read from rounded x
/// values at a crossing, so no crossing is missed. Edge 2k and 2k+1 bound
/// the k-th filled span; its trapezoid stays open until one of its edges
/// ends or swaps, so the output is about one trapezoid per vertex and two
/// per crossing, not one per edge per row.
fn sweep_trapezoids(loops: &[Vec<V2>], mut emit: impl FnMut([V2; 4])) -> Result<(), String> {
    const NONE: usize = usize::MAX;
    let mut edges: Vec<(V2, V2)> = Vec::new();
    let mut scale = 1.0f64;
    for l in loops {
        for (a, b) in poly_segs(l, true) {
            scale = scale.max(a.x.abs()).max(a.y.abs());
            if (a.y - b.y).abs() > 1e-15 {
                edges.push(if a.y < b.y { (a, b) } else { (b, a) });
            }
        }
    }
    // spans narrower than this at both ends are coincident edges, not area
    let thin = 1e-13 * scale;
    let mut ys: Vec<f64> = edges.iter().flat_map(|(a, b)| [a.y, b.y]).collect();
    ys.sort_by(f64::total_cmp);
    ys.dedup_by(|a, b| (*a - *b).abs() < 1e-12);
    // exact at the ends, so edges meeting at a vertex agree there
    let x_at = |i: usize, y: f64| {
        let (a, b) = edges[i];
        let t = (y - a.y) / (b.y - a.y);
        if t <= 0.0 {
            a.x
        } else if t >= 1.0 {
            b.x
        } else {
            a.x + (b.x - a.x) * t
        }
    };
    let mut put = |l: usize, r: usize, ya: f64, yb: f64| {
        if yb <= ya {
            return;
        }
        let ends = [(x_at(l, ya), x_at(r, ya)), (x_at(l, yb), x_at(r, yb))].map(|(xl, xr)| if xr < xl { (0.5 * (xl + xr), 0.5 * (xl + xr)) } else { (xl, xr) });
        let [(la, ra), (lb, rb)] = ends;
        if ra - la > thin || rb - lb > thin {
            emit([v2(la, ya), v2(ra, ya), v2(rb, yb), v2(lb, yb)]);
        }
    };
    let n = edges.len();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&i, &j| edges[i].0.y.total_cmp(&edges[j].0.y));
    let mut next = 0;
    // live edges left to right, and where each one is in that order
    let (mut act, mut pos): (Vec<usize>, Vec<usize>) = (Vec::new(), vec![NONE; n]);
    // for the left edge of an open trapezoid: its right edge and its bottom
    let (mut partner, mut since) = (vec![NONE; n], vec![0.0f64; n]);
    // x of each live edge at the row's bottom and top
    let (mut x0, mut x1) = (vec![0.0f64; n], vec![0.0f64; n]);
    let mut old: Vec<(usize, usize)> = Vec::new();
    let mut heap = std::collections::BinaryHeap::new();
    let (mut crossings, mut work) = (0usize, 0usize);
    let too_many = || format!("too complex to fill (its edges cross more than {MAX_HATCH_CROSSINGS} times)");
    let too_long = || format!("too complex to fill (over {MAX_HATCH_WORK} sweep steps)");
    for w in ys.windows(2) {
        let (y0, y1) = (w[0], w[1]);
        let ym = 0.5 * (y0 + y1);
        old.clear();
        old.extend(act.as_chunks::<2>().0.iter().map(|&[l, r]| (l, r)));
        for &i in &act {
            pos[i] = NONE;
        }
        // no edge starts or ends strictly inside this row, so one live set serves it
        act.retain(|&i| edges[i].1.y > ym);
        while next < n && edges[order[next]].0.y <= ym {
            if edges[order[next]].1.y > ym {
                act.push(order[next]);
            }
            next += 1;
        }
        work += act.len() + old.len();
        if work > MAX_HATCH_WORK {
            return Err(too_long());
        }
        for &i in &act {
            x0[i] = x_at(i, y0);
            x1[i] = x_at(i, y1);
        }
        // mostly in order already; edges meeting at y0 go by where they head
        act.sort_by(|&i, &j| x0[i].total_cmp(&x0[j]).then(x1[i].total_cmp(&x1[j])).then(i.cmp(&j)));
        for (k, &i) in act.iter().enumerate() {
            pos[i] = k;
        }
        // spans whose edges are no longer side by side end at y0, new ones start
        for &(l, r) in &old {
            if !(pos[l] != NONE && pos[l] % 2 == 0 && pos[r] == pos[l] + 1) {
                put(l, r, since[l], y0);
                partner[l] = NONE;
            }
        }
        for &[l, r] in act.as_chunks::<2>().0 {
            if partner[l] != r {
                partner[l] = r;
                since[l] = y0;
            }
        }
        // where neighbour a (left) meets b, from their x at both ends of the row;
        // never below the sweep's current height
        let meet = |a: usize, b: usize, ycur: f64| {
            let (d0, d1) = (x0[b] - x0[a], x1[b] - x1[a]);
            let t = if d0 <= 0.0 { 0.0 } else { (d0 / (d0 - d1)).min(1.0) };
            (y0 + (y1 - y0) * t).max(ycur)
        };
        heap.clear();
        for k in 1..act.len() {
            let (a, b) = (act[k - 1], act[k]);
            if x1[a] > x1[b] {
                heap.push(std::cmp::Reverse((y_key(meet(a, b, y0)), a, b)));
            }
        }
        while let Some(std::cmp::Reverse((key, a, b))) = heap.pop() {
            let k = pos[a];
            if pos[b] != k.wrapping_add(1) {
                continue; // no longer neighbours
            }
            crossings += 1;
            work += 1;
            if crossings > MAX_HATCH_CROSSINGS {
                return Err(too_many());
            }
            if work > MAX_HATCH_WORK {
                return Err(too_long());
            }
            let y = y_unkey(key);
            // the spans holding a or b end at the crossing and restart above it
            let slots = if k % 2 == 0 { [k / 2, k / 2] } else { [k / 2, k / 2 + 1] };
            for s in slots {
                if 2 * s + 1 < act.len() && partner[act[2 * s]] != NONE {
                    let (l, r) = (act[2 * s], act[2 * s + 1]);
                    put(l, r, since[l], y);
                    partner[l] = NONE;
                }
            }
            act.swap(k, k + 1);
            pos[a] = k + 1;
            pos[b] = k;
            for s in slots {
                if 2 * s + 1 < act.len() {
                    partner[act[2 * s]] = act[2 * s + 1];
                    since[act[2 * s]] = y;
                }
            }
            if k > 0 && x1[act[k - 1]] > x1[b] {
                heap.push(std::cmp::Reverse((y_key(meet(act[k - 1], b, y)), act[k - 1], b)));
            }
            if k + 2 < act.len() && x1[a] > x1[act[k + 2]] {
                heap.push(std::cmp::Reverse((y_key(meet(a, act[k + 2], y)), a, act[k + 2])));
            }
        }
    }
    if let Some(&top) = ys.last() {
        for &[l, r] in act.as_chunks::<2>().0 {
            put(l, r, since[l], top);
        }
    }
    Ok(())
}

pub fn point_in_poly(p: V2, poly: &[V2]) -> bool {
    let mut inside = false;
    let n = poly.len();
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Arc through three points (CCW or CW decided by point order).
pub fn arc_from_3(p1: V2, p2: V2, p3: V2) -> Option<Shape> {
    // Work relative to p1 for numerical stability.
    let b = p2 - p1;
    let c = p3 - p1;
    let d = 2.0 * b.cross(c);
    if d == 0.0 || d.abs() < 1e-12 * b.len() * c.len() {
        return None;
    }
    let ux = (c.y * b.dot(b) - b.y * c.dot(c)) / d;
    let uy = (b.x * c.dot(c) - c.x * b.dot(b)) / d;
    let ctr = p1 + v2(ux, uy);
    let r = ctr.dist(p1);
    let ccw = (p2 - p1).cross(p3 - p2) > 0.0;
    let (a0, a1) = if ccw { ((p1 - ctr).ang(), (p3 - ctr).ang()) } else { ((p3 - ctr).ang(), (p1 - ctr).ang()) };
    Some(Shape::Arc { c: ctr, r, a0, a1 })
}

// -------------------------------------------------------- Intersections

fn seg_seg(a: V2, b: V2, c: V2, d: V2) -> Option<V2> {
    let r = b - a;
    let s = d - c;
    let den = r.cross(s);
    if den.abs() <= 1e-12 * r.len() * s.len() {
        return None;
    }
    let t = (c - a).cross(s) / den;
    let u = (c - a).cross(r) / den;
    let e = 1e-9;
    (t >= -e && t <= 1.0 + e && u >= -e && u <= 1.0 + e).then(|| a + r * t)
}

fn line_circle(a: V2, b: V2, c: V2, r: f64) -> Vec<V2> {
    let d = b - a;
    let f = a - c;
    let aa = d.dot(d);
    if aa < 1e-24 {
        return vec![];
    }
    let bb = 2.0 * f.dot(d);
    let cc = f.dot(f) - r * r;
    let disc = bb * bb - 4.0 * aa * cc;
    let tol = 1e-12 * (aa * r * r).max(1e-300);
    let ts: Vec<f64> = if disc < -tol {
        vec![]
    } else if disc.abs() <= tol {
        vec![-bb / (2.0 * aa)]
    } else {
        let sq = disc.sqrt();
        vec![(-bb - sq) / (2.0 * aa), (-bb + sq) / (2.0 * aa)]
    };
    ts.into_iter().filter(|t| *t >= -1e-9 && *t <= 1.0 + 1e-9).map(|t| a + d * t).collect()
}

fn circle_circle(c1: V2, r1: f64, c2: V2, r2: f64) -> Vec<V2> {
    let d = c1.dist(c2);
    let e = 1e-9 * (r1 + r2);
    if d < 1e-12 || d > r1 + r2 + e || d < (r1 - r2).abs() - e {
        return vec![];
    }
    let a = (r1 * r1 - r2 * r2 + d * d) / (2.0 * d);
    let h = (r1 * r1 - a * a).max(0.0).sqrt();
    let u = (c2 - c1) * (1.0 / d);
    let p = c1 + u * a;
    if h < 1e-12 {
        vec![p]
    } else {
        vec![p + u.perp() * h, p - u.perp() * h]
    }
}

pub fn isect(p: &Piece, q: &Piece, out: &mut Vec<V2>) {
    use Piece::*;
    match (p, q) {
        (Seg(a, b), Seg(c, d)) => out.extend(seg_seg(*a, *b, *c, *d)),
        (Seg(a, b), arc @ Arc { c, r, .. }) | (arc @ Arc { c, r, .. }, Seg(a, b)) => {
            out.extend(line_circle(*a, *b, *c, *r).into_iter().filter(|x| arc.on_arc(*x)))
        }
        (Arc { c: c1, r: r1, .. }, Arc { c: c2, r: r2, .. }) => {
            out.extend(circle_circle(*c1, *r1, *c2, *r2).into_iter().filter(|x| p.on_arc(*x) && q.on_arc(*x)))
        }
    }
}

pub fn isect_shapes(a: &Shape, b: &Shape) -> Vec<V2> {
    let mut out = Vec::new();
    if !a.bbox().expand(1e-9).overlaps(&b.bbox()) {
        return out;
    }
    let (pa, pb) = (a.piece_vec(), b.piece_vec());
    for x in &pa {
        let xb = x.bbox().expand(1e-9);
        for y in &pb {
            if xb.overlaps(&y.bbox()) {
                isect(x, y, &mut out);
            }
        }
    }
    out
}

// ------------------------------------------------------------- Offset

fn line_x(p: (V2, V2), q: (V2, V2)) -> Option<V2> {
    let r = p.1 - p.0;
    let s = q.1 - q.0;
    let den = r.cross(s);
    if den.abs() < 1e-12 * r.len() * s.len() {
        return None;
    }
    Some(p.0 + r * ((q.0 - p.0).cross(s) / den))
}

/// Offset by `d`: positive = left of direction for lines/open polylines,
/// outward for circles, arcs and closed polylines.
pub fn offset(s: &Shape, d: f64) -> Option<Shape> {
    match s {
        Shape::Line { a, b } => {
            let n = (*b - *a).norm().perp() * d;
            Some(Shape::Line { a: *a + n, b: *b + n })
        }
        Shape::Circle { c, r } => (r + d > 1e-12).then(|| Shape::Circle { c: *c, r: r + d }),
        Shape::Arc { c, r, a0, a1 } => (r + d > 1e-12).then(|| Shape::Arc { c: *c, r: r + d, a0: *a0, a1: *a1 }),
        Shape::Poly { pts, closed } => {
            let segs = poly_segs(pts, *closed);
            if segs.is_empty() {
                return None;
            }
            // Closed outlines: positive = outward whatever the winding.
            let n = pts.len();
            let ccw = *closed && (0..n).map(|i| pts[i].cross(pts[(i + 1) % n])).sum::<f64>() > 0.0;
            let d = if ccw { -d } else { d };
            let off: Vec<(V2, V2)> = segs
                .iter()
                .map(|(a, b)| {
                    let n = (*b - *a).norm().perp() * d;
                    (*a + n, *b + n)
                })
                .collect();
            let m = off.len();
            let mut out = Vec::with_capacity(m + 1);
            if *closed {
                for i in 0..m {
                    out.push(line_x(off[(i + m - 1) % m], off[i]).unwrap_or(off[i].0));
                }
            } else {
                out.push(off[0].0);
                for i in 1..m {
                    out.push(line_x(off[i - 1], off[i]).unwrap_or(off[i].0));
                }
                out.push(off[m - 1].1);
            }
            // An inward offset larger than the shape turns edges around and
            // gives an inverted outline: refuse it instead.
            for (i, (a, b)) in segs.iter().enumerate() {
                let (p, q) = (out[i], out[(i + 1) % out.len()]);
                let d = *b - *a;
                if (q - p).dot(d) <= 1e-9 * d.dot(d) {
                    return None;
                }
            }
            if *closed {
                let area = |v: &[V2]| (0..v.len()).map(|i| v[i].cross(v[(i + 1) % v.len()])).sum::<f64>();
                let (a0, a1) = (area(pts), area(&out));
                if a1.abs() < 1e-12 || (a0 > 0.0) != (a1 > 0.0) {
                    return None;
                }
            }
            Some(Shape::Poly { pts: out, closed: *closed })
        }
        Shape::Text { .. } | Shape::Hatch { .. } | Shape::Dim { .. } | Shape::Solid(_) => None,
    }
}

// --------------------------------------------------------------- Trim

/// Quick-trim: remove the piece of `target` around `pick` bounded by the
/// nearest intersections with `cutters`. Returns the remaining shapes.
pub fn trim(target: &Shape, cutters: &[Piece], pick: V2) -> Result<Vec<Shape>, String> {
    let none = || Err("no cutting edge crosses it".to_string());
    let mut pts = Vec::new();
    match target {
        Shape::Line { a, b } => {
            let tp = Piece::Seg(*a, *b);
            let d = *b - *a;
            let l2 = d.dot(d);
            let mut ts = Vec::new();
            for c in cutters {
                pts.clear();
                isect(&tp, c, &mut pts);
                ts.extend(pts.iter().map(|p| (*p - *a).dot(d) / l2).filter(|t| *t > 1e-9 && *t < 1.0 - 1e-9));
            }
            let tp = ((pick - *a).dot(d) / l2).clamp(0.0, 1.0);
            let lo = ts.iter().copied().filter(|t| *t < tp).fold(0.0, f64::max);
            let hi = ts.iter().copied().filter(|t| *t > tp).fold(1.0, f64::min);
            if lo == 0.0 && hi == 1.0 {
                return none();
            }
            let mut out = Vec::new();
            if lo > 0.0 {
                out.push(Shape::Line { a: *a, b: a.lerp(*b, lo) });
            }
            if hi < 1.0 {
                out.push(Shape::Line { a: a.lerp(*b, hi), b: *b });
            }
            Ok(out)
        }
        Shape::Circle { c, r } => {
            let tp = Piece::Arc { c: *c, r: *r, a0: 0.0, a1: 360.0, full: true };
            let mut angs = Vec::new();
            for cut in cutters {
                pts.clear();
                isect(&tp, cut, &mut pts);
                angs.extend(pts.iter().map(|p| (*p - *c).ang()));
            }
            angs.sort_by(f64::total_cmp);
            angs.dedup_by(|x, y| (*x - *y).abs() < 1e-7);
            if angs.len() < 2 {
                return Err("circle needs 2 crossings to trim".into());
            }
            let ap = (pick - *c).ang();
            let lo = angs.iter().copied().rfind(|a| *a <= ap).unwrap_or(*angs.last().unwrap());
            let hi = angs.iter().copied().find(|a| *a > ap).unwrap_or(angs[0]);
            Ok(vec![Shape::Arc { c: *c, r: *r, a0: hi, a1: lo }])
        }
        Shape::Arc { c, r, a0, a1 } => {
            let sw = sweep(*a0, *a1);
            let tp = Piece::Arc { c: *c, r: *r, a0: *a0, a1: *a1, full: false };
            let mut ss = Vec::new();
            for cut in cutters {
                pts.clear();
                isect(&tp, cut, &mut pts);
                ss.extend(pts.iter().map(|p| norm_deg((*p - *c).ang() - a0)).filter(|s| *s > 1e-7 && *s < sw - 1e-7));
            }
            let mut sp = norm_deg((pick - *c).ang() - a0);
            if sp > sw {
                sp = if sp - sw < 360.0 - sp { sw } else { 0.0 };
            }
            let lo = ss.iter().copied().filter(|s| *s < sp).fold(0.0, f64::max);
            let hi = ss.iter().copied().filter(|s| *s > sp).fold(sw, f64::min);
            if lo == 0.0 && hi == sw {
                return none();
            }
            let mut out = Vec::new();
            if lo > 0.0 {
                out.push(Shape::Arc { c: *c, r: *r, a0: *a0, a1: norm_deg(a0 + lo) });
            }
            if hi < sw {
                out.push(Shape::Arc { c: *c, r: *r, a0: norm_deg(a0 + hi), a1: norm_deg(a0 + sw) });
            }
            Ok(out)
        }
        Shape::Poly { pts: vs, closed } => trim_poly(vs, *closed, cutters, pick),
        Shape::Text { .. } => Err("text can't be trimmed".into()),
        Shape::Hatch { .. } => Err("fills can't be trimmed".into()),
        Shape::Dim { .. } => Err("dimensions can't be trimmed".into()),
        Shape::Solid(_) => Err("solids can't be trimmed".into()),
    }
}

fn trim_poly(vs: &[V2], closed: bool, cutters: &[Piece], pick: V2) -> Result<Vec<Shape>, String> {
    let segs = poly_segs(vs, closed);
    if segs.is_empty() {
        return Err("empty polyline".into());
    }
    let mut cum = vec![0.0];
    for (a, b) in &segs {
        cum.push(cum.last().unwrap() + a.dist(*b));
    }
    let total = *cum.last().unwrap();
    let eps = total * 1e-9;
    let mut ss = Vec::new();
    let mut pts = Vec::new();
    for (i, (a, b)) in segs.iter().enumerate() {
        let len = a.dist(*b);
        let pc = Piece::Seg(*a, *b);
        for c in cutters {
            pts.clear();
            isect(&pc, c, &mut pts);
            for p in &pts {
                let t = (*p - *a).dot(*b - *a) / (len * len);
                ss.push(cum[i] + t.clamp(0.0, 1.0) * len);
            }
        }
    }
    let mut best = (f64::INFINITY, 0.0);
    for (i, (a, b)) in segs.iter().enumerate() {
        let q = Piece::Seg(*a, *b).nearest(pick);
        let d = q.dist(pick);
        if d < best.0 {
            best = (d, cum[i] + q.dist(*a));
        }
    }
    let sp = best.1;
    let point_at = |s: f64| -> V2 {
        let i = cum.partition_point(|c| *c <= s).saturating_sub(1).min(segs.len() - 1);
        let (a, b) = segs[i];
        let len = cum[i + 1] - cum[i];
        a.lerp(b, if len > 0.0 { ((s - cum[i]) / len).clamp(0.0, 1.0) } else { 0.0 })
    };
    let sub = |s0: f64, s1: f64| -> Vec<V2> {
        let mut v = vec![point_at(s0)];
        for i in 0..segs.len() {
            if cum[i] > s0 + eps && cum[i] < s1 - eps {
                v.push(segs[i].0);
            }
        }
        v.push(point_at(s1));
        v
    };
    let to_shape = |v: Vec<V2>| -> Shape {
        if v.len() == 2 {
            Shape::Line { a: v[0], b: v[1] }
        } else {
            Shape::Poly { pts: v, closed: false }
        }
    };
    if !closed {
        ss.retain(|s| *s > eps && *s < total - eps);
        let lo = ss.iter().copied().filter(|s| *s < sp).fold(0.0, f64::max);
        let hi = ss.iter().copied().filter(|s| *s > sp).fold(total, f64::min);
        if lo == 0.0 && hi == total {
            return Err("no cutting edge crosses it".into());
        }
        let mut out = Vec::new();
        if lo > 0.0 {
            out.push(to_shape(sub(0.0, lo)));
        }
        if hi < total {
            out.push(to_shape(sub(hi, total)));
        }
        Ok(out)
    } else {
        for s in ss.iter_mut() {
            if *s >= total - eps {
                *s = 0.0;
            }
        }
        ss.sort_by(f64::total_cmp);
        ss.dedup_by(|x, y| (*x - *y).abs() < eps.max(1e-12));
        if ss.len() < 2 {
            return Err("closed polyline needs 2 crossings to trim".into());
        }
        let lo = ss.iter().copied().rfind(|s| *s <= sp).unwrap_or(*ss.last().unwrap());
        let hi = ss.iter().copied().find(|s| *s > sp).unwrap_or(ss[0]);
        let v = if lo > hi {
            sub(hi, lo)
        } else {
            let mut v = sub(hi, total);
            let tail = sub(0.0, lo);
            v.extend(tail.into_iter().skip(1));
            v
        };
        Ok(vec![to_shape(v)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_and_similarity() {
        let m = Affine::mirror(v2(0.0, 0.0), v2(0.0, 1.0));
        assert!((m.apply(v2(3.0, 2.0)) - v2(-3.0, 2.0)).len() < 1e-12);
        assert!(m.similarity().unwrap().2);
        let r = Affine::rotate_about(v2(1.0, 1.0), 90.0);
        assert!((r.apply(v2(2.0, 1.0)) - v2(1.0, 2.0)).len() < 1e-12);
    }

    #[test]
    fn arc3() {
        let a = arc_from_3(v2(1.0, 0.0), v2(0.0, 1.0), v2(-1.0, 0.0)).unwrap();
        if let Shape::Arc { c, r, a0, a1 } = a {
            assert!(c.len() < 1e-12 && (r - 1.0).abs() < 1e-12);
            assert!((a0 - 0.0).abs() < 1e-9 && (a1 - 180.0).abs() < 1e-9);
        } else {
            panic!()
        }
    }

    #[test]
    fn trim_line_between_two() {
        let t = Shape::Line { a: v2(0.0, 0.0), b: v2(10.0, 0.0) };
        let cuts = [Piece::Seg(v2(3.0, -1.0), v2(3.0, 1.0)), Piece::Seg(v2(7.0, -1.0), v2(7.0, 1.0))];
        let r = trim(&t, &cuts, v2(5.0, 0.1)).unwrap();
        assert_eq!(r.len(), 2);
    }

    #[test]
    fn trim_rect_corner() {
        let t = Shape::Poly { pts: vec![v2(0., 0.), v2(10., 0.), v2(10., 10.), v2(0., 10.)], closed: true };
        let cuts = [Piece::Seg(v2(5.0, -1.0), v2(5.0, 11.0))];
        let r = trim(&t, &cuts, v2(10.0, 5.0)).unwrap();
        assert_eq!(r.len(), 1);
        if let Shape::Poly { pts, closed } = &r[0] {
            assert!(!closed);
            assert_eq!(pts.len(), 4); // (5,10) (0,10) (0,0) (5,0)
        } else {
            panic!("{:?}", r)
        }
    }

    #[test]
    fn circle_line_isect() {
        let c = Shape::Circle { c: v2(0.0, 0.0), r: 5.0 };
        let l = Shape::Line { a: v2(-10.0, 0.0), b: v2(10.0, 0.0) };
        assert_eq!(isect_shapes(&c, &l).len(), 2);
    }

    fn pts(xy: &[(f64, f64)]) -> Vec<V2> {
        xy.iter().map(|&(x, y)| v2(x, y)).collect()
    }

    /// Small deterministic generator for the fuzz tests.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> f64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
        fn int(&mut self, n: u32) -> f64 {
            (self.next() * n as f64).floor()
        }
    }

    /// Even-odd area the slow, sure way: cut at every vertex height and every
    /// height where two edges cross, then add up the filled widths at each
    /// slab's middle.
    fn slab_area(loops: &[Vec<V2>]) -> f64 {
        let segs: Vec<(V2, V2)> = loops.iter().flat_map(|l| poly_segs(l, true)).filter(|(a, b)| a.y != b.y).collect();
        let mut ys: Vec<f64> = segs.iter().flat_map(|(a, b)| [a.y, b.y]).collect();
        for (i, &(a, b)) in segs.iter().enumerate() {
            for &(c, d) in &segs[i + 1..] {
                let (r, s) = (b - a, d - c);
                let den = r.cross(s);
                if den != 0.0 {
                    let (t, u) = ((c - a).cross(s) / den, (c - a).cross(r) / den);
                    if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
                        ys.push(a.y + r.y * t);
                    }
                }
            }
        }
        ys.sort_by(f64::total_cmp);
        ys.dedup();
        let mut area = 0.0;
        for w in ys.windows(2) {
            let ym = 0.5 * (w[0] + w[1]);
            let mut xs: Vec<f64> = segs
                .iter()
                .filter(|(a, b)| (a.y < ym) != (b.y < ym))
                .map(|(a, b)| a.x + (b.x - a.x) * (ym - a.y) / (b.y - a.y))
                .collect();
            xs.sort_by(f64::total_cmp);
            area += xs.as_chunks::<2>().0.iter().map(|[l, r]| r - l).sum::<f64>() * (w[1] - w[0]);
        }
        area
    }

    fn even_odd(p: V2, loops: &[Vec<V2>]) -> bool {
        loops.iter().filter(|l| point_in_poly(p, l)).count() % 2 == 1
    }

    fn in_trap(p: V2, q: &[V2; 4]) -> bool {
        if p.y <= q[0].y || p.y >= q[3].y {
            return false;
        }
        let t = (p.y - q[0].y) / (q[3].y - q[0].y);
        let (l, r) = (q[0].x + (q[3].x - q[0].x) * t, q[1].x + (q[2].x - q[1].x) * t);
        p.x > l && p.x < r
    }

    /// Trapezoids are well formed, add up to `hatch_area`, and cover each
    /// sample point once exactly where the even-odd rule fills it.
    fn check_cover(loops: &[Vec<V2>], rng: &mut Lcg, what: &str) {
        let tz = trapezoids(loops);
        let mut sum = 0.0;
        for q in &tz {
            assert!(q[3].y > q[0].y && q[0].y == q[1].y && q[2].y == q[3].y, "{what}: bad trapezoid {q:?}");
            assert!(q[1].x >= q[0].x && q[2].x >= q[3].x, "{what}: twisted trapezoid {q:?}");
            sum += 0.5 * ((q[1].x - q[0].x) + (q[2].x - q[3].x)) * (q[3].y - q[0].y);
        }
        let area = hatch_area(loops);
        assert!((sum - area).abs() <= 1e-9 * (1.0 + area), "{what}: {sum} vs {area}");
        let bb = Shape::Hatch { loops: loops.to_vec() }.bbox();
        let segs: Vec<(V2, V2)> = loops.iter().flat_map(|l| poly_segs(l, true)).collect();
        for _ in 0..300 {
            let p = v2(bb.min.x + rng.next() * (bb.max.x - bb.min.x), bb.min.y + rng.next() * (bb.max.y - bb.min.y));
            // too close to an edge or a vertex height to call
            let near = segs.iter().any(|&(a, b)| Piece::Seg(a, b).nearest(p).dist(p) < 1e-6 || (a.y - p.y).abs() < 1e-6);
            if near {
                continue;
            }
            let n = tz.iter().filter(|q| in_trap(p, q)).count();
            assert_eq!(n, even_odd(p, loops) as usize, "{what}: at {p:?}");
        }
    }

    #[test]
    fn self_crossing_hatch_areas_are_exact() {
        let m = pts(&[(8., 1.), (7., 9.), (1., 2.), (0., 9.), (8., 2.)]);
        assert!((hatch_area(std::slice::from_ref(&m)) - 24.140350877192983).abs() < 1e-9, "{}", hatch_area(&[m]));
        let w = pts(&[(4., 3.), (1., 1.), (3., 2.), (2., 1.), (1., 3.)]);
        assert!((hatch_area(std::slice::from_ref(&w)) - 2.6).abs() < 1e-9, "{}", hatch_area(&[w]));
        for (r, want) in [(5.0, 19.391918804168604), (10.0, 77.56767521667442)] {
            let star: Vec<V2> = (0..5).map(|i| polar(r, 90.0 + 144.0 * i as f64)).collect();
            let a = hatch_area(&[star]);
            assert!((a - want).abs() < 1e-9 * want, "pentagram r={r}: {a} vs {want}");
        }
        let mut rng = Lcg(7);
        check_cover(&[m], &mut rng, "M");
        check_cover(&[w], &mut rng, "W");
    }

    #[test]
    fn random_self_crossing_hatches_match_even_odd() {
        let mut rng = Lcg(12345);
        for case in 0..3000 {
            let nl = if case % 5 == 0 { 2 } else { 1 };
            let loops: Vec<Vec<V2>> = (0..nl)
                .map(|_| {
                    let n = 3 + rng.int(8) as usize;
                    // half on a small integer grid (shared heights, touching and
                    // collinear edges), half anywhere
                    (0..n).map(|_| if case % 2 == 0 { v2(rng.int(9), rng.int(9)) } else { v2(rng.next() * 100.0, rng.next() * 100.0) }).collect()
                })
                .collect();
            let (a, want) = (hatch_area(&loops), slab_area(&loops));
            assert!((a - want).abs() <= 1e-9 * (1.0 + want), "case {case} {loops:?}: {a} vs {want}");
            if case % 10 == 0 {
                check_cover(&loops, &mut rng, &format!("case {case} {loops:?}"));
            }
        }
    }

    #[test]
    fn many_sided_self_crossing_hatch_stays_bounded() {
        let mut rng = Lcg(99);
        let l: Vec<V2> = (0..300).map(|_| v2(rng.int(1000), rng.int(1000))).collect();
        let loops = vec![l];
        let tz = trapezoids(&loops);
        let want = slab_area(&loops);
        assert!((hatch_area(&loops) - want).abs() <= 1e-9 * want, "{} vs {want}", hatch_area(&loops));
        // about one trapezoid per vertex and two per crossing (about 10k
        // crossings here), not one per live edge per row
        assert!(tz.len() < 40_000, "{} trapezoids", tz.len());
        check_cover(&loops, &mut rng, "300 random");
        // a {1000/333} star crosses itself 332,000 times: refused quickly, not filled
        let star: Vec<V2> = (0..1000).map(|i| polar(100.0, 360.0 * (333 * i % 1000) as f64 / 1000.0)).collect();
        let star = vec![star];
        let t = std::time::Instant::now();
        let why = hatch_error(&star).expect("too complex");
        assert!(why.contains("cross more than"), "{why}");
        assert_eq!(hatch_area(&star), 0.0);
        assert!(trapezoids(&star).is_empty());
        assert!(!Shape::Hatch { loops: star }.is_valid());
        assert!(t.elapsed().as_secs_f64() < 5.0, "{:?}", t.elapsed());
        assert!(hatch_error(&loops).is_none());
    }

    #[test]
    fn hole_touching_the_outline_leaves_no_zero_width_trapezoid() {
        let loops = vec![pts(&[(0., 0.), (10., 0.), (10., 10.), (0., 10.)]), pts(&[(0., 0.), (5., 0.), (5., 5.), (0., 5.)])];
        let tz = trapezoids(&loops);
        assert_eq!(tz.len(), 2, "{tz:?}");
        assert!(tz.iter().all(|q| q[1].x - q[0].x > 0.0 || q[2].x - q[3].x > 0.0), "{tz:?}");
        assert_eq!(hatch_area(&loops), 75.0);
    }

    #[test]
    fn text_width_follows_the_preview_font() {
        // Ubuntu Light: 'W' is 0.921 em, 'i' 0.237 em, digits 0.564 em; em = 1.42 h
        assert!((text_width("W", 10.0) - 0.921 * 14.2).abs() < 1e-9);
        assert!((text_width("i", 10.0) - 0.237 * 14.2).abs() < 1e-9);
        assert!((text_width("12\n3", 1.0) - 2.0 * 0.564 * 1.42).abs() < 1e-9, "widest line");
        let t = Shape::Text { p: v2(0.0, 0.0), h: 10.0, rot: 0.0, s: "WIDE MEMO WWW".into() };
        let bb = t.bbox();
        assert!((bb.max.x - 123.5968).abs() < 1e-6, "{bb:?}");
        assert!((bb.max.y - 10.0).abs() < 1e-9);
    }

    /// The width table stays in step with the font the previews draw.
    #[cfg(feature = "png")]
    #[test]
    fn text_width_table_matches_the_drawn_font() {
        for c in ' '..='~' {
            let s = c.to_string();
            let drawn = crate::png::text_width(&s, (TEXT_EM * 1000.0) as f32) as f64;
            assert!((text_width(&s, 1000.0) - drawn).abs() < 2.0, "{c:?}: {} vs {drawn}", text_width(&s, 1000.0));
        }
    }

    #[test]
    fn mirrored_text_lands_on_the_mirror_image_of_its_box() {
        let t = Shape::Text { p: v2(5.0, 5.0), h: 5.0, rot: 0.0, s: "Mirror me".into() };
        let b = t.bbox();
        let m = t.transform(&Affine::mirror(v2(0.0, -1.0), v2(0.0, 1.0)));
        let mb = m.bbox();
        assert!((mb.min.x + b.max.x).abs() < 1e-9 && (mb.max.x + b.min.x).abs() < 1e-9, "{b:?} -> {mb:?}");
        assert!((mb.min.y - b.min.y).abs() < 1e-9 && (mb.max.y - b.max.y).abs() < 1e-9, "{b:?} -> {mb:?}");
        let Shape::Text { rot, .. } = m else { panic!() };
        assert_eq!(rot, 0.0, "stays readable");
        // about a horizontal line: y 5..10 goes to -10..-5, not -5..0
        let f = t.transform(&Affine::mirror(v2(-1.0, 0.0), v2(1.0, 0.0)));
        let fb = f.bbox();
        assert!((fb.min.y + 10.0).abs() < 1e-9 && (fb.max.y + 5.0).abs() < 1e-9, "{fb:?}");
        assert!((fb.min.x - b.min.x).abs() < 1e-9, "{fb:?}");
        // multi-line text, mirrored about a slanted line, keeps its box centre on the image
        let ml = Shape::Text { p: v2(3.0, 1.0), h: 2.0, rot: 30.0, s: "A\nBB\nCCC".into() };
        let mir = Affine::mirror(v2(0.0, 0.0), v2(1.0, 2.0));
        let c = |s: &Shape| {
            let k = s.text_corners().unwrap();
            (k[0] + k[2]) * 0.5
        };
        assert!((c(&ml.transform(&mir)) - mir.apply(c(&ml))).len() < 1e-9);
        // plain moves and rotations still carry the start point along
        let r = t.transform(&Affine::rotate_about(v2(0.0, 0.0), 90.0));
        let Shape::Text { p, rot, .. } = r else { panic!() };
        assert!((p - v2(-5.0, 5.0)).len() < 1e-9 && (rot - 90.0).abs() < 1e-9);
    }

    #[test]
    fn solid_draw_bbox_covers_cut_away_outlines() {
        let so = crate::solid::parse("box(0,0,0 100,60,20) - cyl(100,30,-10 20 40)", &|r| Err(format!("no {r}"))).unwrap();
        let s = Shape::Solid(Box::new(so));
        assert_eq!(s.bbox(), BBox::of(v2(0.0, 0.0), v2(100.0, 60.0)), "material extent");
        let d = s.draw_bbox();
        assert!(d.max.x >= 120.0 - 1e-9 && d.min.y <= 10.0 && d.max.y >= 60.0, "{d:?}");
        let l = Shape::Line { a: v2(0.0, 0.0), b: v2(1.0, 2.0) };
        assert_eq!(l.draw_bbox(), l.bbox());
    }
}
