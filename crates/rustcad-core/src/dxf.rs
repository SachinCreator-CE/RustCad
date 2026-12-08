//! Minimal ASCII DXF reader (R12..2018 common entities, blocks/inserts
//! exploded) and an R12 writer that any CAD program can open.

use crate::doc::Doc;
use crate::geom::*;
use crate::solid::V3;
use std::collections::{BTreeMap, HashMap};

type Pair<'a> = (i32, &'a str);

fn pairs(src: &str) -> Result<Vec<Pair<'_>>, String> {
    if src.starts_with("AutoCAD Binary DXF") {
        return Err("binary DXF is not supported; save as ASCII DXF".into());
    }
    let mut v = Vec::new();
    let mut it = src.lines();
    while let Some(code) = it.next() {
        let code = code.trim();
        if code.is_empty() {
            continue;
        }
        let c: i32 = code.parse().map_err(|_| format!("bad DXF group code '{code}'"))?;
        // numbers and names may be padded; text (1, and 3 for MTEXT) keeps its spaces
        let raw = it.next().unwrap_or("");
        let val = if c == 1 || c == 3 { raw.trim_end_matches('\r') } else { raw.trim() };
        v.push((c, val));
    }
    Ok(v)
}

/// Split a pair slice into (type, body) records at each code-0 pair.
fn records<'a, 'b>(p: &'b [Pair<'a>]) -> Vec<(&'a str, &'b [Pair<'a>])> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < p.len() {
        if p[i].0 == 0 {
            let ty = p[i].1;
            let st = i + 1;
            let mut j = st;
            while j < p.len() && p[j].0 != 0 {
                j += 1;
            }
            out.push((ty, &p[st..j]));
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

fn g<'a>(b: &[Pair<'a>], code: i32) -> Option<&'a str> {
    b.iter().find(|(c, _)| *c == code).map(|(_, v)| *v)
}
fn f(b: &[Pair], code: i32) -> Option<f64> {
    g(b, code).and_then(|v| v.parse().ok())
}
fn fd(b: &[Pair], code: i32, d: f64) -> f64 {
    f(b, code).unwrap_or(d)
}
fn xy(b: &[Pair], cx: i32) -> V2 {
    v2(fd(b, cx, 0.0), fd(b, cx + 10, 0.0))
}

/// DXF colour number as read: 1..=255 explicit, 0 by block, 256 by layer.
type Aci = i32;

enum Raw {
    S(String, Shape, Aci),
    I { layer: String, name: String, t: Affine, color: Aci },
}

/// A resolved entity colour.
#[derive(Clone, Debug, PartialEq)]
enum Col {
    ByLayer,
    Aci(u8),
    /// "by block" inside an insert that is itself "by layer": that layer's colour
    LayerOf(String),
}

fn entity_color(b: &[Pair]) -> Aci {
    g(b, 62).and_then(|v| v.parse::<i32>().ok()).map(|c| c.abs()).filter(|c| *c <= 256).unwrap_or(256)
}

/// Boundary loops of a HATCH: polyline paths (with bulges) and edge paths
/// (lines, arcs, elliptic arcs, splines), each chained into a closed loop.
fn hatch_loops(b: &[Pair], st: &mut Stats) -> Vec<Vec<V2>> {
    let mut i = 0;
    let n = b.len();
    let take = |code: i32, i: &mut usize| -> Option<f64> {
        if *i < n && b[*i].0 == code {
            *i += 1;
            b[*i - 1].1.parse().ok()
        } else {
            None
        }
    };
    // skip to the path count
    while i < n && b[i].0 != 91 {
        i += 1;
    }
    let paths = take(91, &mut i).unwrap_or(0.0) as usize;
    let mut loops = Vec::new();
    for _ in 0..paths.min(10_000) {
        while i < n && b[i].0 != 92 {
            i += 1;
        }
        let Some(flag) = take(92, &mut i) else { break };
        let mut pts: Vec<V2> = Vec::new();
        if (flag as i32) & 2 != 0 {
            let has_bulge = take(72, &mut i).unwrap_or(0.0) != 0.0;
            let _closed = take(73, &mut i);
            let nv = take(93, &mut i).unwrap_or(0.0) as usize;
            let mut verts: Vec<(V2, f64)> = Vec::new();
            for _ in 0..nv.min(1_000_000) {
                let (Some(x), Some(y)) = (take(10, &mut i), take(20, &mut i)) else { break };
                // 42 is only written when the path has bulges
                let bulge = if has_bulge { take(42, &mut i).unwrap_or(0.0) } else { 0.0 };
                verts.push((v2(x, y), bulge));
            }
            for k in 0..verts.len() {
                let (p, bl) = verts[k];
                let q = verts[(k + 1) % verts.len()].0;
                if pts.is_empty() {
                    pts.push(p);
                }
                if k + 1 < verts.len() || p.dist(q) > 1e-12 {
                    bulge_pts(p, q, bl, &mut pts);
                }
            }
        } else {
            let ne = take(93, &mut i).unwrap_or(0.0) as usize;
            for _ in 0..ne.min(100_000) {
                let Some(ty) = take(72, &mut i) else { break };
                let mut seg: Vec<V2> = match ty as i32 {
                    1 => {
                        let a = v2(take(10, &mut i).unwrap_or(0.0), take(20, &mut i).unwrap_or(0.0));
                        let c = v2(take(11, &mut i).unwrap_or(0.0), take(21, &mut i).unwrap_or(0.0));
                        vec![a, c]
                    }
                    2 | 3 => {
                        let c = v2(take(10, &mut i).unwrap_or(0.0), take(20, &mut i).unwrap_or(0.0));
                        let (maj, ratio) = if ty as i32 == 3 {
                            let m = v2(take(11, &mut i).unwrap_or(1.0), take(21, &mut i).unwrap_or(0.0));
                            (m, take(40, &mut i).unwrap_or(1.0))
                        } else {
                            let r = take(40, &mut i).unwrap_or(1.0);
                            (v2(r, 0.0), 1.0)
                        };
                        let a0 = take(50, &mut i).unwrap_or(0.0);
                        let a1 = take(51, &mut i).unwrap_or(360.0);
                        let ccw = take(73, &mut i).unwrap_or(1.0) != 0.0;
                        // clockwise edges store mirrored angles
                        let (s0, s1) = if ccw { (a0, a1) } else { (-a0, -a1) };
                        let mut sw = if ccw { s1 - s0 } else { s0 - s1 };
                        while sw <= 1e-9 {
                            sw += 360.0;
                        }
                        let sw = sw.min(360.0);
                        let steps = 64;
                        let minor = maj.perp() * ratio;
                        (0..=steps)
                            .map(|k| {
                                let t = (if ccw { s0 + sw * k as f64 / steps as f64 } else { s0 - sw * k as f64 / steps as f64 }).to_radians();
                                c + maj * t.cos() + minor * t.sin()
                            })
                            .collect()
                    }
                    4 => {
                        let deg = take(94, &mut i).unwrap_or(3.0).max(1.0) as usize;
                        let rational = take(73, &mut i).unwrap_or(0.0) != 0.0;
                        let _periodic = take(74, &mut i);
                        let nk = take(95, &mut i).unwrap_or(0.0) as usize;
                        let nc = take(96, &mut i).unwrap_or(0.0) as usize;
                        let knots: Vec<f64> = (0..nk.min(100_000)).filter_map(|_| take(40, &mut i)).collect();
                        let mut ctl = Vec::new();
                        let mut w = Vec::new();
                        for _ in 0..nc.min(100_000) {
                            let (Some(x), Some(y)) = (take(10, &mut i), take(20, &mut i)) else { break };
                            ctl.push(v2(x, y));
                            if rational {
                                w.push(take(42, &mut i).unwrap_or(1.0));
                            }
                        }
                        let nf = take(97, &mut i).unwrap_or(0.0) as usize;
                        let mut fit = Vec::new();
                        for _ in 0..nf.min(100_000) {
                            let (Some(x), Some(y)) = (take(11, &mut i), take(21, &mut i)) else { break };
                            fit.push(v2(x, y));
                        }
                        for c in [12, 22, 13, 23] {
                            take(c, &mut i);
                        }
                        st.approx += 1;
                        bspline(deg, &ctl, &w, &knots, 16).unwrap_or(if fit.len() >= 2 { fit } else { ctl })
                    }
                    _ => vec![],
                };
                if seg.is_empty() {
                    continue;
                }
                if let Some(last) = pts.last().copied() {
                    if last.dist(*seg.last().unwrap()) < last.dist(seg[0]) {
                        seg.reverse();
                    }
                    if last.dist(seg[0]) < 1e-9 {
                        seg.remove(0);
                    }
                }
                pts.extend(seg);
            }
        }
        // source-object handles that follow each path
        if let Some(ns) = take(97, &mut i) {
            for _ in 0..(ns as usize).min(100_000) {
                if take(330, &mut i).is_none() {
                    break;
                }
            }
        }
        if pts.len() > 2 && pts[0].dist(*pts.last().unwrap()) < 1e-9 {
            pts.pop();
        }
        pts.dedup_by(|a, b| a.dist(*b) < 1e-12);
        if pts.len() >= 3 {
            loops.push(pts);
        }
    }
    loops
}

struct Block {
    base: V2,
    items: Vec<Raw>,
}

#[derive(Default)]
struct Stats {
    skipped: BTreeMap<String, usize>,
    approx: usize,
}

/// Points along a bulged polyline segment p->q (excluding p, including q).
fn bulge_pts(p: V2, q: V2, b: f64, out: &mut Vec<V2>) {
    if b.abs() < 1e-12 {
        out.push(q);
        return;
    }
    let d = q - p;
    let h = d.len() / 2.0;
    if h < 1e-15 {
        out.push(q);
        return;
    }
    let c = p.lerp(q, 0.5) + d.norm().perp() * (h * (1.0 - b * b) / (2.0 * b));
    let r = c.dist(p);
    let theta = 4.0 * b.atan().to_degrees();
    let a0 = (p - c).ang();
    let n = arc_steps(r, theta.abs(), r * 2e-3);
    for k in 1..=n {
        out.push(c + polar(r, a0 + theta * k as f64 / n as f64));
    }
}

fn poly_from(verts: &[(V2, f64)], closed: bool, st: &mut Stats) -> Option<Shape> {
    if verts.len() < 2 {
        return None;
    }
    let bulged = verts.iter().any(|(_, b)| b.abs() > 1e-12);
    if bulged {
        st.approx += 1;
    }
    let mut pts = vec![verts[0].0];
    let n = verts.len();
    for i in 0..n - 1 {
        bulge_pts(verts[i].0, verts[i + 1].0, verts[i].1, &mut pts);
    }
    if closed {
        bulge_pts(verts[n - 1].0, verts[0].0, verts[n - 1].1, &mut pts);
        if bulged || pts.len() > n {
            pts.pop(); // last point equals first
        }
    }
    Some(Shape::Poly { pts, closed })
}

/// Decode AutoCAD text control codes shared by TEXT and MTEXT:
/// `%%c` diameter, `%%d` degree, `%%p` plus-minus, `%%nnn` char code,
/// `%%u`/`%%o` underline/overline toggles (dropped), and `\U+XXXX` escapes.
fn decode_codes(s: &str) -> String {
    let cs: Vec<char> = s.chars().collect();
    let mut o = String::with_capacity(s.len());
    let mut i = 0;
    while i < cs.len() {
        if cs[i] == '%' && cs.get(i + 1) == Some(&'%') {
            match cs.get(i + 2).map(|c| c.to_ascii_lowercase()) {
                Some('c') => o.push('Ø'),
                Some('d') => o.push('°'),
                Some('p') => o.push('±'),
                Some('%') => o.push('%'),
                Some('u') | Some('o') | Some('k') => {}
                Some(d) if d.is_ascii_digit() => {
                    let digits: String = cs[i + 2..].iter().take(3).take_while(|c| c.is_ascii_digit()).collect();
                    if let Some(ch) = digits.parse::<u32>().ok().and_then(char::from_u32) {
                        o.push(ch);
                    }
                    i += 2 + digits.len();
                    continue;
                }
                _ => {
                    o.push('%');
                    i += 1;
                    continue;
                }
            }
            i += 3;
            continue;
        }
        let esc = |i: usize| {
            if cs[i] != '\\' || !matches!(cs.get(i + 1), Some('U') | Some('u')) || cs.get(i + 2) != Some(&'+') {
                return None;
            }
            let hex: String = cs.get(i + 3..i + 7)?.iter().collect();
            u32::from_str_radix(&hex, 16).ok().filter(|_| hex.bytes().all(|b| b.is_ascii_hexdigit()))
        };
        if let Some(u) = esc(i) {
            if let Some(ch) = char::from_u32(u) {
                o.push(ch);
                i += 7;
                continue;
            }
            // a UTF-16 surrogate pair, for characters beyond U+FFFF
            let lo = (i + 7 < cs.len()).then(|| esc(i + 7)).flatten();
            if let Some(ch) = lo.and_then(|lo| char::decode_utf16([u as u16, lo as u16]).next()?.ok()) {
                o.push(ch);
                i += 14;
                continue;
            }
        }
        o.push(cs[i]);
        i += 1;
    }
    o
}

/// TEXT as written, so `decode_codes` (and any CAD program) reads back the
/// very same characters: where a `%%` or `\U+` would be taken as a control
/// code, every `%` goes out as `%%%` and the backslash as `%%092`. The file
/// stays plain ASCII, since R12 readers take 8-bit text in their own code
/// page: Ø ° ± go out as `%%c %%d %%p`, other characters as `\U+XXXX`
/// (beyond U+FFFF as a UTF-16 surrogate pair).
fn encode_codes(s: &str) -> String {
    let unicode = |s: &str| s.contains("\\U+") || s.contains("\\u+");
    let symbol = |c: char| matches!(c, 'Ø' | '°' | '±');
    let t = if s.contains("%%") || unicode(s) || s.chars().any(symbol) {
        s.replace('%', "%%%").replace("\\U+", "%%092U+").replace("\\u+", "%%092u+")
    } else {
        s.to_string()
    };
    if t.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        return t;
    }
    let mut o = String::with_capacity(t.len() + 16);
    let mut u = [0u16; 2];
    for c in t.chars() {
        match c {
            ' '..='~' => o.push(c),
            'Ø' => o.push_str("%%c"),
            '°' => o.push_str("%%d"),
            '±' => o.push_str("%%p"),
            _ => {
                for w in c.encode_utf16(&mut u) {
                    o.push_str(&format!("\\U+{w:04X}"));
                }
            }
        }
    }
    o
}

/// Strip MTEXT formatting. `\P` and `\N` become line breaks, `\~` a space,
/// `\S a^b;` stacked fractions become `a/b`; codes with arguments end at ';'.
fn strip_mtext(s: &str) -> String {
    let s = decode_codes(s);
    let mut o = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' => match it.next() {
                Some('P') | Some('N') => o.push('\n'),
                Some('~') => o.push(' '),
                Some('\\') => o.push('\\'),
                Some('{') => o.push('{'),
                Some('}') => o.push('}'),
                // toggles without arguments
                Some('L' | 'l' | 'O' | 'o' | 'K' | 'k') => {}
                Some('S') => {
                    for ch in it.by_ref() {
                        match ch {
                            ';' => break,
                            '^' | '#' => o.push('/'),
                            ch => o.push(ch),
                        }
                    }
                }
                // codes with an argument: \A1; \C2; \Fname; \H2x; \Q15; \T2; \W0.8; \pxi..;
                Some(_) => {
                    for ch in it.by_ref() {
                        if ch == ';' {
                            break;
                        }
                    }
                }
                None => {}
            },
            '{' | '}' => {}
            c => o.push(c),
        }
    }
    o.lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim().to_string()
}

/// Evaluate a (rational) B-spline by de Boor's algorithm.
fn bspline(deg: usize, ctl: &[V2], w: &[f64], knots: &[f64], per_span: usize) -> Option<Vec<V2>> {
    let n = ctl.len();
    if deg == 0 || n <= deg || knots.len() != n + deg + 1 {
        return None;
    }
    let wt = |i: usize| w.get(i).copied().filter(|v| *v > 0.0).unwrap_or(1.0);
    let (t0, t1) = (knots[deg], knots[n]);
    if t1 <= t0 {
        return None;
    }
    let eval = |t: f64| -> V2 {
        let mut k = deg;
        while k + 1 < n && knots[k + 1] <= t {
            k += 1;
        }
        // homogeneous points (x*w, y*w, w)
        let mut d: Vec<(f64, f64, f64)> = (0..=deg).map(|j| {
            let i = k - deg + j;
            let wi = wt(i);
            (ctl[i].x * wi, ctl[i].y * wi, wi)
        }).collect();
        for r in 1..=deg {
            for j in (r..=deg).rev() {
                let i = k - deg + j;
                let den = knots[i + deg + 1 - r] - knots[i];
                let a = if den.abs() < 1e-15 { 0.0 } else { (t - knots[i]) / den };
                d[j] = (
                    (1.0 - a) * d[j - 1].0 + a * d[j].0,
                    (1.0 - a) * d[j - 1].1 + a * d[j].1,
                    (1.0 - a) * d[j - 1].2 + a * d[j].2,
                );
            }
        }
        let (x, y, ww) = d[deg];
        v2(x / ww, y / ww)
    };
    let spans = (n - deg).max(1);
    let steps = (spans * per_span).clamp(64, 4000);
    Some((0..=steps).map(|i| eval(t0 + (t1 - t0) * i as f64 / steps as f64)).collect())
}

/// Shift justified TEXT from its alignment point to its baseline start.
/// AutoCAD writes the computed start in group 10, so that wins when it
/// differs from the alignment point (group 11).
fn text_start(b: &[Pair], s: &str, h: f64, rot: f64) -> V2 {
    let (hj, vj) = (fd(b, 72, 0.0) as i32, fd(b, 73, 0.0) as i32);
    let p10 = xy(b, 10);
    if (hj == 0 && vj == 0) || g(b, 11).is_none() {
        return p10;
    }
    let p11 = xy(b, 11);
    if hj == 3 || hj == 5 || p10.dist(p11) > 1e-9 * (1.0 + p11.x.abs() + p11.y.abs()) {
        return p10; // aligned/fit run from 10 to 11; otherwise 10 is AutoCAD's computed start
    }
    let w = text_width(s, h);
    let fx = match hj {
        1 | 4 => 0.5,
        2 => 1.0,
        _ => 0.0,
    };
    let fy = match (hj, vj) {
        (4, _) | (_, 2) => 0.5,
        (_, 3) => 1.0,
        _ => 0.0,
    };
    p11 - polar(w * fx, rot) - polar(h * fy, rot + 90.0)
}

fn parse_entities(recs: &[(&str, &[Pair])], st: &mut Stats) -> Vec<Raw> {
    let mut out = Vec::new();
    let mut k = 0;
    while k < recs.len() {
        let (ty, b) = recs[k];
        k += 1;
        if g(b, 67) == Some("1") {
            continue; // paper space
        }
        let layer = g(b, 8).unwrap_or("0").to_string();
        // Extrusion (0,0,-1): the entity's own coordinate system is mirrored in x
        // (AutoCAD's arbitrary-axis rule), as left by MIRROR on arcs, blocks, etc.
        let mir = fd(b, 230, 1.0) < 0.0;
        let ocs = mir && matches!(ty, "ARC" | "CIRCLE" | "LWPOLYLINE" | "POLYLINE" | "SOLID" | "TRACE" | "HATCH" | "TEXT" | "ATTRIB" | "INSERT");
        let flip = Affine::scale_xy(-1.0, 1.0);
        let shape = match ty {
            "LINE" => Some(Shape::Line { a: xy(b, 10), b: xy(b, 11) }),
            "CIRCLE" => Some(Shape::Circle { c: xy(b, 10), r: fd(b, 40, 1.0) }),
            "ARC" => {
                let (c, r) = (xy(b, 10), fd(b, 40, 1.0));
                let (a0, a1) = (norm_deg(fd(b, 50, 0.0)), norm_deg(fd(b, 51, 360.0)));
                Some(if (a0 - a1).abs() < 1e-9 { Shape::Circle { c, r } } else { Shape::Arc { c, r, a0, a1 } })
            }
            "LWPOLYLINE" => {
                let closed = (fd(b, 70, 0.0) as i32) & 1 == 1;
                let mut verts: Vec<(V2, f64)> = Vec::new();
                let mut x = None;
                for (c, v) in b {
                    match c {
                        10 => x = v.parse::<f64>().ok(),
                        20 => {
                            if let (Some(xx), Ok(yy)) = (x, v.parse::<f64>()) {
                                verts.push((v2(xx, yy), 0.0));
                            }
                        }
                        42 => {
                            if let (Some(last), Ok(bv)) = (verts.last_mut(), v.parse::<f64>()) {
                                last.1 = bv;
                            }
                        }
                        _ => {}
                    }
                }
                poly_from(&verts, closed, st)
            }
            "POLYLINE" => {
                let flags = fd(b, 70, 0.0) as i32;
                let mut verts = Vec::new();
                while k < recs.len() && recs[k].0 == "VERTEX" {
                    let vb = recs[k].1;
                    let vf = fd(vb, 70, 0.0) as i32;
                    if vf & 16 == 0 {
                        verts.push((xy(vb, 10), fd(vb, 42, 0.0)));
                    }
                    k += 1;
                }
                if k < recs.len() && recs[k].0 == "SEQEND" {
                    k += 1;
                }
                if flags & (16 | 64) != 0 {
                    *st.skipped.entry("MESH".into()).or_default() += 1;
                    None
                } else {
                    poly_from(&verts, flags & 1 == 1, st)
                }
            }
            "TEXT" | "ATTRIB" => {
                let s = decode_codes(g(b, 1).unwrap_or(""));
                let (h, rot) = (fd(b, 40, 1.0), fd(b, 50, 0.0));
                let p = text_start(b, &s, h, rot);
                (!s.trim().is_empty() && fd(b, 70, 0.0) as i32 & 1 == 0).then(|| Shape::Text { p, h, rot: norm_deg(rot), s })
            }
            "MTEXT" => {
                let mut s = String::new();
                for (c, v) in b {
                    if *c == 3 || *c == 1 {
                        s.push_str(v);
                    }
                }
                let s = strip_mtext(&s);
                let rot = match (f(b, 11), f(b, 21)) {
                    (Some(x), Some(y)) => v2(x, y).ang(),
                    _ => fd(b, 50, 0.0),
                };
                let h = fd(b, 40, 1.0);
                // MTEXT inserts at the top-left by default; shift to baseline.
                let p = xy(b, 10) - polar(h, rot + 90.0);
                (!s.trim().is_empty()).then(|| Shape::Text { p, h, rot: norm_deg(rot), s })
            }
            "ELLIPSE" => {
                let c = xy(b, 10);
                let maj = xy(b, 11);
                let ratio = fd(b, 40, 1.0);
                let (t0, t1) = (fd(b, 41, 0.0), fd(b, 42, std::f64::consts::TAU));
                let mut sw = t1 - t0;
                if sw <= 0.0 {
                    sw += std::f64::consts::TAU;
                }
                // minor axis = extrusion x major: a -Z extrusion (mirrored ellipse) flips it
                let minor = maj.perp() * (ratio * if mir { -1.0 } else { 1.0 });
                let n = 96;
                let pts: Vec<V2> = (0..=n)
                    .map(|i| {
                        let t = t0 + sw * i as f64 / n as f64;
                        c + maj * t.cos() + minor * t.sin()
                    })
                    .collect();
                st.approx += 1;
                let full = (sw - std::f64::consts::TAU).abs() < 1e-9;
                let mut pts = pts;
                if full {
                    pts.pop();
                }
                Some(Shape::Poly { pts, closed: full })
            }
            "SPLINE" => {
                let mut fit = Vec::new();
                let mut ctl = Vec::new();
                let (mut x10, mut x11) = (None, None);
                for (c, v) in b {
                    match c {
                        10 => x10 = v.parse::<f64>().ok(),
                        20 => {
                            if let (Some(x), Ok(y)) = (x10, v.parse::<f64>()) {
                                ctl.push(v2(x, y))
                            }
                        }
                        11 => x11 = v.parse::<f64>().ok(),
                        21 => {
                            if let (Some(x), Ok(y)) = (x11, v.parse::<f64>()) {
                                fit.push(v2(x, y))
                            }
                        }
                        _ => {}
                    }
                }
                let knots: Vec<f64> = b.iter().filter(|(c, _)| *c == 40).filter_map(|(_, v)| v.parse().ok()).collect();
                let weights: Vec<f64> = b.iter().filter(|(c, _)| *c == 41).filter_map(|(_, v)| v.parse().ok()).collect();
                let deg = fd(b, 71, 3.0).max(1.0) as usize;
                let curve = bspline(deg, &ctl, &weights, &knots, 16);
                let pts = match curve {
                    Some(c) => c,
                    None if fit.len() >= 2 => fit,
                    None => ctl,
                };
                st.approx += 1;
                let closed = (fd(b, 70, 0.0) as i32) & 1 == 1;
                let mut pts = pts;
                if closed && pts.len() > 2 && pts[0].dist(*pts.last().unwrap()) < 1e-9 {
                    pts.pop();
                }
                (pts.len() >= 2).then_some(Shape::Poly { pts, closed })
            }
            "INSERT" => {
                let name = g(b, 2).unwrap_or("").to_string();
                let p = xy(b, 10);
                let (sx, sy) = (fd(b, 41, 1.0), fd(b, 42, 1.0));
                let rot = fd(b, 50, 0.0);
                let (nc, nr) = (fd(b, 70, 1.0).max(1.0) as usize, fd(b, 71, 1.0).max(1.0) as usize);
                let (dc, dr) = (fd(b, 44, 0.0), fd(b, 45, 0.0));
                for i in 0..nc.min(1000) {
                    for j in 0..nr.min(1000) {
                        let off = Affine::rotate(rot).apply(v2(dc * i as f64, dr * j as f64));
                        let mut t = Affine::scale_xy(sx, sy).then(&Affine::rotate(rot)).then(&Affine::translate(p + off));
                        if ocs {
                            t = t.then(&flip);
                        }
                        out.push(Raw::I { layer: layer.clone(), name: name.clone(), t, color: entity_color(b) });
                    }
                }
                // attributes follow an INSERT
                None
            }
            "DIMENSION" => {
                if let Some(name) = g(b, 2) {
                    out.push(Raw::I { layer: layer.clone(), name: name.to_string(), t: Affine::ID, color: entity_color(b) });
                }
                None
            }
            "SOLID" | "TRACE" => {
                let (p0, p1, p2, p3) = (xy(b, 10), xy(b, 11), xy(b, 12), g(b, 13).map(|_| xy(b, 13)));
                let mut l = vec![p0, p1];
                match p3 {
                    Some(p3) if p3.dist(p2) > 1e-12 => l.extend([p3, p2]),
                    _ => l.push(p2),
                }
                Some(Shape::Hatch { loops: vec![l] })
            }
            "HATCH" => {
                let loops = hatch_loops(b, st);
                if loops.is_empty() {
                    *st.skipped.entry("HATCH (no boundary)".into()).or_default() += 1;
                    None
                } else if fd(b, 70, 0.0) as i32 & 1 == 1 {
                    Some(Shape::Hatch { loops })
                } else {
                    // pattern hatches: keep the boundary, the pattern itself is not drawn
                    *st.skipped.entry("hatch pattern (boundary kept)".into()).or_default() += 1;
                    let color = entity_color(b);
                    for l in loops {
                        let pl = Shape::Poly { pts: l, closed: true };
                        out.push(Raw::S(layer.clone(), if ocs { pl.transform(&flip) } else { pl }, color));
                    }
                    None
                }
            }
            "SEQEND" | "VERTEX" | "ATTDEF" | "ENDBLK" | "BLOCK" => None,
            other => {
                *st.skipped.entry(other.to_string()).or_default() += 1;
                None
            }
        };
        if let Some(s) = shape {
            let s = if ocs { s.transform(&flip) } else { s };
            out.push(Raw::S(layer, s, entity_color(b)));
        }
    }
    out
}

/// Flatten inserts. Layer "0" inside a block takes the insert's layer and
/// "by block" colours take the insert's colour, as in AutoCAD.
fn expand(items: &[Raw], blocks: &HashMap<String, Block>, t: &Affine, parent: Option<(&str, &Col)>, depth: usize, out: &mut Vec<(String, Shape, Col)>) {
    let resolve = |l: &str| -> String {
        match parent {
            Some((p, _)) if l == "0" => p.to_string(),
            _ => l.to_string(),
        }
    };
    let color = |c: Aci| -> Col {
        match c {
            1..=255 => Col::Aci(c as u8),
            0 => match parent {
                Some((_, pc)) => pc.clone(),
                None => Col::Aci(7),
            },
            _ => Col::ByLayer,
        }
    };
    for r in items {
        match r {
            Raw::S(l, s, c) => out.push((resolve(l), s.transform(t), color(*c))),
            Raw::I { layer, name, t: it, color: c } => {
                if depth > 16 {
                    continue;
                }
                if let Some(b) = blocks.get(&name.to_ascii_uppercase()) {
                    let tt = Affine::translate(-b.base).then(it).then(t);
                    let l = resolve(layer);
                    let pc = match color(*c) {
                        Col::ByLayer => Col::LayerOf(l.clone()),
                        other => other,
                    };
                    expand(&b.items, blocks, &tt, Some((&l, &pc)), depth + 1, out);
                }
            }
        }
    }
}

pub fn read(src: &str) -> Result<(Doc, String), String> {
    let p = pairs(src)?;
    let mut st = Stats::default();
    let mut layers: Vec<(String, u8, bool)> = Vec::new();
    let mut blocks: HashMap<String, Block> = HashMap::new();
    let mut top: Vec<Raw> = Vec::new();
    let mut i = 0;
    while i < p.len() {
        if p[i] == (0, "SECTION") && i + 1 < p.len() && p[i + 1].0 == 2 {
            let name = p[i + 1].1;
            let st0 = i + 2;
            let mut end = st0;
            while end < p.len() && p[end] != (0, "ENDSEC") {
                end += 1;
            }
            let recs = records(&p[st0..end]);
            match name {
                "TABLES" => {
                    for (ty, b) in &recs {
                        if *ty == "LAYER" {
                            if let Some(n) = g(b, 2).filter(|n| !n.trim().is_empty()) {
                                let c = fd(b, 62, 7.0) as i32;
                                let frozen = (fd(b, 70, 0.0) as i32) & 1 == 1;
                                layers.push((n.to_string(), c.unsigned_abs().clamp(1, 255) as u8, c >= 0 && !frozen));
                            }
                        }
                    }
                }
                "BLOCKS" => {
                    let mut k = 0;
                    while k < recs.len() {
                        if recs[k].0 == "BLOCK" {
                            let b = recs[k].1;
                            let bname = g(b, 2).unwrap_or("").to_ascii_uppercase();
                            let base = xy(b, 10);
                            let s = k + 1;
                            let mut e = s;
                            while e < recs.len() && recs[e].0 != "ENDBLK" {
                                e += 1;
                            }
                            let items = parse_entities(&recs[s..e], &mut st);
                            blocks.insert(bname, Block { base, items });
                            k = e + 1;
                        } else {
                            k += 1;
                        }
                    }
                }
                "ENTITIES" => top = parse_entities(&recs, &mut st),
                _ => {}
            }
            i = end + 1;
        } else {
            i += 1;
        }
    }
    let mut flat = Vec::new();
    expand(&top, &blocks, &Affine::ID, None, 0, &mut flat);

    let mut doc = Doc::new();
    for (n, c, on) in &layers {
        let li = doc.ensure_layer(n, Some(*c));
        doc.layers[li].on = *on;
    }
    let total = flat.len();
    for (l, s, col) in flat {
        if !s.is_valid() {
            let why = match &s {
                Shape::Hatch { loops } if hatch_error(loops).is_some() => "hatch too complex to fill",
                _ => "degenerate",
            };
            *st.skipped.entry(why.into()).or_default() += 1;
            continue;
        }
        let l = if l.trim().is_empty() { "0".to_string() } else { l };
        let li = match doc.layer_idx(&l) {
            Some(i) => i,
            None => doc.ensure_layer(&l, None),
        };
        let color = match col {
            Col::ByLayer => 0,
            Col::Aci(c) => c,
            Col::LayerOf(name) if name.eq_ignore_ascii_case(&l) => 0,
            Col::LayerOf(name) => doc.layer_idx(&name).map_or(7, |i| doc.layers[i].color),
        };
        doc.add_full(li, color, s);
    }
    doc.clear_history();
    let mut rep = format!("{total} entities");
    if st.approx > 0 {
        rep.push_str(&format!(", {} approximated", st.approx));
    }
    if !st.skipped.is_empty() {
        let s: Vec<String> = st.skipped.iter().map(|(k, v)| format!("{k}:{v}")).collect();
        rep.push_str(&format!(", skipped {}", s.join(" ")));
    }
    Ok((doc, rep))
}

// -------------------------------------------------------------- write

fn r(v: f64) -> String {
    let s = crate::fmt::num(v, crate::fmt::EXACT);
    if s.contains(['.', 'e']) {
        s
    } else {
        s + ".0"
    }
}

/// R12 layer names: letters, digits, `$ _ -`, at most 31 chars, unique.
fn dxf_layer_names(doc: &Doc) -> Vec<String> {
    let mut used = std::collections::HashSet::new();
    doc.layers
        .iter()
        .map(|l| {
            let mut base: String = l.name.chars().map(|c| if c.is_ascii_alphanumeric() || "$_-".contains(c) { c } else { '_' }).take(31).collect();
            if base.is_empty() {
                base.push('_');
            }
            let mut name = base.clone();
            let mut k = 1;
            while !used.insert(name.to_ascii_uppercase()) {
                k += 1;
                let suf = format!("_{k}");
                name = format!("{}{suf}", &base[..base.len().min(31 - suf.len())]);
            }
            name
        })
        .collect()
}

/// DXF text being written, one group code and value per line pair.
struct Out(String);

impl Out {
    fn w(&mut self, code: i32, v: &str) {
        self.0.push_str(&code.to_string());
        self.0.push('\n');
        self.0.push_str(v);
        self.0.push('\n');
    }
    /// Point number `k` (codes 10+k, 20+k, 30+k).
    fn pt(&mut self, k: i32, x: f64, y: f64, z: f64) {
        self.w(10 + k, &r(x));
        self.w(20 + k, &r(y));
        self.w(30 + k, &r(z));
    }
    /// Start an entity: type, layer and own colour (left out = by layer).
    fn ent(&mut self, ty: &str, layer: &str, col: u8) {
        self.w(0, ty);
        self.w(8, layer);
        if col != 0 {
            self.w(62, &col.to_string());
        }
    }
}

/// Invisible-edge flags (group 70) for a solid's triangles, written as
/// corners t0 t1 t2 t2: the diagonal two coplanar neighbours share inside a
/// fan (one face split into triangles) is hidden in both, so wireframe
/// views show a face's own edges only. Edge 1 runs t0->t1, edge 4 t2->t0.
fn hidden_edges(tris: &[[V3; 3]]) -> Vec<u8> {
    let nrm = |t: &[V3; 3]| (t[1] - t[0]).cross(t[2] - t[0]).norm();
    let mut f = vec![0u8; tris.len()];
    for i in 1..tris.len() {
        let (a, b) = (&tris[i - 1], &tris[i]);
        if b[0] == a[0] && b[1] == a[2] && nrm(a).dot(nrm(b)) > 1.0 - 1e-9 {
            f[i - 1] |= 8;
            f[i] |= 1;
        }
    }
    f
}

pub fn write(doc: &Doc) -> String {
    let lnames = dxf_layer_names(doc);
    let mut o = Out(String::with_capacity(64 * doc.len() + 1024));
    let bb = doc.bbox(false);
    let (mn, mx) = if bb.is_empty() { (V2::default(), V2::default()) } else { (bb.min, bb.max) };
    // 2D objects lie at z = 0; solids add their height
    let (mut z0, mut z1) = (0.0f64, 0.0f64);
    for (i, e) in doc.ents().enumerate() {
        let (lo, hi) = match &e.shape {
            Shape::Solid(s) => {
                let b = s.bbox3();
                if b.is_empty() {
                    continue;
                }
                (b.min.z, b.max.z)
            }
            _ => (0.0, 0.0),
        };
        (z0, z1) = if i == 0 { (lo, hi) } else { (z0.min(lo), z1.max(hi)) };
    }
    o.w(0, "SECTION");
    o.w(2, "HEADER");
    o.w(9, "$ACADVER");
    o.w(1, "AC1009");
    o.w(9, "$EXTMIN");
    o.pt(0, mn.x, mn.y, z0);
    o.w(9, "$EXTMAX");
    o.pt(0, mx.x, mx.y, z1);
    o.w(0, "ENDSEC");
    o.w(0, "SECTION");
    o.w(2, "TABLES");
    o.w(0, "TABLE");
    o.w(2, "LTYPE");
    o.w(70, "1");
    o.w(0, "LTYPE");
    o.w(2, "CONTINUOUS");
    o.w(70, "0");
    o.w(3, "Solid line");
    o.w(72, "65");
    o.w(73, "0");
    o.w(40, "0.0");
    o.w(0, "ENDTAB");
    o.w(0, "TABLE");
    o.w(2, "LAYER");
    o.w(70, &doc.layers.len().to_string());
    for (l, nm) in doc.layers.iter().zip(&lnames) {
        o.w(0, "LAYER");
        o.w(2, nm);
        o.w(70, "0");
        let c = l.color as i32;
        o.w(62, &(if l.on { c } else { -c }).to_string());
        o.w(6, "CONTINUOUS");
    }
    o.w(0, "ENDTAB");
    o.w(0, "ENDSEC");
    o.w(0, "SECTION");
    o.w(2, "ENTITIES");
    for e in doc.ents() {
        let (ln, col) = (lnames[e.layer].as_str(), e.color);
        if let Shape::Solid(so) = &e.shape {
            // real 3D: one 3DFACE per triangle (corner 4 repeats corner 3)
            let tris = so.mesh().tris;
            for (t, hid) in tris.iter().zip(hidden_edges(&tris)) {
                o.ent("3DFACE", ln, col);
                for (k, p) in [t[0], t[1], t[2], t[2]].iter().enumerate() {
                    o.pt(k as i32, p.x, p.y, p.z);
                }
                if hid != 0 {
                    o.w(70, &hid.to_string());
                }
            }
            continue;
        }
        // dimensions go out as their plain lines and label text
        let flat = e.shape.flat();
        let parts: &[Shape] = match &flat {
            Some(v) => v,
            None => std::slice::from_ref(&e.shape),
        };
        for shape in parts {
            match shape {
                Shape::Line { a, b } => {
                    o.ent("LINE", ln, col);
                    o.pt(0, a.x, a.y, 0.0);
                    o.pt(1, b.x, b.y, 0.0);
                }
                Shape::Circle { c, r: rad } => {
                    o.ent("CIRCLE", ln, col);
                    o.pt(0, c.x, c.y, 0.0);
                    o.w(40, &r(*rad));
                }
                Shape::Arc { c, r: rad, a0, a1 } => {
                    o.ent("ARC", ln, col);
                    o.pt(0, c.x, c.y, 0.0);
                    o.w(40, &r(*rad));
                    o.w(50, &r(*a0));
                    o.w(51, &r(*a1));
                }
                Shape::Poly { pts, closed } => {
                    o.ent("POLYLINE", ln, col);
                    o.w(66, "1");
                    o.pt(0, 0.0, 0.0, 0.0);
                    o.w(70, if *closed { "1" } else { "0" });
                    for p in pts {
                        o.ent("VERTEX", ln, col);
                        o.pt(0, p.x, p.y, 0.0);
                    }
                    o.ent("SEQEND", ln, col);
                }
                Shape::Hatch { loops } => {
                    // R12 has no HATCH: write the fill as SOLID trapezoids (corner order 1,2,4,3)
                    for q in trapezoids(loops) {
                        o.ent("SOLID", ln, col);
                        for (k, p) in [q[0], q[1], q[3], q[2]].iter().enumerate() {
                            o.pt(k as i32, p.x, p.y, 0.0);
                        }
                    }
                }
                Shape::Text { p, h, rot, s } => {
                    // R12 has no MTEXT: one TEXT per line, stepped down by the line pitch
                    for (k, line) in s.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
                        let q = *p - polar(TEXT_LINE_PITCH * h * k as f64, rot + 90.0);
                        o.ent("TEXT", ln, col);
                        o.pt(0, q.x, q.y, 0.0);
                        o.w(40, &r(*h));
                        o.w(1, &encode_codes(line));
                        if rot.abs() > 1e-12 {
                            o.w(50, &r(*rot));
                        }
                    }
                }
                // flat parts are plain shapes
                Shape::Dim { .. } | Shape::Solid(_) => {}
            }
        }
    }
    o.w(0, "ENDSEC");
    o.w(0, "EOF");
    o.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd;

    #[test]
    fn dxf_roundtrip() {
        let mut d = Doc::new();
        cmd::run(&mut d, "LA walls 1; R 0,0 10,5; LA 0; C 3,3 1; A 0,0 2 10 80; T 0,0 1 \"hi\"; L 0,0 1,1");
        let s = write(&d);
        let (d2, rep) = read(&s).unwrap();
        assert_eq!(d2.len(), 5, "{rep}");
        assert_eq!(crate::io::to_rcad(&d2), crate::io::to_rcad(&d));
    }

    #[test]
    fn dimension_goes_out_as_plain_lines_and_text() {
        let mut d = Doc::new();
        let out = cmd::run(&mut d, "CO 3; DIM 0,0 0,50 -8 2");
        assert!(out.ok, "{}", out.text);
        let s = write(&d);
        assert!(!s.contains("DIMENSION"), "{s}");
        let (d2, rep) = read(&s).unwrap();
        let parts = d.ents().next().unwrap().shape.flat().unwrap();
        assert_eq!(d2.len(), parts.len(), "{rep}");
        assert!(d2.ents().all(|e| e.color == 3));
        let Some(Shape::Text { p, h, rot, s: label }) = d2.ents().find(|e| matches!(e.shape, Shape::Text { .. })).map(|e| e.shape.clone()) else { panic!("{rep}") };
        let Some(Shape::Text { p: p0, .. }) = parts.last().cloned() else { panic!() };
        assert_eq!(label, "50");
        assert!(p.dist(p0) < 1e-9 && (h - 2.0).abs() < 1e-12 && (rot - 90.0).abs() < 1e-9, "{p:?} {h} {rot}");
    }

    #[test]
    fn solids_go_out_as_3dfaces_and_read_back_without_error() {
        let mut d = Doc::new();
        let out = cmd::run(&mut d, "S box(0,0,0 100,60,20) - cyl(25,30,-10 10 40) =p; DIM 0,0 100,0 -10; L 0,0 5,5");
        assert!(out.ok, "{}", out.text);
        let tris = match &d.ents().next().unwrap().shape {
            Shape::Solid(so) => so.mesh().tris.len(),
            _ => panic!(),
        };
        let s = write(&d);
        assert_eq!(s.matches("\n3DFACE\n").count(), tris);
        // heights reach the header extents: z from 0 (the box floor) to 20
        let ext_z = |k: &str| {
            let h = &s[s.find(k).unwrap()..];
            let i = h.find("\n30\n").unwrap() + 4;
            h[i..].lines().next().unwrap().parse::<f64>().unwrap()
        };
        assert_eq!((ext_z("$EXTMIN"), ext_z("$EXTMAX")), (0.0, 20.0), "{s}");
        // a box's side splits into two triangles: their shared diagonal is hidden
        assert!(s.contains("\n70\n8\n") && s.contains("\n70\n1\n"), "{s}");
        let (d2, rep) = read(&s).unwrap();
        assert!(rep.contains(&format!("3DFACE:{tris}")), "{rep}");
        // the dimension's 6 parts and the line come back as plain geometry
        assert_eq!(d2.len(), 7, "{rep}");
        assert!(d2.ents().all(|e| e.shape.flat().is_none()));
    }

    #[test]
    fn block_insert_and_bulge() {
        let src = "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nB1\n10\n1\n20\n0\n0\nLINE\n8\n0\n10\n1\n20\n0\n11\n2\n21\n0\n0\nENDBLK\n0\nENDSEC\n\
0\nSECTION\n2\nENTITIES\n0\nINSERT\n8\nL1\n2\nB1\n10\n10\n20\n10\n50\n90\n\
0\nLWPOLYLINE\n8\n0\n90\n2\n70\n0\n10\n0\n20\n0\n42\n1\n10\n2\n20\n0\n0\nENDSEC\n0\nEOF\n";
        let (d, rep) = read(src).unwrap();
        assert_eq!(d.len(), 2, "{rep}");
        let e = d.ents().next().unwrap();
        assert_eq!(d.layers[e.layer].name, "L1");
        if let Shape::Line { a, b } = &e.shape {
            assert!((a.dist(v2(10.0, 10.0))) < 1e-9 && b.dist(v2(10.0, 11.0)) < 1e-9, "{a:?} {b:?}");
        } else {
            panic!()
        }
    }

    fn dxf(body: &str) -> String {
        format!("0\nSECTION\n2\nENTITIES\n{body}0\nENDSEC\n0\nEOF\n")
    }

    #[test]
    fn text_codes_and_mtext() {
        let src = dxf("0\nTEXT\n8\n0\n10\n0\n20\n0\n40\n2.5\n1\n%%c20 %%p0.1 90%%d \\U+00E9 100%%%\n\
0\nMTEXT\n8\n0\n10\n0\n20\n50\n40\n2\n1\n{\\fArial|b1;Line one}\\PSecond\\~line \\S1^2; ~tilde\n");
        let (d, _) = read(&src).unwrap();
        let texts: Vec<String> = d.ents().filter_map(|e| if let Shape::Text { s, .. } = &e.shape { Some(s.clone()) } else { None }).collect();
        assert_eq!(texts[0], "Ø20 ±0.1 90° é 100%");
        assert_eq!(texts[1], "Line one\nSecond line 1/2 ~tilde");
    }

    #[test]
    fn text_with_control_code_lookalikes_and_spaces_round_trips() {
        let texts = ["50%%d off", "  indented  ", "\\U+0041 x", "5%\\U+0041", "%%%5 %%c", "100%", "a\\u+00e9%%"];
        let mut d = Doc::new();
        for (i, t) in texts.iter().enumerate() {
            d.add(Shape::Text { p: v2(0.0, 10.0 * i as f64), h: 2.0, rot: 0.0, s: t.to_string() });
        }
        let (d2, rep) = read(&write(&d)).unwrap();
        assert!(!rep.contains("skipped"), "{rep}");
        let back: Vec<String> = d2.ents().filter_map(|e| if let Shape::Text { s, .. } = &e.shape { Some(s.clone()) } else { None }).collect();
        let want: Vec<String> = d.ents().filter_map(|e| if let Shape::Text { s, .. } = &e.shape { Some(s.clone()) } else { None }).collect();
        assert_eq!(back, want);
        assert_eq!(want[2], "\\U+0041 x");
        // what other programs see: plain text stays plain
        assert!(write(&d).contains("\n1\n100%\n"));
    }

    #[test]
    fn non_ascii_text_goes_out_as_ascii_codes() {
        let texts = ["Ø20 90° ±0.1", "5%Ø", "%%c Ø \\U+0041 °F", "é\tµ — 中 😀", "100%", "\\U+D83D lone"];
        let mut d = Doc::new();
        for (i, t) in texts.iter().enumerate() {
            d.add(Shape::Text { p: v2(0.0, 10.0 * i as f64), h: 2.0, rot: 0.0, s: t.to_string() });
        }
        let s = write(&d);
        assert!(s.bytes().all(|b| b == b'\n' || (b' '..=b'~').contains(&b)), "an R12 file is plain ASCII");
        assert!(s.contains("\n1\n%%c20 90%%d %%p0.1\n"), "{s}");
        assert!(s.contains("\n1\n\\U+00E9\\U+0009\\U+00B5 \\U+2014 \\U+4E2D \\U+D83D\\U+DE00\n"), "{s}");
        assert!(s.contains("\n1\n100%\n"));
        let (d2, rep) = read(&s).unwrap();
        assert!(!rep.contains("skipped"), "{rep}");
        let back: Vec<String> = d2.ents().filter_map(|e| if let Shape::Text { s, .. } = &e.shape { Some(s.clone()) } else { None }).collect();
        assert_eq!(back, texts);
    }

    #[test]
    fn hatch_with_a_hole_on_its_outline_round_trips_cleanly() {
        let mut d = Doc::new();
        cmd::run(&mut d, "H 0,0 10,0 10,10 0,10 / 0,0 5,0 5,5 0,5");
        let s = write(&d);
        assert_eq!(s.matches("\nSOLID\n").count(), 2, "{s}");
        let (d2, rep) = read(&s).unwrap();
        assert!(!rep.contains("skipped"), "{rep}");
        let area: f64 = d2.ents().filter_map(|e| e.shape.area()).sum();
        assert!((area - 75.0).abs() < 1e-9, "{area}");
    }

    #[test]
    fn self_crossing_hatch_exports_as_its_even_odd_fill() {
        let mut d = Doc::new();
        cmd::run(&mut d, "H 8,1 7,9 1,2 0,9 8,2");
        let (d2, rep) = read(&write(&d)).unwrap();
        assert!(!rep.contains("skipped"), "{rep}");
        let area: f64 = d2.ents().filter_map(|e| e.shape.area()).sum();
        assert!((area - 24.140350877192983).abs() < 1e-6, "{area}");
    }

    #[test]
    fn justified_text_lands_at_its_start() {
        // centred text: only the alignment point is meaningful (10 = 11)
        let src = dxf("0\nTEXT\n8\n0\n10\n50\n20\n0\n11\n50\n21\n0\n40\n10\n1\nABCD\n72\n1\n");
        let (d, _) = read(&src).unwrap();
        let Shape::Text { p, .. } = &d.ents().next().unwrap().shape else { panic!() };
        assert!((p.x - (50.0 - 0.5 * text_width("ABCD", 10.0))).abs() < 1e-9, "{p:?}");
        // AutoCAD-style: 10 is the computed start and wins
        let src = dxf("0\nTEXT\n8\n0\n10\n38\n20\n0\n11\n50\n21\n0\n40\n10\n1\nABCD\n72\n1\n");
        let (d, _) = read(&src).unwrap();
        let Shape::Text { p, .. } = &d.ents().next().unwrap().shape else { panic!() };
        assert_eq!(p.x, 38.0);
    }

    #[test]
    fn spline_follows_the_curve_not_the_control_polygon() {
        // clamped quadratic: control points (0,0) (10,10) (20,0); midpoint of curve is (10,5)
        let src = dxf("0\nSPLINE\n8\n0\n71\n2\n40\n0\n40\n0\n40\n0\n40\n1\n40\n1\n40\n1\n10\n0\n20\n0\n10\n10\n20\n10\n10\n20\n20\n0\n");
        let (d, _) = read(&src).unwrap();
        let Shape::Poly { pts, .. } = &d.ents().next().unwrap().shape else { panic!() };
        let top = pts.iter().map(|p| p.y).fold(f64::MIN, f64::max);
        assert!((top - 5.0).abs() < 1e-6, "peak {top}");
        assert_eq!(pts[0], v2(0.0, 0.0));
        assert_eq!(*pts.last().unwrap(), v2(20.0, 0.0));
    }

    #[test]
    fn full_turn_arc_becomes_circle() {
        let (d, _) = read(&dxf("0\nARC\n8\n0\n10\n0\n20\n0\n40\n5\n50\n0\n51\n360\n")).unwrap();
        assert!(matches!(d.ents().next().unwrap().shape, Shape::Circle { .. }));
    }

    #[test]
    fn layer_names_are_sanitized_and_unique() {
        let mut d = Doc::new();
        cmd::run(&mut d, "LA \"a/b;c\"; L 0,0 1,1; LA a_b_c; L 0,0 2,2; LA \"my walls\"; T 0,0 1 \"one\\ntwo\"");
        let out = write(&d);
        assert!(out.contains("\n2\na_b_c\n") && out.contains("\n2\na_b_c_2\n") && out.contains("\n2\nmy_walls\n"), "{out}");
        assert!(!out.contains("a/b;c"));
        let (d2, _) = read(&out).unwrap();
        assert_eq!(d2.ents().filter(|e| matches!(e.shape, Shape::Text { .. })).count(), 2, "one TEXT per line");
    }

    fn sq(x0: f64, y0: f64, s: f64) -> String {
        format!("92\n2\n72\n0\n73\n1\n93\n4\n10\n{x0}\n20\n{y0}\n10\n{}\n20\n{y0}\n10\n{}\n20\n{}\n10\n{x0}\n20\n{}\n97\n0\n", x0 + s, x0 + s, y0 + s, y0 + s)
    }

    #[test]
    fn solid_hatch_with_hole_solid_and_colours() {
        let src = dxf(&format!(
            "0\nHATCH\n8\n0\n62\n1\n10\n0\n20\n0\n70\n1\n91\n2\n{}{}75\n0\n76\n1\n98\n0\n\
0\nSOLID\n8\n0\n10\n20\n20\n0\n11\n22\n21\n0\n12\n20\n22\n2\n13\n22\n23\n2\n\
0\nHATCH\n8\n0\n10\n0\n20\n0\n70\n0\n91\n1\n{}75\n0\n76\n1\n98\n0\n",
            sq(0.0, 0.0, 10.0),
            sq(3.0, 3.0, 4.0),
            sq(30.0, 0.0, 5.0)
        ));
        let (d, rep) = read(&src).unwrap();
        let es: Vec<_> = d.ents().collect();
        assert_eq!(es.len(), 3, "{rep}");
        assert!(matches!(&es[0].shape, Shape::Hatch { loops } if loops.len() == 2));
        assert!((es[0].shape.area().unwrap() - 84.0).abs() < 1e-9, "hole is subtracted");
        assert_eq!(es[0].color, 1);
        assert!(es[0].shape.dist_to(v2(5.0, 5.0)) > 0.5, "the hole is not inside the fill");
        assert_eq!(es[0].shape.dist_to(v2(1.0, 1.0)), 0.0);
        assert!((es[1].shape.area().unwrap() - 4.0).abs() < 1e-9, "SOLID corner order 1,2,4,3");
        assert_eq!(es[1].color, 0, "no 62 = by layer");
        assert!(matches!(&es[2].shape, Shape::Poly { closed: true, .. }), "pattern hatch keeps its outline");
    }

    #[test]
    fn byblock_takes_the_insert_colour() {
        let src = "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nB\n10\n0\n20\n0\n0\nLINE\n8\n0\n62\n0\n10\n0\n20\n0\n11\n1\n21\n0\n\
0\nLINE\n8\n0\n62\n5\n10\n0\n20\n0\n11\n0\n21\n1\n0\nENDBLK\n0\nENDSEC\n\
0\nSECTION\n2\nENTITIES\n0\nINSERT\n8\n0\n62\n3\n2\nB\n10\n0\n20\n0\n0\nENDSEC\n0\nEOF\n";
        let (d, rep) = read(src).unwrap();
        let cols: Vec<u8> = d.ents().map(|e| e.color).collect();
        assert_eq!(cols, vec![3, 5], "{rep}");
    }

    #[test]
    fn mirrored_entities_use_their_extrusion() {
        // extrusion (0,0,-1): OCS x points the other way
        let src = dxf("0\nARC\n8\n0\n10\n10\n20\n0\n40\n1\n50\n0\n51\n90\n230\n-1\n\
0\nELLIPSE\n8\n0\n10\n0\n20\n0\n11\n10\n21\n0\n40\n0.5\n41\n0\n42\n1.5707963267948966\n230\n-1\n");
        let (d, rep) = read(&src).unwrap();
        let es: Vec<_> = d.ents().collect();
        assert_eq!(es.len(), 2, "{rep}");
        let Shape::Arc { c, a0, a1, .. } = es[0].shape else { panic!("{:?}", es[0].shape) };
        assert!(c.dist(v2(-10.0, 0.0)) < 1e-9 && (a0 - 90.0).abs() < 1e-9 && (a1 - 180.0).abs() < 1e-9, "{c:?} {a0} {a1}");
        // ellipse quarter runs from (10,0) to (0,-5), below the x axis
        let pts = es[1].shape.polylines(0.01).concat();
        assert!(pts.first().unwrap().dist(v2(10.0, 0.0)) < 1e-9 && pts.last().unwrap().dist(v2(0.0, -5.0)) < 1e-9, "{pts:?}");
        assert!(pts.iter().all(|p| p.y <= 1e-9));
    }
}
