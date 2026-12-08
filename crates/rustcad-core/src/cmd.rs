//! The RustCAD command language: terse, line-oriented, shared by the GUI,
//! the CLI and the MCP server. Every statement is one undo step.

use crate::doc::{Doc, Entity};
use crate::fillet::{chamfer, chamfer_poly, default_pick, extend, fillet, fillet_poly, no_default_picks, Corner};
use crate::geom::*;
use crate::{fmt, io};

pub const HELP: &str = r#"RustCAD 2D+3D CAD. Statements split by ; or newline. Case-insensitive. // comment
Points: x,y | @dx,dy (rel. last pt) | r<deg | @r<deg | @ (last). Numbers accept + - * / ( ) pi
Select s: #3 | #3-7 | #2,5,9 | #* | #$ last created | #@layer | #@"my layer" | #name | #bed* | #:S (kind: L C A PL T H DIM S)
Name: end any creating command with =name (several: name.1 name.2..) | N s name | N s - (clear)
Draw: L p p.. | PL p p.. [c] | C p r|p | A c r a0 a1 (deg, CCW) | A3 p p p | R p p | PG c r n [rot]
      T p h "text" [rot] | H p p p.. [/ p p p..] (fill; inner loops are holes) | DIM p p [off] [h] | AD s [off] (overall dims of the geometry). Dim h: last dim's, else size/36
3D:   BOX p p h [z0] | CYL c r h [z0] | SPH c r [z] | EXT s h [z0] [each|one] (closed 2D; nested = holes; each: a solid per shape; one: all loops even-odd) | S expr
      UN s.. (union into first) | SUB s tools.. | IX s.. (intersect) | MZ s dz | RX s deg [y,z] | RY s deg [x,z]
      expr: box(x,y,z x,y,z) cyl(x,y,z r h [n]) sph(x,y,z r [n]) ext(z0 h x,y x,y x,y [/ ..]) #id; + - & ( ) (max 10000 terms); t | mv(dx,dy,dz) rz(deg [x,y]) rx(..) ry(..) sc(f [x,y,z]) xf(12 nums: 3x4 matrix by rows): | binds one term, so (a - b) | mv(..)
Edit: M s v|p p | CP s v|p p [n] | RO s c deg | SC s c f | MI s p p [m] (m: move) | E s..
      O s d [side_p] (+d outward/left) | TR #id pick_p | X s.. (explode) | AR s nx ny dx dy | PA s c n [deg] | CL s.. layer
      F #a #b r [pa pb] | F #pl r [p] (fillet; open pl; pa pb: on the parts kept; p: one corner, else all; r 0: sharp)
      CH: as F on lines and polyline ends (CH #pl: any polyline), d [d2] for r (chamfer) | EX #id pick_p (extend that end)
Layer: LA [name [aci]] (create/set current, list) | LAON name | LAOFF name
Color: CO aci|0 (for new objects; 0 = by layer) | CO s aci|0 (recolour)
Query: LS [s..] (long cut; LS! s full) | BB [s..] (solids: z too) | INFO | D p p | AREA s.. (solids: volume, surface) | ID p | INT s..
Other: U [n] | REDO [n] | NEW | OPEN f (not MCP) | SAVE [f] | EXPORT f.dxf|.svg|.png|.stl|.obj | IMPORT f.rcad|.dxf (merge)
Reply: +ids created  ~ids changed  -ids erased  ! error  (..) note"#;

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
    let out = run_statements(doc, src, allow_io, batch);
    // a mesh kept for a later statement is not kept past the run: its solid
    // may already be erased, undone or never applied
    crate::solid::forget_kept_mesh();
    out
}

fn run_statements(doc: &mut Doc, src: &str, allow_io: bool, batch: bool) -> Out {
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
    if s.starts_with('#') {
        return Err(second_selection(s, "a number"));
    }
    let mut p = P { b: s.as_bytes(), i: 0, d: 0 };
    match p.expr() {
        Some(v) if p.i == s.len() && v.is_finite() => Ok(v),
        _ => Err(format!("bad number '{}'", clip(s))),
    }
}

/// A selection where a number or point goes (`C 0,0 #1`, or `EXT #o #i 2`:
/// see `combine_hint`).
fn second_selection(s: &str, want: &str) -> String {
    format!("'{}' {SEL_WHERE} {want} goes", clip(s))
}

const SEL_WHERE: &str = "is a selection where";

/// `EXT #o #i 2`: a command whose first argument is a selection (it read
/// one, and the first token is one) got a second one straight after it,
/// where a number or point goes; say how to combine them. A stray selection
/// further on (`CP #1 1,0 #1`, in a count) is not a second one to combine.
fn combine_hint(e: String, a: &[Tok], took_sel: bool) -> String {
    match (a.first(), a.get(1)) {
        (Some(t), Some(u)) if took_sel && t.raw().starts_with('#') && u.raw().starts_with('#') && e.contains(&format!("'{}' {SEL_WHERE}", clip(u.raw()))) => e + " (one selection: combine several as #a,b)",
        _ => e,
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
    if s.starts_with('#') {
        return Err(second_selection(s, "a point"));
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

/// LS cuts a shape's text longer than LS_CUT bytes to its first LS_HEAD, and
/// stops after LS_LINES objects or LS_BYTES of text; LS! shows everything.
/// INT lists at most LS_LINES points.
const LS_CUT: usize = 600;
const LS_HEAD: usize = 240;
const LS_LINES: usize = 500;
const LS_BYTES: usize = 30_000;
/// Longest id list a hint to list the rest may give.
const LS_REST: usize = 200;

/// The ids `v` as a selection body ("3-5,9") at most LS_REST characters
/// long, and how many ids it names: all of them, or the lowest ones.
fn ids_upto(v: &[u32]) -> (String, usize) {
    let mut v = v.to_vec();
    v.sort_unstable();
    v.dedup();
    let (mut len, mut i) = (0, 0);
    while i < v.len() {
        let mut j = i;
        while j + 1 < v.len() && v[j + 1] == v[j] + 1 {
            j += 1;
        }
        let piece = v[i].to_string().len() + if j > i { 1 + v[j].to_string().len() } else { 0 };
        if i > 0 && len + 1 + piece > LS_REST {
            break;
        }
        len += piece + usize::from(i > 0);
        i = j + 1;
    }
    (fmt::ids(&v[..i]), i)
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
            let (d, rep) = io::load_unnamed(std::path::Path::new(p))?;
            *doc = d;
            // a new revision (views keyed on it refresh), and as freshly loaded, not unsaved
            doc.rev += 1;
            doc.saved_rev = doc.rev;
            return Ok((format!("opened {} n={}{}", p, doc.len(), if rep.is_empty() { String::new() } else { format!(" ({rep})") }), true));
        }
        "SAVE" | "EXPORT" => {
            let path = match args.first() {
                Some(t) => std::path::PathBuf::from(t.raw()),
                None => doc.path.clone().ok_or("no file name: SAVE file.rcad")?,
            };
            // a bad extension is named once, before the absolute path is
            io::format_of(&path)?;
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
    let mut cx = Cx { doc, last, allow_io, made: None, replay: !allow_io && !batch, took_sel: Default::default() };
    let res = cx.run(&cmd, args).map_err(|e| combine_hint(e, args, cx.took_sel.get())).and_then(|t| match &name {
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
    /// Replaying a saved file: take what older versions wrote (e.g. a
    /// polyline of one repeated point) instead of refusing it.
    replay: bool,
    /// A selection was read (so a later `#..` token may be a second one).
    took_sel: std::cell::Cell<bool>,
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
    let v = acc.with_mesh(|m| m.volume()).abs();
    v.is_nan() || v <= 1e-12 * r
}

/// Two boxes overlap with some thickness on every axis (relative to their size).
fn meets(a: &crate::solid::B3, b: &crate::solid::B3) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let s = a.size();
    let t = b.size();
    let tol = 1e-9 * s.x.abs().max(s.y.abs()).max(s.z.abs()).max(t.x.abs()).max(t.y.abs()).max(t.z.abs());
    a.min.x.max(b.min.x) < a.max.x.min(b.max.x) - tol && a.min.y.max(b.min.y) < a.max.y.min(b.max.y) - tol && a.min.z.max(b.min.z) < a.max.z.min(b.max.z) - tol
}

/// Offset `s` by `|d|` to the side `sp` is on: into or out of a closed
/// shape, left or right of an open one. None if that side can't be offset
/// (e.g. inward by more than the shape allows): never the other side.
pub fn offset_toward(s: &Shape, d: f64, sp: V2) -> Option<Shape> {
    let inward = match s {
        Shape::Circle { c, r } | Shape::Arc { c, r, .. } => sp.dist(*c) < *r,
        Shape::Poly { pts, closed: true } => point_in_poly(sp, pts),
        _ => {
            // lines and open polylines: whichever side a hair's offset nears
            let bb = s.bbox();
            let eps = 1e-6 * bb.size().len().max(1e-9);
            match (offset(s, eps), offset(s, -eps)) {
                (Some(p), Some(m)) => m.dist_to(sp) < p.dist_to(sp),
                (p, _) => p.is_none(),
            }
        }
    };
    offset_kept(s, if inward { -d.abs() } else { d.abs() })
}

/// `offset`, but None where the result collapses to nothing (a polyline of
/// one repeated point, say), as PL refuses.
fn offset_kept(s: &Shape, d: f64) -> Option<Shape> {
    offset(s, d).filter(|r| r.length() > 1e-9 * s.length())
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
    /// The area of its largest loop: anything inside it is smaller.
    area: f64,
    /// Bounds of all its loops.
    bb: BBox,
    /// A circle (center, radius): cut from a plate as the exact cyl() it
    /// extrudes to.
    circle: Option<(V2, f64)>,
    /// Its edges on a grid, made when first needed.
    grid: std::cell::OnceCell<EdgeGrid>,
}

/// Rounding steps (of the largest coordinate) within which outlines touch.
const TOUCH_ULPS: f64 = 16.0;

/// Area `a` is clearly bigger than `b`: an outline inside another is
/// smaller, and copies of one outline differ only by rounding.
fn bigger(a: f64, b: f64) -> bool {
    a > b * (1.0 + 1e-9)
}

/// Up to this many edges are simply all looked at, as that is quicker
/// than finding their cells.
const FEW_EDGES: usize = 16;

/// A cell of an EdgeGrid listing more edges than this gets a grid of its
/// own, so that a dense patch of small edges in a big outline (fine teeth
/// on one side of a long plate, say) is not looked through whole.
const CELL_EDGES: usize = 32;

/// Levels of grids within cells, the whole grid being the first.
const GRID_DEPTH: usize = 6;

/// A cell holding a grid of its own: (SPLIT, its level).
const SPLIT: u32 = u32::MAX;

/// One level of an EdgeGrid: `n` x `n` cells over min..max, the cells
/// `first..first + n * n` of the grid, row by row.
#[derive(Clone, Copy)]
struct Level {
    min: V2,
    max: V2,
    cell: V2,
    n: usize,
    first: usize,
}

impl Level {
    fn new(min: V2, max: V2, n: usize, first: usize) -> Level {
        let sz = max - min;
        Level { min, max, cell: v2((sz.x / n as f64).max(f64::MIN_POSITIVE), (sz.y / n as f64).max(f64::MIN_POSITIVE)), n, first }
    }

    fn col(&self, x: f64) -> usize {
        (((x - self.min.x) / self.cell.x).floor().max(0.0) as usize).min(self.n - 1)
    }

    fn row(&self, y: f64) -> usize {
        (((y - self.min.y) / self.cell.y).floor().max(0.0) as usize).min(self.n - 1)
    }

    /// The cells within `r` (grown by `pad`) of segment `a`-`b`, as runs
    /// (row, first column, last column) given to `f` until it returns true;
    /// true if it did.
    fn rows(&self, pad: f64, a: V2, b: V2, r: f64, mut f: impl FnMut(usize, usize, usize) -> bool) -> bool {
        let r = r + pad;
        let (lo, hi) = (a.y.min(b.y) - r, a.y.max(b.y) + r);
        if hi < self.min.y || lo > self.max.y || a.x.max(b.x) + r < self.min.x || a.x.min(b.x) - r > self.max.x {
            return false;
        }
        for y in self.row(lo)..=self.row(hi) {
            // the part of a-b in this row (grown by r), then its columns
            let (x0, x1) = if a.y == b.y {
                (a.x.min(b.x), a.x.max(b.x))
            } else {
                let x_at = |v: f64| a.x + (b.x - a.x) * ((v - a.y) / (b.y - a.y)).clamp(0.0, 1.0);
                let (p, q) = (x_at(self.min.y + y as f64 * self.cell.y - r), x_at(self.min.y + (y + 1) as f64 * self.cell.y + r));
                (p.min(q), p.max(q))
            };
            if x1 + r < self.min.x || x0 - r > self.max.x {
                continue;
            }
            if f(y, self.col(x0 - r), self.col(x1 + r)) {
                return true;
            }
        }
        false
    }
}

/// The edges of some loops, bucketed on a grid so that the edges near a
/// segment or a point are found without looking at all of them. Each edge
/// is listed in every cell it passes through, and a cell listing many is
/// split into a grid of its own (to GRID_DEPTH levels), so a lookup costs
/// only the cells it touches and the few edges listed in each.
struct EdgeGrid {
    segs: Vec<(V2, V2)>,
    /// The loop and the index in it of each edge.
    at: Vec<(u32, u32)>,
    /// The top level first.
    levels: Vec<Level>,
    /// Each cell's edges `list[lo..hi]` as (lo, hi), or (SPLIT, level).
    cells: Vec<(u32, u32)>,
    list: Vec<u32>,
    /// For each row of the top level, the edges listed (at any level) in
    /// its cells left of each column: row y, column x at y * (n + 1) + x.
    tally: Vec<usize>,
    /// How far past the cells it passes through an edge is listed, and a
    /// lookup looks, for rounding.
    pad: f64,
    /// The last lookup that met each edge, so a lookup meets each edge once.
    seen: Vec<std::cell::Cell<u32>>,
    stamp: std::cell::Cell<u32>,
    /// The cells and listed edges looked at so far: the work done on it.
    spent: std::cell::Cell<usize>,
}

impl EdgeGrid {
    fn new(loops: &[Vec<V2>]) -> EdgeGrid {
        let (mut segs, mut at) = (Vec::new(), Vec::new());
        for (li, l) in loops.iter().enumerate() {
            for i in 0..l.len() {
                let (a, b) = (l[i], l[(i + 1) % l.len()]);
                if a != b {
                    segs.push((a, b));
                    at.push((li as u32, i as u32));
                }
            }
        }
        let mut bb = BBox::empty();
        for (a, b) in &segs {
            bb.add(*a);
            bb.add(*b);
        }
        let (min, max) = if bb.is_empty() { (V2::default(), V2::default()) } else { (bb.min, bb.max) };
        let sz = max - min;
        // a few cells per edge (outlines fill few of them), but fewer when
        // long edges would make the lists much longer than the edges
        let len: f64 = segs.iter().map(|(a, b)| (b.x - a.x).abs() / sz.x.max(f64::MIN_POSITIVE) + (b.y - a.y).abs() / sz.y.max(f64::MIN_POSITIVE)).sum();
        let budget = (16 * segs.len()).max(1 << 22);
        let n = ((2.0 * (segs.len() as f64).sqrt()).ceil().min(budget as f64 / len.max(1.0)) as usize).clamp(1, 512);
        // rounding grows with the coordinates, not just with the size
        let far = [min.x, min.y, max.x, max.y].iter().fold(0.0f64, |m, v| m.max(v.abs()));
        let pad = 1e-9 * sz.x.max(sz.y) + 1e-14 * far;
        let k = segs.len();
        let mut g = EdgeGrid { segs, at, levels: Vec::new(), cells: Vec::new(), list: Vec::new(), tally: Vec::new(), pad, seen: (0..k).map(|_| Default::default()).collect(), stamp: Default::default(), spent: Default::default() };
        let all: Vec<u32> = (0..k as u32).collect();
        // the cells and entries the split cells may add, past the top level's
        let mut room = 8 * k.max(4096);
        g.level(min, max, n, &all, 0, &mut room);
        let mut tally = Vec::with_capacity(n * (n + 1));
        for y in 0..n {
            tally.push(0);
            for x in 0..n {
                let held = g.held(y * n + x);
                tally.push(tally[tally.len() - 1] + held);
            }
        }
        g.tally = tally;
        g
    }

    /// Adds a level of `n` x `n` cells over min..max listing those of
    /// `edges` that pass through each, and splits the cells listing more
    /// than CELL_EDGES while `room` lasts. None, adding nothing, if this
    /// level would not fit in `room` (the top level always does).
    fn level(&mut self, min: V2, max: V2, n: usize, edges: &[u32], depth: usize, room: &mut usize) -> Option<u32> {
        let lv = Level::new(min, max, n, self.cells.len());
        let mut start = vec![0usize; n * n + 1];
        for &e in edges {
            let (a, b) = self.segs[e as usize];
            lv.rows(self.pad, a, b, 0.0, |y, x0, x1| {
                for x in x0..=x1 {
                    start[y * n + x + 1] += 1;
                }
                false
            });
        }
        for c in 0..n * n {
            start[c + 1] += start[c];
        }
        if depth > 0 {
            if start[n * n] + n * n > *room {
                return None;
            }
            *room -= start[n * n] + n * n;
        }
        let mut fill = start.clone();
        let mut tmp = vec![0u32; start[n * n]];
        for &e in edges {
            let (a, b) = self.segs[e as usize];
            lv.rows(self.pad, a, b, 0.0, |y, x0, x1| {
                for x in x0..=x1 {
                    tmp[fill[y * n + x]] = e;
                    fill[y * n + x] += 1;
                }
                false
            });
        }
        let id = self.levels.len() as u32;
        self.levels.push(lv);
        self.cells.resize(lv.first + n * n, (0, 0));
        for c in 0..n * n {
            let here = &tmp[start[c]..start[c + 1]];
            // a cell about as small as the rounding is not worth splitting
            if here.len() > CELL_EDGES && depth + 1 < GRID_DEPTH && lv.cell.x.max(lv.cell.y) > 64.0 * self.pad {
                // how far across the cell its edges reach: an edge is listed
                // in about 1 + m * reach of m x m cells, so that edges that
                // mostly cross it (long ones, or many meeting at a point)
                // would be listed many times over for little gain
                let reach: f64 = here
                    .iter()
                    .map(|&e| {
                        let (a, b) = self.segs[e as usize];
                        ((b.x - a.x).abs() / lv.cell.x).min(1.0) + ((b.y - a.y).abs() / lv.cell.y).min(1.0)
                    })
                    .sum();
                let k = here.len() as f64;
                let m = (2.0 * k.sqrt()).min(3.0 * k / reach.max(f64::MIN_POSITIVE)).min(64.0) as usize;
                let lo = lv.min + v2((c % n) as f64 * lv.cell.x, (c / n) as f64 * lv.cell.y);
                let hi = v2(if c % n + 1 == n { lv.max.x } else { lo.x + lv.cell.x }, if c / n + 1 == n { lv.max.y } else { lo.y + lv.cell.y });
                if let Some(sub) = if m >= 4 { self.level(lo, hi, m, here, depth + 1, room) } else { None } {
                    self.cells[lv.first + c] = (SPLIT, sub);
                    continue;
                }
            }
            let lo = self.list.len() as u32;
            self.list.extend_from_slice(here);
            self.cells[lv.first + c] = (lo, self.list.len() as u32);
        }
        Some(id)
    }

    /// The entries listed in cell `c` and the levels within it.
    fn held(&self, c: usize) -> usize {
        match self.cells[c] {
            (SPLIT, sub) => {
                let l = &self.levels[sub as usize];
                (l.first..l.first + l.n * l.n).map(|c| self.held(c)).sum()
            }
            (lo, hi) => (hi - lo) as usize,
        }
    }

    /// A new stamp for `seen`: no edge carries it yet.
    fn next_stamp(&self) -> u32 {
        let stamp = self.stamp.get().wrapping_add(1);
        if stamp == 0 {
            self.seen.iter().for_each(|s| s.set(0));
            self.stamp.set(1);
            return 1;
        }
        self.stamp.set(stamp);
        stamp
    }

    /// Gives `f` each edge listed in cells of level `lv` within `r` of
    /// segment `a`-`b`, until it returns true; true if it did.
    fn visit(&self, lv: usize, a: V2, b: V2, r: f64, f: &mut impl FnMut(u32) -> bool) -> bool {
        let l = &self.levels[lv];
        l.rows(self.pad, a, b, r, |y, x0, x1| {
            self.spent.set(self.spent.get() + x1 - x0 + 1);
            (x0..=x1).any(|x| self.each(l.first + y * l.n + x, &mut *f, |sub, f| self.visit(sub, a, b, r, f)))
        })
    }

    /// Gives `f` each edge listed in cells of level `lv` on the ray from
    /// `p` to the right (or left), until it returns true; true if it did.
    fn ray(&self, lv: usize, p: V2, right: bool, f: &mut impl FnMut(u32) -> bool) -> bool {
        let l = &self.levels[lv];
        let (y, x) = (l.row(p.y), l.col(p.x));
        let cols = if right { x..l.n } else { 0..x + 1 };
        self.spent.set(self.spent.get() + cols.len());
        cols.into_iter().any(|x| self.each(l.first + y * l.n + x, &mut *f, |sub, f| self.ray(sub, p, right, f)))
    }

    /// Gives `f` each edge listed in cell `c`, or has `down` look through
    /// the level it is split into.
    fn each<F: FnMut(u32) -> bool>(&self, c: usize, f: &mut F, down: impl FnOnce(usize, &mut F) -> bool) -> bool {
        match self.cells[c] {
            (SPLIT, sub) => down(sub as usize, f),
            (lo, hi) => {
                self.spent.set(self.spent.get() + (hi - lo) as usize);
                self.list[lo as usize..hi as usize].iter().any(|&k| f(k))
            }
        }
    }

    /// Calls `f` once with each edge that may come within `r` of segment
    /// `a`-`b`, until it returns true; true if it did. `f` must not look
    /// this grid up again.
    fn any_near(&self, a: V2, b: V2, r: f64, mut f: impl FnMut(usize) -> bool) -> bool {
        let stamp = self.next_stamp();
        self.visit(0, a, b, r, &mut |k| {
            let s = &self.seen[k as usize];
            s.get() != stamp && {
                s.set(stamp);
                f(k as usize)
            }
        })
    }

    /// `p` is within `tol` of an edge.
    fn on_edge(&self, p: V2, tol: f64) -> bool {
        if self.segs.len() <= FEW_EDGES {
            return self.segs.iter().any(|&e| near_seg(p, e, tol));
        }
        self.any_near(p, p, tol, |k| near_seg(p, self.segs[k], tol))
    }

    /// `p` is inside by the even-odd rule: a ray along its row of cells, to
    /// whichever side lists fewer edges, crosses an odd number of edges.
    fn covers(&self, p: V2) -> bool {
        if self.segs.len() <= FEW_EDGES {
            return segs_cover(&self.segs, p);
        }
        let top = &self.levels[0];
        if p.y < top.min.y || p.y > top.max.y || p.x < top.min.x || p.x > top.max.x {
            return false;
        }
        let (n, y, x) = (top.n, top.row(p.y), top.col(p.x));
        let t = &self.tally[y * (n + 1)..(y + 1) * (n + 1)];
        let right = t[n] - t[x] <= t[x + 1];
        let stamp = self.next_stamp();
        let mut odd = false;
        self.ray(0, p, right, &mut |k| {
            let s = &self.seen[k as usize];
            if s.get() != stamp {
                s.set(stamp);
                let (a, b) = self.segs[k as usize];
                if (a.y > p.y) != (b.y > p.y) && left_of(p, (a, b)) == right {
                    odd = !odd;
                }
            }
            false
        });
        odd
    }
}

/// `p` is within `tol` of segment `a`-`b`.
fn near_seg(p: V2, (a, b): (V2, V2), tol: f64) -> bool {
    if p.x < a.x.min(b.x) - tol || p.x > a.x.max(b.x) + tol || p.y < a.y.min(b.y) - tol || p.y > a.y.max(b.y) + tol {
        return false;
    }
    let d = b - a;
    let t = ((p - a).dot(d) / d.dot(d)).clamp(0.0, 1.0);
    p.dist(a + d * t) <= tol
}

/// A ray from `p` to +x crosses segment `a`-`b`.
fn ray_crosses(p: V2, (a, b): (V2, V2)) -> bool {
    (a.y > p.y) != (b.y > p.y) && left_of(p, (a, b))
}

/// `p` lies left of where segment `a`-`b` (which spans `p.y`) crosses its
/// row, as `geom::point_in_poly` tells it: by x offsets from `a`, which
/// keep their digits far from the origin.
fn left_of(p: V2, (a, b): (V2, V2)) -> bool {
    p.x - a.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y)
}

/// `p` is inside these edges by the even-odd rule.
fn segs_cover(segs: &[(V2, V2)], p: V2) -> bool {
    segs.iter().filter(|&&e| ray_crosses(p, e)).count() % 2 == 1
}

/// How segment `p`-`q` meets `r`-`s`: not at all, crossing through both, or
/// touching at the given positions along `p`-`q` (0..1).
enum Meet {
    No,
    Cross,
    At(f64, f64),
}

fn meet(p: V2, q: V2, r: V2, s: V2, tol: f64) -> Meet {
    if p.x.max(q.x) + tol < r.x.min(s.x) || r.x.max(s.x) + tol < p.x.min(q.x) || p.y.max(q.y) + tol < r.y.min(s.y) || r.y.max(s.y) + tol < p.y.min(q.y) {
        return Meet::No;
    }
    let (d, e) = (q - p, s - r);
    // one lies wholly past 2 tol to one side of the other's line: they stay
    // apart (cheaper than the rest, for edges in crowded cells)
    let apart = |o: V2, dir: V2, v: V2, w: V2| {
        let (a, b, dd) = ((v - o).cross(dir), (w - o).cross(dir), dir.dot(dir));
        dd > 16.0 * tol * tol && a * b > 0.0 && a.abs().min(b.abs()) > 2.0 * tol * dd.sqrt()
    };
    if apart(p, d, r, s) || apart(r, e, p, q) {
        return Meet::No;
    }
    let (dl, el) = (d.len(), e.len());
    let den = d.cross(e);
    // one lies within tol of the other's line all along: they run together
    // (at most touching), however slightly they are tilted
    let off = |v: V2, o: V2, dir: V2, len: f64| (v - o).cross(dir).abs() / len <= tol;
    let along = (off(r, p, d, dl) && off(s, p, d, dl)) || (off(p, r, e, el) && off(q, r, e, el));
    if !along && den.abs() > 1e-12 * dl * el {
        let t = (r - p).cross(e) / den;
        let u = (r - p).cross(d) / den;
        let (et, eu) = (tol / dl, tol / el);
        if t < -et || t > 1.0 + et || u < -eu || u > 1.0 + eu {
            return Meet::No;
        }
        // an end within tol of the other segment touches it, however
        // shallow the angle that puts the crossing point past et or eu
        let end_on = || [p, q].iter().any(|&v| near_seg(v, (r, s), tol)) || [r, s].iter().any(|&v| near_seg(v, (p, q), tol));
        if t > et && t < 1.0 - et && u > eu && u < 1.0 - eu && !end_on() {
            return Meet::Cross;
        }
        let t = t.clamp(0.0, 1.0);
        return Meet::At(t, t);
    }
    // parallel: they touch only on one line, where their spans overlap
    if !along && !off(r, p, d, dl) {
        return Meet::No;
    }
    let (tr, ts) = ((r - p).dot(d) / (dl * dl), (s - p).dot(d) / (dl * dl));
    let (lo, hi) = (tr.min(ts).max(0.0), tr.max(ts).min(1.0));
    if lo > hi + tol / dl {
        return Meet::No;
    }
    Meet::At(lo, hi.max(lo))
}

/// How segment `p`-`q` meets the circle (`c`, `r`), as `meet` does.
fn circle_meet(p: V2, q: V2, c: V2, r: f64, tol: f64) -> Meet {
    let d = q - p;
    let t = ((c - p).dot(d) / d.dot(d)).clamp(0.0, 1.0);
    let (dp, dq, dm) = (p.dist(c) - r, q.dist(c) - r, (p + d * t).dist(c) - r);
    if dm < -tol && dp.max(dq) > tol {
        return Meet::Cross;
    }
    match (dp.abs() <= tol, dq.abs() <= tol) {
        (true, true) => Meet::At(0.0, 1.0),
        (true, false) => Meet::At(0.0, 0.0),
        (false, true) => Meet::At(1.0, 1.0),
        (false, false) if dm.abs() <= tol => Meet::At(t, t),
        _ => Meet::No,
    }
}

/// Where a point lies against an outline.
#[derive(Clone, Copy, PartialEq)]
enum Side {
    In,
    On,
    Out,
}

impl Profile {
    fn grid(&self) -> &EdgeGrid {
        self.grid.get_or_init(|| EdgeGrid::new(&self.loops))
    }

    /// Up to 64 of its vertices, spread over its loops, each with the
    /// middle of the edge after it: if one lies clearly outside a bigger
    /// shape (not on its outline), it is not inside it, so most shapes in a
    /// bigger one's box but not in the shape are told apart without the
    /// full `fit`. The middle is looked at when the vertex is on the outline.
    fn samples(&self) -> Vec<(V2, V2)> {
        let step = self.edges().div_ceil(64).max(1);
        self.loops.iter().flat_map(|l| (0..l.len()).map(move |i| (l[i], (l[i] + l[(i + 1) % l.len()]) * 0.5))).step_by(step).collect()
    }

    fn edges(&self) -> usize {
        self.loops.iter().map(Vec::len).sum()
    }

    /// Its edges (loop, index in it, ends), leaving out any of no length.
    fn each_edge(&self) -> impl Iterator<Item = (usize, usize, V2, V2)> + '_ {
        self.loops.iter().enumerate().flat_map(|(li, l)| (0..l.len()).map(move |i| (li, i, l[i], l[(i + 1) % l.len()]))).filter(|(_, _, a, b)| a != b)
    }

    /// Where `p` lies: clearly inside, on the outline (within `tol`), or
    /// clearly outside. A circle is the exact circle.
    fn side(&self, p: V2, tol: f64) -> Side {
        if let Some((c, r)) = self.circle {
            let d = p.dist(c) - r;
            return if d.abs() <= tol { Side::On } else if d < 0.0 { Side::In } else { Side::Out };
        }
        let g = self.grid();
        if g.on_edge(p, tol) {
            Side::On
        } else if g.covers(p) {
            Side::In
        } else {
            Side::Out
        }
    }

    /// Its box, grown by rounding: the box of any outline it can hold.
    fn grown_bb(&self) -> BBox {
        self.bb.expand(4.0 * self.tol(self))
    }

    /// How near `o`'s outline and its own count as touching against this
    /// outline: a billionth of its size, but no less than the rounding of
    /// coordinates as far out as either (a small part far from the origin).
    fn tol(&self, o: &Profile) -> f64 {
        let sz = self.bb.size();
        let far = [self.bb.min, self.bb.max, o.bb.min, o.bb.max].iter().fold(0.0f64, |m, v| m.max(v.x.abs()).max(v.y.abs()));
        (1e-9 * sz.x.max(sz.y)).max(TOUCH_ULPS * f64::EPSILON * far)
    }

    /// Their outlines cross: neither shape holds the other, and they overlap
    /// (an edge crosses one of the other's, or the outline of the smaller
    /// passes through the other's at a corner). Touching does not count. Two
    /// circles are told by their centers and radii. Two the same size with
    /// one outline (drawn from another vertex, say) count as crossing too.
    /// False if telling takes more than `cap` work (see `fit`).
    fn crosses(&self, o: &Profile, cap: usize) -> bool {
        if let (Some((c, r)), Some((d, s))) = (self.circle, o.circle) {
            let (gap, tol) = (c.dist(d), if r >= s { self.tol(o) } else { o.tol(self) });
            if gap >= r + s - tol {
                return false;
            }
            if gap > (r - s).abs() + tol {
                return true;
            }
        }
        let (a, b) = if bigger(self.area, o.area) { (o, self) } else { (self, o) };
        match a.fit(b, cap, &mut None) {
            Fit::Cross => true,
            Fit::On => !bigger(b.area, a.area),
            Fit::Out | Fit::In(_) | Fit::Unknown => false,
        }
    }

    /// The work done so far on its grid and `o`'s (see `EdgeGrid::spent`).
    fn spent(&self, o: &Profile) -> usize {
        [self, o].iter().map(|p| p.grid.get().map_or(0, |g| g.spent.get())).sum()
    }

    /// How `self` lies in `o`'s area (even-odd over all of `o`'s loops). It
    /// is inside if none of its edges cross `o`'s, every stretch of its
    /// outline between touching points is inside or on `o`'s outline, and no
    /// loop of `o` lies in `self`'s area. Their outlines cross if an edge
    /// crosses one of `o`'s or some stretches are inside and some outside
    /// (the outline passes through `o`'s at a corner). A circle `o` is the
    /// exact circle, and two circles are told by their centers and radii.
    /// Unknown once the grid lookups pass `cap` work: outlines that run
    /// close along each other for long take that much. `hint` is an edge
    /// (loop, index) of `self` to try first, and is set to the one found
    /// crossing, as one that crossed a shape tried before often crosses this
    /// one too.
    fn fit(&self, o: &Profile, cap: usize, hint: &mut Option<(usize, usize)>) -> Fit {
        if !o.bb.overlaps(&self.bb) {
            return Fit::Out;
        }
        let tol = o.tol(self);
        if let (Some((c, r)), Some((d, s))) = (self.circle, o.circle) {
            let gap = c.dist(d);
            return if gap + r <= s + tol {
                Fit::In(gap + r >= s - tol)
            } else if gap >= r + s - tol {
                Fit::Out
            } else {
                Fit::Cross
            };
        }
        let start = self.spent(o);
        let over = || self.spent(o) - start > cap;
        let mut at = match self.contacts(o, tol, &over, hint) {
            Ok(at) => at,
            Err(f) => return f,
        };
        let (mut touch, mut within, mut outside) = (false, false, false);
        for (l, at) in self.loops.iter().zip(&mut at) {
            let m = l.len();
            at.sort_by(f64::total_cmp);
            at.dedup_by(|b, a| *b - *a < 1e-12);
            touch |= !at.is_empty();
            // the loop between touching points stays on one side of o's outline
            let pos = |u: f64| {
                let u = u.rem_euclid(m as f64);
                let i = (u.floor() as usize).min(m - 1);
                l[i] + (l[(i + 1) % m] - l[i]) * (u - i as f64)
            };
            let k = at.len().max(1);
            for j in 0..k {
                let u = match at.len() {
                    0 => 0.5,
                    _ => (at[j] + if j + 1 < k { at[j + 1] } else { at[0] + m as f64 }) / 2.0,
                };
                match o.side(pos(u), tol) {
                    Side::On => touch = true,
                    Side::In => within = true,
                    Side::Out => outside = true,
                }
                if within && outside {
                    return Fit::Cross;
                }
                if over() {
                    return Fit::Unknown;
                }
            }
        }
        if outside {
            return Fit::Out;
        }
        // a loop of o in self's area (o's own hole, say): self holds some of
        // o's outside (a circle has one loop, which self is inside)
        if o.circle.is_none() {
            let sg = self.grid();
            for l in &o.loops {
                let m = l.len();
                let pick = (0..m.min(8)).flat_map(|i| [l[i], (l[i] + l[(i + 1) % m]) * 0.5]).find(|p| !sg.on_edge(*p, tol));
                if pick.is_some_and(|p| sg.covers(p)) {
                    return Fit::Out;
                }
                if over() {
                    return Fit::Unknown;
                }
            }
        }
        if within {
            Fit::In(touch)
        } else if touch {
            Fit::On
        } else {
            Fit::Out
        }
    }

    /// Where `self`'s outline touches `o`'s: positions along each of its
    /// loops (edge index + t); Err(Cross) if they cross, Err(Unknown) once
    /// `over` says the work is up. The side with fewer edges is walked
    /// against the other's grid, after the `hint` edge (see `fit`).
    fn contacts(&self, o: &Profile, tol: f64, over: &dyn Fn() -> bool, hint: &mut Option<(usize, usize)>) -> Result<Vec<Vec<f64>>, Fit> {
        if let Some((li, i)) = *hint {
            let l = &self.loops[li];
            let (p, q) = (l[i], l[(i + 1) % l.len()]);
            let crossed = match o.circle {
                Some((c, r)) => matches!(circle_meet(p, q, c, r, tol), Meet::Cross),
                None => {
                    let og = o.grid();
                    og.any_near(p, q, 2.0 * tol, |k| matches!(meet(p, q, og.segs[k].0, og.segs[k].1, tol), Meet::Cross))
                }
            };
            if crossed {
                return Err(Fit::Cross);
            }
        }
        let mut at: Vec<Vec<f64>> = vec![Vec::new(); self.loops.len()];
        let mut put = |li: usize, i: usize, m: Meet| match m {
            Meet::No => false,
            Meet::Cross => {
                *hint = Some((li, i));
                true
            }
            Meet::At(t0, t1) => {
                at[li].push(i as f64 + t0);
                at[li].push(i as f64 + t1);
                false
            }
        };
        // each edge in turn until one crosses or the work is up
        let walk = |edges: &mut dyn Iterator<Item = (usize, usize, V2, V2)>, step: &mut dyn FnMut(usize, usize, V2, V2) -> bool| {
            for (li, i, p, q) in edges {
                if step(li, i, p, q) {
                    return Err(Fit::Cross);
                }
                if over() {
                    return Err(Fit::Unknown);
                }
            }
            Ok(())
        };
        let mine = self.edges() <= o.edges();
        let walked = match o.circle {
            Some((c, r)) if mine => walk(&mut self.each_edge(), &mut |li, i, p, q| put(li, i, circle_meet(p, q, c, r, tol))),
            Some((c, r)) => {
                // o's own edges are chords, within this of the circle
                let sg = self.grid();
                let pad = r * (1.0 - (std::f64::consts::PI / o.edges() as f64).cos()) + 2.0 * tol;
                walk(&mut o.each_edge(), &mut |_, _, a, b| {
                    sg.any_near(a, b, pad, |k| {
                        let ((p, q), (li, i)) = (sg.segs[k], sg.at[k]);
                        put(li as usize, i as usize, circle_meet(p, q, c, r, tol))
                    })
                })
            }
            None if mine => {
                let og = o.grid();
                walk(&mut self.each_edge(), &mut |li, i, p, q| og.any_near(p, q, 2.0 * tol, |k| put(li, i, meet(p, q, og.segs[k].0, og.segs[k].1, tol))))
            }
            None => {
                let sg = self.grid();
                walk(&mut o.each_edge(), &mut |_, _, r, s| {
                    sg.any_near(r, s, 2.0 * tol, |k| {
                        let ((p, q), (li, i)) = (sg.segs[k], sg.at[k]);
                        put(li as usize, i as usize, meet(p, q, r, s, tol))
                    })
                })
            }
        };
        walked.map(|()| at)
    }

    /// The same outline as `o` (a doubled shape), to rounding.
    fn same(&self, o: &Profile) -> bool {
        let sz = self.bb.size();
        let tol = 1e-9 * sz.x.max(sz.y);
        self.loops.len() == o.loops.len() && self.loops.iter().zip(&o.loops).all(|(a, b)| a.len() == b.len() && a.iter().zip(b).all(|(p, q)| p.dist(*q) <= tol))
    }
}

/// Indices of profiles that repeat an earlier one (same outline).
fn repeats(ps: &[Profile]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..ps.len()).collect();
    order.sort_by(|&a, &b| ps[a].bb.min.x.total_cmp(&ps[b].bb.min.x).then(a.cmp(&b)));
    let mut dup = vec![false; ps.len()];
    for (n, &i) in order.iter().enumerate() {
        if dup[i] {
            continue;
        }
        let sz = ps[i].bb.size();
        let tol = 1e-9 * sz.x.max(sz.y);
        for &j in &order[n + 1..] {
            if ps[j].bb.min.x - ps[i].bb.min.x > tol {
                break;
            }
            if !dup[j] && ps[i].same(&ps[j]) {
                dup[j.max(i)] = true;
            }
        }
    }
    (0..ps.len()).filter(|&i| dup[i]).collect()
}

/// How one profile lies in another.
enum Fit {
    Out,
    /// Their outlines cross: neither holds the other.
    Cross,
    /// Inside; true if the outlines touch.
    In(bool),
    /// All of its outline lies on the other's.
    On,
    /// Not told within the work allowed.
    Unknown,
}

/// A root solid and its holes: (root, [(hole, touches the root)]).
type Nest = (usize, Vec<(usize, bool)>);

/// Crossing pairs named in EXT's note; one more found means "and others".
const CROSS_NOTE: usize = 3;

/// Which root solids are tested for crossing outlines. With more than
/// CROSS_ROOTS roots, or more than CROSS_EDGES outline edges between them,
/// none are (and there is no note). Otherwise every pair whose boxes
/// overlap, neither inside the other, is tested in id order until
/// CROSS_NOTE + 1 crossing pairs are found, each test stopping after
/// CROSS_STEPS work (grid cells and edges looked at) per edge of the two. A
/// pair stopped that way counts as not crossing, for the note only: which
/// shapes are holes is told by `nest` without such limits. That happens
/// only where outlines run close along each other for long, or edges crowd
/// past what the grids split. So whether a pair is named depends on
/// those two shapes alone, not on where other shapes sit or the order they
/// are listed in, and the note names the crossing pairs with the lowest
/// ids. All the tests together take at most CROSS_STEPS * CROSS_ROOTS *
/// CROSS_EDGES work, besides one grid per root.
const CROSS_ROOTS: usize = 300;
const CROSS_EDGES: usize = 50_000;
const CROSS_STEPS: usize = 8;

/// Even-odd nesting: each profile that is not inside another starts a
/// solid; profiles directly inside it are its holes; islands inside those
/// holes start solids again. Returns the roots in selection order, and up to
/// CROSS_NOTE + 1 pairs (smaller, bigger) of those solids whose outlines
/// cross, so that they overlap as separate solids rather than one being a
/// hole in the other.
fn nest(ps: &[Profile]) -> (Vec<Nest>, Vec<(usize, usize)>) {
    // the smallest profile containing each one; only bigger ones can, so
    // many equal holes in a plate are each checked against the plate alone
    let mut by_area: Vec<usize> = (0..ps.len()).collect();
    by_area.sort_by(|&a, &b| ps[b].area.total_cmp(&ps[a].area));
    // the grown boxes in that order, packed, as most pairs are told apart by
    // them; and the edges of the shapes with few, as the rest by a sample
    let grown: Vec<BBox> = by_area.iter().map(|&j| ps[j].grown_bb()).collect();
    let (mut few, mut few_at) = (Vec::new(), Vec::with_capacity(ps.len()));
    for &j in &by_area {
        if ps[j].edges() <= FEW_EDGES {
            let start = few.len();
            few.extend(ps[j].each_edge().map(|(_, _, a, b)| (a, b)));
            few_at.push(Some(start..few.len()));
        } else {
            few_at.push(None);
        }
    }
    let parent: Vec<Option<(usize, bool)>> = (0..ps.len())
        .map(|i| {
            let n = by_area.partition_point(|&j| bigger(ps[j].area, ps[i].area));
            let b = &ps[i].bb;
            let samples = ps[i].samples();
            // false as soon as a sample is clearly outside candidate k
            let probe = |k: usize| {
                let o = &ps[by_area[k]];
                let tol = o.tol(&ps[i]);
                let side = |p: V2| match (&few_at[k], o.circle) {
                    (Some(r), None) => {
                        let segs = &few[r.clone()];
                        if segs.iter().any(|&e| near_seg(p, e, tol)) {
                            Side::On
                        } else if segs_cover(segs, p) {
                            Side::In
                        } else {
                            Side::Out
                        }
                    }
                    _ => o.side(p, tol),
                };
                samples.iter().all(|&(v, mid)| match side(v) {
                    Side::In => true,
                    Side::On => side(mid) != Side::Out,
                    Side::Out => false,
                })
            };
            let mut hint = None;
            // the full test, however long it takes: which shapes are holes
            // never rests on a limit
            (0..n).rev().filter(|&k| grown[k].contains_box(b) && probe(k)).find_map(|k| match ps[i].fit(&ps[by_area[k]], usize::MAX, &mut hint) {
                Fit::In(t) => Some((by_area[k], t)),
                Fit::Cross | Fit::On | Fit::Out | Fit::Unknown => None,
            })
        })
        .collect();
    let depth = |mut i: usize| {
        let mut d = 0;
        while let Some((p, _)) = parent[i] {
            d += 1;
            i = p;
            if d > ps.len() {
                break;
            }
        }
        d
    };
    let depths: Vec<usize> = (0..ps.len()).map(depth).collect();
    let roots: Vec<Nest> = (0..ps.len())
        .filter(|&i| depths[i].is_multiple_of(2))
        .map(|r| (r, (0..ps.len()).filter_map(|c| parent[c].filter(|&(p, _)| p == r && !depths[c].is_multiple_of(2)).map(|(_, t)| (c, t))).collect()))
        .collect();
    let crossed = crossings(ps, &parent, &roots);
    (roots, crossed)
}

/// Pairs of root solids whose outlines cross (see `nest`): those with the
/// lowest ids, up to CROSS_NOTE + 1 of them, within the limits on
/// CROSS_ROOTS. An island is not tested against the solids around it.
fn crossings(ps: &[Profile], parent: &[Option<(usize, bool)>], roots: &[Nest]) -> Vec<(usize, usize)> {
    if roots.len() > CROSS_ROOTS || roots.iter().map(|(r, _)| ps[*r].edges()).sum::<usize>() > CROSS_EDGES {
        return Vec::new();
    }
    // entry/exit order of a walk down the nesting tree: a is inside b's
    // tree when b's span holds a's
    let mut kids: Vec<Vec<usize>> = vec![Vec::new(); ps.len()];
    for (c, p) in parent.iter().enumerate() {
        if let Some((p, _)) = p {
            kids[*p].push(c);
        }
    }
    let (mut tin, mut tout, mut clock) = (vec![0usize; ps.len()], vec![0usize; ps.len()], 0);
    for top in (0..ps.len()).filter(|&i| parent[i].is_none()) {
        let mut stack = vec![(top, false)];
        while let Some((i, done)) = stack.pop() {
            clock += 1;
            if done {
                tout[i] = clock;
            } else {
                tin[i] = clock;
                stack.push((i, true));
                stack.extend(kids[i].iter().map(|&k| (k, false)));
            }
        }
    }
    let within = |a: usize, b: usize| tin[b] <= tin[a] && tout[a] <= tout[b];
    // the pairs whose boxes overlap (by a sweep over them), in id order
    let mut order: Vec<usize> = roots.iter().map(|(r, _)| *r).collect();
    order.sort_by(|&a, &b| ps[a].bb.min.x.total_cmp(&ps[b].bb.min.x).then(a.cmp(&b)));
    let mut pairs = Vec::new();
    for (n, &a) in order.iter().enumerate() {
        for &b in &order[n + 1..] {
            if ps[b].bb.min.x > ps[a].bb.max.x {
                break;
            }
            if ps[a].bb.overlaps(&ps[b].bb) && !within(a, b) && !within(b, a) {
                pairs.push((a.min(b), a.max(b)));
            }
        }
    }
    pairs.sort_unstable();
    let mut found = Vec::new();
    for (a, b) in pairs {
        if ps[a].crosses(&ps[b], CROSS_STEPS * (ps[a].edges() + ps[b].edges())) {
            // the smaller crosses the bigger; of two the same size, the later one
            found.push(if bigger(ps[a].area, ps[b].area) || !bigger(ps[b].area, ps[a].area) { (b, a) } else { (a, b) });
            if found.len() > CROSS_NOTE {
                break;
            }
        }
    }
    found
}

/// More circle holes than this in one plate (or holes of any shape in a
/// round plate) are written as loops of its profile rather than as cuts,
/// which take longer to mesh.
const CIRCLE_CUTS: usize = 500;

/// A root profile with its holes as one solid: holes that touch the
/// outline, overlap another hole or are circles are cut from it (so doubled
/// or overlapping holes stay holes), and so are all the holes of a round
/// plate (which stays the exact cyl() it extrudes to); the rest become
/// loops of its profile. Past the caps (CIRCLE_CUTS, and the terms a solid
/// may have) the rest are loops too: plain holes first, then overlapping
/// ones, then touching ones.
fn plate(parts: &[Profile], r: usize, holes: &[(usize, bool)], z0: f64, h: f64) -> Result<crate::solid::Solid, String> {
    use crate::solid::{Op, Solid};
    let p = &parts[r];
    if holes.is_empty() {
        return Ok(p.alone.clone());
    }
    // holes whose boxes meet another hole's (sorted by left edge, then swept)
    let mut order: Vec<usize> = (0..holes.len()).collect();
    order.sort_by(|&a, &b| parts[holes[a].0].bb.min.x.total_cmp(&parts[holes[b].0].bb.min.x));
    let mut crowded = vec![false; holes.len()];
    for (n, &a) in order.iter().enumerate() {
        let ba = &parts[holes[a].0].bb;
        for &b in &order[n + 1..] {
            let bb = &parts[holes[b].0].bb;
            if bb.min.x > ba.max.x {
                break;
            }
            if ba.overlaps(bb) {
                crowded[a] = true;
                crowded[b] = true;
            }
        }
    }
    let circles = holes.iter().filter(|(k, _)| parts[*k].circle.is_some()).count();
    let plain = holes.iter().enumerate().filter(|&(i, &(_, touch))| !touch && !crowded[i]).count();
    let mut want: Vec<bool> = holes
        .iter()
        .enumerate()
        .map(|(i, &(k, touch))| touch || crowded[i] || (if p.circle.is_some() { plain <= CIRCLE_CUTS } else { parts[k].circle.is_some() && circles <= CIRCLE_CUTS }))
        .collect();
    // the plate and its cuts are one chain of at most MAX_TERMS terms
    let mut over = want.iter().filter(|&&w| w).count().saturating_sub(crate::solid::MAX_TERMS - 1);
    for rank in 0..3 {
        for (i, &(_, touch)) in holes.iter().enumerate().rev() {
            if over > 0 && want[i] && rank == if touch { 2 } else if crowded[i] { 1 } else { 0 } {
                want[i] = false;
                over -= 1;
            }
        }
    }
    let (mut fold, mut cut) = (Vec::new(), Vec::new());
    for (i, &(k, _)) in holes.iter().enumerate() {
        if want[i] {
            cut.push(k);
        } else {
            fold.push(k);
        }
    }
    let mut so = if fold.is_empty() {
        p.alone.clone()
    } else {
        let loops = p.loops.iter().chain(fold.iter().flat_map(|&k| &parts[k].loops)).cloned().collect();
        Solid::Ext { loops, z0, h }
    };
    for k in cut {
        so = Solid::Bool { op: Op::Sub, a: Box::new(so), b: Box::new(parts[k].alone.clone()) };
    }
    if !so.is_valid() {
        return Err(format!("#{} with the holes inside it is degenerate (EXT .. each: a solid per shape)", p.id));
    }
    Ok(so)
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
                        v.extend(self.doc.ids_in(a, b));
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
        self.took_sel.set(true);
        Ok(v)
    }

    /// The one object a selection names; a selection of several is refused.
    fn sel_one(&self, t: &Tok) -> Result<u32, String> {
        match self.sel(t)?[..] {
            [id] => Ok(id),
            ref v => Err(format!("{} selects {} objects: select one object for each", t.raw(), v.len())),
        }
    }

    /// Puts a fillet or chamfer into the drawing: the two shapes as cut or
    /// lengthened (a circle stays as it was) and the new arc or line, on
    /// the first shape's layer and colour.
    fn corner(&mut self, ea: &Entity, eb: &Entity, k: Corner) -> String {
        let mut changed = Vec::new();
        for (e, s) in [(ea, k.a), (eb, k.b)] {
            if s != e.shape {
                self.doc.set_shape(e.id, s);
                changed.push(e.id);
            }
        }
        let mut out = Vec::new();
        if !changed.is_empty() {
            out.push(format!("~{}", fmt::ids(&changed)));
        }
        if let Some(j) = k.join {
            let id = self.doc.add_full(ea.layer, ea.color, j);
            out.push(self.created(vec![id]));
        }
        if out.is_empty() {
            return "(already a sharp corner)".into();
        }
        out.join(" ")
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
        // =name replaces names the new objects came with (IMPORT keeps a file's
        // names), so one of them can't block another's new name
        for id in &made {
            self.doc.set_name_of(*id, None);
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

    /// The real extent of `ids`: solids by their mesh (a subtraction leaves
    /// the parts' envelope too big), other shapes by their bounds. Text and
    /// dimensions count only with `notes`.
    fn extent(&self, ids: &[u32], notes: bool) -> (BBox, crate::solid::B3) {
        let mut bb = BBox::empty();
        let mut b3 = crate::solid::B3::empty();
        for &id in ids {
            match &self.doc.get(id).unwrap().shape {
                Shape::Solid(so) => {
                    let m = so.mesh().bbox();
                    bb.union(&m.to_2d());
                    b3.union(&m);
                }
                Shape::Text { .. } | Shape::Dim { .. } if !notes => {}
                s => bb.union(&s.bbox()),
            }
        }
        (bb, b3)
    }

    /// `#id shape =name @layer c=color`. Unless `full`, a very long shape
    /// (a solid with many loops, say) is cut short with a note.
    fn shape_line(&self, id: u32, full: bool) -> String {
        let e = self.doc.get(id).unwrap();
        let mut body = fmt::shape(&e.shape, 4);
        if !full && body.len() > LS_CUT {
            let mut cut = LS_HEAD;
            while !body.is_char_boundary(cut) {
                cut -= 1;
            }
            body = format!("{}... ({} more chars; LS! #{id} for all)", &body[..cut], body[cut..].chars().count());
        }
        let mut s = format!("#{id} {body}");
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
                if !self.replay && poly_segs(&pts, closed).is_empty() {
                    return Err("zero-length polyline (all points are the same)".into());
                }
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
                        Some(sp) => offset_toward(&e.shape, d, sp).ok_or_else(|| format!("#{id} can't be offset by {} toward {}", fmt::n(d.abs()), fmt::pt(sp, 4)))?,
                        None => offset_kept(&e.shape, d).ok_or_else(|| format!("#{id} can't be offset by {}", fmt::n(d)))?,
                    };
                    out.push(self.doc.add_full(e.layer, e.color, s));
                }
                Ok(self.created(out))
            }
            "TR" | "TRIM" => {
                need(a, 2, "TR #id pick_point")?;
                let id = self.sel_one(&a[0])?;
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
            "F" | "FILLET" | "CH" | "CHAMFER" => {
                let ch = cmd.starts_with('C');
                let usage = if ch { "CH #a #b d [d2] [pa pb] | CH #pl d [d2] [p]" } else { "F #a #b r [pa pb] | F #pl r [p]" };
                need(a, 2, usage)?;
                let id = self.sel_one(&a[0])?;
                let e = self.doc.get(id).unwrap().clone();
                let is_pt = |t: &Tok| t.raw().starts_with('@') || t.raw().contains([',', '<']);
                if a[1].raw().starts_with('#') {
                    need(a, 3, usage)?;
                    let jd = self.sel_one(&a[1])?;
                    if jd == id {
                        return Err(format!("give two different shapes, or one polyline: {usage}"));
                    }
                    let f = self.doc.get(jd).unwrap().clone();
                    let d1 = num(a[2].raw())?;
                    let rest = &a[3..];
                    let (d2, picks) = match rest {
                        [] => (d1, rest),
                        [p, _] if is_pt(p) => (d1, rest),
                        [d] | [d, _, _] if ch => (num(d.raw())?, &rest[1..]),
                        _ => return Err(format!("usage: {usage}")),
                    };
                    let (pa, pb) = match picks {
                        [p, q] => (self.pt(p)?, self.pt(q)?),
                        _ => match (default_pick(&e.shape, &f.shape), default_pick(&f.shape, &e.shape)) {
                            (Some(p), Some(q)) => (p, q),
                            _ => return Err(format!("#{id} #{jd}: {}", no_default_picks(&e.shape, &f.shape, ch))),
                        },
                    };
                    let k = if ch { chamfer(&e.shape, pa, &f.shape, pb, d1, d2) } else { fillet(&e.shape, pa, &f.shape, pb, d1) };
                    let k = k.map_err(|m| if m.starts_with("can't") { format!("#{id} and #{jd} {m}") } else { format!("#{id} #{jd}: {m}") })?;
                    return Ok(self.corner(&e, &f, k));
                }
                let Shape::Poly { pts, closed } = &e.shape else {
                    return Err(format!("#{id} is not a polyline: give two shapes ({usage})"));
                };
                let d1 = num(a[1].raw())?;
                let (d2, pick) = match &a[2..] {
                    [] => (d1, None),
                    [t] if ch && !is_pt(t) => (num(t.raw())?, None),
                    [t] => (d1, Some(self.pt(t)?)),
                    [d, t] if ch => (num(d.raw())?, Some(self.pt(t)?)),
                    _ => return Err(format!("usage: {usage}")),
                };
                if ch {
                    let s = chamfer_poly(pts, *closed, d1, d2, pick).map_err(|m| format!("#{id}: {m}"))?;
                    self.doc.set_shape(id, s);
                    return Ok(format!("~{id}"));
                }
                if *closed {
                    return Err(format!("#{id}: a closed polyline can't hold fillet arcs and must stay one outline; use CH, or explode it with X first and fillet its lines in pairs"));
                }
                let parts = fillet_poly(pts, false, d1, pick).map_err(|m| format!("#{id}: {m}"))?;
                let mut it = parts.into_iter();
                if let Some(first) = it.next() {
                    self.doc.set_shape(id, first);
                }
                let extra: Vec<u32> = it.map(|s| self.doc.add_full(e.layer, e.color, s)).collect();
                if extra.is_empty() {
                    Ok(format!("~{id}"))
                } else {
                    let c = self.created(extra);
                    Ok(format!("~{id} {c}"))
                }
            }
            "EX" | "EXTEND" => {
                need(a, 2, "EX #id pick_p")?;
                let id = self.sel_one(&a[0])?;
                let pick = self.pt(&a[1])?;
                let e = self.doc.get(id).unwrap().clone();
                let bounds: Vec<Piece> = self.doc.ents().filter(|o| o.id != id && self.doc.visible(o)).flat_map(|o| o.shape.piece_vec()).collect();
                let s = extend(&e.shape, &bounds, pick).map_err(|m| format!("#{id}: {m}"))?;
                self.doc.set_shape(id, s);
                Ok(format!("~{id}"))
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
                // a polyline of one repeated point leaves no lines
                if made.is_empty() {
                    return Ok(format!("-{}", fmt::ids(&gone)));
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
                if (nx > 1 && dx.abs() < 1e-12) || (ny > 1 && dy.abs() < 1e-12) {
                    return Err("zero spacing would stack copies on the original (AR s nx ny dx dy)".into());
                }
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
                // past a full turn copies land on the original or on each other
                if !(total.abs() > 1e-9 && total.abs() <= 360.0 + 1e-9) {
                    return Err("total angle must be within -360..360 and not 0".into());
                }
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
            "LS" | "LIST" | "LS!" | "LIST!" => {
                let ids = self.sel_or_all(a)?;
                let full = cmd.ends_with('!');
                let mut o = String::new();
                let mut shown = 0;
                for id in &ids {
                    if !full && (shown == LS_LINES || o.len() > LS_BYTES) {
                        break;
                    }
                    push_line(&mut o, &self.shape_line(*id, full));
                    shown += 1;
                }
                if shown < ids.len() {
                    let rest = &ids[shown..];
                    let (sel, n) = ids_upto(rest);
                    if n == rest.len() {
                        o.push_str(&format!("\n... ({} more: LS #{sel})", rest.len()));
                    } else {
                        o.push_str(&format!("\n... ({} more; the next {n}: LS #{sel})", rest.len()));
                    }
                }
                Ok(o)
            }
            "BB" | "BBOX" => {
                let ids = self.sel_or_all(a)?;
                let (bb, b3) = self.extent(&ids, true);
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
                // the same extent BB gives
                let (bb, b3) = self.extent(&self.doc.ids(), true);
                if !bb.is_empty() {
                    o.push_str(&format!(" bb={} {}", fmt::pt(bb.min, 4), fmt::pt(bb.max, 4)));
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
                // areas, volumes and lengths are summed apart: mm2, mm3 and mm don't add up
                let (mut area, mut vol, mut len) = (0.0, 0.0, 0.0);
                let (mut flats, mut solids, mut opens) = (0, 0, 0);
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
                        None => {
                            let l = s.length();
                            len += l;
                            opens += 1;
                            lines.push(format!("#{id} len={}", fmt::qty(l)));
                        }
                    }
                }
                if ids.len() > 1 {
                    let kinds: Vec<(&str, f64)> = [("a", area, flats), ("vol", vol, solids), ("len", len, opens)].into_iter().filter(|k| k.2 > 0).map(|k| (k.0, k.1)).collect();
                    // one kind: total=x, as the lines above say what it is; else each labelled
                    lines.push(match kinds.as_slice() {
                        [(_, x)] => format!("total={}", fmt::qty(*x)),
                        _ => format!("total {}", kinds.iter().map(|(k, x)| format!("{k}={}", fmt::qty(*x))).collect::<Vec<_>>().join(" ")),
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
                    Some((d, id)) => format!("{} d={}", self.shape_line(id, false), fmt::n(d)),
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
                if pts.is_empty() {
                    return Ok("none".into());
                }
                let mut o = pts.iter().take(LS_LINES).map(|p| fmt::pt(*p, 4)).collect::<Vec<_>>().join(" ");
                if pts.len() > LS_LINES {
                    o.push_str(&format!(" ... ({} more; select fewer)", pts.len() - LS_LINES));
                }
                Ok(o)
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
                // the geometry's extent: labels and earlier dimensions are not part of
                // it (unless they are all that is selected)
                let (mut bb, _) = self.extent(&ids, false);
                if bb.is_empty() {
                    bb = self.extent(&ids, true).0;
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
                // e.g. parts that do not meet, joined by & or -, as IX and SUB refuse
                if let crate::solid::Solid::Bool { .. } = so {
                    if so.is_valid() && solid_save_error(&so).is_none() {
                        let (mut parts, mut stack) = (Vec::new(), vec![&so]);
                        while let Some(s) = stack.pop() {
                            match s {
                                crate::solid::Solid::Bool { a, b, .. } => stack.extend([&**a, &**b]),
                                _ => parts.push(s),
                            }
                        }
                        if empty_result(&so, &parts) {
                            return Err("solid would be empty".into());
                        }
                    }
                }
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
                        let mut bb = BBox::empty();
                        for p in loops.iter().flatten() {
                            bb.add(*p);
                        }
                        let circle = if let Shape::Circle { c, r } = e.shape { Some((c, r)) } else { None };
                        // a circle extrudes to the exact cyl(), so it is as big as that
                        let area = match circle {
                            Some((_, r)) => std::f64::consts::PI * r * r,
                            None => loops.iter().map(|l| hatch_area(std::slice::from_ref(l))).fold(0.0, f64::max),
                        };
                        parts.push(Profile { id: *id, layer: e.layer, color: e.color, alone, loops, area, bb, circle, grid: Default::default() });
                    }
                }
                if parts.is_empty() {
                    return Err("nothing closed to extrude (circles, closed polylines, fills; with area and h > 0)".into());
                }
                let (mut out, mut note) = (Vec::new(), String::new());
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
                        // a doubled outline would make a second solid (or a hole that cancels)
                        let rep = repeats(&parts);
                        if !rep.is_empty() {
                            // named like the crossings: the first few runs of ids
                            let all = fmt::ids(&rep.iter().map(|&i| parts[i].id).collect::<Vec<_>>());
                            let runs: Vec<&str> = all.split(',').collect();
                            let more = if runs.len() > CROSS_NOTE { " and others" } else { "" };
                            note = format!(" (#{}{more} repeat other outlines: skipped)", runs[..runs.len().min(CROSS_NOTE)].join(","));
                            let mut keep = vec![true; parts.len()];
                            for &i in &rep {
                                keep[i] = false;
                            }
                            let mut it = keep.into_iter();
                            parts.retain(|_| it.next().unwrap_or(true));
                        }
                        // a plate drawn with its holes: shapes inside another are its holes
                        let (roots, crossed) = nest(&parts);
                        for (r, holes) in roots {
                            let so = plate(&parts, r, &holes, z0, h)?;
                            let p = &parts[r];
                            out.push(self.doc.add_full(p.layer, p.color, Shape::Solid(Box::new(so))));
                        }
                        // one crossing another's outline is no hole: say so, as the solids overlap
                        if !crossed.is_empty() {
                            let pairs: Vec<String> = crossed.iter().take(CROSS_NOTE).map(|&(i, j)| format!("#{} crosses #{}", parts[i].id, parts[j].id)).collect();
                            let more = if crossed.len() > CROSS_NOTE { " and others" } else { "" };
                            note += &format!(" ({}{more}: separate solids, not holes)", pairs.join(", "));
                        }
                    }
                }
                Ok(self.created(out) + &note)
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
                let boxes: Vec<crate::solid::B3> = cutters.iter().map(|k| k.bbox3()).collect();
                // tools that reach no target: a wrong position or z, worth a note
                let mut used = vec![false; cutters.len()];
                for &t in &targets {
                    let first = self.solid_of(t)?;
                    let tb = first.bbox3();
                    let mut acc = first.clone();
                    for (i, k) in cutters.iter().enumerate() {
                        // one that only meets the target's box at a face removes nothing either
                        if !meets(&tb, &boxes[i]) {
                            continue;
                        }
                        used[i] = true;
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
                let mut r = format!("~{} -{}", fmt::ids(&targets), fmt::ids(&tools));
                let missed: Vec<u32> = tools.iter().zip(&used).filter(|(_, u)| !**u).map(|(k, _)| *k).collect();
                if !missed.is_empty() {
                    r.push_str(&format!(" (#{} misses #{}: nothing removed)", fmt::ids(&missed), fmt::ids(&targets)));
                }
                Ok(r)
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
                let (src, rep) = io::load_unnamed(std::path::Path::new(p))?;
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
    fn a_checked_solid_mesh_is_not_kept_past_the_run() {
        let e = "box(0.123,0,0 1.4567,1,1) - cyl(0.7,0.5,-1 0.2 3 16)";
        let s = crate::solid::parse(e, &|r| Err(format!("no {r}"))).unwrap();
        for src in [format!("S {e}; E #*"), format!("S {e}; U"), format!("S {e}")] {
            let mut d = Doc::new();
            assert!(run(&mut d, &src).ok, "{src}");
            assert!(!crate::solid::kept_mesh_is_of(&s), "{src}");
        }
        let mut d = Doc::new();
        assert!(run_tx(&mut d, &format!("S {e}"), true).ok);
        assert!(!crate::solid::kept_mesh_is_of(&s));
        // within one run the next statement still gets it: same reply as meshing anew
        let mut d = Doc::new();
        let o = run(&mut d, &format!("S {e}; AREA #1"));
        assert!(o.ok && o.text.lines().nth(1) == run(&mut d, "AREA #1").text.lines().next(), "{}", o.text);
    }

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
    fn edge_grid_agrees_with_point_in_poly() {
        // random star-like loops (long and short edges, some on grid lines) and random points
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        // covers, any_near around a point and along a segment against looking at every edge
        let check = |g: &EdgeGrid, poly: &[V2], p: V2, q: V2, r: f64, what: &str| {
            let m = poly.len();
            if !g.on_edge(p, 1e-9) {
                assert_eq!(g.covers(p), point_in_poly(p, poly), "{what}: {p:?}");
            }
            let near = poly.iter().enumerate().any(|(i, &a)| near_seg(p, (a, poly[(i + 1) % m]), r));
            let mut found = false;
            g.any_near(p, p, r, |k| {
                found |= near_seg(p, g.segs[k], r);
                false
            });
            assert_eq!(found, near, "{what}: {p:?}");
            // every edge within r of segment p-q is met (once)
            let close = |e: (V2, V2)| matches!(meet(p, q, e.0, e.1, 0.0), Meet::Cross | Meet::At(..)) || near_seg(p, e, r) || near_seg(q, e, r) || near_seg(e.0, (p, q), r) || near_seg(e.1, (p, q), r);
            let want = g.segs.iter().filter(|&&e| close(e)).count();
            let mut got = Vec::new();
            g.any_near(p, q, r, |k| {
                got.push(k);
                false
            });
            assert_eq!(got.iter().filter(|&&k| close(g.segs[k])).count(), want, "{what}: {p:?} {q:?}");
            let all = got.len();
            got.sort_unstable();
            got.dedup();
            assert_eq!(got.len(), all, "an edge met twice");
        };
        for round in 0..60 {
            let m = 5 + (rnd() * 400.0) as usize;
            let spiky = round % 3 == 0;
            let poly: Vec<V2> = (0..m)
                .map(|i| {
                    let r = if spiky && i % 2 == 1 { 0.05 + rnd() } else { 1.0 + rnd() * 9.0 };
                    let p = polar(r, 360.0 * (i as f64 + rnd() * 0.5) / m as f64);
                    // snap some to a coarse lattice, so edges and points share lines
                    if round % 4 == 1 { v2((p.x * 4.0).round() / 4.0, (p.y * 4.0).round() / 4.0) } else { p }
                })
                .collect();
            let g = EdgeGrid::new(std::slice::from_ref(&poly));
            for k in 0..400 {
                let p = if k % 4 == 0 { v2((rnd() * 88.0).round() / 4.0 - 11.0, (rnd() * 88.0).round() / 4.0 - 11.0) } else { v2(rnd() * 24.0 - 12.0, rnd() * 24.0 - 12.0) };
                let q = p + polar(rnd() * 15.0, rnd() * 360.0);
                check(&g, &poly, p, q, 0.3, &format!("round {round}"));
            }
        }
        // a huge square with a crowded patch of teeth in one corner (on cell lines or not), so
        // that cells are split into grids of their own, a few levels deep
        for (round, teeth) in [(0, 600usize), (1, 2000), (2, 5000)] {
            let (pitch, big) = if round == 1 { (0.25, 1e4) } else { (0.02, 1e6) };
            let mut poly = vec![v2(0.0, 0.0)];
            for i in 0..teeth {
                let x = i as f64 * pitch;
                poly.extend([v2(x + pitch / 4.0, 0.0), v2(x + pitch / 4.0, 10.0), v2(x + pitch * 0.75, 10.0 + (i % 3) as f64), v2(x + pitch * 0.75, 0.0)]);
            }
            poly.extend([v2(big, 0.0), v2(big, big), v2(0.0, big)]);
            let w = teeth as f64 * pitch;
            let g = EdgeGrid::new(std::slice::from_ref(&poly));
            assert!(g.levels.len() > 2, "{} levels", g.levels.len());
            for k in 0..300 {
                let p = if k % 3 == 0 { v2((rnd() * w * 8.0).round() / 8.0, (rnd() * 112.0).round() / 8.0) } else { v2(rnd() * w * 1.1 - 0.05 * w, rnd() * 15.0 - 1.0) };
                let q = p + polar(rnd() * if k % 2 == 0 { 0.1 } else { w }, rnd() * 360.0);
                check(&g, &poly, p, q, if k % 4 == 0 { 0.0 } else { 0.01 }, &format!("crowded {round}"));
            }
        }
    }

    #[test]
    fn ray_tests_keep_their_digits_far_from_the_origin() {
        // p is 6.9e-9 left of where the edge crosses its row: the old sum
        // about the origin rounded that away and said the ray missed
        let (a, b) = (v2(99999999.20394881, -0.5013385711146268), v2(100000000.59105112, 1.0190390663216582));
        let p = v2(99999999.5447051, -0.12784179334771617);
        assert!(ray_crosses(p, (a, b)));
        assert_eq!(ray_crosses(p, (a, b)), crate::geom::point_in_poly(p, &[a, b, v2(a.x - 5.0, b.y)]));
        // the same edge in a loop with many edges, so the grid's own ray is used
        let mut poly = vec![a, b];
        poly.extend((0..30).map(|i| v2(a.x - 5.0 - (i as f64 * 0.3).sin(), b.y - (b.y - a.y) * i as f64 / 29.0)));
        let g = EdgeGrid::new(std::slice::from_ref(&poly));
        assert!(g.segs.len() > FEW_EDGES);
        assert!(crate::geom::point_in_poly(p, &poly));
        assert!(g.covers(p));
        assert!(segs_cover(&g.segs, p));
    }

    #[test]
    fn three_component_points_get_a_hint() {
        let e = parse_pt("0,0,5", V2::default()).unwrap_err();
        assert!(e.contains("points are 2D") && e.contains("MZ"), "{e}");
        assert!(parse_vec("@1,2,3").is_err());
    }
}
