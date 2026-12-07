//! SVG export: y flipped, colours for a white background. An object's
//! lines, polylines and arcs share one `<path>` (arcs stay true arcs);
//! circles, fills and text are elements of their own. Dimensions and solids
//! are drawn from their flat 2D parts: extension and dimension lines, ticks
//! and the measured label; a solid's top-view outlines.

use crate::doc::Doc;
use crate::geom::*;
use crate::{aci, fmt};

/// Text for XML content and attributes; control characters XML can't carry are dropped.
fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            c if c < ' ' && c != '\t' => {}
            c => o.push(c),
        }
    }
    o
}

/// How one object is drawn.
struct Look {
    /// Colour of its text and fills.
    col: String,
    /// ` stroke="#rrggbb"` when the object has its own colour; else the layer group's applies.
    st: String,
    /// Decimals for coordinates.
    dec: usize,
}

impl Look {
    fn n(&self, v: f64) -> String {
        fmt::num(v, self.dec)
    }
    /// A point on the y-down page.
    fn p(&self, v: V2) -> String {
        format!("{},{}", self.n(v.x), self.n(-v.y))
    }
}

/// Write `s`: strokes gather in the path data `d`, other elements in `els`.
fn put(d: &mut String, els: &mut String, s: &Shape, k: &Look) {
    match s {
        Shape::Line { a, b } => d.push_str(&format!("M{}L{}", k.p(*a), k.p(*b))),
        Shape::Poly { pts, closed } => {
            for (i, q) in pts.iter().enumerate() {
                d.push(if i == 0 { 'M' } else { 'L' });
                d.push_str(&k.p(*q));
            }
            if *closed {
                d.push('Z');
            }
        }
        Shape::Arc { c, r, a0, a1 } => {
            // counter-clockwise turns clockwise on the y-down page (sweep flag 0);
            // over 180° it goes in two halves, so the large-arc flag stays 0
            let sw = sweep(*a0, *a1);
            let halves = if sw > 180.0 { 2 } else { 1 };
            d.push_str(&format!("M{}", k.p(*c + polar(*r, *a0))));
            for i in 1..=halves {
                let e = *c + polar(*r, a0 + sw * i as f64 / halves as f64);
                d.push_str(&format!("A{},{} 0 0 0 {}", k.n(*r), k.n(*r), k.p(e)));
            }
        }
        Shape::Circle { c, r } => {
            els.push_str(&format!("<circle cx=\"{}\" cy=\"{}\" r=\"{}\"{} vector-effect=\"non-scaling-stroke\"/>\n", k.n(c.x), k.n(-c.y), k.n(*r), k.st));
        }
        Shape::Hatch { loops } => {
            let mut f = String::new();
            for l in loops {
                for (i, q) in l.iter().enumerate() {
                    f.push(if i == 0 { 'M' } else { 'L' });
                    f.push_str(&k.p(*q));
                }
                f.push('Z');
            }
            els.push_str(&format!("<path d=\"{f}\" fill=\"{}\" fill-rule=\"evenodd\" stroke=\"none\"/>\n", k.col));
        }
        Shape::Text { p, h, rot, s } => {
            let (x, y) = (k.n(p.x), k.n(-p.y));
            // further lines step down the page; the rotation turns them all
            let body: String = if s.contains('\n') {
                s.lines()
                    .enumerate()
                    .filter(|(_, l)| !l.trim().is_empty())
                    .map(|(i, l)| format!("<tspan x=\"{x}\" y=\"{}\">{}</tspan>", k.n(-p.y + h * TEXT_LINE_PITCH * i as f64), esc(l)))
                    .collect()
            } else {
                esc(s)
            };
            let r = norm_deg(*rot);
            let turn = if r > 1e-9 { format!(" transform=\"rotate({} {x} {y})\"", fmt::num(-r, 6)) } else { String::new() };
            // cap height h is about 0.71 of the font size
            els.push_str(&format!("<text x=\"{x}\" y=\"{y}\" font-size=\"{}\" fill=\"{}\" stroke=\"none\"{turn}>{body}</text>\n", k.n(h * 1.4), k.col));
        }
        Shape::Dim { .. } | Shape::Solid(_) => {
            for part in s.flat().unwrap_or_default() {
                put(d, els, &part, k);
            }
        }
    }
}

pub fn to_svg(doc: &Doc) -> String {
    // frame everything drawn, cut-away outlines of solids included
    let mut bb = BBox::empty();
    for e in doc.ents().filter(|e| doc.visible(e)) {
        bb.union(&e.shape.draw_bbox());
    }
    if bb.is_empty() {
        bb = BBox::of(V2::default(), v2(100.0, 100.0));
    }
    let sz = bb.size();
    let ext = sz.x.max(sz.y).max(1e-6);
    let m = ext * 0.03;
    // about a millionth of the drawing: 4 decimals from 1 unit up, more for tiny drawings
    let dec = (4.0 - ext.log10().floor()).clamp(4.0, 12.0) as usize;
    let n = |v: f64| fmt::num(v, dec);
    let (x0, y0) = (n(bb.min.x - m), n(-(bb.max.y + m)));
    let mut o = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{x0} {y0} {} {}\" fill=\"none\" stroke-width=\"1\" font-family=\"sans-serif\" xml:space=\"preserve\">\n<rect x=\"{x0}\" y=\"{y0}\" width=\"100%\" height=\"100%\" fill=\"white\"/>\n",
        n(sz.x + 2.0 * m),
        n(sz.y + 2.0 * m),
    );
    for (li, l) in doc.layers.iter().enumerate() {
        let mut ents = doc.ents().filter(|e| e.layer == li).peekable();
        if !l.on || ents.peek().is_none() {
            continue;
        }
        let lcol = aci::hex(l.color, false);
        o.push_str(&format!("<g id=\"{}\" stroke=\"{lcol}\">\n", esc(&l.name)));
        for e in ents {
            // an own colour overrides the layer group's stroke
            let k = if e.color != 0 {
                let c = aci::hex(e.color, false);
                Look { st: format!(" stroke=\"{c}\""), col: c, dec }
            } else {
                Look { col: lcol.clone(), st: String::new(), dec }
            };
            let (mut d, mut els) = (String::new(), String::new());
            put(&mut d, &mut els, &e.shape, &k);
            if !d.is_empty() {
                o.push_str(&format!("<path d=\"{d}\"{} vector-effect=\"non-scaling-stroke\"/>\n", k.st));
            }
            o.push_str(&els);
        }
        o.push_str("</g>\n");
    }
    o.push_str("</svg>\n");
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd;

    fn svg(src: &str) -> String {
        let mut d = Doc::new();
        let out = cmd::run(&mut d, src);
        assert!(out.ok, "{}", out.text);
        to_svg(&d)
    }

    /// Every element is closed in order, and no stray '<' or '>' is left in text.
    fn well_formed(s: &str) -> bool {
        let mut open: Vec<&str> = Vec::new();
        let mut rest = s;
        while let Some(i) = rest.find(['<', '>']) {
            if rest.as_bytes()[i] == b'>' {
                return false;
            }
            let Some(j) = rest[i..].find('>').map(|j| i + j) else { return false };
            let tag = &rest[i + 1..j];
            if tag.contains('<') {
                return false;
            }
            if let Some(name) = tag.strip_prefix('/') {
                if open.pop() != Some(name) {
                    return false;
                }
            } else if !tag.ends_with('/') {
                open.push(tag.split_whitespace().next().unwrap_or(""));
            }
            rest = &rest[j + 1..];
        }
        open.is_empty()
    }

    fn paths(s: &str) -> Vec<&str> {
        s.lines().filter(|l| l.starts_with("<path d=")).collect()
    }

    #[test]
    fn dimension_draws_its_lines_ticks_and_label() {
        let s = svg("DIM 0,0 100,0 10 3");
        assert!(s.contains(">100</text>"), "{s}");
        let p = paths(&s);
        assert_eq!(p.len(), 1, "{s}");
        // two extension lines, the dimension line and two ticks, all in one path
        assert_eq!(p[0].matches('M').count(), 5, "{s}");
        assert!(p[0].contains("M0,-10L100,-10"), "dimension line 10 above: {s}");
        assert!(well_formed(&s), "{s}");
    }

    #[test]
    fn vertical_dimension_label_reads_upward() {
        let s = svg("DIM 0,0 0,50 -8 2");
        assert!(s.contains(">50</text>") && s.contains("transform=\"rotate(-90 "), "{s}");
    }

    #[test]
    fn solid_shows_its_plan_outlines() {
        let s = svg("S box(0,0,0 100,60,20) - cyl(25,30,-10 10 40)");
        assert!(s.contains("<path d=\"M0,0L100,0L100,-60L0,-60Z\""), "{s}");
        assert!(s.contains("<circle cx=\"25\" cy=\"-30\" r=\"10\""), "{s}");
        assert!(well_formed(&s), "{s}");
    }

    #[test]
    fn view_box_holds_cut_away_outlines() {
        // the notch's circle reaches x=120 and y=10..50, past the 100x60 box
        let s = svg("S box(0,0,0 100,60,20) - cyl(100,30,-10 20 40)");
        assert!(s.contains("<circle cx=\"100\" cy=\"-30\" r=\"20\""), "{s}");
        let vb: Vec<f64> = s.split("viewBox=\"").nth(1).unwrap().split('"').next().unwrap().split(' ').map(|v| v.parse().unwrap()).collect();
        assert!(vb[0] < 0.0 && vb[0] + vb[2] > 120.0, "{vb:?}");
        assert!(vb[1] < -60.0 && vb[1] + vb[3] > 0.0, "{vb:?}");
    }

    #[test]
    fn solid_with_its_overall_dimensions() {
        let s = svg("BOX 0,0 100,60 20 =p; AD #p; T 0,-20 5 \"x\"");
        assert!(s.contains("<path d=\"M0,0L100,0L100,-60L0,-60Z\""), "{s}");
        assert!(s.contains(">100</text>") && s.contains(">60</text>") && s.contains(">x</text>"), "{s}");
        // outline, two dimensions: three paths and three labels
        assert_eq!((paths(&s).len(), s.matches("<text ").count()), (3, 3), "{s}");
        assert!(well_formed(&s), "{s}");
    }

    #[test]
    fn every_part_takes_the_object_colour() {
        let s = svg("CO 1; DIM 0,0 100,0; CO 0; LA blue 5; AD #1");
        let own: Vec<&str> = s.lines().filter(|l| l.contains("#ff0000")).collect();
        assert!(own.iter().any(|l| l.starts_with("<path ") && l.contains(" stroke=\"#ff0000\"")), "{s}");
        assert!(own.iter().any(|l| l.starts_with("<text ") && l.contains("fill=\"#ff0000\"")), "{s}");
        // by layer: the group strokes, the label fills with the layer colour
        let blue = &s[s.find("<g id=\"blue\" stroke=\"#0000ff\">").expect("blue layer group")..];
        assert_eq!(blue.matches("<text ").count(), 2, "{s}");
        assert_eq!(blue.matches("fill=\"#0000ff\"").count(), 2, "{s}");
        assert!(!blue.contains("#ff0000"), "{s}");
    }

    #[test]
    fn arcs_stay_true_arcs() {
        let mut d = Doc::new();
        cmd::run(&mut d, "A 0,0 10 0 90; A 0,0 10 0 270");
        d.add(Shape::Arc { c: v2(0.0, 0.0), r: 5.0, a0: 0.0, a1: 360.0 });
        let s = to_svg(&d);
        assert!(s.contains("d=\"M10,0A10,10 0 0 0 0,-10\""), "{s}");
        assert!(s.contains("d=\"M10,0A10,10 0 0 0 -7.0711,-7.0711A10,10 0 0 0 0,10\""), "{s}");
        assert!(s.contains("d=\"M5,0A5,5 0 0 0 -5,0A5,5 0 0 0 5,0\""), "full turn in two halves: {s}");
    }

    #[test]
    fn text_is_escaped_rotated_and_split_into_lines() {
        let s = svg("T 0,0 2 \"a<b & \\\"c\\\"\"; T 0,10 2 \"one\\n\\nthree\" 30");
        assert!(s.contains(">a&lt;b &amp; &quot;c&quot;</text>"), "{s}");
        assert!(!s.contains("rotate(0"), "no transform when upright: {s}");
        // blank lines are skipped but keep their space
        assert!(s.contains("<tspan x=\"0\" y=\"-10\">one</tspan><tspan x=\"0\" y=\"-3.3333\">three</tspan>"), "{s}");
        assert!(s.contains("transform=\"rotate(-30 0 -10)\""), "{s}");
        assert!(well_formed(&s), "{s}");
    }

    #[test]
    fn everything_together_is_well_formed() {
        let s = svg("LA \"a&b\" 3; R 0,0 10,10; C 5,5 3 =hole; PL 0,0 3,4 6,0; H 0,0 8,0 8,8 0,8 / 2,2 4,2 4,4; CO 4; DIM 0,0 10,10; AD #*; BOX 20,0 30,10 5; SPH 40,5 4; T 0,-5 1 \"x\"");
        assert!(well_formed(&s), "{s}");
        assert!(s.contains("<g id=\"a&amp;b\""), "{s}");
        assert!(s.contains("fill-rule=\"evenodd\""), "{s}");
    }

    #[test]
    fn hidden_and_empty_layers_are_left_out() {
        let s = svg("LA a; L 0,0 1,1; LA b; L 0,0 2,2; LAOFF a");
        assert!(!s.contains("id=\"a\"") && !s.contains("id=\"0\""), "{s}");
        assert!(s.contains("<g id=\"b\""), "{s}");
    }

    #[test]
    fn tiny_drawings_keep_their_precision() {
        let s = svg("R 0,0 0.002,0.001");
        assert!(s.contains("d=\"M0,0L0.002,0L0.002,-0.001L0,-0.001Z\""), "{s}");
    }
}
