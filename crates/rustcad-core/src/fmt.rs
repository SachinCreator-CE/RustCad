//! Compact, token-cheap text formatting.

use crate::geom::{Shape, V2};

/// Pass as `dec` for the shortest text that reads back to the exact same f64.
pub const EXACT: usize = usize::MAX;

/// Number with up to `dec` decimals, trailing zeros trimmed.
pub fn num(v: f64, dec: usize) -> String {
    if dec == EXACT {
        if v == 0.0 {
            return "0".into();
        }
        let s = format!("{v:?}");
        return s.strip_suffix(".0").map(str::to_string).unwrap_or(s);
    }
    let mut s = format!("{:.*}", dec, v);
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" {
        s = "0".into();
    }
    s
}

pub fn n(v: f64) -> String {
    num(v, 4)
}

/// A measured quantity (length, area, volume): like [`n`], but values too
/// small to show at 4 decimals keep 5 significant digits (`8.7266e-13`)
/// instead of reading as 0.
pub fn qty(v: f64) -> String {
    if v == 0.0 || v.abs() >= 1e-3 || !v.is_finite() {
        return n(v);
    }
    let s = format!("{v:.4e}");
    match s.split_once('e') {
        Some((m, e)) => format!("{}e{e}", num(m.parse().unwrap_or(0.0), 4)),
        None => s,
    }
}

pub fn pt(p: V2, dec: usize) -> String {
    format!("{},{}", num(p.x, dec), num(p.y, dec))
}

/// Compress sorted ids into ranges: [3,4,5,9] -> "3-5,9".
pub fn ids(v: &[u32]) -> String {
    let mut v = v.to_vec();
    v.sort_unstable();
    v.dedup();
    let mut out = String::new();
    let mut i = 0;
    while i < v.len() {
        let start = v[i];
        let mut j = i;
        while j + 1 < v.len() && v[j + 1] == v[j] + 1 {
            j += 1;
        }
        if !out.is_empty() {
            out.push(',');
        }
        if j > i {
            out.push_str(&format!("{}-{}", start, v[j]));
        } else {
            out.push_str(&start.to_string());
        }
        i = j + 1;
    }
    out
}

pub fn quote(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for ch in s.chars() {
        match ch {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Layer names are bare words unless they need quoting: a bare `=x` at the
/// end of a statement would read as a name for the result, and `//`
/// anywhere starts a comment.
pub fn name(s: &str) -> String {
    if s.is_empty() || s.chars().any(|c| c.is_whitespace() || c == ';' || c == '"' || c == '#') || s.starts_with('=') || s.contains("//") {
        quote(s)
    } else {
        s.to_string()
    }
}

/// Canonical command text for a shape (also the .rcad file format).
pub fn shape(s: &Shape, dec: usize) -> String {
    let p = |v: V2| pt(v, dec);
    match s {
        Shape::Line { a, b } => format!("L {} {}", p(*a), p(*b)),
        Shape::Hatch { loops } => {
            let mut o = String::from("H");
            for (k, l) in loops.iter().enumerate() {
                if k > 0 {
                    o.push_str(" /");
                }
                for v in l {
                    o.push(' ');
                    o.push_str(&p(*v));
                }
            }
            o
        }
        Shape::Circle { c, r } => format!("C {} {}", p(*c), num(*r, dec)),
        Shape::Arc { c, r, a0, a1 } => format!("A {} {} {} {}", p(*c), num(*r, dec), num(*a0, dec), num(*a1, dec)),
        Shape::Poly { pts, closed } => {
            let mut o = String::from("PL");
            for v in pts {
                o.push(' ');
                o.push_str(&p(*v));
            }
            if *closed {
                o.push_str(" c");
            }
            o
        }
        Shape::Dim { a, b, off, h } => format!("DIM {} {} {} {}", p(*a), p(*b), num(*off, dec), num(*h, dec)),
        Shape::Solid(so) => format!("S {}", so.expr(dec)),
        Shape::Text { p: at, h, rot, s } => {
            let mut o = format!("T {} {} {}", p(*at), num(*h, dec), quote(s));
            // any rotation that shows at this precision (files keep all of it)
            let r = num(*rot, dec);
            if r != "0" {
                o.push(' ');
                o.push_str(&r);
            }
            o
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_quantities_keep_their_digits() {
        assert_eq!(qty(600.0), "600");
        assert_eq!(qty(0.0), "0");
        assert_eq!(qty(0.00123456), "0.0012");
        assert_eq!(qty(8.72664e-13), "8.7266e-13");
        assert_eq!(qty(1e-15), "1e-15");
        assert_eq!(qty(-2.5e-7), "-2.5e-7");
        // what it prints reads back
        assert_eq!(crate::cmd::num(&qty(8.72664e-13)).unwrap(), 8.7266e-13);
    }
}
