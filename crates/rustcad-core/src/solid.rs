//! 3D solids. A solid is a small construction tree (box, cylinder, sphere,
//! extruded 2D profile, booleans, transforms) stored as a short expression
//! such as `box(0,0,0 100,60,10) - cyl(20,20,0 5 10)`. The expression is what
//! .rcad files and replies show; triangles are only made when a view or an
//! export needs them. Booleans work only where the operands' bounding boxes
//! overlap, cut that region into small cells and use a BSP tree per cell;
//! the final mesh is welded and free of T-junctions, so it is closed.

use crate::fmt;
use crate::geom::*;
use std::ops::{Add, Mul, Neg, Sub};

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct V3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

pub const fn v3(x: f64, y: f64, z: f64) -> V3 {
    V3 { x, y, z }
}

impl Add for V3 {
    type Output = V3;
    fn add(self, o: V3) -> V3 {
        v3(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}
impl Sub for V3 {
    type Output = V3;
    fn sub(self, o: V3) -> V3 {
        v3(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}
impl Mul<f64> for V3 {
    type Output = V3;
    fn mul(self, k: f64) -> V3 {
        v3(self.x * k, self.y * k, self.z * k)
    }
}
impl Neg for V3 {
    type Output = V3;
    fn neg(self) -> V3 {
        v3(-self.x, -self.y, -self.z)
    }
}

impl V3 {
    pub fn dot(self, o: V3) -> f64 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    pub fn cross(self, o: V3) -> V3 {
        v3(self.y * o.z - self.z * o.y, self.z * o.x - self.x * o.z, self.x * o.y - self.y * o.x)
    }
    pub fn len(self) -> f64 {
        self.dot(self).sqrt()
    }
    pub fn norm(self) -> V3 {
        let l = self.len();
        if l < 1e-300 {
            V3::default()
        } else {
            self * (1.0 / l)
        }
    }
    pub fn xy(self) -> V2 {
        v2(self.x, self.y)
    }
    pub fn lerp(self, o: V3, t: f64) -> V3 {
        self + (o - self) * t
    }
    fn finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite() && self.x.abs() < 1e15 && self.y.abs() < 1e15 && self.z.abs() < 1e15
    }
}

/// Axis-aligned 3D box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct B3 {
    pub min: V3,
    pub max: V3,
}

impl B3 {
    pub fn empty() -> B3 {
        B3 { min: v3(f64::INFINITY, f64::INFINITY, f64::INFINITY), max: v3(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY) }
    }
    pub fn add(&mut self, p: V3) {
        self.min = v3(self.min.x.min(p.x), self.min.y.min(p.y), self.min.z.min(p.z));
        self.max = v3(self.max.x.max(p.x), self.max.y.max(p.y), self.max.z.max(p.z));
    }
    pub fn union(&mut self, o: &B3) {
        if !o.is_empty() {
            self.add(o.min);
            self.add(o.max);
        }
    }
    pub fn is_empty(&self) -> bool {
        self.min.x > self.max.x
    }
    pub fn overlaps(&self, o: &B3) -> bool {
        !(o.min.x > self.max.x || o.max.x < self.min.x || o.min.y > self.max.y || o.max.y < self.min.y || o.min.z > self.max.z || o.max.z < self.min.z)
    }
    pub fn corners(&self) -> [V3; 8] {
        let (a, b) = (self.min, self.max);
        [v3(a.x, a.y, a.z), v3(b.x, a.y, a.z), v3(b.x, b.y, a.z), v3(a.x, b.y, a.z), v3(a.x, a.y, b.z), v3(b.x, a.y, b.z), v3(b.x, b.y, b.z), v3(a.x, b.y, b.z)]
    }
    pub fn size(&self) -> V3 {
        self.max - self.min
    }
    pub fn to_2d(&self) -> BBox {
        if self.is_empty() {
            BBox::empty()
        } else {
            BBox::of(self.min.xy(), self.max.xy())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Union,
    Sub,
    Inter,
}

impl Op {
    fn sym(self) -> char {
        match self {
            Op::Union => '+',
            Op::Sub => '-',
            Op::Inter => '&',
        }
    }
}

pub const CYL_N: u32 = 48;
pub const SPH_N: u32 = 32;
/// Deepest nesting (bracketed operands, transforms) a solid may have.
const MAX_DEPTH: usize = 400;
/// Most operands one chain `a - b - c ...` may have. Chains are walked
/// without recursion and evaluated as balanced trees, so they may be long.
pub const MAX_TERMS: usize = 10_000;
/// Booleans treat points closer than this times the model's size (its
/// largest side, at least 1; see `Solid::eps`) as lying on a plane.
const EPS_REL: f64 = 1e-10;
/// Vertices closer than this many times that weld in the final mesh: cuts
/// made by planes that only nearly pass through a vertex land a few eps
/// apart on neighbouring polygons.
const WELD: f64 = 10.0;
/// Largest coordinate a solid may reach.
const MAX_COORD: f64 = 1e9;
/// Smallest feature (box side, radius, height) relative to the model's size.
const MIN_FEATURE: f64 = 1e-8;

#[derive(Debug)]
pub enum Solid {
    /// Opposite corners.
    Box { a: V3, b: V3 },
    /// Base centre, radius, height along +z, facets (the first vertex at angle 0).
    Cyl { c: V3, r: f64, h: f64, n: u32 },
    /// Centre, radius, facets around (the first meridian at angle 0).
    Sph { c: V3, r: f64, n: u32 },
    /// Even-odd 2D profile (inner loops are holes) from z0 up by h.
    Ext { loops: Vec<Vec<V2>>, z0: f64, h: f64 },
    Bool { op: Op, a: Box<Solid>, b: Box<Solid> },
    /// Row-major 3x4 affine matrix applied to the child.
    Xf { m: [f64; 12], s: Box<Solid> },
}

// Clone, equality and drop walk a long chain `a - b - c ...` (a left-deep
// spine of booleans) in a loop: recursion only goes as deep as the nesting.
impl Clone for Solid {
    fn clone(&self) -> Solid {
        match self {
            Solid::Box { a, b } => Solid::Box { a: *a, b: *b },
            Solid::Cyl { c, r, h, n } => Solid::Cyl { c: *c, r: *r, h: *h, n: *n },
            Solid::Sph { c, r, n } => Solid::Sph { c: *c, r: *r, n: *n },
            Solid::Ext { loops, z0, h } => Solid::Ext { loops: loops.clone(), z0: *z0, h: *h },
            Solid::Bool { .. } => self.map_chain(Solid::clone),
            Solid::Xf { m, s } => Solid::Xf { m: *m, s: s.clone() },
        }
    }
}

impl PartialEq for Solid {
    fn eq(&self, o: &Solid) -> bool {
        match (self, o) {
            (Solid::Box { a, b }, Solid::Box { a: a2, b: b2 }) => a == a2 && b == b2,
            (Solid::Cyl { c, r, h, n }, Solid::Cyl { c: c2, r: r2, h: h2, n: n2 }) => c == c2 && r == r2 && h == h2 && n == n2,
            (Solid::Sph { c, r, n }, Solid::Sph { c: c2, r: r2, n: n2 }) => c == c2 && r == r2 && n == n2,
            (Solid::Ext { loops, z0, h }, Solid::Ext { loops: l2, z0: z2, h: h2 }) => loops == l2 && z0 == z2 && h == h2,
            (Solid::Bool { .. }, Solid::Bool { .. }) => {
                let ((f1, r1), (f2, r2)) = (self.spine(), o.spine());
                r1.len() == r2.len() && f1 == f2 && r1.iter().zip(&r2).all(|((p, x), (q, y))| p == q && x == y)
            }
            (Solid::Xf { m, s }, Solid::Xf { m: m2, s: s2 }) => m == m2 && s == s2,
            _ => false,
        }
    }
}

impl Drop for Solid {
    fn drop(&mut self) {
        // unhook the chain below this node one link at a time, so that each
        // link dropped has a leaf on its left and only recurses to its right
        let leaf = || Solid::Box { a: V3::default(), b: V3::default() };
        let Solid::Bool { a, .. } = self else { return };
        let mut next = std::mem::replace(&mut **a, leaf());
        while let Solid::Bool { a, .. } = &mut next {
            let below = std::mem::replace(&mut **a, leaf());
            next = below;
        }
    }
}

/// 3x4 matrix helpers (row-major, last column = translation).
fn m_apply(m: &[f64; 12], p: V3) -> V3 {
    v3(m[0] * p.x + m[1] * p.y + m[2] * p.z + m[3], m[4] * p.x + m[5] * p.y + m[6] * p.z + m[7], m[8] * p.x + m[9] * p.y + m[10] * p.z + m[11])
}
/// `o` after `m`.
fn m_then(m: &[f64; 12], o: &[f64; 12]) -> [f64; 12] {
    let mut r = [0.0; 12];
    for i in 0..3 {
        for j in 0..4 {
            let mut v = o[i * 4] * m[j] + o[i * 4 + 1] * m[4 + j] + o[i * 4 + 2] * m[8 + j];
            if j == 3 {
                v += o[i * 4 + 3];
            }
            r[i * 4 + j] = v;
        }
    }
    r
}
fn m_det(m: &[f64; 12]) -> f64 {
    m[0] * (m[5] * m[10] - m[6] * m[9]) - m[1] * (m[4] * m[10] - m[6] * m[8]) + m[2] * (m[4] * m[9] - m[5] * m[8])
}

/// Rotation about an axis ('x', 'y' or 'z') through point `p`.
pub fn m_rot(axis: char, deg: f64, p: V3) -> [f64; 12] {
    let (s, c) = deg.to_radians().sin_cos();
    let r = match axis {
        'x' => [1.0, 0.0, 0.0, 0.0, 0.0, c, -s, 0.0, 0.0, s, c, 0.0],
        'y' => [c, 0.0, s, 0.0, 0.0, 1.0, 0.0, 0.0, -s, 0.0, c, 0.0],
        _ => [c, -s, 0.0, 0.0, s, c, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
    };
    let t0 = [1.0, 0.0, 0.0, -p.x, 0.0, 1.0, 0.0, -p.y, 0.0, 0.0, 1.0, -p.z];
    let t1 = [1.0, 0.0, 0.0, p.x, 0.0, 1.0, 0.0, p.y, 0.0, 0.0, 1.0, p.z];
    m_then(&m_then(&t0, &r), &t1)
}

/// A 2D affine as a 3D matrix; z is scaled by `zs`.
fn m_from_2d(t: &Affine, zs: f64) -> [f64; 12] {
    [t.a, t.b, 0.0, t.tx, t.c, t.d, 0.0, t.ty, 0.0, 0.0, zs, 0.0]
}

/// Whether turning (or mirroring about a line at `th`/2) by `th` degrees
/// maps `n` facets that start at angle 0 onto themselves.
fn facets_kept(th: f64, n: u32) -> bool {
    let q = th * n as f64 / 360.0;
    (q - q.round()).abs() < 1e-9
}

/// `s` under `m`; a cylinder or sphere whose facets `m` maps onto
/// themselves (turned back, say) becomes a plain one again.
fn xf_of(m: [f64; 12], s: &Solid) -> Solid {
    let keep = || Solid::Xf { m, s: Box::new(s.clone()) };
    if m[2] != 0.0 || m[6] != 0.0 || m[8] != 0.0 || m[9] != 0.0 {
        return keep();
    }
    let t = Affine { a: m[0], b: m[1], c: m[4], d: m[5], tx: m[3], ty: m[7] };
    let Some((k, th, _)) = t.similarity() else { return keep() };
    if (m[10] - k).abs() > 1e-9 * k {
        return keep();
    }
    match s {
        Solid::Cyl { c, r, h, n } if facets_kept(th, *n) => {
            let p = t.apply(c.xy());
            Solid::Cyl { c: v3(p.x, p.y, c.z * m[10] + m[11]), r: r * k, h: h * m[10], n: *n }
        }
        Solid::Sph { c, r, n } if facets_kept(th, *n) => {
            let p = t.apply(c.xy());
            Solid::Sph { c: v3(p.x, p.y, c.z * m[10] + m[11]), r: r * k, n: *n }
        }
        _ => keep(),
    }
}

/// The least a 3x3 linear part stretches any direction (its smallest
/// singular value), as |det| over the norm of the adjugate: that norm is
/// the largest singular value of a well-scaled matrix, so this stays
/// accurate however thin the matrix squashes things.
fn m_min_stretch(m: &[f64; 12]) -> f64 {
    let a = |i: usize, j: usize| m[i * 4 + j];
    let mut c = [[0.0f64; 3]; 3];
    for (i, row) in c.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            let (i1, i2, j1, j2) = ((i + 1) % 3, (i + 2) % 3, (j + 1) % 3, (j + 2) % 3);
            *v = a(i1, j1) * a(i2, j2) - a(i1, j2) * a(i2, j1);
        }
    }
    let mut s = [[0.0f64; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            s[i][j] = (0..3).map(|k| c[k][i] * c[k][j]).sum();
        }
    }
    m_det(m).abs() / sym3_max_eig(&s).sqrt()
}

/// Largest eigenvalue of a symmetric 3x3 matrix (closed form).
fn sym3_max_eig(s: &[[f64; 3]; 3]) -> f64 {
    let p1 = s[0][1] * s[0][1] + s[0][2] * s[0][2] + s[1][2] * s[1][2];
    if p1 == 0.0 {
        return s[0][0].max(s[1][1]).max(s[2][2]);
    }
    let q = (s[0][0] + s[1][1] + s[2][2]) / 3.0;
    let p = (((s[0][0] - q).powi(2) + (s[1][1] - q).powi(2) + (s[2][2] - q).powi(2) + 2.0 * p1) / 6.0).sqrt();
    let b = |i: usize, j: usize| (s[i][j] - if i == j { q } else { 0.0 }) / p;
    let det = b(0, 0) * (b(1, 1) * b(2, 2) - b(1, 2) * b(2, 1)) - b(0, 1) * (b(1, 0) * b(2, 2) - b(1, 2) * b(2, 0)) + b(0, 2) * (b(1, 0) * b(2, 1) - b(1, 1) * b(2, 0));
    q + 2.0 * p * ((det / 2.0).clamp(-1.0, 1.0).acos() / 3.0).cos()
}

fn loops_valid(loops: &[Vec<V2>]) -> bool {
    let f = |p: &V2| p.x.is_finite() && p.y.is_finite() && p.x.abs() < 1e15 && p.y.abs() < 1e15;
    !loops.is_empty() && loops.iter().all(|l| l.len() >= 3 && l.iter().all(f)) && hatch_area(loops) > 1e-18
}

impl Solid {
    /// A chain `a op b op c ...` as its first operand (never a boolean) and
    /// the (op, operand) pairs after it in order, found without recursion.
    fn spine(&self) -> (&Solid, Vec<(Op, &Solid)>) {
        let mut rest = Vec::new();
        let mut cur = self;
        while let Solid::Bool { op, a, b } = cur {
            rest.push((*op, &**b));
            cur = a;
        }
        rest.reverse();
        (cur, rest)
    }

    /// The chain with `f` applied to each of its operands.
    fn map_chain(&self, f: impl Fn(&Solid) -> Solid) -> Solid {
        let (first, rest) = self.spine();
        rest.into_iter().fold(f(first), |a, (op, b)| Solid::Bool { op, a: Box::new(a), b: Box::new(f(b)) })
    }

    /// Finite, not too deep, inside +-1e9 and every feature at least 1e-8 of
    /// the model's size, measured after the transforms and over every part,
    /// subtracted and intersected tools included. (An intersection of parts
    /// that do not meet is valid but empty; commands report that themselves.
    /// A chain with too many operands to keep is valid too: that is
    /// `complexity_error`'s to report, so it is not called degenerate.)
    pub fn is_valid(&self) -> bool {
        if !self.valid_at(0, 0.0) {
            return false;
        }
        let bb = self.bounds(None, true);
        let far = bb_scale(&bb);
        let size = bb.size();
        let min = MIN_FEATURE * size.x.max(size.y).max(size.z).max(1.0).min(far);
        far < MAX_COORD && self.valid_at(0, min.max(WELD * 64.0 * f64::EPSILON * far))
    }

    /// Why the solid is too big a tree to keep, if it is: a chain with more
    /// than MAX_TERMS operands or nesting deeper than MAX_DEPTH.
    pub fn complexity_error(&self) -> Option<String> {
        let mut stack = vec![(self, 0usize)];
        while let Some((s, depth)) = stack.pop() {
            if depth > MAX_DEPTH {
                return Some(format!("nested more than {MAX_DEPTH} deep"));
            }
            match s {
                Solid::Bool { .. } => {
                    let (first, rest) = s.spine();
                    if rest.len() >= MAX_TERMS {
                        return Some(format!("{} terms in one chain, more than {MAX_TERMS}", rest.len() + 1));
                    }
                    stack.push((first, depth + 1));
                    stack.extend(rest.into_iter().map(|(_, b)| (b, depth + 1)));
                }
                Solid::Xf { s, .. } => stack.push((s, depth + 1)),
                _ => {}
            }
        }
        None
    }

    fn valid_at(&self, depth: usize, min: f64) -> bool {
        if depth > MAX_DEPTH {
            return false;
        }
        let len = |r: f64| r.is_finite() && r > 1e-12 && r > min && r < 1e15;
        match self {
            Solid::Box { a, b } => a.finite() && b.finite() && len((a.x - b.x).abs()) && len((a.y - b.y).abs()) && len((a.z - b.z).abs()),
            Solid::Cyl { c, r, h, n } => c.finite() && len(*r) && len(*h) && (3..=1024).contains(n),
            Solid::Sph { c, r, n } => c.finite() && len(*r) && (4..=512).contains(n),
            // The first pass checks the profile. Only the height depends on the
            // minimum feature size in the second pass.
            Solid::Ext { loops, z0, h } => z0.is_finite() && z0.abs() < 1e15 && len(*h) && (min > 0.0 || loops_valid(loops)),
            Solid::Bool { .. } => {
                let (first, rest) = self.spine();
                first.valid_at(depth + 1, min) && rest.iter().all(|(_, b)| b.valid_at(depth + 1, min))
            }
            Solid::Xf { m, s } => {
                if !m.iter().all(|v| v.is_finite() && v.abs() < 1e15) || m_det(m).abs() <= 1e-18 {
                    return false;
                }
                // the child's features end up at least this many times as long
                let k = m_min_stretch(m);
                k.is_finite() && k > 0.0 && s.valid_at(depth + 1, min / k)
            }
        }
    }

    pub fn bbox3(&self) -> B3 {
        self.bounds(None, false)
    }

    /// Bounding box after the matrix `m`, if any. Discs and balls bound
    /// exactly through the matrix rather than through their boxes, so a
    /// turned cylinder or sphere keeps a tight box. `all`: a subtracted or
    /// intersected operand counts in full.
    fn bounds(&self, m: Option<&[f64; 12]>, all: bool) -> B3 {
        let at = |p: V3| m.map_or(p, |m| m_apply(m, p));
        let mut bb = B3::empty();
        match self {
            Solid::Box { a, b } => {
                for p in (B3 { min: *a, max: *b }).corners() {
                    bb.add(at(p));
                }
            }
            Solid::Cyl { c, r, h, .. } => {
                // the end discs: half-widths along each axis after m
                let e = m.map_or(v3(*r, *r, 0.0), |m| v3(r * m[0].hypot(m[1]), r * m[4].hypot(m[5]), r * m[8].hypot(m[9])));
                for z in [c.z, c.z + h] {
                    let q = at(v3(c.x, c.y, z));
                    bb.add(q - e);
                    bb.add(q + e);
                }
            }
            Solid::Sph { c, r, .. } => {
                let row = |m: &[f64; 12], i: usize| (m[i] * m[i] + m[i + 1] * m[i + 1] + m[i + 2] * m[i + 2]).sqrt();
                let e = m.map_or(v3(*r, *r, *r), |m| v3(r * row(m, 0), r * row(m, 4), r * row(m, 8)));
                let q = at(*c);
                bb.add(q - e);
                bb.add(q + e);
            }
            Solid::Ext { loops, z0, h } => {
                for p in loops.iter().flatten() {
                    bb.add(at(v3(p.x, p.y, *z0)));
                    bb.add(at(v3(p.x, p.y, z0 + h)));
                }
            }
            Solid::Bool { .. } => {
                let (first, rest) = self.spine();
                bb = first.bounds(m, all);
                for (op, b) in rest {
                    match op {
                        Op::Sub if !all => {}
                        Op::Inter if !all => {
                            let o = b.bounds(m, all);
                            bb = if bb.overlaps(&o) {
                                B3 { min: v3(bb.min.x.max(o.min.x), bb.min.y.max(o.min.y), bb.min.z.max(o.min.z)), max: v3(bb.max.x.min(o.max.x), bb.max.y.min(o.max.y), bb.max.z.min(o.max.z)) }
                            } else {
                                B3::empty()
                            };
                        }
                        _ => bb.union(&b.bounds(m, all)),
                    }
                }
            }
            Solid::Xf { m: inner, s } => {
                let mm = m.map_or(*inner, |m| m_then(inner, m));
                bb = s.bounds(Some(&mm), all);
            }
        }
        bb
    }

    /// Top-view outlines for the 2D drawing: primitives' footprints, and for
    /// booleans the outlines of both parts (holes show as their circles).
    pub fn plan(&self) -> Vec<Shape> {
        match self {
            Solid::Box { a, b } => {
                let (p, q) = (a.xy(), b.xy());
                vec![Shape::Poly { pts: vec![p, v2(q.x, p.y), q, v2(p.x, q.y)], closed: true }]
            }
            Solid::Cyl { c, r, .. } | Solid::Sph { c, r, .. } => vec![Shape::Circle { c: c.xy(), r: *r }],
            Solid::Ext { loops, .. } => loops.iter().map(|l| Shape::Poly { pts: l.clone(), closed: true }).collect(),
            Solid::Bool { .. } => {
                let (first, rest) = self.spine();
                let mut v = first.plan();
                for (_, b) in rest {
                    v.extend(b.plan());
                }
                v
            }
            Solid::Xf { m, s } => {
                // keeps z vertical: the child's plan maps through the 2D part
                if m[2].abs() < 1e-12 && m[6].abs() < 1e-12 && m[8].abs() < 1e-12 && m[9].abs() < 1e-12 {
                    let t = Affine { a: m[0], b: m[1], c: m[4], d: m[5], tx: m[3], ty: m[7] };
                    s.plan().iter().map(|x| x.transform(&t)).collect()
                } else {
                    let bb = self.bbox3();
                    if bb.is_empty() {
                        return vec![];
                    }
                    vec![Shape::Poly { pts: bb.to_2d().corners().to_vec(), closed: true }]
                }
            }
        }
    }

    /// Apply a 2D affine to x,y; z scales by the transform's similarity scale.
    pub fn transform2(&self, t: &Affine) -> Solid {
        let sim = t.similarity();
        let zs = sim.map(|(s, _, _)| s).unwrap_or(1.0);
        let axis_aligned = t.b.abs() < 1e-15 && t.c.abs() < 1e-15;
        match self {
            Solid::Box { a, b } => {
                if axis_aligned {
                    let (p, q) = (t.apply(a.xy()), t.apply(b.xy()));
                    Solid::Box { a: v3(p.x, p.y, a.z * zs), b: v3(q.x, q.y, b.z * zs) }
                } else {
                    let (p, q) = (a.xy(), b.xy());
                    let l = vec![p, v2(q.x, p.y), q, v2(p.x, q.y)].into_iter().map(|v| t.apply(v)).collect();
                    let (z0, z1) = (a.z.min(b.z) * zs, a.z.max(b.z) * zs);
                    Solid::Ext { loops: vec![l], z0, h: z1 - z0 }
                }
            }
            // the facets turn and mirror with the solid: a cylinder or sphere
            // stays one only when that maps its facets onto themselves
            Solid::Cyl { c, r, h, n } => match sim {
                Some((s, th, _)) if facets_kept(th, *n) => {
                    let p = t.apply(c.xy());
                    Solid::Cyl { c: v3(p.x, p.y, c.z * s), r: r * s, h: h * s, n: *n }
                }
                Some((s, _, _)) => Solid::Xf { m: m_from_2d(t, s), s: Box::new(self.clone()) },
                None => {
                    let l = (0..*n).map(|k| t.apply(c.xy() + polar(*r, 360.0 * k as f64 / *n as f64))).collect();
                    Solid::Ext { loops: vec![l], z0: c.z, h: *h }
                }
            },
            Solid::Sph { c, r, n } => match sim {
                Some((s, th, _)) if facets_kept(th, *n) => {
                    let p = t.apply(c.xy());
                    Solid::Sph { c: v3(p.x, p.y, c.z * s), r: r * s, n: *n }
                }
                Some((s, _, _)) => Solid::Xf { m: m_from_2d(t, s), s: Box::new(self.clone()) },
                None => Solid::Xf { m: m_from_2d(t, 1.0), s: Box::new(self.clone()) },
            },
            Solid::Ext { loops, z0, h } => Solid::Ext { loops: loops.iter().map(|l| l.iter().map(|p| t.apply(*p)).collect()).collect(), z0: z0 * zs, h: h * zs },
            Solid::Bool { .. } => self.map_chain(|s| s.transform2(t)),
            Solid::Xf { m, s } => xf_of(m_then(m, &m_from_2d(t, zs)), s),
        }
    }

    pub fn move_z(&self, dz: f64) -> Solid {
        match self {
            Solid::Box { a, b } => Solid::Box { a: v3(a.x, a.y, a.z + dz), b: v3(b.x, b.y, b.z + dz) },
            Solid::Cyl { c, r, h, n } => Solid::Cyl { c: v3(c.x, c.y, c.z + dz), r: *r, h: *h, n: *n },
            Solid::Sph { c, r, n } => Solid::Sph { c: v3(c.x, c.y, c.z + dz), r: *r, n: *n },
            Solid::Ext { loops, z0, h } => Solid::Ext { loops: loops.clone(), z0: z0 + dz, h: *h },
            Solid::Bool { .. } => self.map_chain(|s| s.move_z(dz)),
            Solid::Xf { m, s } => {
                let mut m = *m;
                m[11] += dz;
                Solid::Xf { m, s: s.clone() }
            }
        }
    }

    /// Apply a general 3D matrix (3D rotations end up here).
    pub fn transform3(&self, m: &[f64; 12]) -> Solid {
        match self {
            Solid::Xf { m: inner, s } => Solid::Xf { m: m_then(inner, m), s: s.clone() },
            Solid::Bool { .. } => self.map_chain(|s| s.transform3(m)),
            _ => Solid::Xf { m: *m, s: Box::new(self.clone()) },
        }
    }

    // ------------------------------------------------------- text form

    /// Expression text; `dec` decimals (fmt::EXACT for files).
    pub fn expr(&self, dec: usize) -> String {
        let mut o = String::new();
        self.write(&mut o, dec, true);
        o
    }

    fn write(&self, o: &mut String, dec: usize, top: bool) {
        let n = |v: f64| fmt::num(v, dec);
        let p3 = |p: V3| format!("{},{},{}", n(p.x), n(p.y), n(p.z));
        match self {
            Solid::Box { a, b } => o.push_str(&format!("box({} {})", p3(*a), p3(*b))),
            Solid::Cyl { c, r, h, n: k } => {
                o.push_str(&format!("cyl({} {} {}", p3(*c), n(*r), n(*h)));
                if *k != CYL_N {
                    o.push_str(&format!(" {k}"));
                }
                o.push(')');
            }
            Solid::Sph { c, r, n: k } => {
                o.push_str(&format!("sph({} {}", p3(*c), n(*r)));
                if *k != SPH_N {
                    o.push_str(&format!(" {k}"));
                }
                o.push(')');
            }
            Solid::Ext { loops, z0, h } => {
                o.push_str(&format!("ext({} {}", n(*z0), n(*h)));
                for (k, l) in loops.iter().enumerate() {
                    if k > 0 {
                        o.push_str(" /");
                    }
                    for p in l {
                        o.push_str(&format!(" {}", fmt::pt(*p, dec)));
                    }
                }
                o.push(')');
            }
            Solid::Bool { .. } => {
                if !top {
                    o.push('(');
                }
                // left-associative: the chain needs no brackets, its operands may
                let (first, rest) = self.spine();
                first.write(o, dec, true);
                for (op, b) in rest {
                    o.push(' ');
                    o.push(op.sym());
                    o.push(' ');
                    b.write(o, dec, false);
                }
                if !top {
                    o.push(')');
                }
            }
            Solid::Xf { m, s } => {
                let wrap = matches!(**s, Solid::Bool { .. });
                if wrap {
                    o.push('(');
                }
                s.write(o, dec, true);
                if wrap {
                    o.push(')');
                }
                o.push_str(" | xf(");
                o.push_str(&m.iter().map(|v| n(*v)).collect::<Vec<_>>().join(" "));
                o.push(')');
            }
        }
    }

    // ------------------------------------------------------- measures

    /// Closed, outward-facing triangle mesh: vertices closer than the
    /// tolerance are welded and no vertex sits on another triangle's edge.
    /// The tolerance is relative to every part's size, tools included, as
    /// their faces' planes are only that exact.
    pub fn mesh(&self) -> Mesh {
        if let Ok(mut kept) = KEPT.lock() {
            if kept.as_ref().is_some_and(|(s, _)| s.same(self)) {
                return kept.take().map(|(_, m)| m).unwrap_or_else(|| self.make_mesh());
            }
        }
        self.make_mesh()
    }

    fn make_mesh(&self) -> Mesh {
        let eps = self.eps();
        Mesh { tris: triangulate(&self.polys(eps), self.weld(eps)) }
    }

    /// `f` of this solid's mesh. The mesh is then kept for the next
    /// [`Solid::mesh`] of this same solid, so a command that checks its
    /// result before storing it doesn't mesh it twice. Only one mesh is kept,
    /// until it is taken or [`forget_kept_mesh`] (at the end of each run).
    pub fn with_mesh<R>(&self, f: impl FnOnce(&Mesh) -> R) -> R {
        let m = self.mesh();
        let r = f(&m);
        if let Ok(mut kept) = KEPT.lock() {
            *kept = Some((self.clone(), m));
        }
        r
    }

    /// Equal down to the bits of every number (`==` takes 0 and -0 as one,
    /// but their meshes can differ in the sign of a zero).
    fn same(&self, o: &Solid) -> bool {
        let f = |a: f64, b: f64| a.to_bits() == b.to_bits();
        let p = |a: V3, b: V3| f(a.x, b.x) && f(a.y, b.y) && f(a.z, b.z);
        match (self, o) {
            (Solid::Box { a, b }, Solid::Box { a: a2, b: b2 }) => p(*a, *a2) && p(*b, *b2),
            (Solid::Cyl { c, r, h, n }, Solid::Cyl { c: c2, r: r2, h: h2, n: n2 }) => p(*c, *c2) && f(*r, *r2) && f(*h, *h2) && n == n2,
            (Solid::Sph { c, r, n }, Solid::Sph { c: c2, r: r2, n: n2 }) => p(*c, *c2) && f(*r, *r2) && n == n2,
            (Solid::Ext { loops, z0, h }, Solid::Ext { loops: l2, z0: z2, h: h2 }) => {
                f(*z0, *z2)
                    && f(*h, *h2)
                    && loops.len() == l2.len()
                    && loops.iter().zip(l2).all(|(a, b)| a.len() == b.len() && a.iter().zip(b).all(|(u, v)| f(u.x, v.x) && f(u.y, v.y)))
            }
            (Solid::Bool { .. }, Solid::Bool { .. }) => {
                let ((f1, r1), (f2, r2)) = (self.spine(), o.spine());
                r1.len() == r2.len() && f1.same(f2) && r1.iter().zip(&r2).all(|((p, x), (q, y))| p == q && x.same(y))
            }
            (Solid::Xf { m, s }, Solid::Xf { m: m2, s: s2 }) => m.iter().zip(m2).all(|(a, b)| f(*a, *b)) && s.same(s2),
            _ => false,
        }
    }

    /// How close vertices weld in the mesh. Faces of one primitive, turned
    /// or not, share exact corners and need only roundoff welding, unlike
    /// faces split by boolean planes; welding those by `WELD` eps would shut
    /// a narrow part of a long profile.
    fn weld(&self, eps: f64) -> f64 {
        if self.has_bool() {
            WELD * eps
        } else {
            64.0 * f64::EPSILON * bb_scale(&self.bbox3())
        }
    }

    fn has_bool(&self) -> bool {
        let mut s = self;
        while let Solid::Xf { s: inner, .. } = s {
            s = inner;
        }
        matches!(s, Solid::Bool { .. })
    }

    /// Tolerance of the booleans, from the model's box, tools included.
    fn eps(&self) -> f64 {
        let bb = self.bounds(None, true);
        if bb.is_empty() {
            return EPS_REL;
        }
        let s = bb.size();
        tolerance(s.x.max(s.y).max(s.z), bb_scale(&bb))
    }

    fn polys(&self, eps: f64) -> Vec<Pg> {
        match self {
            Solid::Box { a, b } => {
                let (l, h) = (v3(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z)), v3(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z)));
                let faces = [
                    [v3(l.x, l.y, l.z), v3(l.x, h.y, l.z), v3(h.x, h.y, l.z), v3(h.x, l.y, l.z)],
                    [v3(l.x, l.y, h.z), v3(h.x, l.y, h.z), v3(h.x, h.y, h.z), v3(l.x, h.y, h.z)],
                    [v3(l.x, l.y, l.z), v3(h.x, l.y, l.z), v3(h.x, l.y, h.z), v3(l.x, l.y, h.z)],
                    [v3(l.x, h.y, l.z), v3(l.x, h.y, h.z), v3(h.x, h.y, h.z), v3(h.x, h.y, l.z)],
                    [v3(l.x, l.y, l.z), v3(l.x, l.y, h.z), v3(l.x, h.y, h.z), v3(l.x, h.y, l.z)],
                    [v3(h.x, l.y, l.z), v3(h.x, h.y, l.z), v3(h.x, h.y, h.z), v3(h.x, l.y, h.z)],
                ];
                faces.iter().filter_map(|f| Pg::new(f.to_vec())).collect()
            }
            Solid::Cyl { c, r, h, n } => {
                let ring: Vec<V2> = (0..*n).map(|k| c.xy() + polar(*r, 360.0 * k as f64 / *n as f64)).collect();
                let (z0, z1) = (c.z, c.z + h);
                let mut out = Vec::new();
                out.extend(Pg::new(ring.iter().rev().map(|p| v3(p.x, p.y, z0)).collect()));
                out.extend(Pg::new(ring.iter().map(|p| v3(p.x, p.y, z1)).collect()));
                for k in 0..ring.len() {
                    let (p, q) = (ring[k], ring[(k + 1) % ring.len()]);
                    out.extend(Pg::new(vec![v3(p.x, p.y, z0), v3(q.x, q.y, z0), v3(q.x, q.y, z1), v3(p.x, p.y, z1)]));
                }
                out
            }
            Solid::Sph { c, r, n } => {
                let n = *n as usize;
                let m = (n / 2).max(2);
                // poles and the seam are exact so neighbouring facets share vertices
                let at = |i: usize, j: usize| {
                    if i == 0 || i == m {
                        return *c + v3(0.0, 0.0, if i == 0 { *r } else { -*r });
                    }
                    let th = std::f64::consts::PI * i as f64 / m as f64;
                    let ph = std::f64::consts::TAU * (j % n) as f64 / n as f64;
                    *c + v3(th.sin() * ph.cos(), th.sin() * ph.sin(), th.cos()) * *r
                };
                let mut out = Vec::new();
                for i in 0..m {
                    for j in 0..n {
                        let mut v = vec![at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                        if i == 0 {
                            v.remove(0);
                        } else if i == m - 1 {
                            v.remove(1);
                        }
                        out.extend(Pg::new(v));
                    }
                }
                out
            }
            Solid::Ext { loops, z0, h } => ext_polys(loops, *z0, *h),
            Solid::Bool { .. } => {
                // a chain is worked one run of an operator at a time, each run
                // as a balanced tree: `a - b - c - d` is `a - ((b + c) + d)`
                // and `a + b + c + d` is `(a + b) + (c + d)`, so each polygon
                // is cut and classified about log n times rather than n times
                let (first, rest) = self.spine();
                let mut acc = first.polys(eps);
                let mut i = 0;
                while i < rest.len() {
                    let op = rest[i].0;
                    let j = i + rest[i..].iter().take_while(|(o, _)| *o == op).count();
                    let parts: Vec<Vec<Pg>> = rest[i..j].iter().map(|(_, b)| b.polys(eps)).collect();
                    acc = match op {
                        Op::Sub => csg(Op::Sub, acc, balanced(Op::Union, parts, eps), eps),
                        _ => balanced(op, std::iter::once(acc).chain(parts).collect(), eps),
                    };
                    i = j;
                }
                acc
            }
            Solid::Xf { m, s } => {
                let flip = m_det(m) < 0.0;
                s.polys(eps)
                    .into_iter()
                    .filter_map(|p| {
                        let mut v: Vec<V3> = p.v.iter().map(|q| m_apply(m, *q)).collect();
                        if flip {
                            v.reverse();
                        }
                        Pg::new(v)
                    })
                    .collect()
            }
        }
    }
}

fn bb_scale(bb: &B3) -> f64 {
    [bb.min.x, bb.min.y, bb.min.z, bb.max.x, bb.max.y, bb.max.z].iter().fold(1.0f64, |m, v| m.max(v.abs()))
}

/// EPS_REL of a model's size (its largest side, at least 1), but no finer
/// than the spacing of f64 values at its largest coordinate `far` allows
/// (64 times the rounding of a number that big) and no coarser than EPS_REL
/// of `far`. So a part far from the origin is cut and joined as finely as
/// the same part at the origin, as far as the numbers carry.
fn tolerance(size: f64, far: f64) -> f64 {
    let far = far.max(1.0);
    (EPS_REL * size.max(1.0).min(far)).max(64.0 * f64::EPSILON * far)
}

/// Closed even-odd profile extruded from z0 by h, as outward-facing polygons.
fn ext_polys(loops: &[Vec<V2>], z0: f64, h: f64) -> Vec<Pg> {
    let z1 = z0 + h;
    let (caps, walls) = profile(loops);
    let mut out = Vec::new();
    for t in caps {
        let mut q: Vec<V2> = Vec::with_capacity(4);
        for p in t {
            if q.last() != Some(&p) {
                q.push(p);
            }
        }
        while q.len() > 1 && q[0] == q[q.len() - 1] {
            q.pop();
        }
        if q.len() < 3 {
            continue;
        }
        out.extend(Pg::new(q.iter().map(|p| v3(p.x, p.y, z1)).collect()));
        out.extend(Pg::new(q.iter().rev().map(|p| v3(p.x, p.y, z0)).collect()));
    }
    for (p, q) in walls {
        out.extend(Pg::new(vec![v3(p.x, p.y, z0), v3(q.x, q.y, z0), v3(q.x, q.y, z1), v3(p.x, p.y, z1)]));
    }
    out
}

/// The even-odd region of `loops` as horizontal trapezoids
/// `[bottom-left, bottom-right, top-right, top-left]` plus its boundary
/// edges, each directed with the region on its left. Loops may cross or
/// overlap: edges are cut where they meet, and edges that coincide an even
/// number of times cancel.
fn profile(loops: &[Vec<V2>]) -> (Vec<[V2; 4]>, Vec<(V2, V2)>) {
    let mut segs = profile_segs(loops);
    // heights a hair apart become one, so every band has real height and an
    // edge rising by a rounding error counts as horizontal
    let snap_tol = 0.1 * profile_tol(&segs);
    let mut ys: Vec<f64> = segs.iter().flat_map(|(a, b)| [a.y, b.y]).collect();
    ys.sort_by(f64::total_cmp);
    ys.dedup();
    let mut snap: Vec<f64> = Vec::with_capacity(ys.len());
    for (i, &y) in ys.iter().enumerate() {
        let start = if i == 0 { y } else { snap[i - 1] };
        snap.push(if y - start <= snap_tol { start } else { y });
    }
    let snapped = |y: f64| snap[ys.partition_point(|v| *v < y)];
    for s in &mut segs {
        s.0.y = snapped(s.0.y);
        s.1.y = snapped(s.1.y);
    }
    segs.retain(|(a, b)| a != b);
    let mut ys = snap;
    ys.dedup();
    // non-horizontal edges bottom-up, horizontal ones left to right
    let mut es: Vec<(V2, V2)> = segs.iter().filter(|(a, b)| a.y != b.y).map(|&(a, b)| if a.y < b.y { (a, b) } else { (b, a) }).collect();
    es.sort_by(|p, q| p.0.y.total_cmp(&q.0.y));
    let mut hz: Vec<(V2, V2)> = segs.iter().filter(|(a, b)| a.y == b.y).map(|&(a, b)| if a.x < b.x { (a, b) } else { (b, a) }).collect();
    hz.sort_by(|p, q| p.0.y.total_cmp(&q.0.y));
    // exact at the ends so caps and walls share their corners
    let x_at = |(a, b): (V2, V2), y: f64| {
        if y == a.y {
            a.x
        } else if y == b.y {
            b.x
        } else {
            a.x + (b.x - a.x) * (y - a.y) / (b.y - a.y)
        }
    };
    let (mut caps, mut walls) = (Vec::new(), Vec::new());
    // per edge: 1 = region to its right (+x), 2 = to its left
    let mut side = vec![0u8; es.len()];
    let (mut up, mut down) = (vec![false; hz.len()], vec![false; hz.len()]);
    let (mut act, mut row, mut next): (Vec<usize>, Vec<(f64, usize)>, usize) = (Vec::new(), Vec::new(), 0);
    for w in ys.windows(2) {
        let (y0, y1) = (w[0], w[1]);
        let ym = 0.5 * (y0 + y1);
        act.retain(|&i| es[i].1.y > ym);
        while next < es.len() && es[next].0.y <= y0 {
            if es[next].1.y > ym {
                act.push(next);
            }
            next += 1;
        }
        row.clear();
        row.extend(act.iter().map(|&i| (x_at(es[i], ym), i)));
        row.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (k, &(_, i)) in row.iter().enumerate() {
            if side[i] == 0 {
                side[i] = if k % 2 == 0 { 1 } else { 2 };
            }
        }
        for [(_, l), (_, r)] in row.as_chunks::<2>().0 {
            let (l, r) = (es[*l], es[*r]);
            caps.push([v2(x_at(l, y0), y0), v2(x_at(r, y0), y0), v2(x_at(r, y1), y1), v2(x_at(l, y1), y1)]);
        }
        // horizontal edges on this band's bottom have it above them, those on its top below
        let filled = |y: f64, x: f64| row.partition_point(|&(_, i)| x_at(es[i], y) < x) % 2 == 1;
        let (a, b) = (hz.partition_point(|s| s.0.y < y0), hz.partition_point(|s| s.0.y <= y0));
        for k in a..b {
            up[k] = filled(y0, 0.5 * (hz[k].0.x + hz[k].1.x));
        }
        let (a, b) = (hz.partition_point(|s| s.0.y < y1), hz.partition_point(|s| s.0.y <= y1));
        for k in a..b {
            down[k] = filled(y1, 0.5 * (hz[k].0.x + hz[k].1.x));
        }
    }
    for (i, &(a, b)) in es.iter().enumerate() {
        match side[i] {
            1 => walls.push((b, a)),
            2 => walls.push((a, b)),
            _ => {}
        }
    }
    for (k, &(a, b)) in hz.iter().enumerate() {
        if up[k] && !down[k] {
            walls.push((a, b));
        } else if down[k] && !up[k] {
            walls.push((b, a));
        }
    }
    (caps, walls)
}

/// Points of a profile closer than this count as one (see `tolerance`).
fn profile_tol(segs: &[(V2, V2)]) -> f64 {
    let (mut lo, mut hi) = (v2(f64::INFINITY, f64::INFINITY), v2(f64::NEG_INFINITY, f64::NEG_INFINITY));
    for p in segs.iter().flat_map(|(a, b)| [a, b]) {
        lo = v2(lo.x.min(p.x), lo.y.min(p.y));
        hi = v2(hi.x.max(p.x), hi.y.max(p.y));
    }
    if segs.is_empty() {
        return EPS_REL;
    }
    let far = [lo.x, lo.y, hi.x, hi.y].iter().fold(1.0f64, |m, v| m.max(v.abs()));
    tolerance((hi.x - lo.x).max(hi.y - lo.y), far)
}

/// All loop edges, cut at every point where two of them cross or touch;
/// pieces that occur an even number of times are dropped.
fn profile_segs(loops: &[Vec<V2>]) -> Vec<(V2, V2)> {
    let segs: Vec<(V2, V2)> = loops.iter().flat_map(|l| poly_segs(l, true)).collect();
    let tol = profile_tol(&segs);
    let n = segs.len();
    let minx = |i: usize| segs[i].0.x.min(segs[i].1.x);
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|i, j| minx(*i).total_cmp(&minx(*j)));
    // parameter along the edge and the point
    let mut cuts: Vec<Vec<(f64, V2)>> = vec![Vec::new(); n];
    let on = |p: V2, (a, b): (V2, V2)| -> Option<f64> {
        let r = b - a;
        let t = (p - a).dot(r) / r.dot(r);
        (t > 0.0 && t < 1.0 && (a + r * t).dist(p) <= tol && p.dist(a) > tol && p.dist(b) > tol).then_some(t)
    };
    for (oi, &i) in order.iter().enumerate() {
        let (a, b) = segs[i];
        let maxx = a.x.max(b.x) + tol;
        let (ylo, yhi) = (a.y.min(b.y) - tol, a.y.max(b.y) + tol);
        for &j in &order[oi + 1..] {
            if minx(j) > maxx {
                break;
            }
            let (c, d) = segs[j];
            if c.y.max(d.y) < ylo || c.y.min(d.y) > yhi {
                continue;
            }
            // an end of one lying on the other (touching or overlapping)
            let mut touch = false;
            for p in [c, d] {
                if let Some(t) = on(p, (a, b)) {
                    cuts[i].push((t, p));
                    touch = true;
                }
            }
            for p in [a, b] {
                if let Some(t) = on(p, (c, d)) {
                    cuts[j].push((t, p));
                    touch = true;
                }
            }
            if touch {
                continue;
            }
            let (r, s) = (b - a, d - c);
            let den = r.cross(s);
            if den.abs() <= 1e-12 * r.len() * s.len() {
                continue;
            }
            let (t, u) = ((c - a).cross(s) / den, (c - a).cross(r) / den);
            if t > 0.0 && t < 1.0 && u > 0.0 && u < 1.0 {
                let x = a + r * t;
                if [a, b, c, d].iter().all(|p| p.dist(x) > tol) {
                    cuts[i].push((t, x));
                    cuts[j].push((u, x));
                }
            }
        }
    }
    let key = |p: V2, q: V2| {
        let (p, q) = if (p.x, p.y) <= (q.x, q.y) { (p, q) } else { (q, p) };
        [(p.x + 0.0).to_bits(), (p.y + 0.0).to_bits(), (q.x + 0.0).to_bits(), (q.y + 0.0).to_bits()]
    };
    let mut seen: std::collections::HashMap<[u64; 4], usize> = std::collections::HashMap::new();
    let mut pieces: Vec<(V2, V2, u32)> = Vec::new();
    let mut add = |p: V2, q: V2| match seen.entry(key(p, q)) {
        std::collections::hash_map::Entry::Occupied(e) => pieces[*e.get()].2 += 1,
        std::collections::hash_map::Entry::Vacant(e) => {
            e.insert(pieces.len());
            pieces.push((p, q, 1));
        }
    };
    for (i, c) in cuts.iter_mut().enumerate() {
        let (a, b) = segs[i];
        c.sort_by(|x, y| x.0.total_cmp(&y.0));
        let mut prev = a;
        for &(_, p) in c.iter() {
            if p.dist(prev) > tol && p.dist(b) > tol {
                add(prev, p);
                prev = p;
            }
        }
        add(prev, b);
    }
    pieces.into_iter().filter(|p| p.2 % 2 == 1).map(|p| (p.0, p.1)).collect()
}

// ------------------------------------------------------------- triangles

/// The mesh [`Solid::with_mesh`] made last, with the solid it is of.
static KEPT: std::sync::Mutex<Option<(Solid, Mesh)>> = std::sync::Mutex::new(None);

#[cfg(test)]
pub(crate) fn kept_mesh_is_of(s: &Solid) -> bool {
    KEPT.lock().is_ok_and(|kept| kept.as_ref().is_some_and(|(k, _)| k.same(s)))
}

/// Drop the mesh [`Solid::with_mesh`] kept, if any.
pub fn forget_kept_mesh() {
    let old = KEPT.lock().ok().and_then(|mut kept| kept.take());
    drop(old);
}

pub struct Mesh {
    pub tris: Vec<[V3; 3]>,
}

impl Mesh {
    /// Integrate flux along the shortest box axis. Its small lever arm avoids
    /// subtracting large tetrahedron volumes for a long, thin extrusion.
    pub fn volume(&self) -> f64 {
        let bb = self.bbox();
        if bb.is_empty() {
            return 0.0;
        }
        let s = bb.size();
        let height: fn(V3) -> f64 = if s.z <= s.x && s.z <= s.y { |p| p.z } else if s.x <= s.y { |p| p.x } else { |p| p.y };
        let base = height(bb.min);
        self.tris.iter().map(|&[a, b, c]| {
            let sum = (height(a) - base) + (height(b) - base) + (height(c) - base);
            sum * height((b - a).cross(c - a))
        }).sum::<f64>() / 6.0
    }
    pub fn area(&self) -> f64 {
        self.tris.iter().map(|t| (t[1] - t[0]).cross(t[2] - t[0]).len()).sum::<f64>() / 2.0
    }
    pub fn bbox(&self) -> B3 {
        let mut bb = B3::empty();
        for t in &self.tris {
            for p in t {
                bb.add(*p);
            }
        }
        bb
    }
}

/// Binary STL of several meshes.
pub fn to_stl(meshes: &[Mesh]) -> Vec<u8> {
    let n: usize = meshes.iter().map(|m| m.tris.len()).sum();
    let mut o = Vec::with_capacity(84 + 50 * n);
    let mut head = b"RustCAD binary STL".to_vec();
    head.resize(80, b' ');
    o.extend(head);
    o.extend((n as u32).to_le_bytes());
    for t in meshes.iter().flat_map(|m| &m.tris) {
        let nrm = (t[1] - t[0]).cross(t[2] - t[0]).norm();
        for v in [nrm, t[0], t[1], t[2]] {
            for c in [v.x, v.y, v.z] {
                o.extend((c as f32).to_le_bytes());
            }
        }
        o.extend([0u8, 0]);
    }
    o
}

/// Wavefront OBJ with shared vertices, one object per (name, mesh).
/// Coordinates keep decimals down to 1e-12 of the largest one (at least 1):
/// well under the kernel's weld distance (1e-9 of that), so vertices the
/// mesh keeps apart stay apart, however small the model.
pub fn to_obj(parts: &[(String, Mesh)]) -> String {
    let mut o = String::from("# RustCAD OBJ\n");
    let mut bb = B3::empty();
    for (_, m) in parts {
        bb.union(&m.bbox());
    }
    let scale = if bb.is_empty() { 1.0 } else { bb_scale(&bb) };
    let dec = (12.0 - scale.log10().floor()).clamp(0.0, 12.0) as usize;
    let mut base = 1usize;
    for (name, m) in parts {
        // one token: OBJ readers split the line on whitespace
        let name: String = name.chars().map(|c| if c.is_whitespace() || c.is_control() { '_' } else { c }).collect();
        o.push_str(&format!("o {}\n", if name.is_empty() { "solid" } else { &name }));
        let mut idx: std::collections::HashMap<[u64; 3], usize> = std::collections::HashMap::new();
        let mut verts: Vec<V3> = Vec::new();
        let mut faces = String::new();
        for t in &m.tris {
            let mut f = [0usize; 3];
            for (k, p) in t.iter().enumerate() {
                let key = [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()];
                f[k] = *idx.entry(key).or_insert_with(|| {
                    verts.push(*p);
                    verts.len() - 1
                }) + base;
            }
            faces.push_str(&format!("f {} {} {}\n", f[0], f[1], f[2]));
        }
        for v in &verts {
            o.push_str(&format!("v {} {} {}\n", fmt::num(v.x, dec), fmt::num(v.y, dec), fmt::num(v.z, dec)));
        }
        o.push_str(&faces);
        base += verts.len();
    }
    o
}

// ------------------------------------------------------------- parsing

/// Parse an expression. `resolve` turns `#3` / `#name` into an existing solid.
pub fn parse(src: &str, resolve: &dyn Fn(&str) -> Result<Solid, String>) -> Result<Solid, String> {
    let mut p = Parser { s: src.as_bytes(), src, i: 0, depth: 0, resolve };
    let s = p.expr()?;
    p.ws();
    if p.i < p.s.len() {
        return Err(format!("unexpected '{}' in solid expression", &src[p.i..]));
    }
    if !s.is_valid() {
        return Err("solid is degenerate or out of range".into());
    }
    Ok(s)
}

struct Parser<'a> {
    s: &'a [u8],
    src: &'a str,
    i: usize,
    depth: usize,
    resolve: &'a dyn Fn(&str) -> Result<Solid, String>,
}

fn pt3(t: &str) -> Result<V3, String> {
    let p: Vec<&str> = t.split(',').collect();
    match p.as_slice() {
        [x, y, z] => Ok(v3(crate::cmd::num(x)?, crate::cmd::num(y)?, crate::cmd::num(z)?)),
        [x, y] => Ok(v3(crate::cmd::num(x)?, crate::cmd::num(y)?, 0.0)),
        _ => Err(format!("bad 3D point '{t}' (x,y,z)")),
    }
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn expr(&mut self) -> Result<Solid, String> {
        self.depth += 1;
        if self.depth > 64 {
            return Err("solid expression nested too deeply".into());
        }
        let mut l = self.unary()?;
        let mut terms = 1;
        loop {
            self.ws();
            let op = match self.s.get(self.i) {
                Some(b'+') => Op::Union,
                Some(b'-') => Op::Sub,
                Some(b'&') => Op::Inter,
                _ => break,
            };
            self.i += 1;
            terms += 1;
            if terms > MAX_TERMS {
                return Err(format!("too many terms in one solid (more than {MAX_TERMS})"));
            }
            let r = self.unary()?;
            l = Solid::Bool { op, a: Box::new(l), b: Box::new(r) };
        }
        self.depth -= 1;
        Ok(l)
    }
    fn unary(&mut self) -> Result<Solid, String> {
        let mut s = self.prim()?;
        loop {
            self.ws();
            if self.s.get(self.i) != Some(&b'|') {
                return Ok(s);
            }
            self.i += 1;
            self.ws();
            let (name, args) = self.call()?;
            s = apply_xf(s, &name, &args)?;
        }
    }
    fn prim(&mut self) -> Result<Solid, String> {
        self.ws();
        match self.s.get(self.i) {
            None => Err("solid expression ended early".into()),
            Some(b'(') => {
                self.i += 1;
                let s = self.expr()?;
                self.ws();
                if self.s.get(self.i) != Some(&b')') {
                    return Err("missing ')' in solid expression".into());
                }
                self.i += 1;
                Ok(s)
            }
            Some(b'#') => {
                let st = self.i;
                self.i += 1;
                while self.i < self.s.len() && (self.s[self.i].is_ascii_alphanumeric() || self.s[self.i] >= 0x80 || matches!(self.s[self.i], b'_' | b'.' | b'$' | b'@')) {
                    self.i += 1;
                }
                (self.resolve)(&self.src[st..self.i])
            }
            Some(_) => {
                let (name, args) = self.call()?;
                prim_from(&name, &args)
            }
        }
    }
    /// `name(arg arg ...)`; arguments split on whitespace.
    fn call(&mut self) -> Result<(String, Vec<String>), String> {
        let st = self.i;
        while self.i < self.s.len() && self.s[self.i].is_ascii_alphabetic() {
            self.i += 1;
        }
        let name = self.src[st..self.i].to_ascii_lowercase();
        if name.is_empty() {
            return Err(format!("expected box( cyl( sph( ext( or #id, got '{}'", &self.src[st..]));
        }
        self.ws();
        if self.s.get(self.i) != Some(&b'(') {
            return Err(format!("expected '(' after {name}"));
        }
        self.i += 1;
        let a0 = self.i;
        let mut depth = 1;
        while self.i < self.s.len() {
            match self.s[self.i] {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            self.i += 1;
        }
        if depth != 0 {
            return Err(format!("missing ')' after {name}("));
        }
        let args = self.src[a0..self.i].split_whitespace().map(str::to_string).collect();
        self.i += 1;
        Ok((name, args))
    }
}

fn nums(args: &[String], from: usize) -> Result<Vec<f64>, String> {
    args[from..].iter().map(|a| crate::cmd::num(a)).collect()
}

fn prim_from(name: &str, a: &[String]) -> Result<Solid, String> {
    let need = |n: usize, usage: &str| if a.len() < n { Err(format!("usage: {usage}")) } else { Ok(()) };
    match name {
        "box" => {
            need(2, "box(x,y,z x,y,z)")?;
            Ok(Solid::Box { a: pt3(&a[0])?, b: pt3(&a[1])? })
        }
        "cyl" => {
            need(3, "cyl(x,y,z r h [facets])")?;
            let c = pt3(&a[0])?;
            let v = nums(a, 1)?;
            let (r, h) = (v[0], v[1]);
            let n = v.get(2).copied().unwrap_or(CYL_N as f64);
            if !(3.0..=1024.0).contains(&n) {
                return Err("cylinder facets must be 3..1024".into());
            }
            // a negative height grows downward
            let (c, h) = if h < 0.0 { (v3(c.x, c.y, c.z + h), -h) } else { (c, h) };
            Ok(Solid::Cyl { c, r, h, n: n as u32 })
        }
        "sph" => {
            need(2, "sph(x,y,z r [facets])")?;
            let v = nums(a, 1)?;
            let n = v.get(1).copied().unwrap_or(SPH_N as f64);
            if !(4.0..=512.0).contains(&n) {
                return Err("sphere facets must be 4..512".into());
            }
            Ok(Solid::Sph { c: pt3(&a[0])?, r: v[0], n: n as u32 })
        }
        "ext" => {
            need(5, "ext(z0 h x,y x,y x,y [/ x,y ..])")?;
            let (z0, h) = (crate::cmd::num(&a[0])?, crate::cmd::num(&a[1])?);
            let (z0, h) = if h < 0.0 { (z0 + h, -h) } else { (z0, h) };
            let mut loops: Vec<Vec<V2>> = vec![vec![]];
            for t in &a[2..] {
                if t == "/" {
                    loops.push(vec![]);
                } else {
                    let p = pt3(t)?;
                    loops.last_mut().unwrap().push(p.xy());
                }
            }
            if loops.iter().any(|l| l.len() < 3) {
                return Err("each ext loop needs 3+ points".into());
            }
            Ok(Solid::Ext { loops, z0, h })
        }
        _ => Err(format!("unknown solid '{name}' (box cyl sph ext)")),
    }
}

fn apply_xf(s: Solid, name: &str, a: &[String]) -> Result<Solid, String> {
    let deg = |i: usize| -> Result<f64, String> { a.get(i).map(|t| crate::cmd::num(t)).transpose()?.ok_or_else(|| format!("usage: {name}(deg [x,y,z])")) };
    let piv = |i: usize| -> Result<V3, String> { a.get(i).map(|t| pt3(t)).transpose().map(|p| p.unwrap_or_default()) };
    Ok(match name {
        "mv" => {
            let v = pt3(a.first().ok_or("usage: mv(dx,dy,dz)")?)?;
            s.transform2(&Affine::translate(v.xy())).move_z(v.z)
        }
        "rz" => {
            let p = piv(1)?;
            s.transform2(&Affine::rotate_about(p.xy(), deg(0)?))
        }
        "rx" | "ry" => s.transform3(&m_rot(name.as_bytes()[1] as char, deg(0)?, piv(1)?)),
        "sc" => {
            let f = deg(0)?;
            if f <= 0.0 {
                return Err("scale must be > 0".into());
            }
            let p = piv(1)?;
            s.move_z(-p.z).transform2(&Affine::scale_about(p.xy(), f)).move_z(p.z)
        }
        "xf" => {
            let v = nums(a, 0)?;
            let m: [f64; 12] = v.try_into().map_err(|_| "xf needs 12 numbers".to_string())?;
            s.transform3(&m)
        }
        _ => return Err(format!("unknown transform '{name}' (mv rx ry rz sc xf)")),
    })
}

// ------------------------------------------------------------- BSP CSG

#[derive(Clone, Copy, Debug)]
struct Pl {
    n: V3,
    w: f64,
}

impl Pl {
    fn flip(self) -> Pl {
        Pl { n: -self.n, w: -self.w }
    }
}

/// Convex planar polygon and its plane.
#[derive(Clone, Debug)]
struct Pg {
    v: Vec<V3>,
    pl: Pl,
    /// The polygon of a boolean's operands it was cut from (NO_SRC: not
    /// followed) and its share of that polygon: a cut halves the share, so
    /// the shares that come out add up to WHOLE only if no part was lost.
    src: u32,
    share: u128,
}

const NO_SRC: u32 = u32::MAX;
const WHOLE: u128 = 1 << 127;

impl Pg {
    /// Polygon with its plane from Newell's method; None if degenerate.
    /// Taken about the first point, so a polygon far from the origin gets
    /// as exact a normal as the same polygon near it.
    fn new(v: Vec<V3>) -> Option<Pg> {
        if v.len() < 3 {
            return None;
        }
        let o = v[0];
        let mut n = V3::default();
        for i in 0..v.len() {
            let (a, b) = (v[i] - o, v[(i + 1) % v.len()] - o);
            n = n + v3((a.y - b.y) * (a.z + b.z), (a.z - b.z) * (a.x + b.x), (a.x - b.x) * (a.y + b.y));
        }
        if n.len() < 1e-24 {
            return None;
        }
        let n = n.norm();
        let w = n.dot(v[0]);
        Some(Pg { v, pl: Pl { n, w }, src: NO_SRC, share: 0 })
    }
    fn flip(&mut self) {
        self.v.reverse();
        self.pl = self.pl.flip();
    }
    fn bbox(&self) -> B3 {
        let mut b = B3::empty();
        for p in &self.v {
            b.add(*p);
        }
        b
    }
}

/// What `split` does with a polygon lying in the plane.
#[derive(Clone, Copy, PartialEq)]
enum Co {
    /// discard it (building a tree: it is part of this node)
    Drop,
    /// front if it faces the same way as the plane, else back
    Facing,
    /// back
    Back,
}

/// Point ordering used to cut a shared edge the same way from both sides.
fn lex_lt(a: V3, b: V3) -> bool {
    (a.x, a.y, a.z) < (b.x, b.y, b.z)
}

/// Sort `p` into front / back of `pl`, cutting it if it spans the plane.
fn split(pl: &Pl, p: Pg, eps: f64, co: Co, f: &mut Vec<Pg>, b: &mut Vec<Pg>) {
    const FR: u8 = 1;
    const BK: u8 = 2;
    let side = |v: V3| {
        let t = pl.n.dot(v) - pl.w;
        if t < -eps {
            BK
        } else if t > eps {
            FR
        } else {
            0
        }
    };
    let ty = p.v.iter().fold(0u8, |acc, v| acc | side(*v));
    match ty {
        0 => {
            // within eps of the plane everywhere: really in it only if the
            // normals agree too; a small piece of a facet tilted against it
            // goes by the side it actually leans to
            let dot = pl.n.dot(p.pl.n);
            let lean = p.v.iter().map(|v| pl.n.dot(*v) - pl.w).fold(0.0f64, |m, t| if t.abs() > m.abs() { t } else { m });
            let front = if dot.abs() > 1.0 - 1e-10 || lean == 0.0 { None } else { Some(lean > 0.0) };
            match (co, front) {
                (Co::Back, _) => b.push(p),
                (_, Some(true)) => f.push(p),
                (_, Some(false)) => b.push(p),
                (Co::Drop, None) => {}
                (Co::Facing, None) => {
                    if dot > 0.0 {
                        f.push(p)
                    } else {
                        b.push(p)
                    }
                }
            }
        }
        FR => f.push(p),
        BK => b.push(p),
        _ => {
            let n = p.v.len();
            let (mut fv, mut bv) = (Vec::with_capacity(n + 1), Vec::with_capacity(n + 1));
            let mut ti = side(p.v[0]);
            for i in 0..n {
                let (vi, vj) = (p.v[i], p.v[(i + 1) % n]);
                let tj = side(vj);
                if ti != BK {
                    fv.push(vi);
                }
                if ti != FR {
                    bv.push(vi);
                }
                if ti | tj == FR | BK {
                    // computed from the same end whichever way the edge runs
                    let (u, w) = if lex_lt(vi, vj) { (vi, vj) } else { (vj, vi) };
                    let t = (pl.w - pl.n.dot(u)) / pl.n.dot(w - u);
                    let x = u + (w - u) * t;
                    fv.push(x);
                    bv.push(x);
                }
                ti = tj;
            }
            // a share too small to halve is lost, so its polygon stays cut
            let (sf, sb) = if p.share >= 2 { (p.share / 2, p.share - p.share / 2) } else { (0, 0) };
            if fv.len() >= 3 {
                f.push(Pg { v: fv, pl: p.pl, src: p.src, share: sf });
            }
            if bv.len() >= 3 {
                b.push(Pg { v: bv, pl: p.pl, src: p.src, share: sb });
            }
        }
    }
}

/// Index of a polygon whose plane splits few of the others and divides
/// them evenly (judged on a sample).
fn pick_plane(ps: &[Pg], eps: f64) -> usize {
    if ps.len() <= 3 {
        return 0;
    }
    let (cands, samples) = (ps.len().min(5), ps.len().min(40));
    let mut best = (usize::MAX, 0);
    for c in 0..cands {
        let ci = c * ps.len() / cands;
        let pl = ps[ci].pl;
        let (mut fr, mut bk, mut sp) = (0usize, 0usize, 0usize);
        for s in 0..samples {
            let mut ty = 0u8;
            for v in &ps[s * ps.len() / samples].v {
                let t = pl.n.dot(*v) - pl.w;
                if t > eps {
                    ty |= 1;
                } else if t < -eps {
                    ty |= 2;
                }
            }
            match ty {
                1 => fr += 1,
                2 => bk += 1,
                3 => sp += 1,
                _ => {}
            }
        }
        let score = 8 * sp + fr.abs_diff(bk);
        if score < best.0 {
            best = (score, ci);
        }
    }
    best.1
}

#[derive(Clone, Copy)]
struct Node {
    pl: Pl,
    /// child indices; 0 means none (the root is never a child)
    front: usize,
    back: usize,
}

/// BSP tree of a closed surface, in an arena and walked with explicit stacks
/// (no deep recursion). A point is inside when its walk leaves the tree
/// through a missing back child. Built only from a non-empty surface.
struct Bsp {
    nodes: Vec<Node>,
    eps: f64,
}

impl Bsp {
    fn new(polys: Vec<Pg>, eps: f64) -> Bsp {
        let mut t = Bsp { nodes: Vec::new(), eps };
        if polys.is_empty() {
            return t;
        }
        let mut stack: Vec<(usize, Vec<Pg>)> = Vec::new();
        t.push_node(polys, eps, &mut stack);
        while let Some((ni, ps)) = stack.pop() {
            let pl = t.nodes[ni].pl;
            let (mut f, mut b) = (Vec::new(), Vec::new());
            for p in ps {
                split(&pl, p, eps, Co::Drop, &mut f, &mut b);
            }
            if !f.is_empty() {
                t.nodes[ni].front = t.push_node(f, eps, &mut stack);
            }
            if !b.is_empty() {
                t.nodes[ni].back = t.push_node(b, eps, &mut stack);
            }
        }
        t
    }
    /// New node on the plane of one of `ps`; the rest wait on the stack.
    fn push_node(&mut self, mut ps: Vec<Pg>, eps: f64, stack: &mut Vec<(usize, Vec<Pg>)>) -> usize {
        let k = pick_plane(&ps, eps);
        let pl = ps.swap_remove(k).pl;
        self.nodes.push(Node { pl, front: 0, back: 0 });
        let i = self.nodes.len() - 1;
        stack.push((i, ps));
        i
    }
    fn invert(&mut self) {
        for n in &mut self.nodes {
            n.pl = n.pl.flip();
            std::mem::swap(&mut n.front, &mut n.back);
        }
    }
    /// The parts of `polys` outside this solid. Parts lying on its surface
    /// stay when they face the same way as the surface.
    fn clip(&self, polys: Vec<Pg>) -> Vec<Pg> {
        if self.nodes.is_empty() {
            return polys;
        }
        let mut out = Vec::new();
        let mut stack = vec![(0usize, polys)];
        while let Some((ni, ps)) = stack.pop() {
            let nd = self.nodes[ni];
            let (mut f, mut b) = (Vec::new(), Vec::new());
            for p in ps {
                split(&nd.pl, p, self.eps, Co::Facing, &mut f, &mut b);
            }
            if nd.front == 0 {
                out.extend(f);
            } else if !f.is_empty() {
                stack.push((nd.front, f));
            }
            if nd.back != 0 && !b.is_empty() {
                stack.push((nd.back, b));
            }
        }
        out
    }
}

fn flip_all(mut v: Vec<Pg>) -> Vec<Pg> {
    for p in &mut v {
        p.flip();
    }
    v
}

/// Winding number of a closed surface around `p` (1 inside, 0 outside),
/// from the solid angles of its triangles.
fn winding<'a>(polys: impl IntoIterator<Item = &'a Pg>, p: V3) -> f64 {
    let mut s = 0.0;
    for g in polys {
        let a = g.v[0] - p;
        let la = a.len();
        for k in 1..g.v.len() - 1 {
            let (b, c) = (g.v[k] - p, g.v[k + 1] - p);
            let (lb, lc) = (b.len(), c.len());
            let num = a.dot(b.cross(c));
            let den = la * lb * lc + a.dot(b) * lc + a.dot(c) * lb + b.dot(c) * la;
            s += 2.0 * num.atan2(den);
        }
    }
    s / (4.0 * std::f64::consts::PI)
}

/// Split polygons into the parts inside box `r` and the parts outside.
fn split_box(polys: Vec<Pg>, r: &B3, eps: f64) -> (Vec<Pg>, Vec<Pg>) {
    let planes = [
        Pl { n: v3(1.0, 0.0, 0.0), w: r.max.x },
        Pl { n: v3(-1.0, 0.0, 0.0), w: -r.min.x },
        Pl { n: v3(0.0, 1.0, 0.0), w: r.max.y },
        Pl { n: v3(0.0, -1.0, 0.0), w: -r.min.y },
        Pl { n: v3(0.0, 0.0, 1.0), w: r.max.z },
        Pl { n: v3(0.0, 0.0, -1.0), w: -r.min.z },
    ];
    let (mut inn, mut out) = (Vec::new(), Vec::new());
    for p in polys {
        let b = p.bbox();
        if !b.overlaps(r) {
            out.push(p);
        } else if b.min.x >= r.min.x && b.min.y >= r.min.y && b.min.z >= r.min.z && b.max.x <= r.max.x && b.max.y <= r.max.y && b.max.z <= r.max.z {
            inn.push(p);
        } else {
            let mut cur = vec![p];
            for pl in &planes {
                let mut rest = Vec::new();
                for q in cur {
                    split(pl, q, eps, Co::Back, &mut out, &mut rest);
                }
                cur = rest;
                if cur.is_empty() {
                    break;
                }
            }
            inn.extend(cur);
        }
    }
    (inn, out)
}

fn polys_box(ps: &[Pg]) -> B3 {
    let mut b = B3::empty();
    for p in ps {
        for v in &p.v {
            b.add(*v);
        }
    }
    b
}

/// Inside / outside test against one closed surface: ray parity through a
/// bounding-volume tree (built on first use), or the winding number when
/// every ray tried grazes an edge.
struct Classifier<'a> {
    polys: Vec<&'a Pg>,
    eps: f64,
    /// tree nodes and the polygon order their leaf ranges index
    bvh: std::cell::OnceCell<(Vec<BNode>, Vec<usize>)>,
}

struct BNode {
    bb: B3,
    /// children, or (0, 0) for a leaf owning `order[lo..hi]`
    kids: (usize, usize),
    lo: usize,
    hi: usize,
}

fn ray_hits_box(bb: &B3, p: V3, inv: V3, pad: f64) -> bool {
    let (mut t0, mut t1) = (0.0f64, f64::INFINITY);
    for (o, iv, lo, hi) in [(p.x, inv.x, bb.min.x, bb.max.x), (p.y, inv.y, bb.min.y, bb.max.y), (p.z, inv.z, bb.min.z, bb.max.z)] {
        let (a, b) = ((lo - pad - o) * iv, (hi + pad - o) * iv);
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
        if t0 > t1 {
            return false;
        }
    }
    true
}

impl<'a> Classifier<'a> {
    fn new(polys: Vec<&'a Pg>, eps: f64) -> Classifier<'a> {
        Classifier { polys, eps, bvh: std::cell::OnceCell::new() }
    }

    fn tree(&self) -> &(Vec<BNode>, Vec<usize>) {
        self.bvh.get_or_init(|| {
            let n = self.polys.len();
            let boxes: Vec<B3> = self.polys.iter().map(|p| p.bbox()).collect();
            let mut order: Vec<usize> = (0..n).collect();
            let mut nodes = vec![BNode { bb: B3::empty(), kids: (0, 0), lo: 0, hi: n }];
            let mut stack = vec![0usize];
            while let Some(i) = stack.pop() {
                let (lo, hi) = (nodes[i].lo, nodes[i].hi);
                let mut bb = B3::empty();
                for &k in &order[lo..hi] {
                    bb.union(&boxes[k]);
                }
                nodes[i].bb = bb;
                if hi - lo <= 4 {
                    continue;
                }
                let s = bb.size();
                let ax = if s.x >= s.y && s.x >= s.z { 0 } else if s.y >= s.z { 1 } else { 2 };
                let c = |k: &usize| {
                    let m = boxes[*k].min + boxes[*k].max;
                    [m.x, m.y, m.z][ax]
                };
                let mid = (lo + hi) / 2;
                order[lo..hi].select_nth_unstable_by(mid - lo, |p, q| c(p).total_cmp(&c(q)));
                let l = nodes.len();
                nodes.push(BNode { bb: B3::empty(), kids: (0, 0), lo, hi: mid });
                nodes.push(BNode { bb: B3::empty(), kids: (0, 0), lo: mid, hi });
                nodes[i].kids = (l, l + 1);
                stack.push(l);
                stack.push(l + 1);
            }
            (nodes, order)
        })
    }

    fn inside(&self, p: V3) -> bool {
        if self.polys.is_empty() {
            return false;
        }
        const DIRS: [V3; 4] = [v3(0.5773, 0.5774, 0.5775), v3(-0.6011, 0.3797, 0.7031), v3(0.2183, -0.8462, 0.4862), v3(-0.3331, -0.4423, -0.8327)];
        for d in DIRS {
            if let Some(odd) = self.parity(p, d.norm()) {
                return odd;
            }
        }
        winding(self.polys.iter().copied(), p) > 0.5
    }

    /// Whether a ray from `p` along `d` crosses the surface an odd number of
    /// times; None if it passes too close to an edge to tell.
    fn parity(&self, p: V3, d: V3) -> Option<bool> {
        let (nodes, order) = self.tree();
        let tol = 16.0 * self.eps;
        let inv = v3(1.0 / d.x, 1.0 / d.y, 1.0 / d.z);
        let mut odd = false;
        let mut stack = vec![0usize];
        while let Some(i) = stack.pop() {
            let nd = &nodes[i];
            if nd.bb.is_empty() || !ray_hits_box(&nd.bb, p, inv, tol) {
                continue;
            }
            if nd.kids.0 != 0 {
                stack.push(nd.kids.0);
                stack.push(nd.kids.1);
                continue;
            }
            for &k in &order[nd.lo..nd.hi] {
                let g = self.polys[k];
                let den = g.pl.n.dot(d);
                if den.abs() < 1e-9 {
                    // along the plane: only a problem if the ray lies in it
                    if (g.pl.w - g.pl.n.dot(p)).abs() <= tol && g.v.iter().any(|v| (*v - p).cross(d).len() <= tol * 1e6) {
                        return None;
                    }
                    continue;
                }
                let t = (g.pl.w - g.pl.n.dot(p)) / den;
                if t <= -tol {
                    continue;
                }
                let x = p + d * t;
                let m = g.v.len();
                let mut near = f64::INFINITY;
                let mut out = false;
                for j in 0..m {
                    let (a, b) = (g.v[j], g.v[(j + 1) % m]);
                    let e = b - a;
                    let s = g.pl.n.dot(e.cross(x - a)) / e.len().max(1e-300);
                    if s < -tol {
                        out = true;
                        break;
                    }
                    near = near.min(s);
                }
                if out {
                    continue;
                }
                if near <= tol || t <= tol {
                    return None;
                }
                odd = !odd;
            }
        }
        Some(odd)
    }
}

/// Union or intersection of many closed surfaces, combined in pairs of
/// neighbours, then pairs of those, and so on.
fn balanced(op: Op, mut parts: Vec<Vec<Pg>>, eps: f64) -> Vec<Pg> {
    while parts.len() > 1 {
        let mut next = Vec::with_capacity(parts.len().div_ceil(2));
        let mut it = parts.into_iter();
        while let Some(a) = it.next() {
            next.push(match it.next() {
                Some(b) => csg(op, a, b, eps),
                None => a,
            });
        }
        parts = next;
    }
    parts.pop().unwrap_or_default()
}

fn rep_point(ps: &[Pg]) -> V3 {
    ps[0].v.iter().fold(V3::default(), |s, v| s + *v) * (1.0 / ps[0].v.len() as f64)
}

/// Boolean of two closed surfaces. Only the parts inside the overlap of
/// their bounding boxes (slightly enlarged) take part: a part of one solid
/// outside that box is outside the other solid too. That box is cut into
/// cells holding few polygons each, and in every cell each surface, cut to
/// the cell, becomes a BSP tree that classifies the other's polygons (a tree
/// of a surface cut to a box classifies points in that box correctly). A
/// cell one surface does not reach lies wholly inside or outside it.
/// Parts whose boxes stay more than eps apart skip the cut; parts that only
/// nearly touch go through it, so the faces they share are removed rather
/// than kept as a double wall.
fn csg(op: Op, a: Vec<Pg>, b: Vec<Pg>, eps: f64) -> Vec<Pg> {
    let (ba, bb) = (polys_box(&a), polys_box(&b));
    let lo = v3(ba.min.x.max(bb.min.x), ba.min.y.max(bb.min.y), ba.min.z.max(bb.min.z));
    let hi = v3(ba.max.x.min(bb.max.x), ba.max.y.min(bb.max.y), ba.max.z.min(bb.max.z));
    let disjoint = ba.is_empty() || bb.is_empty() || lo.x > hi.x + eps || lo.y > hi.y + eps || lo.z > hi.z + eps;
    if disjoint {
        return match op {
            Op::Union => a.into_iter().chain(b).collect(),
            Op::Sub => a,
            Op::Inter => Vec::new(),
        };
    }
    // an odd margin, so faces rarely lie on the box
    let s = hi - lo;
    let m = 0.0137 * s.x.max(s.y).max(s.z).max(0.0) + 64.0 * eps;
    let r = B3 { min: lo - v3(m, m, m), max: hi + v3(m, m, m) };
    // polygons reaching the box may be cut: keep them whole too
    let mut whole: Vec<Pg> = Vec::new();
    let mut follow = |mut ps: Vec<Pg>| {
        for p in &mut ps {
            if p.bbox().overlaps(&r) {
                p.src = whole.len() as u32;
                p.share = WHOLE;
                whole.push(p.clone());
            } else {
                p.src = NO_SRC;
            }
        }
        ps
    };
    let (a, b) = (follow(a), follow(b));
    let (a_in, a_out) = split_box(a, &r, eps);
    let (b_in, b_out) = split_box(b, &r, eps);
    let mut out = Vec::new();
    if !a_in.is_empty() || !b_in.is_empty() {
        let (ac, bc) = (a_in.clone(), b_in.clone());
        let ka = Classifier::new(ac.iter().chain(a_out.iter()).collect(), eps);
        let kb = Classifier::new(bc.iter().chain(b_out.iter()).collect(), eps);
        out = cells(op, a_in, b_in, r, eps, &ka, &kb, 0);
    }
    match op {
        Op::Union => {
            out.extend(a_out);
            out.extend(b_out);
        }
        Op::Sub => out.extend(a_out),
        Op::Inter => {}
    }
    unsplit(out, whole, eps)
}

/// Put each polygon whose parts all came out of a boolean, all the same way
/// round, back whole, and join the pieces of the others where they meet
/// edge to edge and the join stays convex. Cuts by the box, the cells and
/// the other surface's planes that did not change what is kept would
/// otherwise pile up through every later boolean. Neighbours left cut meet
/// a polygon with vertices on its edges, which the final clean-up joins in.
fn unsplit(out: Vec<Pg>, whole: Vec<Pg>, eps: f64) -> Vec<Pg> {
    if whole.is_empty() {
        return out;
    }
    // per polygon: the shares out, and which way they face (1 as it did, 2 flipped)
    let mut got = vec![(0u128, 0u8); whole.len()];
    for p in &out {
        if p.src != NO_SRC {
            let g = &mut got[p.src as usize];
            g.0 = g.0.saturating_add(p.share);
            g.1 |= if p.pl.n.dot(whole[p.src as usize].pl.n) > 0.0 { 1 } else { 2 };
        }
    }
    let mut whole: Vec<Option<Pg>> = whole.into_iter().map(Some).collect();
    let mut res = Vec::with_capacity(out.len());
    // pieces of polygons that came out only in part, by polygon and facing
    let mut pieces: Vec<(u32, bool, Pg)> = Vec::new();
    for p in out {
        if p.src != NO_SRC {
            let k = p.src as usize;
            if got[k].0 == WHOLE && got[k].1 != 3 {
                if let Some(mut w) = whole[k].take() {
                    if got[k].1 == 2 {
                        w.flip();
                    }
                    w.src = NO_SRC;
                    res.push(w);
                }
                continue;
            }
            let same = whole[k].as_ref().is_none_or(|w| p.pl.n.dot(w.pl.n) > 0.0);
            pieces.push((p.src, same, p));
            continue;
        }
        res.push(p);
    }
    pieces.sort_by_key(|(k, same, _)| (*k, *same));
    let mut it = pieces.into_iter().peekable();
    while let Some((k, same, p)) = it.next() {
        let mut group = vec![p];
        while let Some((_, _, q)) = it.next_if(|(k2, s2, _)| *k2 == k && *s2 == same) {
            group.push(q);
        }
        res.extend(join_pieces(group, eps).into_iter().map(|mut p| {
            p.src = NO_SRC;
            p
        }));
    }
    res
}

/// Pieces of one convex polygon (same plane, same facing) joined two at a
/// time where one's edge is the other's run backwards and the two together
/// are still convex. Points of the join that end up on a straight line are
/// dropped, so pieces cut further along a seam can match the piece across
/// it again.
fn join_pieces(ps: Vec<Pg>, eps: f64) -> Vec<Pg> {
    use std::collections::HashMap;
    if ps.len() < 2 {
        return ps;
    }
    let key = |p: V3| [(p.x + 0.0).to_bits(), (p.y + 0.0).to_bits(), (p.z + 0.0).to_bits()];
    type Key = ([u64; 3], [u64; 3]);
    let edge_keys = |p: &Pg| -> Vec<Key> { (0..p.v.len()).map(|i| (key(p.v[i]), key(p.v[(i + 1) % p.v.len()]))).collect() };
    let mut alive: Vec<Option<Pg>> = ps.into_iter().map(Some).collect();
    let mut edges: HashMap<Key, usize> = HashMap::new();
    for (i, p) in alive.iter().enumerate() {
        for e in edge_keys(p.as_ref().unwrap()) {
            edges.insert(e, i);
        }
    }
    // a point counts as on the line through its neighbours this close to it
    let flat = 1e-3 * eps;
    let mut work: Vec<usize> = (0..alive.len()).collect();
    while let Some(i) = work.pop() {
        let Some(p) = alive[i].as_ref() else { continue };
        let mut joined = None;
        for (k, (a, b)) in edge_keys(p).into_iter().enumerate() {
            let Some(&j) = edges.get(&(b, a)) else { continue };
            if j == i {
                continue;
            }
            if let Some(v) = alive[j].as_ref().and_then(|q| join_two(p, k, q, flat)) {
                joined = Some((j, v));
                break;
            }
        }
        let Some((j, v)) = joined else { continue };
        let (p, q) = (alive[i].take().unwrap(), alive[j].take().unwrap());
        for (e, owner) in edge_keys(&p).into_iter().map(|e| (e, i)).chain(edge_keys(&q).into_iter().map(|e| (e, j))) {
            if edges.get(&e) == Some(&owner) {
                edges.remove(&e);
            }
        }
        let n = Pg { v, pl: p.pl, src: p.src, share: 0 };
        let ni = alive.len();
        for e in edge_keys(&n) {
            edges.insert(e, ni);
        }
        alive.push(Some(n));
        work.push(ni);
    }
    alive.into_iter().flatten().collect()
}

/// `p` and `q` as one convex polygon, joined along `p`'s edge `k` (which
/// `q` runs the other way), or None if the join would not be convex.
fn join_two(p: &Pg, k: usize, q: &Pg, flat: f64) -> Option<Vec<V3>> {
    let (m, mq) = (p.v.len(), q.v.len());
    let (a, b) = (p.v[k], p.v[(k + 1) % m]);
    let l = (0..mq).find(|&l| q.v[l] == b && q.v[(l + 1) % mq] == a)?;
    // p from b round to a, then q's points strictly between a and b
    let mut v: Vec<V3> = (0..m).map(|i| p.v[(k + 1 + i) % m]).collect();
    v.extend((2..mq).map(|i| q.v[(l + i) % mq]));
    // how far a point lies to the inner side of the line through its neighbours
    let n = p.pl.n;
    let bend = |v: &[V3], i: usize| {
        let c = v.len();
        let (u, x, w) = (v[(i + c - 1) % c], v[i], v[(i + 1) % c]);
        let d = w - u;
        n.dot((x - u).cross(d)) / d.len().max(1e-300)
    };
    // the joins are at a (index m - 1) and b (index 0)
    let ja = m - 1;
    if bend(&v, ja) < -flat || bend(&v, 0) < -flat {
        return None;
    }
    // drop join points that lie on a straight line (a first: its index is higher)
    for i in [ja, 0] {
        if v.len() > 3 && bend(&v, i).abs() <= flat {
            v.remove(i);
        }
    }
    Some(v)
}

/// Polygons per cell below which a cell is not cut further.
const CELL_POLYS: usize = 64;

/// The boolean of the parts of two surfaces inside `cell`, cutting the cell
/// in two (across its longest side) while that leaves fewer polygons on
/// each side.
#[allow(clippy::too_many_arguments)]
fn cells(op: Op, a: Vec<Pg>, b: Vec<Pg>, cell: B3, eps: f64, ka: &Classifier, kb: &Classifier, depth: usize) -> Vec<Pg> {
    let n = a.len() + b.len();
    if n == 0 {
        return Vec::new();
    }
    let (mut a, mut b) = (a, b);
    if n > CELL_POLYS && depth < 40 && !a.is_empty() && !b.is_empty() {
        // across the longest side of what the polygons fill in the cell
        let mut pb = polys_box(&a);
        pb.union(&polys_box(&b));
        let lo3 = v3(pb.min.x.max(cell.min.x), pb.min.y.max(cell.min.y), pb.min.z.max(cell.min.z));
        let s = v3(pb.max.x.min(cell.max.x), pb.max.y.min(cell.max.y), pb.max.z.min(cell.max.z)) - lo3;
        let ax = if s.x >= s.y && s.x >= s.z { 0 } else if s.y >= s.z { 1 } else { 2 };
        let (lo, ext) = ([lo3.x, lo3.y, lo3.z][ax], [s.x, s.y, s.z][ax]);
        let at = |v: &V3| [v.x, v.y, v.z][ax];
        // off the middle when a face lies flat on it
        let flat = |pos: f64| a.iter().chain(&b).any(|p| p.v.iter().all(|v| (at(v) - pos).abs() <= 4.0 * eps));
        let mut pos = lo + 0.5 * ext;
        for k in 1..8 {
            if !flat(pos) {
                break;
            }
            pos = lo + ext * (0.5 + 0.0617 * k as f64 * if k % 2 == 0 { 1.0 } else { -1.0 });
        }
        let mut nrm = [0.0; 3];
        nrm[ax] = 1.0;
        let pl = Pl { n: v3(nrm[0], nrm[1], nrm[2]), w: pos };
        let (mut af, mut ab, mut bf, mut bk) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for p in a {
            split(&pl, p, eps, Co::Back, &mut af, &mut ab);
        }
        for p in b {
            split(&pl, p, eps, Co::Back, &mut bf, &mut bk);
        }
        if (af.len() + bf.len()).max(ab.len() + bk.len()) < n {
            let (mut lo_cell, mut hi_cell) = (cell, cell);
            match ax {
                0 => (lo_cell.max.x, hi_cell.min.x) = (pos, pos),
                1 => (lo_cell.max.y, hi_cell.min.y) = (pos, pos),
                _ => (lo_cell.max.z, hi_cell.min.z) = (pos, pos),
            }
            let mut out = cells(op, ab, bk, lo_cell, eps, ka, kb, depth + 1);
            out.extend(cells(op, af, bf, hi_cell, eps, ka, kb, depth + 1));
            return out;
        }
        ab.extend(af);
        bk.extend(bf);
        (a, b) = (ab, bk);
    }
    // a surface that misses the cell leaves the other's parts all in or all out
    if a.is_empty() {
        let inside = ka.inside(rep_point(&b));
        return match op {
            Op::Union => if inside { Vec::new() } else { b },
            Op::Sub => if inside { flip_all(b) } else { Vec::new() },
            Op::Inter => if inside { b } else { Vec::new() },
        };
    }
    if b.is_empty() {
        let inside = kb.inside(rep_point(&a));
        return match op {
            Op::Union | Op::Sub => if inside { Vec::new() } else { a },
            Op::Inter => if inside { a } else { Vec::new() },
        };
    }
    let mut ta = Bsp::new(a.clone(), eps);
    let mut tb = Bsp::new(b.clone(), eps);
    // the classic sequence: surfaces lying on each other keep one copy when
    // they face the same way and none when they face apart
    let (af, bf) = match op {
        Op::Union => {
            let ar = tb.clip(a);
            let br = ta.clip(b);
            (ar, flip_all(ta.clip(flip_all(br))))
        }
        Op::Sub => {
            ta.invert();
            let ar = tb.clip(flip_all(a));
            let br = ta.clip(b);
            let br = flip_all(ta.clip(flip_all(br)));
            (flip_all(ar), flip_all(br))
        }
        Op::Inter => {
            ta.invert();
            let br = ta.clip(b);
            tb.invert();
            let br = flip_all(br);
            let ar = tb.clip(flip_all(a));
            let br = ta.clip(br);
            (flip_all(ar), flip_all(br))
        }
    };
    let mut v = af;
    v.extend(bf);
    v
}

// ------------------------------------------------------------- clean-up

/// A quick hash for keys made of a few integers (grid cells, vertex ids,
/// coordinate bits). The standard one resists keys chosen to collide, which
/// geometry does not need, and is several times slower, worst of all in
/// debug builds.
#[derive(Default)]
struct QuickHash(u64);

impl std::hash::Hasher for QuickHash {
    fn finish(&self) -> u64 {
        self.0.rotate_left(26)
    }
    fn write(&mut self, bytes: &[u8]) {
        for c in bytes.chunks(8) {
            let mut b = [0u8; 8];
            b[..c.len()].copy_from_slice(c);
            self.write_u64(u64::from_le_bytes(b));
        }
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(26) ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    fn write_u32(&mut self, v: u32) {
        self.write_u64(u64::from(v));
    }
    fn write_usize(&mut self, v: usize) {
        self.write_u64(v as u64);
    }
}

type QuickMap<K, V> = std::collections::HashMap<K, V, std::hash::BuildHasherDefault<QuickHash>>;

/// Final triangles: weld vertices closer than `tol`, put every vertex that
/// lies on a polygon edge into that edge (no T-junctions, so the surface is
/// closed edge to edge), then split each convex polygon into triangles
/// without zero-area slivers.
fn triangulate(polys: &[Pg], tol: f64) -> Vec<[V3; 3]> {
    triangulate_by(polys, tol, true)
}

/// Vertices of `polys`, those closer than `tol` welded, and each polygon as
/// vertex ids without repeats; polygons left with fewer than three are
/// dropped. A new point joins the first vertex within tol found in the 27
/// tol-sized cells around its own, taken in order of their offset and then
/// by id. Those vertices are looked up in cells `WIDE` times bigger, so most
/// points look in one cell rather than 27.
fn weld_vertices(polys: &[Pg], tol: f64) -> (Vec<V3>, Vec<Vec<u32>>) {
    const WIDE: f64 = 32.0;
    let bits = |p: V3| ((p.x + 0.0).to_bits(), (p.y + 0.0).to_bits(), (p.z + 0.0).to_bits());
    let cell = |p: V3, size: f64| ((p.x / size).floor() as i64, (p.y / size).floor() as i64, (p.z / size).floor() as i64);
    let t2 = v3(2.0 * tol, 2.0 * tol, 2.0 * tol);
    let mut verts: Vec<V3> = Vec::new();
    let mut faces: Vec<Vec<u32>> = Vec::with_capacity(polys.len());
    let mut exact: QuickMap<(u64, u64, u64), u32> = QuickMap::default();
    let mut grid: QuickMap<(i64, i64, i64), Vec<u32>> = QuickMap::default();
    for p in polys {
        let mut f: Vec<u32> = Vec::with_capacity(p.v.len());
        for &q in &p.v {
            let id = match exact.get(&bits(q)) {
                Some(&i) => i,
                None => {
                    let k = cell(q, tol);
                    let (lo, hi) = (cell(q - t2, WIDE * tol), cell(q + t2, WIDE * tol));
                    let mut best: Option<((i64, i64, i64), u32)> = None;
                    for x in lo.0..=hi.0 {
                        for y in lo.1..=hi.1 {
                            for z in lo.2..=hi.2 {
                                for &i in grid.get(&(x, y, z)).map_or(&[][..], |v| v.as_slice()) {
                                    let v = verts[i as usize];
                                    let c = cell(v, tol);
                                    let d = (c.0 - k.0, c.1 - k.1, c.2 - k.2);
                                    if d.0.abs() <= 1 && d.1.abs() <= 1 && d.2.abs() <= 1 && (v - q).len() <= tol && best.is_none_or(|b| (d, i) < b) {
                                        best = Some((d, i));
                                    }
                                }
                            }
                        }
                    }
                    let i = match best {
                        Some((_, i)) => i,
                        None => {
                            verts.push(q);
                            let i = (verts.len() - 1) as u32;
                            grid.entry(cell(q, WIDE * tol)).or_default().push(i);
                            i
                        }
                    };
                    exact.insert(bits(q), i);
                    i
                }
            };
            if f.last() != Some(&id) {
                f.push(id);
            }
        }
        while f.len() > 1 && f[0] == f[f.len() - 1] {
            f.pop();
        }
        if f.len() >= 3 {
            faces.push(f);
        }
    }
    (verts, faces)
}

/// `triangulate`, searching long edges by slabs or not: the result is the
/// same either way, only the time differs.
fn triangulate_by(polys: &[Pg], tol: f64, slabs_ok: bool) -> Vec<[V3; 3]> {
    let (verts, mut faces) = weld_vertices(polys, tol);
    if verts.is_empty() {
        return Vec::new();
    }
    // vertices on edges, found through a coarse grid walked along each edge
    let mut bb = B3::empty();
    for v in &verts {
        bb.add(*v);
    }
    let s = bb.size();
    let h = ((s.x.max(tol) * s.y.max(tol) * s.z.max(tol)) / verts.len() as f64).cbrt().max(8.0 * tol);
    let key = |p: V3| (((p.x - bb.min.x) / h).floor() as i64, ((p.y - bb.min.y) / h).floor() as i64, ((p.z - bb.min.z) / h).floor() as i64);
    let t3 = v3(tol, tol, tol);
    let mut grid: QuickMap<(i64, i64, i64), Vec<u32>> = QuickMap::default();
    for (i, v) in verts.iter().enumerate() {
        let (lo, hi) = (key(*v - t3), key(*v + t3));
        for x in lo.0..=hi.0 {
            for y in lo.1..=hi.1 {
                for z in lo.2..=hi.2 {
                    grid.entry((x, y, z)).or_default().push(i as u32);
                }
            }
        }
    }
    // Thin or flat parts can put thousands of vertices in one grid cell.
    // Crowded cells keep them ordered along each axis, and an edge looks
    // only in the narrowest interval its own extent picks out.
    let coord = |v: V3, axis: usize| [v.x, v.y, v.z][axis];
    let mut crowded: QuickMap<(i64, i64, i64), [Vec<u32>; 3]> = QuickMap::default();
    for (cell, ids) in &grid {
        if ids.len() >= 64 {
            crowded.insert(*cell, [0, 1, 2].map(|axis| {
                let mut sorted = ids.clone();
                sorted.sort_unstable_by(|&i, &j| coord(verts[i as usize], axis).total_cmp(&coord(verts[j as usize], axis)));
                sorted
            }));
        }
    }
    let mut on_edge: QuickMap<(u32, u32), Vec<u32>> = QuickMap::default();
    let mut found: Vec<(f64, u32)> = Vec::new();
    // Vertex ids ordered along each axis, made when a long edge first needs
    // them: such an edge can cross many cells yet pass few vertices.
    let mut slabs: Option<[Vec<(f64, u32)>; 3]> = None;
    for f in &mut faces {
        let mut g = Vec::with_capacity(f.len() + 4);
        for k in 0..f.len() {
            let (i, j) = (f[k], f[(k + 1) % f.len()]);
            g.push(i);
            let (lo, hi) = (i.min(j), i.max(j));
            let ins = on_edge.entry((lo, hi)).or_insert_with(|| {
                let (a, b) = (verts[lo as usize], verts[hi as usize]);
                let d = b - a;
                let l2 = d.dot(d);
                let steps = ((l2.sqrt() / h).ceil() as usize).clamp(1, 1 << 16);
                found.clear();
                let mut test = |c: u32| {
                    if c == lo || c == hi {
                        return;
                    }
                    let pc = verts[c as usize];
                    let t = (pc - a).dot(d) / l2;
                    if t > 0.0 && t < 1.0 && (a + d * t - pc).len() <= tol {
                        found.push((t, c));
                    }
                };
                // Every vertex on the edge lies within tol of its box on
                // each axis, so the thinnest slab of vertices holds them all.
                let mut slab: &[(f64, u32)] = &[];
                if slabs_ok && steps >= 4 {
                    let sorted = slabs.get_or_insert_with(|| {
                        [0, 1, 2].map(|axis| {
                            let mut ids: Vec<(f64, u32)> = verts.iter().enumerate().map(|(i, v)| (coord(*v, axis), i as u32)).collect();
                            ids.sort_unstable_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
                            ids
                        })
                    });
                    // the axis the edge spans least first: its slab is
                    // usually thin enough to stop there
                    let mut axes = [0, 1, 2];
                    axes.sort_by(|&i, &j| coord(d, i).abs().total_cmp(&coord(d, j).abs()));
                    let mut best: Option<&[(f64, u32)]> = None;
                    for axis in axes {
                        let ids = &sorted[axis];
                        let (u, v) = (coord(a, axis), coord(b, axis));
                        let (lower, upper) = (u.min(v) - 2.0 * tol, u.max(v) + 2.0 * tol);
                        let start = ids.partition_point(|x| x.0 < lower);
                        let end = ids.partition_point(|x| x.0 <= upper);
                        if best.is_none_or(|s| end - start < s.len()) {
                            best = Some(&ids[start..end]);
                        }
                        if end - start <= 16 {
                            break;
                        }
                    }
                    slab = best.unwrap_or(&[]);
                }
                if slabs_ok && steps >= 4 && slab.len() < 8 * steps {
                    for &(_, c) in slab {
                        test(c);
                    }
                } else {
                    for st in 0..steps {
                        let (p, q) = (a + d * (st as f64 / steps as f64), a + d * ((st + 1) as f64 / steps as f64));
                        let (k0, k1) = (key(v3(p.x.min(q.x), p.y.min(q.y), p.z.min(q.z)) - t3), key(v3(p.x.max(q.x), p.y.max(q.y), p.z.max(q.z)) + t3));
                        for x in k0.0..=k1.0 {
                            for y in k0.1..=k1.1 {
                                for z in k0.2..=k1.2 {
                                    let cell = (x, y, z);
                                    let Some(ids) = grid.get(&cell) else { continue };
                                    let mut candidates = ids.as_slice();
                                    for (axis, ids) in crowded.get(&cell).into_iter().flatten().enumerate() {
                                        let (u, v) = (coord(a, axis), coord(b, axis));
                                        let lower = u.min(v) - 2.0 * tol;
                                        let upper = u.max(v) + 2.0 * tol;
                                        let lo = ids.partition_point(|&i| coord(verts[i as usize], axis) < lower);
                                        let hi = ids.partition_point(|&i| coord(verts[i as usize], axis) <= upper);
                                        if hi - lo < candidates.len() {
                                            candidates = &ids[lo..hi];
                                        }
                                    }
                                    for &c in candidates {
                                        test(c);
                                    }
                                }
                            }
                        }
                    }
                }
                // ordered along the edge, equal positions by id, whichever
                // search found them
                found.sort_unstable_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
                found.dedup_by_key(|x| x.1);
                found.iter().map(|x| x.1).collect()
            });
            if lo == i {
                g.extend(ins.iter().copied());
            } else {
                g.extend(ins.iter().rev().copied());
            }
        }
        *f = g;
    }
    // triangles: fan from a corner whose neighbours are corners too (then no
    // triangle has three points on one line), else from the centre
    let mut tris = Vec::with_capacity(faces.len() * 2);
    let mut corner: Vec<bool> = Vec::new();
    for f in &faces {
        let m = f.len();
        let p = |k: usize| verts[f[k % m] as usize];
        corner.clear();
        corner.extend((0..m).map(|k| {
            let (a, b, c) = (p(k + m - 1), p(k), p(k + 1));
            let ac = c - a;
            let l = ac.len();
            l <= tol || (b - a).cross(ac).len() > tol * l
        }));
        // a polygon flattened onto a line keeps its triangles (of no area):
        // a fan always uses each boundary edge once, so the surface stays closed
        let apex = if corner.iter().all(|c| *c) || corner.iter().filter(|c| **c).count() < 3 {
            Some(0)
        } else {
            (0..m).find(|&k| corner[k] && corner[(k + 1) % m] && corner[(k + m - 1) % m])
        };
        match apex {
            Some(k) => {
                for i in 1..m - 1 {
                    let (a, b, c) = (f[k], f[(k + i) % m], f[(k + i + 1) % m]);
                    // a polygon pinched to one vertex repeats it; such a triangle has no area
                    if a != b && b != c && a != c {
                        tris.push([p(k), p(k + i), p(k + i + 1)]);
                    }
                }
            }
            None => {
                let c = (0..m).fold(V3::default(), |s, k| s + p(k)) * (1.0 / m as f64);
                for i in 0..m {
                    if f[i] != f[(i + 1) % m] {
                        tris.push([c, p(i), p(i + 1)]);
                    }
                }
            }
        }
    }
    tris
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Solid {
        parse(s, &|r| Err(format!("no {r}"))).unwrap()
    }

    #[test]
    fn a_kept_mesh_goes_only_to_the_same_solid() {
        let bits = |m: &Mesh| m.tris.iter().flat_map(|t| t.iter().flat_map(|v| [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()])).collect::<Vec<_>>();
        let a = p("box(0,0,0 2,2,2) - cyl(1,1,-1 0.5 4 24) + sph(3,1,1 1 24)");
        let want = bits(&a.make_mesh());
        assert!(a.with_mesh(|m| m.volume()) > 0.0);
        // handed on once, as it would have been made
        assert_eq!(bits(&a.clone().mesh()), want);
        assert_eq!(bits(&a.mesh()), want);
        // 0 and -0 are == but not the same solid: the zero's sign can show
        let (z, n) = (p("box(0,0,0 1,1,1)"), p("box(-0,0,0 1,1,1)"));
        assert!(z == n && !z.same(&n));
        z.with_mesh(|_| ());
        assert_eq!(bits(&n.mesh()), bits(&n.make_mesh()));
        // a different solid meshes itself and leaves the kept mesh alone
        let b = p("box(0,0,0 1,1,3)");
        b.with_mesh(|_| ());
        assert_eq!(bits(&a.mesh()), want);
        assert_eq!(bits(&b.mesh()), bits(&b.make_mesh()));
    }

    #[test]
    fn primitives_have_the_right_volume() {
        assert!((p("box(0,0,0 10,20,30)").mesh().volume() - 6000.0).abs() < 1e-6);
        let c = p("cyl(0,0,0 10 5 512)").mesh().volume();
        assert!((c - std::f64::consts::PI * 500.0).abs() / c < 1e-3, "{c}");
        let s = p("sph(0,0,0 10 128)").mesh().volume();
        assert!((s - 4.0 / 3.0 * std::f64::consts::PI * 1000.0).abs() / s < 3e-3, "{s}");
        // ring: 10x10 outer, 4x4 hole, 2 high
        let r = p("ext(0 2 0,0 10,0 10,10 0,10 / 3,3 7,3 7,7 3,7)").mesh().volume();
        assert!((r - 168.0).abs() < 1e-6, "{r}");
    }

    #[test]
    fn booleans() {
        let v = |s: &str| p(s).mesh().volume();
        assert!((v("box(0,0,0 10,10,10) - box(5,0,0 10,10,10)") - 500.0).abs() < 1e-6);
        assert!((v("box(0,0,0 10,10,10) + box(5,0,0 15,10,10)") - 1500.0).abs() < 1e-6);
        assert!((v("box(0,0,0 10,10,10) & box(5,5,5 15,15,15)") - 125.0).abs() < 1e-6);
        // plate with a through hole
        let hole = v("box(0,0,0 100,60,10) - cyl(50,30,-1 10 12 256)");
        assert!((hole - (60000.0 - std::f64::consts::PI * 1000.0)).abs() < 5.0, "{hole}");
        // disjoint parts skip the BSP
        assert!((v("box(0,0,0 1,1,1) + box(5,5,5 6,6,6)") - 2.0).abs() < 1e-9);
        assert_eq!(p("box(0,0,0 1,1,1) & box(5,5,5 6,6,6)").mesh().tris.len(), 0);
    }

    #[test]
    fn text_round_trips_exactly() {
        for s in ["box(0,0,0 1,2,3)", "cyl(1,2,3 4 5 12) - sph(0,0,0 1)", "(box(0,0,0 1,1,1) + box(1,0,0 2,1,1)) | xf(1 0 0 0 0 0 -1 0 0 1 0 0)", "box(0,0,0 1,1,1) - (sph(0,0,0 0.5) & box(0,0,0 2,2,2))", "ext(0 1 0,0 1,0 0,1)"] {
            let a = p(s);
            let t = a.expr(fmt::EXACT);
            assert_eq!(p(&t), a, "{s} -> {t}");
        }
    }

    #[test]
    fn transforms_keep_volume_and_orientation() {
        let base = "box(0,0,0 10,4,2) - cyl(5,2,-1 1 4)";
        let v0 = p(base).mesh().volume();
        for t in ["mv(5,5,5)", "rz(30 1,1)", "rx(90)", "ry(-45 0,0,1)", "xf(-1 0 0 0 0 1 0 0 0 0 1 0)"] {
            let v = p(&format!("({base}) | {t}")).mesh().volume();
            assert!((v - v0).abs() < 1e-6 * v0, "{t}: {v} vs {v0}");
        }
        let m = p(base).transform2(&Affine::mirror(v2(0.0, 0.0), v2(0.0, 1.0)));
        assert!((m.mesh().volume() - v0).abs() < 1e-6 * v0, "mirror keeps outward faces");
        assert!((p(base).transform2(&Affine::scale_about(v2(0.0, 0.0), 2.0)).mesh().volume() - 8.0 * v0).abs() < 1e-6 * v0);
        assert!(m.bbox3().max.x <= 1e-9);
    }

    #[test]
    fn long_edges_find_the_same_vertices_by_slab_as_by_grid() {
        // a toothed ring (long cap chords), a comb of thin arms, the arms
        // turned, and booleans with cut faces
        let gear: Vec<V2> = (0..4000).map(|k| polar(if k % 2 == 0 { 5.0 } else { 4.9 }, 360.0 * k as f64 / 4000.0)).collect();
        let mut comb = vec![v2(-5.0, 1.0)];
        for i in 0..16 {
            let y = 1.0 + f64::from(i) / 32.0;
            comb.extend([v2(0.0, y), v2(1000.0, 1000.0 + y), v2(1000.0, 1000.0 + y + 1.0 / 64.0), v2(0.0, y + 1.0 / 64.0)]);
        }
        comb.push(v2(-5.0, comb.last().unwrap().y));
        let gear = Solid::Ext { loops: vec![gear, vec![v2(-1.0, -1.0), v2(1.0, -1.0), v2(1.0, 1.0), v2(-1.0, 1.0)]], z0: 0.0, h: 2.0 };
        let comb = Solid::Ext { loops: vec![comb], z0: 0.0, h: 1.0 };
        let turned = comb.transform3(&m_rot('y', 30.0, v3(1.0, 2.0, 3.0)));
        let cut = Solid::Bool { op: Op::Sub, a: Box::new(gear.clone()), b: Box::new(p("box(-6,-0.5,1 6,0.5,3) + cyl(3,0,-1 1 4 64)")) };
        for s in [gear, comb, turned, cut, p("sph(0,0,0 1 64) + (sph(0,0,0 1 64) | rz(0.3))")] {
            let eps = s.eps();
            let polys = s.polys(eps);
            let (a, b) = (triangulate_by(&polys, s.weld(eps), true), triangulate_by(&polys, s.weld(eps), false));
            assert_eq!(a, b, "{}", s.expr(4));
            assert_eq!(a, s.mesh().tris);
        }
    }

    /// Welding as it was first written: every point looks through the 27
    /// tol-sized cells around its own and takes the first vertex in reach.
    fn weld_by_fine_cells(polys: &[Pg], tol: f64) -> (Vec<V3>, Vec<Vec<u32>>) {
        let cell = |p: V3| [(p.x / tol).floor() as i64, (p.y / tol).floor() as i64, (p.z / tol).floor() as i64];
        let (mut verts, mut faces): (Vec<V3>, Vec<Vec<u32>>) = (Vec::new(), Vec::new());
        let mut grid: std::collections::HashMap<[i64; 3], Vec<u32>> = std::collections::HashMap::new();
        let mut exact: std::collections::HashMap<[u64; 3], u32> = std::collections::HashMap::new();
        for p in polys {
            let mut f: Vec<u32> = Vec::new();
            for &q in &p.v {
                let bits = [(q.x + 0.0).to_bits(), (q.y + 0.0).to_bits(), (q.z + 0.0).to_bits()];
                let id = *exact.entry(bits).or_insert_with(|| {
                    let k = cell(q);
                    let near = (0..27).flat_map(|n| grid.get(&[k[0] + n / 9 - 1, k[1] + n / 3 % 3 - 1, k[2] + n % 3 - 1]).into_iter().flatten()).find(|&&i| (verts[i as usize] - q).len() <= tol).copied();
                    near.unwrap_or_else(|| {
                        verts.push(q);
                        grid.entry(k).or_default().push(verts.len() as u32 - 1);
                        verts.len() as u32 - 1
                    })
                });
                if f.last() != Some(&id) {
                    f.push(id);
                }
            }
            while f.len() > 1 && f[0] == f[f.len() - 1] {
                f.pop();
            }
            if f.len() >= 3 {
                faces.push(f);
            }
        }
        (verts, faces)
    }

    #[test]
    fn welding_through_wide_cells_picks_the_same_vertices() {
        let gear: Vec<V2> = (0..2000).map(|k| polar(if k % 2 == 0 { 5.0 } else { 4.9 }, 360.0 * k as f64 / 2000.0)).collect();
        let gear = Solid::Ext { loops: vec![gear], z0: 0.0, h: 2.0 };
        for s in [gear.clone(), gear.transform3(&m_rot('y', 30.0, v3(1.0, 2.0, 3.0))), p("box(0,0,0 2,2,2) - sph(1,1,1 1.2 48) + cyl(1,1,-1 0.3 4 40)"), p("sph(0,0,0 1 64) + (sph(0,0,0 1 64) | rz(0.3))")] {
            let eps = s.eps();
            let polys = s.polys(eps);
            for tol in [s.weld(eps), WELD * eps, 1e-3] {
                assert!(weld_vertices(&polys, tol) == weld_by_fine_cells(&polys, tol), "{} at {tol}", s.expr(4));
            }
        }
        // crowds of points a fraction of tol apart on both sides of cell
        // walls, so that many vertices are in reach of a new point
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        for (tol, far) in [(1e-3, 0.0), (0.25, 3.0), (1e-6, 1e6)] {
            let centres: Vec<V3> = (0..6).map(|k| v3(far + tol * f64::from(k / 2), far - tol * f64::from(k % 3), 0.5 * tol)).collect();
            let polys: Vec<Pg> = (0..3000)
                .filter_map(|_| {
                    let mut pt = || {
                        let c = centres[(rnd() * 6.0) as usize];
                        c + v3(rnd() - 0.5, rnd() - 0.5, rnd() - 0.5) * (3.0 * tol)
                    };
                    Pg::new(vec![pt(), pt(), pt(), pt()])
                })
                .collect();
            assert!(polys.len() > 2000);
            let (verts, faces) = weld_vertices(&polys, tol);
            assert!((verts.clone(), faces) == weld_by_fine_cells(&polys, tol), "tol {tol}");
            assert!(verts.len() > 6, "tol {tol}: {}", verts.len());
        }
    }

    #[test]
    fn bad_input_is_rejected() {
        for s in ["box(0,0,0 0,1,1)", "cyl(0,0,0 0 1)", "sph(0,0,0 -1)", "ext(0 1 0,0 1,0)", "box(0,0,0 1,1,1", "box(0,0,0 1,1,1) ^ box(0,0,0 2,2,2)", "foo(1)", "cyl(0,0,0 1 1 2)", "", "#3"] {
            assert!(parse(s, &|r| Err(format!("no {r}"))).is_err(), "{s} should fail");
        }
    }
}
