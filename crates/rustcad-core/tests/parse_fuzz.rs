use rustcad_core::fillet::{chamfer, chamfer_poly, default_pick, extend, fillet, fillet_poly};
use rustcad_core::{cmd, doc::fold_name, geom, io, Doc, Shape, V2};
use std::collections::{BTreeMap, HashSet};

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn int(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.below((hi - lo + 1) as usize) as i64
    }

    fn pick<'a>(&mut self, values: &[&'a str]) -> &'a str {
        values[self.below(values.len())]
    }
}

const KINDS: &[(&str, usize)] = &[
    ("L", 6),
    ("PL", 6),
    ("C", 5),
    ("A", 3),
    ("A3", 3),
    ("R", 4),
    ("PG", 2),
    ("T", 2),
    ("H", 3),
    ("DIM", 2),
    ("AD", 1),
    ("BOX", 3),
    ("CYL", 3),
    ("SPH", 2),
    ("EXT", 3),
    ("S", 3),
    ("UN", 3),
    ("SUB", 3),
    ("IX", 6),
    ("MZ", 2),
    ("RX", 2),
    ("RY", 2),
    ("M", 2),
    ("CP", 2),
    ("RO", 2),
    ("SC", 2),
    ("MI", 2),
    ("E", 1),
    ("O", 3),
    ("TR", 3),
    ("F", 3),
    ("CH", 3),
    ("EX", 2),
    ("X", 1),
    ("AR", 1),
    ("PA", 1),
    ("CL", 1),
    ("N", 1),
    ("LA", 1),
    ("CO", 1),
    ("LS", 1),
    ("BB", 1),
    ("INFO", 1),
    ("D", 1),
    ("AREA", 1),
    ("ID", 1),
    ("INT", 1),
];

const CREATES: &[&str] = &["L", "PL", "C", "A", "A3", "R", "PG", "T", "H", "DIM", "AD", "BOX", "CYL", "SPH", "EXT", "S", "CP", "O", "AR", "PA"];

const JUNK: &[&str] = &[
    "1e400", "-1e400", "1e14", "9e14", "1e15", "-1e16", "1e-13", "1e12*1e3", "NaN", "nan", "inf", "∞", "界", "-0", "1e-200", "1e308", "0/0", "1/0", "(3+4", "3+",
    "\"open", "\"a;b\"", "\"//\"", "\"\"", "#界", "#@0", "#pin*", "#:PL", "#0", "#99999", "#1-99999999", "#", "@", "<", "@3<90", "1<", ",", "1,", ",1", "1,2,3",
    "//", "// note", ";", "=pin", "=Pin", "=界", "=", "=1x", "c", "one", "each", "m", "/", "|", "box(", "sph(0,0,0 1", "\u{0}", "\u{feff}", "é", "-", "--1", ".",
];

const NAMES: &[&str] = &["pin", "Pin", "wall", "a", "q_1", "界"];

struct Gen {
    r: Random,
    serial: u32,
}

impl Gen {
    fn num(&mut self, lo: i64, hi: i64) -> String {
        let v = self.r.int(lo, hi);
        match self.r.below(12) {
            0 => format!("{v}.5"),
            1 => format!("({v}+0)"),
            2 => format!("{}/2", 2 * v),
            3 => format!("{v}e0"),
            4 if v == 0 => "-0".to_string(),
            5 => format!("{}*1", v),
            _ => v.to_string(),
        }
    }

    fn pos(&mut self, lo: i64, hi: i64) -> String {
        let v = self.r.int(lo.max(1), hi);
        match self.r.below(10) {
            0 => format!("{v}.25"),
            1 => format!("({v}*1)"),
            _ => v.to_string(),
        }
    }

    fn xy(&mut self) -> String {
        format!("{},{}", self.num(0, 20), self.num(0, 20))
    }

    fn point(&mut self) -> String {
        match self.r.below(12) {
            0 => format!("@{},{}", self.pos(1, 5), self.num(-5, 5)),
            1 => format!("{}<{}", self.pos(1, 20), self.num(0, 359)),
            2 => format!("@{}<{}", self.pos(1, 9), self.num(0, 359)),
            _ => self.xy(),
        }
    }

    fn first_point(&mut self) -> String {
        if self.r.one_in(8) {
            "@".to_string()
        } else {
            self.point()
        }
    }

    fn step(&mut self) -> String {
        let v = self.pos(1, 8);
        if self.r.one_in(2) {
            format!("-{v}")
        } else {
            v
        }
    }

    fn vector(&mut self) -> String {
        format!("{},{}", self.num(-8, 8), self.num(-8, 8))
    }

    fn polygon(&mut self) -> String {
        let (x, y) = (self.r.int(0, 14), self.r.int(0, 14));
        let (w, h) = (self.r.int(2, 8), self.r.int(2, 8));
        let mut pts = vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)];
        if self.r.one_in(2) {
            pts.insert(2, (x + w + self.r.int(1, 3), y + h / 2));
        }
        if self.r.one_in(3) {
            pts.reverse();
        }
        pts.iter().map(|(a, b)| format!("{a},{b}")).collect::<Vec<_>>().join(" ")
    }

    fn sel(&mut self, doc: &Doc, want: fn(&Shape) -> bool) -> String {
        let fits: Vec<(u32, Option<String>)> = doc.ents().filter(|e| want(&e.shape)).map(|e| (e.id, e.name.clone())).collect();
        if fits.is_empty() || self.r.one_in(20) {
            return self.r.pick(&["#$", "#*", "#:L", "#:C", "#:PL", "#:S", "#@0", "#pin", "#wall*"]).to_string();
        }
        let (id, name) = fits[self.r.below(fits.len())].clone();
        match (self.r.below(10), name) {
            (0 | 1, Some(n)) => format!("#{n}"),
            (2, _) => {
                let (other, _) = fits[self.r.below(fits.len())];
                if other == id {
                    format!("#{id}")
                } else {
                    format!("#{},{}", id, other)
                }
            }
            (3, _) => {
                let (other, _) = fits[self.r.below(fits.len())];
                format!("#{}-{}", id.min(other), id.max(other))
            }
            _ => format!("#{id}"),
        }
    }

    fn two(&mut self, doc: &Doc, overlapping: bool) -> String {
        let pairs = solid_pairs(doc, overlapping);
        if pairs.is_empty() {
            return "#:S".to_string();
        }
        let (a, b) = pairs[self.r.below(pairs.len())];
        format!("#{a} #{b}")
    }

    fn solid_term(&mut self, doc: &Doc, at: (i64, i64)) -> String {
        let (x, y, z) = (at.0 + self.r.int(-1, 1), at.1 + self.r.int(-1, 1), self.r.int(-1, 1));
        let mut term = match self.r.below(5) {
            0 => format!("box({},{},{} {},{},{})", x - 2, y - 2, z - 1, x + self.r.int(1, 4), y + self.r.int(1, 4), z + self.r.int(1, 4)),
            1 => format!("cyl({x},{y},{} {} {} {})", z - 1, self.r.int(2, 4), self.r.int(2, 6), self.r.int(5, 12)),
            2 => format!("sph({x},{y},{z} {} {})", self.r.int(2, 4), self.r.int(5, 10)),
            3 => {
                let (w, h) = (self.r.int(2, 4), self.r.int(2, 4));
                let mut e = format!("ext({} {} {},{} {},{} {},{} {},{}", z - 1, self.r.int(2, 4), x - w, y - h, x + w, y - h, x + w, y + h, x - w, y + h);
                if self.r.one_in(3) {
                    e = format!("{e} / {},{} {},{} {},{}", x - 1, y - 1, x + 1, y - 1, x, y + 1);
                }
                format!("{e})")
            }
            _ => {
                let ids: Vec<u32> = doc.ents().filter(|e| solid(&e.shape)).map(|e| e.id).collect();
                if ids.is_empty() {
                    format!("box({x},{y},{z} {},{},{})", x + 2, y + 2, z + 2)
                } else {
                    format!("#{}", ids[self.r.below(ids.len())])
                }
            }
        };
        if self.r.one_in(3) {
            let t = match self.r.below(5) {
                0 => format!("mv({},{},{})", self.r.int(-3, 3), self.r.int(-3, 3), self.r.int(-3, 3)),
                1 => format!("rz({} {},{})", self.r.int(0, 90), x, y),
                2 => format!("rx({})", self.r.int(0, 90)),
                3 => format!("sc({} {},{},{})", self.r.pick(&["2", "0.5", "1.5"]), x, y, z),
                _ => "xf(1 0 0 1 0 1 0 2 0 0 1 3)".to_string(),
            };
            term = format!("{term} | {t}");
        }
        term
    }

    fn valid(&mut self, kind: &str, doc: &Doc) -> String {
        match kind {
            "L" => {
                let n = self.r.int(1, 3);
                let mut s = format!("L {}", self.first_point());
                for _ in 0..n {
                    s = format!("{s} {}", self.point());
                }
                s
            }
            "PL" => {
                if self.r.one_in(2) {
                    format!("PL {} c", self.polygon())
                } else {
                    let n = self.r.int(2, 5);
                    let mut s = format!("PL {}", self.xy());
                    for _ in 0..n {
                        s = format!("{s} {}", self.xy());
                    }
                    s
                }
            }
            "C" => match self.r.below(3) {
                0 => format!("C {} {}", self.xy(), self.point()),
                _ => format!("C {} {}", self.first_point(), self.pos(1, 8)),
            },
            "A" => format!("A {} {} {} {}", self.xy(), self.pos(1, 8), self.num(-180, 180), self.num(-180, 360)),
            "A3" => {
                let (x, y, r) = (self.r.int(4, 16), self.r.int(4, 16), self.r.int(2, 6));
                let a = self.r.int(0, 3);
                let pts = [(x + r, y), (x, y + r), (x - r, y), (x, y - r)];
                let p = |i: i64| pts[((a + i) % 4) as usize];
                let (p0, p1, p2) = (p(0), p(1), p(2));
                format!("A3 {},{} {},{} {},{}", p0.0, p0.1, p1.0, p1.1, p2.0, p2.1)
            }
            "R" => format!("R {} {}", self.xy(), self.point()),
            "PG" => {
                let mut s = format!("PG {} {} {}", self.xy(), self.pos(1, 8), self.r.int(3, 9));
                if self.r.one_in(2) {
                    s = format!("{s} {}", self.num(-90, 90));
                }
                s
            }
            "T" => {
                let text = self.r.pick(&["\"a;b\"", "\"界\"", "\"//\"", "\"label\"", "\"x y\"", "\"\\\"q\\\"\""]);
                let mut s = format!("T {} {} {text}", self.point(), self.pos(1, 4));
                if self.r.one_in(2) {
                    s = format!("{s} {}", self.num(-90, 90));
                }
                s
            }
            "H" => {
                let (x, y) = (self.r.int(0, 12), self.r.int(0, 12));
                let (w, h) = (self.r.int(4, 9), self.r.int(4, 9));
                let mut s = format!("H {x},{y} {},{y} {},{} {x},{}", x + w, x + w, y + h, y + h);
                if self.r.one_in(2) {
                    s = format!("{s} / {},{} {},{} {},{}", x + 1, y + 1, x + w - 1, y + 1, x + 1, y + h - 1);
                }
                s
            }
            "DIM" => {
                let mut s = format!("DIM {} {}", self.xy(), self.xy());
                if self.r.one_in(2) {
                    s = format!("{s} {}", self.num(-3, 3));
                    if self.r.one_in(2) {
                        s = format!("{s} {}", self.pos(1, 2));
                    }
                }
                s
            }
            "AD" => format!("AD {} {}", self.sel(doc, flat), self.pos(1, 3)),
            "BOX" => {
                let (x, y) = (self.r.int(0, 14), self.r.int(0, 14));
                let mut s = format!("BOX {x},{y} {},{} {}", x + self.r.int(1, 6), y + self.r.int(1, 6), self.num(-4, 6));
                if self.r.one_in(2) {
                    s = format!("{s} {}", self.num(-3, 3));
                }
                s
            }
            "CYL" => format!("CYL {} {} {} {}", self.xy(), self.pos(1, 4), self.num(-4, 6), self.num(-2, 2)),
            "SPH" => format!("SPH {} {} {}", self.xy(), self.pos(1, 4), self.num(-2, 2)),
            "EXT" => {
                let mut s = format!("EXT {} {}", self.sel(doc, closed), self.step());
                if self.r.one_in(2) {
                    s = format!("{s} {}", self.num(-2, 2));
                    if self.r.one_in(2) {
                        s = format!("{s} {}", self.r.pick(&["each", "one"]));
                    }
                }
                s
            }
            "S" => {
                let at = (self.r.int(3, 14), self.r.int(3, 14));
                let mut s = format!("S {}", self.solid_term(doc, at));
                for _ in 0..self.r.below(3) {
                    s = format!("{s} {} {}", self.r.pick(&["+", "-", "&"]), self.solid_term(doc, at));
                }
                s
            }
            "UN" | "SUB" => format!("{kind} {}", self.two(doc, false)),
            "IX" => format!("IX {}", self.two(doc, true)),
            "MZ" => format!("MZ {} {}", self.sel(doc, solid), self.num(-5, 5)),
            "RX" | "RY" => {
                let mut s = format!("{kind} {} {}", self.sel(doc, solid), self.num(-180, 180));
                if self.r.one_in(2) {
                    s = format!("{s} {}", self.xy());
                }
                s
            }
            "M" => match self.r.below(2) {
                0 => format!("M {} {}", self.sel(doc, any), self.vector()),
                _ => format!("M {} {} {}", self.sel(doc, any), self.xy(), self.point()),
            },
            "CP" => {
                let mut s = format!("CP {} {}", self.sel(doc, any), self.vector());
                if self.r.one_in(2) {
                    s = format!("{s} {}", self.r.int(1, 3));
                }
                s
            }
            "RO" => format!("RO {} {} {}", self.sel(doc, any), self.xy(), self.num(-180, 180)),
            "SC" => format!("SC {} {} {}", self.sel(doc, any), self.xy(), self.r.pick(&["2", "0.5", "3/2", "1.25", "-1", "0.1*5"])),
            "MI" => {
                let mut s = format!("MI {} {} {}", self.sel(doc, any), self.xy(), self.xy());
                if self.r.one_in(2) {
                    s = format!("{s} m");
                }
                s
            }
            "E" => format!("E {}", self.sel(doc, any)),
            "O" => {
                let mut s = format!("O {} {}", self.sel(doc, curve), self.r.pick(&["1", "-1", "0.5", "2", "-0.5", "1/4"]));
                if self.r.one_in(2) {
                    s = format!("{s} {}", self.xy());
                }
                s
            }
            "TR" => {
                let targets = trim_targets(doc);
                if targets.is_empty() {
                    return format!("TR #$ {}", self.xy());
                }
                let (id, picks) = &targets[self.r.below(targets.len())];
                let p = picks[self.r.below(picks.len())];
                format!("TR #{id} {:.9},{:.9}", p.x, p.y)
            }
            "F" | "CH" => self.corner(kind, doc),
            "EX" => {
                let targets = extend_targets(doc);
                for _ in 0..12 {
                    if targets.is_empty() {
                        break;
                    }
                    let (id, s) = &targets[self.r.below(targets.len())];
                    let ends = ends_of(s);
                    let p = ends[self.r.below(ends.len())];
                    let bounds: Vec<_> = doc.ents().filter(|o| o.id != *id && doc.visible(o)).flat_map(|o| o.shape.piece_vec()).collect();
                    if extend(s, &bounds, p).is_ok() {
                        return format!("EX #{id} {}", at(p));
                    }
                }
                format!("EX {} {}", self.sel(doc, curve), self.xy())
            }
            "X" => format!("X {}", self.sel(doc, explodable)),
            "AR" => format!("AR {} {} {} {} {}", self.sel(doc, any), self.r.int(2, 3), self.r.int(1, 2), self.step(), self.step()),
            "PA" => {
                let mut s = format!("PA {} {} {}", self.sel(doc, any), self.xy(), self.r.int(2, 4));
                if self.r.one_in(2) {
                    s = format!("{s} {}", self.num(-360, 360));
                }
                s
            }
            "CL" => format!("CL {} {}", self.sel(doc, any), self.r.pick(&["walls", "0", "\"my layer\"", "Walls", "界"])),
            "N" => {
                let name = if self.r.one_in(4) { "-".to_string() } else { self.name() };
                format!("N {} {name}", self.sel(doc, any))
            }
            "LA" => match self.r.below(3) {
                0 => "LA".to_string(),
                1 => format!("LA {}", self.r.pick(&["walls", "0", "\"my layer\"", "Walls", "界"])),
                _ => format!("LA {} {}", self.r.pick(&["walls", "0", "\"my layer\"", "Walls", "界"]), self.r.int(1, 255)),
            },
            "CO" => match self.r.below(2) {
                0 => format!("CO {}", self.r.int(0, 255)),
                _ => format!("CO {} {}", self.sel(doc, any), self.r.int(0, 255)),
            },
            "LS" | "BB" | "AREA" => {
                let sel = self.sel(doc, any);
                if kind == "AREA" {
                    format!("AREA {sel}")
                } else {
                    format!("{}{} {sel}", kind, if kind == "LS" && self.r.one_in(4) { "!" } else { "" })
                }
            }
            "INFO" => "INFO".to_string(),
            "D" => format!("D {} {}", self.xy(), self.point()),
            "ID" => format!("ID {}", self.point()),
            "INT" => format!("INT {} {}", self.sel(doc, curve), self.sel(doc, curve)),
            _ => unreachable!("{kind}"),
        }
    }

    /// An F or CH statement, of 2 to 6 arguments, tried on the drawing
    /// first so that most of them work: two shapes with or without picks,
    /// or one polyline with or without a corner pick.
    fn corner(&mut self, kind: &str, doc: &Doc) -> String {
        let ch = kind == "CH";
        let ok_part = |s: &Shape| match s {
            Shape::Line { .. } | Shape::Poly { closed: false, .. } => true,
            Shape::Arc { .. } | Shape::Circle { .. } => !ch,
            _ => false,
        };
        let parts: Vec<(u32, Shape)> = doc.ents().filter(|e| ok_part(&e.shape)).map(|e| (e.id, e.shape.clone())).collect();
        let polys: Vec<(u32, Vec<V2>, bool)> = doc
            .ents()
            .filter_map(|e| match &e.shape {
                Shape::Poly { pts, closed } if ch || !closed => Some((e.id, pts.clone(), *closed)),
                _ => None,
            })
            .collect();
        for _ in 0..12 {
            let d1 = self.r.pick(&["0.25", "0.5", "1", "2", "0"]);
            let d2 = self.r.pick(&["0.25", "0.5", "1"]);
            let (v1, v2): (f64, f64) = (d1.parse().unwrap(), d2.parse().unwrap());
            if !polys.is_empty() && (parts.len() < 2 || self.r.one_in(3)) {
                if d1 == "0" {
                    continue;
                }
                let (id, pts, closed) = &polys[self.r.below(polys.len())];
                let pick = self.r.one_in(2).then(|| pts[self.r.below(pts.len())]);
                let two = ch && self.r.one_in(2);
                let worked = if ch { chamfer_poly(pts, *closed, v1, if two { v2 } else { v1 }, pick).is_ok() } else { fillet_poly(pts, false, v1, pick).is_ok() };
                if worked {
                    let mut s = format!("{kind} #{id} {d1}");
                    if two {
                        s = format!("{s} {d2}");
                    }
                    if let Some(p) = pick {
                        s = format!("{s} {}", at(p));
                    }
                    return s;
                }
                continue;
            }
            if parts.len() < 2 {
                break;
            }
            let (i, j) = (self.r.below(parts.len()), self.r.below(parts.len()));
            if i == j {
                continue;
            }
            let ((ia, a), (ib, b)) = (&parts[i], &parts[j]);
            let explicit = self.r.one_in(2);
            let picks = if explicit { point_on(&mut self.r, a).zip(point_on(&mut self.r, b)) } else { default_pick(a, b).zip(default_pick(b, a)) };
            let Some((pa, pb)) = picks else { continue };
            let two = ch && v1 > 0.0 && self.r.one_in(2);
            let k = if ch { chamfer(a, pa, b, pb, v1, if two { v2 } else { v1 }) } else { fillet(a, pa, b, pb, v1) };
            if k.is_ok() {
                let mut s = format!("{kind} #{ia} #{ib} {d1}");
                if two {
                    s = format!("{s} {d2}");
                }
                if explicit {
                    s = format!("{s} {} {}", at(pa), at(pb));
                }
                return s;
            }
        }
        format!("{kind} {} {}", self.sel(doc, curve), self.r.pick(&["1", "0.5"]))
    }

    fn name(&mut self) -> String {
        if self.r.one_in(3) {
            self.r.pick(NAMES).to_string()
        } else {
            self.serial += 1;
            format!("n{}", self.serial)
        }
    }

    fn mutate(&mut self, src: &str) -> String {
        let mut toks: Vec<String> = src.split(' ').map(str::to_string).collect();
        for _ in 0..self.r.int(1, 2) {
            let i = self.r.below(toks.len());
            match self.r.below(7) {
                0 => toks[i] = self.r.pick(JUNK).to_string(),
                1 => toks.insert(i, self.r.pick(JUNK).to_string()),
                2 if toks.len() > 1 => {
                    toks.remove(i);
                }
                3 => toks[i] = format!("{}{}", toks[i], self.r.pick(JUNK)),
                4 => {
                    let (k, _) = KINDS[self.r.below(KINDS.len())];
                    toks[0] = if self.r.one_in(2) { k.to_lowercase() } else { k.to_string() };
                }
                5 => {
                    let cut = toks[i].char_indices().map(|(c, _)| c).nth(self.r.below(toks[i].chars().count().max(1)));
                    if let Some(c) = cut {
                        toks[i].truncate(c);
                    }
                }
                _ => toks.push(self.r.pick(JUNK).to_string()),
            }
        }
        toks.join(" ")
    }

    fn kind(&mut self) -> &'static str {
        let total: usize = KINDS.iter().map(|(_, w)| w).sum();
        let mut roll = self.r.below(total);
        for &(k, w) in KINDS {
            if roll < w {
                return k;
            }
            roll -= w;
        }
        unreachable!()
    }

    fn statement(&mut self, doc: &Doc) -> (&'static str, String, bool) {
        let mut kind = self.kind();
        for _ in 0..20 {
            if ready(kind, doc) {
                break;
            }
            kind = self.kind();
        }
        let mut src = self.valid(kind, doc);
        if CREATES.contains(&kind) && self.r.one_in(4) {
            src = format!("{src} ={}", self.name());
        }
        if self.r.one_in(8) {
            src = format!("{src} // note 界");
        }
        if self.r.one_in(6) {
            src = src.to_lowercase();
        }
        let clean = !self.r.one_in(4);
        if !clean {
            src = self.mutate(&src);
        }
        (kind, src, clean)
    }
}

fn any(_: &Shape) -> bool {
    true
}

fn solid(s: &Shape) -> bool {
    matches!(s, Shape::Solid(_))
}

fn flat(s: &Shape) -> bool {
    !solid(s)
}

fn curve(s: &Shape) -> bool {
    matches!(s, Shape::Line { .. } | Shape::Circle { .. } | Shape::Arc { .. } | Shape::Poly { .. })
}

fn closed(s: &Shape) -> bool {
    matches!(s, Shape::Circle { .. } | Shape::Poly { closed: true, .. } | Shape::Hatch { .. })
}

fn explodable(s: &Shape) -> bool {
    matches!(s, Shape::Poly { .. } | Shape::Hatch { .. } | Shape::Dim { .. })
}

fn has(doc: &Doc, want: fn(&Shape) -> bool) -> bool {
    doc.ents().any(|e| want(&e.shape))
}

fn deep_overlap(a: &Shape, b: &Shape) -> bool {
    let (Shape::Solid(a), Shape::Solid(b)) = (a, b) else { return false };
    let (a, b) = (a.bbox3(), b.bbox3());
    let axis = |a0: f64, a1: f64, b0: f64, b1: f64| a1.min(b1) - a0.max(b0) >= 0.6 * (a1 - a0).min(b1 - b0);
    axis(a.min.x, a.max.x, b.min.x, b.max.x) && axis(a.min.y, a.max.y, b.min.y, b.max.y) && axis(a.min.z, a.max.z, b.min.z, b.max.z)
}

fn solid_pairs(doc: &Doc, overlapping: bool) -> Vec<(u32, u32)> {
    let solids: Vec<_> = doc.ents().filter(|e| solid(&e.shape)).collect();
    let mut out = Vec::new();
    for (i, a) in solids.iter().enumerate() {
        for b in &solids[i + 1..] {
            if !overlapping || deep_overlap(&a.shape, &b.shape) {
                out.push((a.id, b.id));
                out.push((b.id, a.id));
            }
        }
    }
    out
}

fn trim_targets(doc: &Doc) -> Vec<(u32, Vec<V2>)> {
    let flats: Vec<_> = doc.ents().filter(|e| flat(&e.shape) && doc.visible(e)).collect();
    let mut out = Vec::new();
    for e in &flats {
        if !matches!(e.shape, Shape::Line { .. } | Shape::Circle { .. } | Shape::Arc { .. }) {
            continue;
        }
        let hits: Vec<V2> = flats.iter().filter(|o| o.id != e.id).flat_map(|o| geom::isect_shapes(&e.shape, &o.shape)).collect();
        let mut at: Vec<f64> = match e.shape {
            Shape::Line { a, b } => {
                let d = b - a;
                let mut t: Vec<f64> = hits.iter().map(|&p| (p - a).dot(d) / d.dot(d)).filter(|t| *t > 1e-6 && *t < 1.0 - 1e-6).collect();
                t.extend([0.0, 1.0]);
                t
            }
            Shape::Circle { c, .. } => hits.iter().map(|&p| (p.y - c.y).atan2(p.x - c.x).to_degrees().rem_euclid(360.0)).collect(),
            Shape::Arc { c, a0, a1, .. } => {
                let span = geom::sweep(a0, a1);
                let mut t: Vec<f64> = hits.iter().map(|&p| ((p.y - c.y).atan2(p.x - c.x).to_degrees() - a0).rem_euclid(360.0)).filter(|t| *t > 1e-4 && *t < span - 1e-4).collect();
                t.extend([0.0, span]);
                t
            }
            _ => unreachable!(),
        };
        at.sort_by(f64::total_cmp);
        at.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        let picks: Vec<V2> = match e.shape {
            Shape::Line { a, b } if at.len() > 2 => at.windows(2).map(|w| a.lerp(b, (w[0] + w[1]) / 2.0)).collect(),
            Shape::Circle { c, r } if at.len() > 1 => {
                let mut ends = at.clone();
                ends.push(at[0] + 360.0);
                ends.windows(2).map(|w| c + geom::polar(r, (w[0] + w[1]) / 2.0)).collect()
            }
            Shape::Arc { c, r, a0, .. } if at.len() > 2 => at.windows(2).map(|w| c + geom::polar(r, a0 + (w[0] + w[1]) / 2.0)).collect(),
            _ => continue,
        };
        out.push((e.id, picks));
    }
    out
}

/// A point printed so that it reads back as (nearly) the same point.
fn at(p: V2) -> String {
    format!("{:.9},{:.9}", p.x, p.y)
}

/// A point on a line, arc, circle or polyline.
fn point_on(r: &mut Random, s: &Shape) -> Option<V2> {
    let t = [0.05, 0.3, 0.5, 0.7, 0.95][r.below(5)];
    match s {
        Shape::Line { a, b } => Some(a.lerp(*b, t)),
        Shape::Arc { c, r: rad, a0, a1 } => Some(*c + geom::polar(*rad, a0 + geom::sweep(*a0, *a1) * t)),
        Shape::Circle { c, r: rad } => Some(*c + geom::polar(*rad, 360.0 * t)),
        Shape::Poly { pts, .. } if pts.len() >= 2 => {
            let n = pts.len();
            Some(if r.one_in(2) { pts[0].lerp(pts[1], t) } else { pts[n - 1].lerp(pts[n - 2], t) })
        }
        _ => None,
    }
}

/// The free ends of a line, arc or open polyline.
fn ends_of(s: &Shape) -> Vec<V2> {
    match s {
        Shape::Line { a, b } => vec![*a, *b],
        Shape::Arc { c, r, a0, a1 } => vec![*c + geom::polar(*r, *a0), *c + geom::polar(*r, *a1)],
        Shape::Poly { pts, closed: false } if !pts.is_empty() => vec![pts[0], pts[pts.len() - 1]],
        _ => vec![],
    }
}

fn extend_targets(doc: &Doc) -> Vec<(u32, Shape)> {
    doc.ents().filter(|e| !ends_of(&e.shape).is_empty()).map(|e| (e.id, e.shape.clone())).collect()
}

fn ready(kind: &str, doc: &Doc) -> bool {
    match kind {
        "M" | "CP" | "RO" | "SC" | "MI" | "E" | "AR" | "PA" | "CL" | "N" | "LS" | "BB" | "AREA" => !doc.is_empty(),
        "AD" => has(doc, flat),
        "EXT" => has(doc, closed),
        "UN" | "SUB" => !solid_pairs(doc, false).is_empty(),
        "IX" => !solid_pairs(doc, true).is_empty(),
        "MZ" | "RX" | "RY" => has(doc, solid),
        "O" | "INT" => has(doc, curve),
        "X" => has(doc, explodable),
        "TR" => !trim_targets(doc).is_empty(),
        "F" | "CH" => doc.ents().filter(|e| curve(&e.shape)).count() >= 2 || has(doc, |s| matches!(s, Shape::Poly { .. })),
        "EX" => !extend_targets(doc).is_empty(),
        _ => true,
    }
}

fn kind_tag(s: &Shape) -> &'static str {
    match s {
        Shape::Line { .. } => "line",
        Shape::Circle { .. } => "circle",
        Shape::Arc { .. } => "arc",
        Shape::Poly { closed: false, .. } => "open poly",
        Shape::Poly { closed: true, .. } => "closed poly",
        Shape::Text { .. } => "text",
        Shape::Hatch { .. } => "hatch",
        Shape::Dim { .. } => "dim",
        Shape::Solid(_) => "solid",
    }
}

fn check(doc: &mut Doc, seed: u64, src: &str) {
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    for e in doc.ents() {
        assert!(ids.insert(e.id) && e.shape.is_valid(), "seed {seed}: {src}");
        if let Some(name) = &e.name {
            assert!(names.insert(fold_name(name)), "seed {seed}: {src}");
            assert_eq!(doc.id_by_name(name), Some(e.id), "seed {seed}: {src}");
        }
    }
    if doc.can_undo() {
        let before = io::to_rcad(doc);
        assert!(cmd::run(doc, "U").ok && cmd::run(doc, "REDO").ok, "seed {seed}: {src}");
        assert_eq!(io::to_rcad(doc), before, "seed {seed}: {src}");
    }
}

#[test]
fn generated_statements_preserve_document_and_history() {
    let scale = std::env::var("FUZZ_SCALE").ok().and_then(|s| s.parse::<u64>().ok()).unwrap_or(1);
    let mut tried: BTreeMap<&str, (u32, u32)> = BTreeMap::new();
    let mut shapes: HashSet<&str> = HashSet::new();
    let mut bad = 0;
    for seed in 1..=512 * scale {
        let mut gen = Gen { r: Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1), serial: 0 };
        let mut docs = [Doc::new(), Doc::new()];
        for _ in 0..40 {
            let (kind, src, clean) = gen.statement(&docs[0]);
            let same = io::to_rcad(&docs[0]) == io::to_rcad(&docs[1]) && docs[0].last_pt == docs[1].last_pt && docs[0].last_new == docs[1].last_new;
            let a = cmd::run(&mut docs[0], &src);
            let b = cmd::run_tx(&mut docs[1], &src, false);
            if same && a.ok && b.ok {
                assert_eq!(io::to_rcad(&docs[0]), io::to_rcad(&docs[1]), "seed {seed}: {src}");
            }
            if clean {
                let slot = tried.entry(kind).or_default();
                slot.0 += 1;
                slot.1 += a.ok as u32;
            } else if !a.ok {
                bad += 1;
            }
            shapes.extend(docs[0].ents().map(|e| kind_tag(&e.shape)));
            for doc in docs.iter_mut() {
                check(doc, seed, &src);
            }
        }
    }
    for &(kind, _) in KINDS {
        let (n, ok) = tried.get(kind).copied().unwrap_or_default();
        assert!(n as u64 >= 20 * scale && ok * 2 >= n, "{kind}: {ok} of {n} clean statements succeeded");
    }
    for tag in ["line", "circle", "arc", "open poly", "closed poly", "text", "hatch", "dim", "solid"] {
        assert!(shapes.contains(tag), "no {tag} was ever made");
    }
    assert!(bad as u64 >= 100 * scale, "only {bad} mutated statements were rejected");
}
