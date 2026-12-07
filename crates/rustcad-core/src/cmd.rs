//! The RustCAD command language: terse, line-oriented, shared by the GUI,
//! the CLI and the MCP server. Every statement is one undo step.

use crate::doc::Doc;
use crate::geom::*;
use crate::{fmt, io};

pub const HELP: &str = r#"RustCAD 2D+3D CAD. Statements split by ; or newline. Case-insensitive. // comment
Points: x,y | @dx,dy (rel. last pt) | r<deg | @r<deg | @ (last). Numbers accept + - * / ( ) pi
Select s: #3 | #3-7 | #2,5,9 | #* | #$ last created | #@layer | #@"my layer" | #name | #bed* | #:S (kind: L C A PL T H DIM S)
Name: end any creating command with =name (several: name.1 name.2..) | N s name | N s - (clear)
Draw: L p p.. | PL p p.. [c] | C p r|p | A c r a0 a1 (deg, CCW) | A3 p p p | R p p | PG c r n [rot]
      T p h "text" [rot] | H p p p.. [/ p p p..] (fill; inner loops are holes) | DIM p p [off] [h] | AD s [off] (overall dims). Dim h: last dim's, else size/36
3D:   BOX p p h [z0] | CYL c r h [z0] | SPH c r [z] | EXT s h [z0] [each|one] (closed 2D; nested = holes; each: a solid per shape; one: all loops even-odd) | S expr
      UN s.. (union into first) | SUB s tools.. | IX s.. (intersect; up to 10000 terms) | MZ s dz | RX s deg [y,z] | RY s deg [x,z]
      expr: box(x,y,z x,y,z) cyl(x,y,z r h [n]) sph(x,y,z r [n]) ext(z0 h x,y x,y x,y [/ ..]) #id; + - & ( ); t | mv(dx,dy,dz) rz(deg [x,y]) rx(..) ry(..) sc(f): | binds one term, so (a - b) | mv(..)
Edit: M s v|p p | CP s v|p p [n] | RO s c deg | SC s c f | MI s p p [m] (m: move) | E s..
      O s d [side_p] (+d outward/left) | TR #id pick_p | X s.. (explode) | AR s nx ny dx dy | PA s c n [deg] | CL s.. layer
Layer: LA [name [aci]] (create/set current, list) | LAON name | LAOFF name
Color: CO aci|0 (for new objects; 0 = by layer) | CO s aci|0 (recolour)
Query: LS [s..] | BB [s..] (solids: z too) | INFO | D p p | AREA s.. (solids: volume, surface) | ID p | INT s..
Other: U [n] | REDO [n] | NEW | OPEN f (not MCP) | SAVE [f] | EXPORT f.dxf|.svg|.png|.stl|.obj | IMPORT f.rcad|.dxf (merge)
Reply: +ids created  ~ids changed  -ids erased  ! error"#;

/// Result of running a script.
#[derive(Debug, Clone)]
pub struct Out {
    pub text: String,
    pub changed: bool,
    pub ok: bool,
}

/// Run statements; stops at the first error. File commands allowed.
pub fn run(doc: &mut Doc, src: &str) -> Out {
    run_with(doc, src, true)
}

/// `allow_io = false` refuses OPEN/SAVE/EXPORT/IMPORT (used when loading files).
pub fn run_with(doc: &mut Doc, src: &str, allow_io: bool) -> Out {
    run_inner(doc, src, allow_io, false)
}

/// All-or-nothing: every statement applies as one undo step, or, if any
/// fails (or `dry`), none does. File commands, U, REDO and OPEN are refused.
pub fn run_tx(doc: &mut Doc, src: &str, dry: bool) -> Out {
    let (lp, ln) = (doc.last_pt, doc.last_new.clone());
    let m = doc.mark();
    let out = run_inner(doc, src, false, true);
    if out.ok && !dry {
        let changed = doc.squash_since(m);
        return Out { changed, ..out };
    }
    doc.discard_since(m);
    doc.last_pt = lp;
    doc.last_new = ln;
    let note = if out.ok { "(dry run: nothing applied)" } else { "! nothing applied (all-or-nothing)" };
    let mut text = out.text;
    push_line(&mut text, note);
    Out { text, changed: false, ok: out.ok }
}

/// Read-only: run queries (anything, really) and take every change back.
pub fn run_ro(doc: &mut Doc, src: &str) -> Out {
    let (lp, ln) = (doc.last_pt, doc.last_new.clone());
    let m = doc.mark();
    let out = run_inner(doc, src, false, true);
    doc.discard_since(m);
    doc.last_pt = lp;
    doc.last_new = ln;
    Out { text: out.text, changed: false, ok: out.ok }
}

fn run_inner(doc: &mut Doc, src: &str, allow_io: bool, batch: bool) -> Out {
    let mut text = String::new();
    let mut changed = false;
    for stmt in split_statements(src) {
        let s = stmt.trim();
        if s.is_empty() {
            continue;
        }
        match exec(doc, s, allow_io, batch) {
            Ok((t, c)) => {
                changed |= c;
                push_line(&mut text, &t);
            }
            Err(e) => {
                push_line(&mut text, &format!("! {}: {}", clip(s), e));
                return Out { text, changed, ok: false };
            }
        }
    }
    Out { text, changed, ok: true }
}

/// A statement or token as quoted back in an error: long ones are cut short.
fn clip(s: &str) -> std::borrow::Cow<'_, str> {
    match s.char_indices().nth(200) {
        Some((i, _)) => format!("{}...", &s[..i]).into(),
        None => s.into(),
    }
}

fn push_line(buf: &mut String, s: &str) {
    if s.is_empty() {
        return;
    }
    if !buf.is_empty() {
        buf.push('\n');
    }
    buf.push_str(s);
}

pub fn split_statements(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = src.chars().peekable();
    let mut in_q = false;
    while let Some(c) = chars.next() {
        if in_q {
            cur.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            } else if c == '"' {
                in_q = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_q = true;
                cur.push(c);
            }
            ';' | '\n' => out.push(std::mem::take(&mut cur)),
            '/' if chars.peek() == Some(&'/') => {
                for n in chars.by_ref() {
                    if n == '\n' {
                        break;
                    }
                }
                out.push(std::mem::take(&mut cur));
            }
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

#[derive(Clone, Debug)]
pub enum Tok {
    W(String),
    S(String),
}

impl Tok {
    pub fn raw(&self) -> &str {
        match self {
            Tok::W(s) | Tok::S(s) => s,
        }
    }
}

/// The rest of a quoted string whose opening quote was just read.
fn quoted(chars: &mut impl Iterator<Item = char>, v: &mut String) -> Result<(), String> {
    loop {
        match chars.next() {
            None => return Err("unterminated string".into()),
            Some('"') => return Ok(()),
            Some('\\') => match chars.next() {
                Some('n') => v.push('\n'),
                Some(x) => v.push(x),
                None => return Err("unterminated string".into()),
            },
            Some(x) => v.push(x),
        }
    }
}

pub fn tokenize(s: &str) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    let mut chars = s.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == '"' {
            chars.next();
            let mut v = String::new();
            quoted(&mut chars, &mut v)?;
            out.push(Tok::S(v));
        } else {
            let mut v = String::new();
            while let Some(&x) = chars.peek() {
                if x.is_whitespace() {
                    break;
                }
                chars.next();
                // #@"my walls": a layer name quoted the way LS prints it
                if x == '"' && v == "#@" {
                    quoted(&mut chars, &mut v)?;
                    continue;
                }
                v.push(x);
            }
            out.push(Tok::W(v));
        }
    }
    Ok(out)
}

// ---------------------------------------------------------- numbers

/// Evaluate a tiny arithmetic expression: + - * / ( ) pi.
pub fn num(s: &str) -> Result<f64, String> {
    struct P<'a> {
        b: &'a [u8],
        i: usize,
        /// Nesting of ( and unary signs; bounded so deep input can't overflow the stack.
        d: u32,
    }
    impl P<'_> {
        fn ws(&mut self) {
            while self.i < self.b.len() && self.b[self.i] == b' ' {
                self.i += 1;
            }
        }
        fn expr(&mut self) -> Option<f64> {
            let mut v = self.term()?;
            loop {
                self.ws();
                match self.b.get(self.i) {
                    Some(b'+') => {
                        self.i += 1;
                        v += self.term()?
                    }
                    Some(b'-') => {
                        self.i += 1;
                        v -= self.term()?
                    }
                    _ => return Some(v),
                }
            }
        }
        fn term(&mut self) -> Option<f64> {
            let mut v = self.factor()?;
            loop {
                self.ws();
                match self.b.get(self.i) {
                    Some(b'*') => {
                        self.i += 1;
                        v *= self.factor()?
                    }
                    Some(b'/') => {
                        self.i += 1;
                        v /= self.factor()?
                    }
                    _ => return Some(v),
                }
            }
        }
        fn factor(&mut self) -> Option<f64> {
            if self.d >= 200 {
                return None;
            }
            self.d += 1;
            let v = self.atom();
            self.d -= 1;
            v
        }
        fn atom(&mut self) -> Option<f64> {
            self.ws();
            match self.b.get(self.i)? {
                b'-' => {
                    self.i += 1;
                    Some(-self.factor()?)
                }
                b'+' => {
                    self.i += 1;
                    self.factor()
                }
                b'(' => {
                    self.i += 1;
                    let v = self.expr()?;
                    self.ws();
                    (self.b.get(self.i) == Some(&b')')).then(|| self.i += 1)?;
                    Some(v)
                }
                b'p' | b'P' if self.b.get(self.i + 1).is_some_and(|c| c.eq_ignore_ascii_case(&b'i')) => {
                    self.i += 2;
                    Some(std::f64::consts::PI)
                }
                _ => {
                    let st = self.i;
                    while self.i < self.b.len() && (self.b[self.i].is_ascii_digit() || self.b[self.i] == b'.') {
                        self.i += 1;
                    }
                    // exponent: 1e9, 2.5E-7, 3e+2
                    if self.i > st && matches!(self.b.get(self.i), Some(b'e' | b'E')) {
                        let mut j = self.i + 1;
                        if matches!(self.b.get(j), Some(b'+' | b'-')) {
                            j += 1;
                        }
                        if self.b.get(j).is_some_and(u8::is_ascii_digit) {
                            while self.b.get(j).is_some_and(u8::is_ascii_digit) {
                                j += 1;
                            }
                            self.i = j;
                        }
                    }
                    std::str::from_utf8(&self.b[st..self.i]).ok()?.parse().ok()
                }
            }
        }
    }
    let mut p = P { b: s.as_bytes(), i: 0, d: 0 };
    match p.expr() {
        Some(v) if p.i == s.len() && v.is_finite() => Ok(v),
        _ => Err(format!("bad number '{}'", clip(s))),
    }
}

/// True if the token looks like a point/vector rather than a scalar.
pub fn is_pt(s: &str) -> bool {
    s.contains(',') || s.contains('<') || s.starts_with('@')
}

/// Parse a point token relative to `last`.
pub fn parse_pt(s: &str, last: V2) -> Result<V2, String> {
    if s == "@" {
        return Ok(last);
    }
    let (rel, body) = match s.strip_prefix('@') {
        Some(b) => (true, b),
        None => (false, s),
    };
    let v = if let Some((r, a)) = body.split_once('<') {
        polar(num(r)?, num(a)?)
    } else if let Some((x, y)) = body.split_once(',') {
        if y.contains(',') {
            return Err(format!("bad point '{s}': {POINT_2D}"));
        }
        v2(num(x)?, num(y)?)
    } else {
        return Err(format!("bad point '{s}' (use x,y @dx,dy r<a)"));
    };
    Ok(if rel { last + v } else { v })
}

const POINT_2D: &str = "points are 2D x,y; give z as z0 (BOX p p h [z0], CYL c r h [z0], SPH c r [z], EXT s h [z0]) or move with MZ s dz";

/// A displacement: dx,dy or r<a (a leading @ is allowed and ignored).
pub fn parse_vec(s: &str) -> Result<V2, String> {
    parse_pt(s.trim_start_matches('@'), V2::default())
}

// ------------------------------------------------------- statements

/// Names: a letter or _ first, then letters, digits, _ and . (at most 64).
pub fn valid_name(n: &str) -> bool {
    let mut c = n.chars();
    c.next().is_some_and(|f| f.is_alphabetic() || f == '_') && n.chars().all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '.') && n.chars().count() <= 64
}

const NAME_NEEDS_NEW: &str = "=name only follows a command that creates objects (use N s name)";

fn exec(doc: &mut Doc, s: &str, allow_io: bool, batch: bool) -> Result<(String, bool), String> {
    let mut toks = tokenize(s)?;
    // a trailing =name names whatever the statement creates
    let mut name = None;
    if let Some(Tok::W(w)) = toks.last() {
        if let Some(n) = w.strip_prefix('=') {
            if !valid_name(n) {
                return Err(format!("bad name '{n}' (letter or _ first, then letters, digits, _ .)"));
            }
            name = Some(n.to_string());
            toks.pop();
        }
    }
    let Some((head, args)) = toks.split_first() else {
        return if name.is_some() { Err(NAME_NEEDS_NEW.into()) } else { Ok((String::new(), false)) };
    };
    let cmd = head.raw().to_ascii_uppercase();
    let count = |a: &[Tok]| -> Result<usize, String> { Ok(a.first().map(|t| num(t.raw())).transpose()?.unwrap_or(1.0).max(1.0) as usize) };
    if batch && matches!(cmd.as_str(), "U" | "UNDO" | "REDO" | "OPEN") {
        return Err(format!("{cmd} is not allowed inside a transaction"));
    }
    match cmd.as_str() {
        "U" | "UNDO" | "REDO" | "HELP" | "?" | "OPEN" | "SAVE" | "EXPORT" if name.is_some() => return Err(NAME_NEEDS_NEW.into()),
        "U" | "UNDO" => {
            let n = count(args)?;
            let k = (0..n).take_while(|_| doc.undo()).count();
            if k == 0 {
                return Err("nothing to undo".into());
            }
            return Ok((format!("undo {k}"), true));
        }
        "REDO" => {
            let n = count(args)?;
            let k = (0..n).take_while(|_| doc.redo()).count();
            if k == 0 {
                return Err("nothing to redo".into());
            }
            return Ok((format!("redo {k}"), true));
        }
        "HELP" | "?" => return Ok((HELP.to_string(), false)),
        "OPEN" | "SAVE" | "EXPORT" if !allow_io => return Err("file commands disabled here".into()),
        "OPEN" => {
            let p = args.first().ok_or("usage: OPEN file")?.raw();
            let (d, rep) = io::load(std::path::Path::new(p))?;
            *doc = d;
            doc.rev += 1;
            return Ok((format!("opened {} n={}{}", p, doc.len(), if rep.is_empty() { String::new() } else { format!(" ({rep})") }), true));
        }
        "SAVE" | "EXPORT" => {
            let path = match args.first() {
                Some(t) => std::path::PathBuf::from(t.raw()),
                None => doc.path.clone().ok_or("no file name: SAVE file.rcad")?,
            };
            // replies name the file actually written
            let path = std::path::absolute(&path).unwrap_or(path);
            let msg = io::save(doc, &path)?;
            if cmd == "SAVE" {
                doc.path = Some(path);
                doc.saved_rev = doc.rev;
            }
            return Ok((msg, false));
        }
        _ => {}
    }
    let last = doc.last_pt;
    doc.begin();
    let mut cx = Cx { doc, last, allow_io, made: None };
    let res = cx.run(&cmd, args).and_then(|t| match &name {
        Some(n) => cx.name_made(n).map(|_| t),
        None => Ok(t),
    });
    match res {
        Ok(_) if cx.doc.first_invalid_touched().is_some() => {
            let id = cx.doc.first_invalid_touched().unwrap_or(0);
            let why = match cx.doc.get(id).map(|e| &e.shape) {
                Some(Shape::Solid(so)) if so.is_valid() => solid_save_error(so).map(|e| format!("result #{id} is too complex to save ({e}); nothing changed")),
                Some(Shape::Hatch { loops }) => crate::geom::hatch_error(loops).map(|e| format!("hatch #{id} is {e}; nothing changed")),
                _ => None,
            };
            cx.doc.rollback();
            Err(why.unwrap_or_else(|| format!("result #{id} would be degenerate or out of range; nothing changed")))
        }
        Ok(t) => {
            cx.doc.last_pt = cx.last;
            let changed = cx.doc.commit();
            Ok((t, changed))
        }
        Err(e) => {
            cx.doc.rollback();
            Err(e)
        }
    }
}

struct Cx<'a> {
    doc: &'a mut Doc,
    last: V2,
    allow_io: bool,
    /// Ids created by this statement (for =name).
    made: Option<Vec<u32>>,
}

fn need(a: &[Tok], n: usize, usage: &str) -> Result<(), String> {
    if a.len() < n {
        Err(format!("usage: {usage}"))
    } else {
        Ok(())
    }
}

/// A boolean result must be something a file can hold; checked before the
/// (costly) mesh is made.
fn savable(s: &crate::solid::Solid, id: u32) -> Result<(), String> {
    match solid_save_error(s) {
        Some(e) => Err(format!("result #{id} is too complex to save ({e}); union the tools in groups first (UN #a #b..), then SUB the groups")),
        None => Ok(()),
    }
}

/// Several selection arguments as one id list, in order, without repeats.
fn sel_all(cx: &Cx, a: &[Tok]) -> Result<Vec<u32>, String> {
    let mut ids: Vec<u32> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for t in a {
        for id in cx.sel(t)? {
            if seen.insert(id) {
                ids.push(id);
            }
        }
    }
    Ok(ids)
}

/// Copy commands make at most 100000 copies and 1000000 objects in all.
fn copies_ok(selected: usize, copies: usize) -> Result<(), String> {
    if copies > 100_000 || selected.saturating_mul(copies) > 1_000_000 {
        return Err("too many copies (max 100000 copies, 1000000 objects)".into());
    }
    Ok(())
}

/// A boolean result with (next to) no volume: an intersection of parts that
/// do not meet, or a subtraction that removes everything. Relative to the
/// smallest operand, so parts modelled in small units still work.
fn empty_result(acc: &crate::solid::Solid, operands: &[&crate::solid::Solid]) -> bool {
    let vol = |s: &crate::solid::Solid| {
        let z = s.bbox3().size();
        (z.x * z.y * z.z).abs()
    };
    let r = operands.iter().map(|s| vol(s)).fold(f64::INFINITY, f64::min);
    let r = if r.is_finite() { r } else { 1.0 };
    let v = acc.mesh().volume().abs();
    v.is_nan() || v <= 1e-12 * r
}

/// The text height a new dimension gets by default: the last dimension's,
/// so one drawing reads consistently, else `size`/36.
fn default_dim_h(doc: &Doc, size: f64) -> f64 {
    doc.ents().rev().find_map(|e| if let Shape::Dim { h, .. } = e.shape { Some(h) } else { None }).unwrap_or(size / 36.0)
}

/// One closed 2D outline for EXT.
struct Profile {
    id: u32,
    layer: usize,
    color: u8,
    /// The solid this shape makes on its own.
    alone: crate::solid::Solid,
    loops: Vec<Vec<V2>>,
    /// Its largest loop, and that loop's area and bounds.
    outer: usize,
    area: f64,
    bb: BBox,
}

/// Area `a` is clearly bigger than `b`: an outline inside another is
/// smaller, and copies of one outline differ only by rounding.
fn bigger(a: f64, b: f64) -> bool {
    a > b * (1.0 + 1e-9)
}

impl Profile {
    /// `self` lies inside `o`'s outer loop (sampled points of its own outer loop).
    fn inside(&self, o: &Profile) -> bool {
        if !bigger(o.area, self.area) || !(o.bb.min.x <= self.bb.min.x && o.bb.min.y <= self.bb.min.y && o.bb.max.x >= self.bb.max.x && o.bb.max.y >= self.bb.max.y) {
            return false;
        }
        let pts = &self.loops[self.outer];
        let step = pts.len().div_ceil(64).max(1);
        pts.iter().step_by(step).all(|p| point_in_poly(*p, &o.loops[o.outer]))
    }
}

/// Even-odd nesting: each profile that is not inside another starts a
/// solid; profiles directly inside it are its holes; islands inside those
/// holes start solids again. Returns (root, holes) pairs in selection order.
fn nest(ps: &[Profile]) -> Vec<(usize, Vec<usize>)> {
    // the smallest profile containing each one; only bigger ones can, so
    // many equal holes in a plate are each checked against the plate alone
    let mut by_area: Vec<usize> = (0..ps.len()).collect();
    by_area.sort_by(|&a, &b| ps[b].area.total_cmp(&ps[a].area));
    let parent: Vec<Option<usize>> = (0..ps.len())
        .map(|i| {
            let n = by_area.partition_point(|&j| bigger(ps[j].area, ps[i].area));
            by_area[..n].iter().rev().copied().find(|&j| ps[i].inside(&ps[j]))
        })
        .collect();
    let depth = |mut i: usize| {
        let mut d = 0;
        while let Some(p) = parent[i] {
            d += 1;
            i = p;
            if d > ps.len() {
                break;
            }
        }
        d
    };
    let depths: Vec<usize> = (0..ps.len()).map(depth).collect();
    (0..ps.len()).filter(|&i| depths[i].is_multiple_of(2)).map(|r| (r, (0..ps.len()).filter(|&c| parent[c] == Some(r) && !depths[c].is_multiple_of(2)).collect())).collect()
}

impl Cx<'_> {
    fn pt(&mut self, t: &Tok) -> Result<V2, String> {
        let p = parse_pt(t.raw(), self.last)?;
        self.last = p;
        Ok(p)
    }

    fn pts(&mut self, a: &[Tok]) -> Result<Vec<V2>, String> {
        a.iter().map(|t| self.pt(t)).collect()
    }

    fn sel(&self, t: &Tok) -> Result<Vec<u32>, String> {
        let s = t.raw();
        let body = s.strip_prefix('#').ok_or_else(|| format!("selection expected (#id), got '{s}'"))?;
        let mut v: Vec<u32> = match body {
            "*" => self.doc.ids(),
            "$" => self.doc.last_new.iter().copied().filter(|id| self.doc.get(*id).is_some()).collect(),
            _ if body.starts_with('@') => {
                let li = self.doc.layer_idx(&body[1..]).ok_or_else(|| format!("no layer '{}'", &body[1..]))?;
                self.doc.ents().filter(|e| e.layer == li).map(|e| e.id).collect()
            }
            _ if body.starts_with(':') => {
                let k = &body[1..];
                self.doc.ents().filter(|e| e.shape.kind().eq_ignore_ascii_case(k)).map(|e| e.id).collect()
            }
            _ => {
                let mut v = Vec::new();
                for part in body.split(',') {
                    if part.starts_with(|c: char| c.is_alphabetic() || c == '_') {
                        if let Some(pre) = part.strip_suffix('*') {
                            let pre = crate::doc::fold_name(pre);
                            v.extend(self.doc.ents().filter(|e| e.name.as_deref().is_some_and(|n| crate::doc::fold_name(n).starts_with(&pre))).map(|e| e.id));
                        } else {
                            v.push(self.doc.id_by_name(part).ok_or_else(|| format!("no #{part}"))?);
                        }
                    } else if let Some((a, b)) = part.split_once('-') {
                        let (a, b): (u32, u32) = (a.parse().map_err(|_| format!("bad id '{part}'"))?, b.parse().map_err(|_| format!("bad id '{part}'"))?);
                        v.extend((a.min(b)..=a.max(b)).filter(|id| self.doc.get(*id).is_some()));
                    } else {
                        let id: u32 = part.parse().map_err(|_| format!("bad id '{part}'"))?;
                        if self.doc.get(id).is_none() {
                            return Err(format!("no #{id}"));
                        }
                        v.push(id);
                    }
                }
                v
            }
        };
        v.sort_unstable();
        v.dedup();
        if v.is_empty() {
            return Err(format!("{s} selects nothing"));
        }
        Ok(v)
    }

    fn sel_or_all(&self, a: &[Tok]) -> Result<Vec<u32>, String> {
        if a.is_empty() {
            Ok(self.doc.ids())
        } else {
            sel_all(self, a)
        }
    }

    /// Displacement from one vector token or two point tokens.
    fn delta(&mut self, a: &[Tok]) -> Result<V2, String> {
        match a {
            [v] => parse_vec(v.raw()),
            [p, q] => {
                let p = self.pt(p)?;
                let q = self.pt(q)?;
                Ok(q - p)
            }
            _ => Err("expected dx,dy or two points".into()),
        }
    }

    fn created(&mut self, ids: Vec<u32>) -> String {
        let s = format!("+{}", fmt::ids(&ids));
        self.made.get_or_insert_with(Vec::new).extend(&ids);
        self.doc.last_new = ids;
        s
    }

    fn name_made(&mut self, n: &str) -> Result<(), String> {
        let made = self.made.clone().unwrap_or_default();
        if made.is_empty() {
            return Err(NAME_NEEDS_NEW.into());
        }
        let names: Vec<String> = if made.len() == 1 { vec![n.to_string()] } else { (1..=made.len()).map(|k| format!("{n}.{k}")).collect() };
        // the numbered names must be valid too, or the saved file would not load
        if let Some(bad) = names.iter().find(|nm| !valid_name(nm)) {
            return Err(format!("name '{bad}' is too long (64 characters at most)"));
        }
        for (id, nm) in made.iter().zip(names) {
            self.set_name(*id, &nm)?;
        }
        Ok(())
    }

    fn set_name(&mut self, id: u32, nm: &str) -> Result<(), String> {
        if let Some(other) = self.doc.id_by_name(nm) {
            if other != id {
                return Err(format!("name '{nm}' is taken by #{other}"));
            }
        }
        self.doc.set_name_of(id, Some(nm.to_string()));
        Ok(())
    }

    fn solid_of(&self, id: u32) -> Result<crate::solid::Solid, String> {
        match &self.doc.get(id).unwrap().shape {
            Shape::Solid(s) => Ok((**s).clone()),
            _ => Err(format!("#{id} is not a solid")),
        }
    }

    /// Replace `target` by `op` of it with each of `tools`, erasing the tools.
    fn boolean(&mut self, target: u32, tools: &[u32], op: crate::solid::Op) -> Result<(), String> {
        let first = self.solid_of(target)?;
        let others = tools.iter().map(|&t| self.solid_of(t)).collect::<Result<Vec<_>, _>>()?;
        let mut acc = first.clone();
        for t in &others {
            acc = crate::solid::Solid::Bool { op, a: Box::new(acc), b: Box::new(t.clone()) };
        }
        // e.g. an intersection of solids that do not touch
        if !acc.is_valid() {
            return Err(format!("result #{target} would be empty or degenerate"));
        }
        savable(&acc, target)?;
        if empty_result(&acc, &std::iter::once(&first).chain(&others).collect::<Vec<_>>()) {
            return Err(format!("result #{target} would be empty"));
        }
        self.doc.set_shape(target, Shape::Solid(Box::new(acc)));
        for &t in tools {
            self.doc.remove(t);
        }
        Ok(())
    }

    fn add_solid(&mut self, s: crate::solid::Solid) -> Result<String, String> {
        if !s.is_valid() {
            return Err("solid is degenerate or out of range".into());
        }
        if let Some(e) = solid_save_error(&s) {
            return Err(format!("solid is too complex to save ({e})"));
        }
        let id = self.doc.add(Shape::Solid(Box::new(s)));
        Ok(self.created(vec![id]))
    }

    fn xform(&mut self, ids: &[u32], t: &Affine, copy: bool) -> Vec<u32> {
        let mut out = Vec::with_capacity(ids.len());
        for &id in ids {
            let e = self.doc.get(id).cloned().expect("selected id exists");
            let s = e.shape.transform(t);
            if copy {
                out.push(self.doc.add_full(e.layer, e.color, s));
            } else {
                self.doc.set_shape(id, s);
                out.push(id);
            }
        }
        out
    }

    fn shape_line(&self, id: u32) -> String {
        let e = self.doc.get(id).unwrap();
        let mut s = format!("#{} {}", id, fmt::shape(&e.shape, 4));
        if let Some(n) = &e.name {
            s.push_str(" =");
            s.push_str(n);
        }
        if e.layer != 0 {
            s.push_str(" @");
            s.push_str(&fmt::name(&self.doc.layers[e.layer].name));
        }
        if e.color != 0 {
            s.push_str(&format!(" c={}", e.color));
        }
        s
    }

    fn run(&mut self, cmd: &str, a: &[Tok]) -> Result<String, String> {
        match cmd {
            // ------------------------------------------------ draw
            "L" | "LINE" => {
                need(a, 2, "L p1 p2 [p3..]")?;
                let p = self.pts(a)?;
                if p.windows(2).any(|w| w[0].dist(w[1]) < 1e-12) {
                    return Err("zero-length segment".into());
                }
                let ids = p.windows(2).map(|w| self.doc.add(Shape::Line { a: w[0], b: w[1] })).collect();
                Ok(self.created(ids))
            }
            "PL" | "PLINE" => {
                let mut a = a;
                let mut closed = false;
                if let Some(l) = a.last() {
                    if matches!(l.raw().to_ascii_lowercase().as_str(), "c" | "close") {
                        closed = true;
                        a = &a[..a.len() - 1];
                    }
                }
                need(a, 2, "PL p1 p2 [p3..] [c]")?;
                let pts = self.pts(a)?;
                let id = self.doc.add(Shape::Poly { pts, closed });
                Ok(self.created(vec![id]))
            }
            "C" | "CIRCLE" => {
                need(a, 2, "C center r|point")?;
                let c = self.pt(&a[0])?;
                let r = if is_pt(a[1].raw()) { self.pt(&a[1])?.dist(c) } else { num(a[1].raw())? };
                if r <= 0.0 {
                    return Err("radius must be > 0".into());
                }
                let id = self.doc.add(Shape::Circle { c, r });
                Ok(self.created(vec![id]))
            }
            "A" | "ARC" => {
                need(a, 4, "A center r a0 a1")?;
                let c = self.pt(&a[0])?;
                let (r, a0, a1) = (num(a[1].raw())?, num(a[2].raw())?, num(a[3].raw())?);
                if r <= 0.0 {
                    return Err("radius must be > 0".into());
                }
                let (a0, a1) = (norm_deg(a0), norm_deg(a1));
                // equal angles mean a full turn: store it as the circle it is
                let s = if (a0 - a1).abs() < 1e-9 { Shape::Circle { c, r } } else { Shape::Arc { c, r, a0, a1 } };
                let id = self.doc.add(s);
                Ok(self.created(vec![id]))
            }
            "A3" => {
                need(a, 3, "A3 p1 p2 p3")?;
                let p = self.pts(&a[..3])?;
                let s = arc_from_3(p[0], p[1], p[2]).ok_or("points are collinear")?;
                let id = self.doc.add(s);
                Ok(self.created(vec![id]))
            }
            "R" | "RECT" => {
                need(a, 2, "R p1 p2")?;
                let p1 = self.pt(&a[0])?;
                let p2 = self.pt(&a[1])?;
                if (p1.x - p2.x).abs() < 1e-12 || (p1.y - p2.y).abs() < 1e-12 {
                    return Err("rectangle has zero width or height".into());
                }
                let pts = vec![p1, v2(p2.x, p1.y), p2, v2(p1.x, p2.y)];
                let id = self.doc.add(Shape::Poly { pts, closed: true });
                Ok(self.created(vec![id]))
            }
            "PG" | "POLYGON" => {
                need(a, 3, "PG center r n [rot]")?;
                let c = self.pt(&a[0])?;
                let r = num(a[1].raw())?;
                let n = num(a[2].raw())? as usize;
                let rot = a.get(3).map(|t| num(t.raw())).transpose()?.unwrap_or(0.0);
                if !(3..=100_000).contains(&n) || r <= 0.0 {
                    return Err("need 3 <= n <= 100000 and r > 0".into());
                }
                let pts = (0..n).map(|k| c + polar(r, rot + 360.0 * k as f64 / n as f64)).collect();
                let id = self.doc.add(Shape::Poly { pts, closed: true });
                Ok(self.created(vec![id]))
            }
            "H" | "HATCH" => {
                let mut loops: Vec<Vec<V2>> = vec![vec![]];
                for t in a {
                    if t.raw() == "/" {
                        loops.push(vec![]);
                    } else {
                        let p = self.pt(t)?;
                        loops.last_mut().unwrap().push(p);
                    }
                }
                if loops.iter().any(|l| l.len() < 3) {
                    return Err("each loop needs 3+ points (H p p p [/ p p p])".into());
                }
                let id = self.doc.add(Shape::Hatch { loops });
                Ok(self.created(vec![id]))
            }
            "CO" | "COLOR" | "COLOUR" => {
                need(a, 1, "CO aci | CO s aci")?;
                let parse = |t: &Tok| -> Result<u8, String> {
                    let r = t.raw();
                    if r.eq_ignore_ascii_case("bylayer") {
                        return Ok(0);
                    }
                    let c = num(r)?;
                    if !(0.0..=255.0).contains(&c) || c.fract() != 0.0 {
                        return Err(format!("bad color {r} (ACI 1-255, 0 = by layer)"));
                    }
                    Ok(c as u8)
                };
                if a.len() == 1 {
                    self.doc.color = parse(&a[0])?;
                    return Ok(format!("color {}", if self.doc.color == 0 { "bylayer".to_string() } else { self.doc.color.to_string() }));
                }
                let ids = self.sel(&a[0])?;
                let c = parse(&a[1])?;
                for &id in &ids {
                    self.doc.set_color_of(id, c);
                }
                Ok(format!("~{}", fmt::ids(&ids)))
            }
            "T" | "TEXT" => {
                need(a, 3, "T p h \"text\" [rot]")?;
                let p = self.pt(&a[0])?;
                let h = num(a[1].raw())?;
                let s = a[2].raw().to_string();
                let rot = a.get(3).map(|t| num(t.raw())).transpose()?.unwrap_or(0.0);
                if h <= 0.0 {
                    return Err("height must be > 0".into());
                }
                if s.trim().is_empty() {
                    return Err("text is empty".into());
                }
                let id = self.doc.add(Shape::Text { p, h, rot: norm_deg(rot), s });
                Ok(self.created(vec![id]))
            }
            // ------------------------------------------------ edit
            "M" | "MOVE" => {
                need(a, 2, "M s dx,dy | M s p1 p2")?;
                let ids = self.sel(&a[0])?;
                let v = self.delta(&a[1..])?;
                let out = self.xform(&ids, &Affine::translate(v), false);
                Ok(format!("~{}", fmt::ids(&out)))
            }
            "CP" | "COPY" => {
                need(a, 2, "CP s dx,dy [n] | CP s p1 p2 [n]")?;
                let ids = self.sel(&a[0])?;
                let rest = &a[1..];
                let (vt, n) = match rest.last() {
                    Some(l) if rest.len() >= 2 && !is_pt(l.raw()) => (&rest[..rest.len() - 1], num(l.raw())?.max(1.0) as usize),
                    _ => (rest, 1),
                };
                copies_ok(ids.len(), n)?;
                let v = self.delta(vt)?;
                let mut out = Vec::new();
                for k in 1..=n {
                    out.extend(self.xform(&ids, &Affine::translate(v * k as f64), true));
                }
                Ok(self.created(out))
            }
            "RO" | "ROTATE" => {
                need(a, 3, "RO s center deg")?;
                let ids = self.sel(&a[0])?;
                let c = self.pt(&a[1])?;
                let ang = num(a[2].raw())?;
                let out = self.xform(&ids, &Affine::rotate_about(c, ang), false);
                Ok(format!("~{}", fmt::ids(&out)))
            }
            "SC" | "SCALE" => {
                need(a, 3, "SC s center factor")?;
                let ids = self.sel(&a[0])?;
                let c = self.pt(&a[1])?;
                let f = num(a[2].raw())?;
                if f <= 0.0 {
                    return Err("factor must be > 0".into());
                }
                let out = self.xform(&ids, &Affine::scale_about(c, f), false);
                Ok(format!("~{}", fmt::ids(&out)))
            }
            "MI" | "MIRROR" => {
                need(a, 3, "MI s p1 p2 [m]")?;
                let ids = self.sel(&a[0])?;
                let p1 = self.pt(&a[1])?;
                let p2 = self.pt(&a[2])?;
                if p1.dist(p2) < 1e-12 {
                    return Err("mirror line needs two distinct points".into());
                }
                if a.len() > 4 {
                    return Err("usage: MI s p1 p2 [m]".into());
                }
                let mv = match a.get(3).map(|t| t.raw().to_ascii_lowercase()) {
                    None => false,
                    Some(m) if matches!(m.as_str(), "m" | "move" | "m=move") => true,
                    Some(m) => return Err(format!("MI: '{m}' is not an option (m moves instead of copying)")),
                };
                let t = Affine::mirror(p1, p2);
                if mv {
                    let out = self.xform(&ids, &t, false);
                    Ok(format!("~{}", fmt::ids(&out)))
                } else {
                    let out = self.xform(&ids, &t, true);
                    Ok(self.created(out))
                }
            }
            "E" | "ERASE" | "DEL" => {
                need(a, 1, "E s..")?;
                let ids = sel_all(self, a)?;
                for id in &ids {
                    self.doc.remove(*id);
                }
                Ok(format!("-{}", fmt::ids(&ids)))
            }
            "O" | "OFFSET" => {
                need(a, 2, "O s dist [side_point]")?;
                let ids = self.sel(&a[0])?;
                let d = num(a[1].raw())?;
                if d.abs() < 1e-12 {
                    return Err("offset distance must not be 0".into());
                }
                let side = a.get(2).map(|t| self.pt(t)).transpose()?;
                let mut out = Vec::new();
                for id in ids {
                    let e = self.doc.get(id).unwrap().clone();
                    let s = match side {
                        Some(sp) => {
                            let c1 = offset(&e.shape, d.abs());
                            let c2 = offset(&e.shape, -d.abs());
                            match (c1, c2) {
                                (Some(x), Some(y)) => Some(if x.dist_to(sp) <= y.dist_to(sp) { x } else { y }),
                                (x, y) => x.or(y),
                            }
                        }
                        None => offset(&e.shape, d),
                    }
                    .ok_or_else(|| format!("#{id} can't be offset by {}", fmt::n(d)))?;
                    out.push(self.doc.add_full(e.layer, e.color, s));
                }
                Ok(self.created(out))
            }
            "TR" | "TRIM" => {
                need(a, 2, "TR #id pick_point")?;
                let id = self.sel(&a[0])?[0];
                let pick = self.pt(&a[1])?;
                let e = self.doc.get(id).unwrap().clone();
                let tb = e.shape.draw_bbox().expand(1e-9);
                let cutters: Vec<Piece> = self
                    .doc
                    .ents()
                    .filter(|o| o.id != id && self.doc.visible(o) && o.shape.draw_bbox().overlaps(&tb))
                    .flat_map(|o| o.shape.piece_vec())
                    .collect();
                let parts = trim(&e.shape, &cutters, pick).map_err(|m| format!("#{id}: {m}"))?;
                let mut it = parts.into_iter();
                match it.next() {
                    None => {
                        self.doc.remove(id);
                        Ok(format!("-{id}"))
                    }
                    Some(first) => {
                        self.doc.set_shape(id, first);
                        let extra: Vec<u32> = it.map(|s| self.doc.add_full(e.layer, e.color, s)).collect();
                        if extra.is_empty() {
                            Ok(format!("~{id}"))
                        } else {
                            let c = self.created(extra);
                            Ok(format!("~{id} {c}"))
                        }
                    }
                }
            }
            "X" | "EXPLODE" => {
                need(a, 1, "X s..")?;
                let ids = sel_all(self, a)?;
                let (mut gone, mut made) = (Vec::new(), Vec::new());
                for id in ids {
                    let e = self.doc.get(id).unwrap().clone();
                    match &e.shape {
                        Shape::Poly { pts, closed } => {
                            self.doc.remove(id);
                            gone.push(id);
                            for (p, q) in poly_segs(pts, *closed) {
                                made.push(self.doc.add_full(e.layer, e.color, Shape::Line { a: p, b: q }));
                            }
                        }
                        Shape::Hatch { loops } => {
                            self.doc.remove(id);
                            gone.push(id);
                            for l in loops {
                                made.push(self.doc.add_full(e.layer, e.color, Shape::Poly { pts: l.clone(), closed: true }));
                            }
                        }
                        Shape::Dim { .. } => {
                            self.doc.remove(id);
                            gone.push(id);
                            for part in e.shape.flat().unwrap_or_default() {
                                made.push(self.doc.add_full(e.layer, e.color, part));
                            }
                        }
                        _ => {}
                    }
                }
                if gone.is_empty() {
                    return Err("nothing to explode (only polylines, fills and dimensions)".into());
                }
                let c = self.created(made);
                Ok(format!("-{} {}", fmt::ids(&gone), c))
            }
            "AR" | "ARRAY" => {
                need(a, 5, "AR s nx ny dx dy")?;
                let ids = self.sel(&a[0])?;
                let (fx, fy) = (num(a[1].raw())?.floor(), num(a[2].raw())?.floor());
                let (dx, dy) = (num(a[3].raw())?, num(a[4].raw())?);
                // sizes are checked as numbers first: a product of huge counts must not wrap
                if !(fx >= 1.0 && fy >= 1.0 && fx * fy <= 100_000.0) {
                    return Err("bad array size (nx, ny >= 1, nx*ny <= 100000)".into());
                }
                let (nx, ny) = (fx as usize, fy as usize);
                if nx * ny == 1 {
                    return Err("nothing to array (1 x 1 makes no copies)".into());
                }
                copies_ok(ids.len(), nx * ny - 1)?;
                let mut out = Vec::new();
                for j in 0..ny {
                    for i in 0..nx {
                        if i == 0 && j == 0 {
                            continue;
                        }
                        out.extend(self.xform(&ids, &Affine::translate(v2(dx * i as f64, dy * j as f64)), true));
                    }
                }
                Ok(self.created(out))
            }
            "PA" | "PARRAY" => {
                need(a, 3, "PA s center n [total_deg]")?;
                let ids = self.sel(&a[0])?;
                let c = self.pt(&a[1])?;
                let n = num(a[2].raw())? as usize;
                let total = a.get(3).map(|t| num(t.raw())).transpose()?.unwrap_or(360.0);
                if !(2..=100_000).contains(&n) {
                    return Err("n must be >= 2".into());
                }
                copies_ok(ids.len(), n - 1)?;
                let step = if (total.abs() - 360.0).abs() < 1e-9 { total / n as f64 } else { total / (n - 1) as f64 };
                let mut out = Vec::new();
                for k in 1..n {
                    out.extend(self.xform(&ids, &Affine::rotate_about(c, step * k as f64), true));
                }
                Ok(self.created(out))
            }
            "CL" | "CHLAYER" => {
                need(a, 2, "CL s.. layer")?;
                let (sel, layer) = a.split_at(a.len() - 1);
                let ids = sel_all(self, sel)?;
                let layer = &layer[0];
                if layer.raw().trim().is_empty() {
                    return Err("layer name is empty".into());
                }
                // CL #1 #2 forgot the layer; a layer really called #2 is written "#2"
                if matches!(layer, Tok::W(w) if w.starts_with('#')) {
                    return Err(format!("'{}' is a selection, not a layer name (CL s.. layer)", layer.raw()));
                }
                let li = self.doc.ensure_layer(layer.raw(), None);
                for id in &ids {
                    self.doc.set_layer_of(*id, li);
                }
                Ok(format!("~{}", fmt::ids(&ids)))
            }
            // ---------------------------------------------- layers
            "LA" | "LAYER" => {
                if a.is_empty() {
                    let mut o = String::new();
                    for (i, l) in self.doc.layers.iter().enumerate() {
                        let n = self.doc.ents().filter(|e| e.layer == i).count();
                        push_line(&mut o, &format!("{} {} n={}{}{}", fmt::name(&l.name), l.color, n, if l.on { "" } else { " off" }, if i == self.doc.cur { " *" } else { "" }));
                    }
                    return Ok(o);
                }
                if a[0].raw().trim().is_empty() {
                    return Err("layer name is empty".into());
                }
                let color = match a.get(1) {
                    Some(t) => {
                        let c = num(t.raw())?;
                        if !(1.0..=255.0).contains(&c) || c.fract() != 0.0 {
                            return Err(format!("bad color {} (ACI 1-255)", t.raw()));
                        }
                        Some(c as u8)
                    }
                    None => None,
                };
                let li = self.doc.ensure_layer(a[0].raw(), color);
                self.doc.cur = li;
                Ok(format!("layer {}", fmt::name(&self.doc.layers[li].name)))
            }
            "LAON" | "LAOFF" => {
                need(a, 1, "LAON|LAOFF name")?;
                let li = self.doc.layer_idx(a[0].raw()).ok_or_else(|| format!("no layer '{}'", a[0].raw()))?;
                self.doc.layers[li].on = cmd == "LAON";
                Ok(format!("{} {}", fmt::name(&self.doc.layers[li].name), if cmd == "LAON" { "on" } else { "off" }))
            }
            // ----------------------------------------------- query
            "LS" | "LIST" => {
                let ids = self.sel_or_all(a)?;
                Ok(ids.iter().map(|id| self.shape_line(*id)).collect::<Vec<_>>().join("\n"))
            }
            "BB" | "BBOX" => {
                let ids = self.sel_or_all(a)?;
                let mut bb = BBox::empty();
                let mut b3 = crate::solid::B3::empty();
                for id in ids {
                    match &self.doc.get(id).unwrap().shape {
                        // the real extent (the mesh), not the parts' envelope
                        Shape::Solid(so) => {
                            let m = so.mesh().bbox();
                            bb.union(&m.to_2d());
                            b3.union(&m);
                        }
                        s => bb.union(&s.bbox()),
                    }
                }
                if bb.is_empty() {
                    return Ok("empty".into());
                }
                let s = bb.size();
                let mut o = format!("{} {} w={} h={}", fmt::pt(bb.min, 4), fmt::pt(bb.max, 4), fmt::qty(s.x), fmt::qty(s.y));
                if !b3.is_empty() {
                    o.push_str(&format!(" z={}..{} d={}", fmt::n(b3.min.z), fmt::n(b3.max.z), fmt::qty(b3.max.z - b3.min.z)));
                }
                Ok(o)
            }
            "INFO" => {
                let mut counts = std::collections::BTreeMap::new();
                for e in self.doc.ents() {
                    *counts.entry(e.shape.kind()).or_insert(0usize) += 1;
                }
                let mut o = format!("n={}", self.doc.len());
                for (k, v) in counts {
                    o.push_str(&format!(" {k}={v}"));
                }
                o.push_str(&format!(" layers={} cur={}", self.doc.layers.len(), fmt::name(&self.doc.layers[self.doc.cur].name)));
                let bb = self.doc.bbox(false);
                if !bb.is_empty() {
                    o.push_str(&format!(" bb={} {}", fmt::pt(bb.min, 4), fmt::pt(bb.max, 4)));
                }
                let mut b3 = crate::solid::B3::empty();
                for e in self.doc.ents() {
                    if let Shape::Solid(so) = &e.shape {
                        b3.union(&so.bbox3());
                    }
                }
                if !b3.is_empty() {
                    o.push_str(&format!(" z={}..{}", fmt::n(b3.min.z), fmt::n(b3.max.z)));
                }
                Ok(o)
            }
            "D" | "DIST" => {
                need(a, 2, "D p1 p2")?;
                let p = self.pt(&a[0])?;
                let q = self.pt(&a[1])?;
                let d = q - p;
                Ok(format!("d={} ang={} dx={} dy={}", fmt::n(d.len()), fmt::n(d.ang()), fmt::n(d.x), fmt::n(d.y)))
            }
            "AREA" => {
                need(a, 1, "AREA s..")?;
                let ids = sel_all(self, a)?;
                let mut lines = Vec::new();
                // areas and volumes are summed apart: mm2 and mm3 don't add up
                let (mut area, mut vol, mut solids, mut flats) = (0.0, 0.0, 0, 0);
                for id in &ids {
                    let s = &self.doc.get(*id).unwrap().shape;
                    if let Shape::Solid(so) = s {
                        let m = so.mesh();
                        let v = m.volume();
                        vol += v;
                        solids += 1;
                        lines.push(format!("#{id} vol={} surf={}", fmt::qty(v), fmt::qty(m.area())));
                        continue;
                    }
                    match s.area() {
                        Some(ar) => {
                            area += ar;
                            flats += 1;
                            lines.push(format!("#{id} a={} p={}", fmt::qty(ar), fmt::qty(s.length())));
                        }
                        None => lines.push(format!("#{id} len={}", fmt::qty(s.length()))),
                    }
                }
                if ids.len() > 1 {
                    lines.push(match (flats, solids) {
                        (0, 0) => "total=0".to_string(),
                        (_, 0) => format!("total={}", fmt::qty(area)),
                        (0, _) => format!("total={}", fmt::qty(vol)),
                        _ => format!("total a={} vol={}", fmt::qty(area), fmt::qty(vol)),
                    });
                }
                Ok(lines.join("\n"))
            }
            "ID" => {
                need(a, 1, "ID p")?;
                let p = self.pt(&a[0])?;
                let best = self
                    .doc
                    .ents()
                    .filter(|e| self.doc.visible(e))
                    .map(|e| (e.shape.dist_to(p), e.id))
                    .min_by(|x, y| x.0.total_cmp(&y.0));
                Ok(match best {
                    Some((d, id)) => format!("{} d={}", self.shape_line(id), fmt::n(d)),
                    None => "none".into(),
                })
            }
            "INT" | "ISECT" => {
                need(a, 1, "INT s..")?;
                let ids = sel_all(self, a)?;
                let mut pts: Vec<V2> = Vec::new();
                for i in 0..ids.len() {
                    for j in i + 1..ids.len() {
                        let (x, y) = (&self.doc.get(ids[i]).unwrap().shape, &self.doc.get(ids[j]).unwrap().shape);
                        for p in isect_shapes(x, y) {
                            if !pts.iter().any(|q| q.dist(p) < 1e-9) {
                                pts.push(p);
                            }
                        }
                    }
                }
                Ok(if pts.is_empty() { "none".into() } else { pts.iter().map(|p| fmt::pt(*p, 4)).collect::<Vec<_>>().join(" ") })
            }
            // ------------------------------------------ names, dims
            "N" | "NAME" => {
                need(a, 2, "N s name | N s -")?;
                let ids = self.sel(&a[0])?;
                let n = a[1].raw();
                if n == "-" {
                    for &id in &ids {
                        self.doc.set_name_of(id, None);
                    }
                    return Ok(format!("~{}", fmt::ids(&ids)));
                }
                if ids.len() != 1 {
                    return Err(format!("N gives one object a name; {} selected", ids.len()));
                }
                if a.len() > 2 {
                    return Err("a name is one word (letters, digits, _ .)".into());
                }
                if !valid_name(n) {
                    return Err(format!("bad name '{n}' (letter or _ first, then letters, digits, _ .)"));
                }
                self.set_name(ids[0], n)?;
                Ok(format!("~{}", ids[0]))
            }
            "DIM" => {
                need(a, 2, "DIM p1 p2 [offset] [text_h]")?;
                let p1 = self.pt(&a[0])?;
                let p2 = self.pt(&a[1])?;
                let l = p1.dist(p2);
                if l < 1e-12 {
                    return Err("dimension needs two distinct points".into());
                }
                let off = a.get(2).map(|t| num(t.raw())).transpose()?.unwrap_or(l / 8.0);
                let h = match a.get(3) {
                    Some(t) => num(t.raw())?,
                    None => {
                        // not tied to the offset: a dimension placed further out keeps its text size
                        let mut bb = self.doc.bbox(false);
                        bb.add(p1);
                        bb.add(p2);
                        let sz = bb.size();
                        default_dim_h(self.doc, sz.x.max(sz.y))
                    }
                };
                if h <= 0.0 {
                    return Err("text height must be > 0".into());
                }
                let id = self.doc.add(Shape::Dim { a: p1, b: p2, off, h });
                Ok(self.created(vec![id]))
            }
            "AD" | "AUTODIM" => {
                need(a, 1, "AD s [offset]")?;
                let ids = self.sel(&a[0])?;
                let mut bb = BBox::empty();
                for id in &ids {
                    bb.union(&self.doc.get(*id).unwrap().shape.bbox());
                }
                let sz = bb.size();
                if bb.is_empty() || sz.x < 1e-12 || sz.y < 1e-12 {
                    return Err("selection has no width or height to dimension".into());
                }
                let off = a.get(1).map(|t| num(t.raw())).transpose()?.unwrap_or(sz.x.max(sz.y) / 12.0).abs();
                let h = default_dim_h(self.doc, sz.x.max(sz.y));
                // width below, height to the right (left of the direction = negative offset)
                let w = self.doc.add(Shape::Dim { a: bb.min, b: v2(bb.max.x, bb.min.y), off: -off, h });
                let hh = self.doc.add(Shape::Dim { a: v2(bb.max.x, bb.min.y), b: bb.max, off: -off, h });
                Ok(self.created(vec![w, hh]))
            }
            // ------------------------------------------------- 3D
            "S" | "SOLID" => {
                need(a, 1, "S expr  e.g. S box(0,0,0 10,10,5) - cyl(5,5,0 2 5)")?;
                let src = a.iter().map(|t| t.raw()).collect::<Vec<_>>().join(" ");
                let so = {
                    let resolve = |r: &str| -> Result<crate::solid::Solid, String> {
                        let ids = self.sel(&Tok::W(r.to_string()))?;
                        if ids.len() != 1 {
                            return Err(format!("{r} must select one solid"));
                        }
                        self.solid_of(ids[0])
                    };
                    crate::solid::parse(&src, &resolve)?
                };
                self.add_solid(so)
            }
            "BOX" => {
                if let Some(t) = a.iter().find(|t| t.raw().matches(',').count() > 1) {
                    return Err(format!("bad point '{}': {POINT_2D}", t.raw()));
                }
                need(a, 3, "BOX p1 p2 h [z0]")?;
                let p1 = self.pt(&a[0])?;
                let p2 = self.pt(&a[1])?;
                let h = num(a[2].raw())?;
                let z0 = a.get(3).map(|t| num(t.raw())).transpose()?.unwrap_or(0.0);
                use crate::solid::v3;
                self.add_solid(crate::solid::Solid::Box { a: v3(p1.x, p1.y, z0), b: v3(p2.x, p2.y, z0 + h) })
            }
            "CYL" => {
                need(a, 3, "CYL center r h [z0]")?;
                let c = self.pt(&a[0])?;
                let r = num(a[1].raw())?;
                let h = num(a[2].raw())?;
                let z0 = a.get(3).map(|t| num(t.raw())).transpose()?.unwrap_or(0.0);
                let (z0, h) = if h < 0.0 { (z0 + h, -h) } else { (z0, h) };
                self.add_solid(crate::solid::Solid::Cyl { c: crate::solid::v3(c.x, c.y, z0), r, h, n: crate::solid::CYL_N })
            }
            "SPH" => {
                need(a, 2, "SPH center r [z]")?;
                let c = self.pt(&a[0])?;
                let r = num(a[1].raw())?;
                let z = a.get(2).map(|t| num(t.raw())).transpose()?.unwrap_or(0.0);
                self.add_solid(crate::solid::Solid::Sph { c: crate::solid::v3(c.x, c.y, z), r, n: crate::solid::SPH_N })
            }
            "EXT" | "EXTRUDE" => {
                need(a, 2, "EXT s h [z0] [each|one]")?;
                let ids = self.sel(&a[0])?;
                let mut rest = &a[1..];
                let mode = rest.last().map(|t| t.raw().to_ascii_lowercase()).filter(|m| m == "one" || m == "each");
                if mode.is_some() {
                    rest = &rest[..rest.len() - 1];
                }
                need(rest, 1, "EXT s h [z0] [each|one]")?;
                let h = num(rest[0].raw())?;
                let z0 = rest.get(1).map(|t| num(t.raw())).transpose()?.unwrap_or(0.0);
                let (z0, h) = if h < 0.0 { (z0 + h, -h) } else { (z0, h) };
                use crate::solid::{v3, Solid};
                let mut parts: Vec<Profile> = Vec::new();
                for id in &ids {
                    let e = self.doc.get(*id).unwrap().clone();
                    let (alone, loops) = match &e.shape {
                        Shape::Circle { c, r } => {
                            let ring = (0..crate::solid::CYL_N).map(|k| *c + polar(*r, 360.0 * k as f64 / crate::solid::CYL_N as f64)).collect();
                            (Solid::Cyl { c: v3(c.x, c.y, z0), r: *r, h, n: crate::solid::CYL_N }, vec![ring])
                        }
                        Shape::Poly { pts, closed: true } if pts.len() >= 3 => (Solid::Ext { loops: vec![pts.clone()], z0, h }, vec![pts.clone()]),
                        Shape::Hatch { loops } => (Solid::Ext { loops: loops.clone(), z0, h }, loops.clone()),
                        _ => continue,
                    };
                    // outlines without area (collinear points) are skipped like open ones
                    if alone.is_valid() {
                        let areas: Vec<f64> = loops.iter().map(|l| hatch_area(std::slice::from_ref(l))).collect();
                        let outer = (0..loops.len()).max_by(|&i, &j| areas[i].total_cmp(&areas[j])).unwrap_or(0);
                        let mut bb = BBox::empty();
                        for p in &loops[outer] {
                            bb.add(*p);
                        }
                        parts.push(Profile { id: *id, layer: e.layer, color: e.color, alone, area: areas[outer], outer, loops, bb });
                    }
                }
                if parts.is_empty() {
                    return Err("nothing closed to extrude (circles, closed polylines, fills; with area and h > 0)".into());
                }
                let mut out = Vec::new();
                match mode.as_deref() {
                    Some("one") => {
                        let loops: Vec<Vec<V2>> = parts.iter().flat_map(|p| p.loops.clone()).collect();
                        let so = Solid::Ext { loops, z0, h };
                        if !so.is_valid() {
                            return Err("combined profile is degenerate".into());
                        }
                        out.push(self.doc.add_full(parts[0].layer, parts[0].color, Shape::Solid(Box::new(so))));
                    }
                    Some(_) => {
                        for p in parts {
                            out.push(self.doc.add_full(p.layer, p.color, Shape::Solid(Box::new(p.alone))));
                        }
                    }
                    None => {
                        // a plate drawn with its holes: shapes inside another are its holes
                        for (r, holes) in nest(&parts) {
                            let p = &parts[r];
                            let so = if holes.is_empty() {
                                p.alone.clone()
                            } else {
                                let loops = p.loops.iter().chain(holes.iter().flat_map(|&k| &parts[k].loops)).cloned().collect();
                                let so = Solid::Ext { loops, z0, h };
                                if !so.is_valid() {
                                    return Err(format!("#{} with the holes inside it is degenerate (EXT .. each: a solid per shape)", p.id));
                                }
                                so
                            };
                            out.push(self.doc.add_full(p.layer, p.color, Shape::Solid(Box::new(so))));
                        }
                    }
                }
                Ok(self.created(out))
            }
            "UN" | "UNION" | "IX" | "INTERSECT" => {
                need(a, 1, "UN s.. | IX s..")?;
                let ids = sel_all(self, a)?;
                if ids.len() < 2 {
                    return Err("select two or more solids".into());
                }
                let op = if cmd.starts_with('U') { crate::solid::Op::Union } else { crate::solid::Op::Inter };
                self.boolean(ids[0], &ids[1..], op)?;
                Ok(format!("~{} -{}", ids[0], fmt::ids(&ids[1..])))
            }
            "SUB" | "SUBTRACT" => {
                need(a, 2, "SUB s tools..")?;
                let targets = self.sel(&a[0])?;
                let tools = sel_all(self, &a[1..])?;
                if tools.iter().any(|t| targets.contains(t)) {
                    return Err("a solid can't be subtracted from itself".into());
                }
                let cutters = tools.iter().map(|&k| self.solid_of(k)).collect::<Result<Vec<_>, _>>()?;
                for &t in &targets {
                    let first = self.solid_of(t)?;
                    let mut acc = first.clone();
                    for k in &cutters {
                        acc = crate::solid::Solid::Bool { op: crate::solid::Op::Sub, a: Box::new(acc), b: Box::new(k.clone()) };
                    }
                    if !acc.is_valid() {
                        return Err(format!("result #{t} would be empty or degenerate"));
                    }
                    savable(&acc, t)?;
                    // relative to the part being cut: what is left of it must not be (next to) nothing
                    if empty_result(&acc, &[&first]) {
                        return Err(format!("result #{t} would be empty"));
                    }
                    self.doc.set_shape(t, Shape::Solid(Box::new(acc)));
                }
                for &k in &tools {
                    self.doc.remove(k);
                }
                Ok(format!("~{} -{}", fmt::ids(&targets), fmt::ids(&tools)))
            }
            "MZ" => {
                need(a, 2, "MZ s dz")?;
                let ids = self.sel(&a[0])?;
                let dz = num(a[1].raw())?;
                let mut out = Vec::new();
                for id in ids {
                    if let Ok(so) = self.solid_of(id) {
                        self.doc.set_shape(id, Shape::Solid(Box::new(so.move_z(dz))));
                        out.push(id);
                    }
                }
                if out.is_empty() {
                    return Err("MZ moves solids; none selected".into());
                }
                Ok(format!("~{}", fmt::ids(&out)))
            }
            "RX" | "RY" => {
                need(a, 2, if cmd == "RX" { "RX s deg [y,z]" } else { "RY s deg [x,z]" })?;
                let ids = self.sel(&a[0])?;
                let deg = num(a[1].raw())?;
                let p = a.get(2).map(|t| parse_vec(t.raw())).transpose()?.unwrap_or_default();
                use crate::solid::v3;
                let (axis, piv) = if cmd == "RX" { ('x', v3(0.0, p.x, p.y)) } else { ('y', v3(p.x, 0.0, p.y)) };
                let m = crate::solid::m_rot(axis, deg, piv);
                let mut out = Vec::new();
                for id in ids {
                    if let Ok(so) = self.solid_of(id) {
                        self.doc.set_shape(id, Shape::Solid(Box::new(so.transform3(&m))));
                        out.push(id);
                    }
                }
                if out.is_empty() {
                    return Err(format!("{cmd} turns solids; none selected"));
                }
                Ok(format!("~{}", fmt::ids(&out)))
            }
            // ----------------------------------------------- misc
            "NEW" => {
                for id in self.doc.ids() {
                    self.doc.remove(id);
                }
                self.doc.layers.truncate(1);
                self.doc.layers[0] = crate::doc::Layer { name: "0".into(), color: 7, on: true };
                self.doc.cur = 0;
                self.doc.color = 0;
                Ok("new".into())
            }
            "IMPORT" => {
                if !self.allow_io {
                    return Err("file commands disabled here".into());
                }
                let p = a.first().ok_or("usage: IMPORT file.rcad|file.dxf")?.raw();
                let (src, rep) = io::load(std::path::Path::new(p))?;
                let mut out = Vec::new();
                for e in src.ents() {
                    let l = &src.layers[e.layer];
                    let li = match self.doc.layer_idx(&l.name) {
                        Some(i) => i,
                        None => {
                            let i = self.doc.ensure_layer(&l.name, Some(l.color));
                            self.doc.layers[i].on = l.on;
                            i
                        }
                    };
                    let id = self.doc.add_full(li, e.color, e.shape.clone());
                    // keep names that are still free here
                    if let Some(n) = &e.name {
                        if self.doc.id_by_name(n).is_none() {
                            self.doc.set_name_of(id, Some(n.clone()));
                        }
                    }
                    out.push(id);
                }
                let mut r = if out.is_empty() {
                    self.doc.last_new.clear();
                    "nothing imported".to_string()
                } else {
                    self.created(out)
                };
                if !rep.is_empty() {
                    r.push_str(&format!(" ({rep})"));
                }
                Ok(r)
            }
            _ => Err(format!("unknown command '{cmd}' (HELP lists all)")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draw_edit_undo() {
        let mut d = Doc::new();
        let o = run(&mut d, "L 0,0 @100,0 @0,50; C 50,25 10; R 0,0 100,50");
        assert!(o.ok, "{}", o.text);
        assert_eq!(o.text, "+1-2\n+3\n+4");
        let o = run(&mut d, "M #3 10,0; CP #3 0,20 3; LS #3");
        assert!(o.ok, "{}", o.text);
        assert!(o.text.ends_with("#3 C 60,25 10"), "{}", o.text);
        assert_eq!(d.len(), 7);
        run(&mut d, "U 2");
        assert_eq!(d.len(), 4);
        run(&mut d, "REDO");
        assert_eq!(d.len(), 4); // redo the move only
        assert!(run(&mut d, "LS #3").text.contains("60,25"));
    }

    #[test]
    fn errors_roll_back() {
        let mut d = Doc::new();
        let o = run(&mut d, "L 0,0 10,0; E #9; C 0,0 5");
        assert!(!o.ok);
        assert!(o.text.contains("! E #9: no #9"));
        assert_eq!(d.len(), 1);
    }

    #[test]
    fn expressions_and_polar() {
        let mut d = Doc::new();
        assert!(run(&mut d, "L 0,0 @100/2<90").ok);
        assert!(run(&mut d, "LS").text.contains("L 0,0 0,50"));
        assert_eq!(num("2*(3+4)-1").unwrap(), 13.0);
        assert!((num("pi/2").unwrap() - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
    }

    #[test]
    fn trim_and_offset() {
        let mut d = Doc::new();
        run(&mut d, "L 0,0 10,0; L 3,-1 3,1; L 7,-1 7,1");
        let o = run(&mut d, "TR #1 5,0");
        assert_eq!(o.text, "~1 +4", "{}", o.text);
        let o = run(&mut d, "O #2 2 10,0; LS #$");
        assert!(o.text.contains("L 5,-1 5,1"), "{}", o.text);
    }

    #[test]
    fn layers_and_selection() {
        let mut d = Doc::new();
        run(&mut d, "LA walls 1; R 0,0 10,10; LA 0; C 0,0 1; LAOFF walls");
        assert_eq!(run(&mut d, "LS #@walls").text, "#1 PL 0,0 10,0 10,10 0,10 c @walls");
        assert!(run(&mut d, "LA").text.contains("walls 1 n=1 off"));
    }

    #[test]
    fn rejects_runaway_and_degenerate_input() {
        let mut d = Doc::new();
        assert!(run(&mut d, "R 0,0 1,1").ok);
        for bad in ["CP #1 1,0 200000", "PG 0,0 5 2000000", "O #1 0", "T 0,0 1 \"\"", "T 0,0 1 \"  \"", "LA \"\"", "LA x 300", "LA x 0", "LA x 2.5", "CL #1 \"\"", "CL #1 \" \""] {
            let out = run(&mut d, bad);
            assert!(!out.ok, "{bad} should fail: {}", out.text);
        }
        assert_eq!(d.len(), 1);
        assert!(d.layer_idx("x").is_none());
        assert!(run(&mut d, "LA x 3; PG 0,0 5 6; CP #1 1,0 3; A 0,0 5 0 360").ok);
        assert!(matches!(d.ents().last().unwrap().shape, Shape::Circle { .. }), "full-turn arc stored as circle");
    }

    #[test]
    fn number_nesting_is_bounded() {
        assert_eq!(num(&("(".repeat(150) + "1" + &")".repeat(150))).unwrap(), 1.0);
        assert_eq!(num("--+-2").unwrap(), -2.0);
        assert!(num(&("(".repeat(500) + "1" + &")".repeat(500))).is_err());
        let e = num(&("-".repeat(2_000_000) + "1")).unwrap_err();
        assert!(e.len() < 300, "the error quotes the input cut short");
    }

    #[test]
    fn quoted_layer_in_a_selection_is_one_token() {
        let t = tokenize("LS #@\"my walls\" #@\"a\\\"b\" \"#@x y\"").unwrap();
        let raw: Vec<&str> = t.iter().map(Tok::raw).collect();
        assert_eq!(raw, ["LS", "#@my walls", "#@a\"b", "#@x y"]);
        // quotes elsewhere in a word are left alone
        assert_eq!(tokenize("a\"b").unwrap()[0].raw(), "a\"b");
    }

    #[test]
    fn three_component_points_get_a_hint() {
        let e = parse_pt("0,0,5", V2::default()).unwrap_err();
        assert!(e.contains("points are 2D") && e.contains("MZ"), "{e}");
        assert!(parse_vec("@1,2,3").is_err());
    }
}
