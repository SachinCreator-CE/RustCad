//! Minimal MCP (Model Context Protocol) stdio server with four tools:
//!
//! - `eval`    run statements; each is one undo step; stops at the first error
//! - `tx`      all-or-nothing batch (or a dry run that applies nothing)
//! - `inspect` read-only queries, optionally with a rendered image
//! - `export`  write .rcad .dxf .svg .png .stl .obj
//!
//! The schema stays tiny (the language reference is in the server
//! instructions and `inspect {q:"HELP"}`), and replies are terse, so an
//! agent spends few tokens per edit. The drawing autosaves to FILE after each
//! change, so a RustCAD window with the same file open reloads live, and
//! edits saved by that window are picked up before the next call. The server
//! works in FILE's folder, so relative paths (export, SAVE, EXPORT, IMPORT)
//! land next to the drawing whatever folder the client started it in.
//! Arguments of the wrong type, and keys a tool does not take, are refused
//! with an error, never defaulted or ignored.
//!
//! Wire format: JSON-RPC 2.0, one message per line. Only replies go to
//! stdout (logs go to stderr); every request gets exactly one reply and
//! notifications get none.

use rustcad_core::png::View;
use rustcad_core::{cmd, io, Doc};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// MCP revisions this server speaks, newest first. A client asking for any
/// other one is offered the newest, as the specification asks.
pub const PROTOCOLS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

pub const INSTRUCTIONS: &str = "RustCAD: 2D drafting + 3D solids (CSG) driven by a terse command language. \
Edit with eval (or tx for all-or-nothing), look with inspect, write files with export. \
Batch many statements per call. Name things (=name) and select by #name: names survive reloads, ids may not. \
Look at an image only when you need to (view costs image tokens).";

/// What `inspect` runs: the query commands, and LA alone (which lists layers).
const QUERIES: &str = "LS LS! BB INFO AREA D ID INT LA HELP";

fn b64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::with_capacity(data.len().div_ceil(3) * 4);
    for ch in data.chunks(3) {
        let n = (ch[0] as u32) << 16 | (*ch.get(1).unwrap_or(&0) as u32) << 8 | *ch.get(2).unwrap_or(&0) as u32;
        o.push(T[(n >> 18) as usize & 63] as char);
        o.push(T[(n >> 12) as usize & 63] as char);
        o.push(if ch.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        o.push(if ch.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    o
}

/// Modification time and size of a file: enough to notice another program's save.
type Stamp = Option<(SystemTime, u64)>;

fn stamp(p: &Path) -> Stamp {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// The file an autosave of `path` lands in: symlinks in the last component
/// are followed (a dangling one names the file to create), as
/// io::write_atomic resolves them.
fn save_target(path: &Path) -> PathBuf {
    let mut p = path.to_path_buf();
    // the OS resolved `path` (enter_folder checks), so the chain is short
    for _ in 0..64 {
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_symlink() => match std::fs::read_link(&p) {
                Ok(to) => p = p.parent().map(|d| d.join(&to)).unwrap_or(to),
                Err(_) => break,
            },
            _ => break,
        }
    }
    p
}

pub fn tools() -> Value {
    const VIEWS: [&str; 4] = ["auto", "plan", "iso", "four"];
    let insp = json!({
        "q": { "type": "string", "description": format!("queries: {QUERIES} (default INFO, or none with an image)") },
        "view": { "type": "string", "enum": VIEWS, "description": "four = top, front, right + iso; auto = four if there are solids, else plan" },
        "dims": { "type": "boolean", "description": "overall dimensions (none on iso; a plan with its own DIMs shows just those)" },
        "w": { "type": "integer", "description": "px 64..2048 (larger is scaled down, shape kept), default 1000" },
        "h": { "type": "integer", "description": "px 64..2048, default 3/4 of w" }
    });
    // the image options again, described once (in inspect)
    let exp = json!({
        "path": { "type": "string", "description": "absolute, or relative to the drawing's folder, e.g. part.stl" },
        "view": { "type": "string", "enum": VIEWS, "description": ".png only, as in inspect" },
        "dims": { "type": "boolean", "description": ".png only, as in inspect" },
        "w": { "type": "integer", "description": ".png px 64..2048 as in inspect, default 1600" },
        "h": { "type": "integer", "description": "px 64..2048, default 3/4 of w" }
    });
    json!({ "tools": [
        {
            "name": "eval",
            "description": "Run RustCAD statements (; or newline separated), e.g. `BOX 0,0 100,60 10 =plate; CYL 50,30 8 12 -1 =hole; SUB #plate #hole`. Each is one undo step; stops at the first error, keeping earlier ones. Reply: +ids created ~changed -erased ! error. Language: server instructions or inspect q=HELP.",
            "inputSchema": { "type": "object", "properties": { "cmds": { "type": "string" } }, "required": ["cmds"], "additionalProperties": false }
        },
        {
            "name": "tx",
            "description": "Run statements as one all-or-nothing undo step: if any fails, none applies. dry=true checks them and applies nothing. No file commands, U or REDO.",
            "inputSchema": { "type": "object", "properties": { "cmds": { "type": "string" }, "dry": { "type": "boolean" } }, "required": ["cmds"], "additionalProperties": false }
        },
        {
            "name": "inspect",
            "description": "Read-only: run queries (q) and/or render a PNG (give view, dims, w or h). Never changes the drawing.",
            "inputSchema": { "type": "object", "properties": insp, "additionalProperties": false },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "export",
            "description": "Write the drawing to a file, format by extension: .rcad .dxf .svg .png, or .stl .obj (solids only).",
            "inputSchema": { "type": "object", "properties": exp, "required": ["path"], "additionalProperties": false }
        }
    ]})
}

fn text(t: impl Into<String>, err: bool) -> Value {
    let mut t = t.into();
    if t.is_empty() {
        t = "ok".into();
    }
    json!({ "content": [{ "type": "text", "text": t }], "isError": err })
}

/// Put a line before (or after) the text of a tool result, adding a text
/// item in front when the result is only an image.
fn note(r: &mut Value, line: &str, front: bool) {
    let Some(items) = r["content"].as_array_mut() else { return };
    match items.iter_mut().find(|i| i["type"] == "text") {
        Some(i) => {
            let t = i["text"].as_str().unwrap_or_default();
            i["text"] = json!(if front { format!("{line}\n{t}") } else { format!("{t}\n{line}") });
        }
        None => items.insert(0, json!({ "type": "text", "text": line })),
    }
}

fn error(id: Value, code: i64, message: String) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// A JSON value as quoted in a reply, shortened.
fn short(v: &Value) -> String {
    let v = v.to_string();
    if v.chars().count() > 40 { v.chars().take(37).chain("...".chars()).collect() } else { v }
}

/// An optional tool argument: `None` when absent (or null), the value when
/// it has the right type, and otherwise an error naming the argument. A
/// wrong type is refused, never read as the default: `dry: "true"` taken
/// for false would commit what the caller meant only to check.
fn opt<'a, T>(args: &'a Value, k: &str, ty: &str, get: impl Fn(&'a Value) -> Option<T>) -> Result<Option<T>, String> {
    match &args[k] {
        Value::Null => Ok(None),
        v => get(v).map(Some).ok_or_else(|| format!("'{k}' must be {ty}, not {}", short(v))),
    }
}

const BOOL: &str = "true or false";

/// The largest image side, in px: inspect sends its images inline.
const MAX_PX: f64 = 2048.0;

/// Image options shared by inspect and export; `w0` is the default width.
/// Returns view, dims, width, height, and whether the size asked for was
/// out of range: a side over the cap scales both down, keeping the shape,
/// and a side under 64 px is raised to 64.
fn image_opts(args: &Value, w0: u32) -> Result<(View, bool, u32, u32, bool), String> {
    let view = match &args["view"] {
        Value::Null => View::Auto,
        Value::String(v) => View::parse(v).ok_or(format!("view '{v}': use auto plan iso four"))?,
        v => return Err(format!("view {v}: use auto plan iso four")),
    };
    let px = |k: &str| opt(args, k, "a number of pixels (64..2048)", Value::as_f64).map(|v| v.map(f64::round));
    let w = px("w")?.unwrap_or(w0 as f64);
    let h = px("h")?.unwrap_or((w * 0.75).floor());
    let s = if w.max(h) > MAX_PX { MAX_PX / w.max(h) } else { 1.0 };
    let fit = |v: f64| (v * s).round().clamp(64.0, MAX_PX);
    let (wf, hf) = (fit(w), fit(h));
    let capped = s < 1.0 || wf != w || hf != h;
    Ok((view, opt(args, "dims", BOOL, Value::as_bool)?.unwrap_or(false), wf as u32, hf as u32, capped))
}

/// The first statement of `src` whose command word (upper case) and token
/// count match `pick`, shortened for quoting in a reply.
fn find_statement(src: &str, pick: impl Fn(&str, usize) -> bool) -> Option<String> {
    let s = cmd::split_statements(src).into_iter().map(|s| s.trim().to_string()).find(|s| {
        // an unterminated string is left for the command runner to report
        let Ok(toks) = cmd::tokenize(s) else { return false };
        toks.first().is_some_and(|head| pick(&head.raw().to_ascii_uppercase(), toks.len()))
    })?;
    Some(if s.chars().count() > 60 { s.chars().take(57).chain("...".chars()).collect() } else { s })
}

/// The first statement of `q` that is not a query, if any.
fn not_a_query(q: &str) -> Option<String> {
    find_statement(q, |head, n| {
        let query = matches!(head, "LS" | "LIST" | "LS!" | "LIST!" | "BB" | "BBOX" | "INFO" | "D" | "DIST" | "AREA" | "ID" | "INT" | "ISECT" | "HELP" | "?");
        !(query || matches!(head, "LA" | "LAYER") && n == 1)
    })
}

fn inspect(doc: &mut Doc, args: &Value, legacy: bool) -> Value {
    // every argument is checked before anything runs
    let checked = (|| {
        // a blank q counts as none, so the reply is never empty
        let q = opt(args, "q", "a string", Value::as_str)?.filter(|q| !q.trim().is_empty());
        let dims = opt(args, "dims", BOOL, Value::as_bool)?;
        let image = legacy || ["view", "w", "h"].iter().any(|k| !args[*k].is_null()) || dims == Some(true);
        Ok::<_, String>((q, if image { Some(image_opts(args, 1000)?) } else { None }))
    })();
    let (q, image) = match checked {
        Ok(c) => c,
        Err(e) => return text(format!("! {e}; nothing ran"), true),
    };
    let q = q.unwrap_or(if image.is_some() { "" } else { "INFO" });
    let mut content = Vec::new();
    let mut err = false;
    if !q.trim().is_empty() {
        // refuse rather than run and quietly discard: a reply like "+5" would
        // read as if #5 now exists
        if let Some(s) = not_a_query(q) {
            return text(format!("! inspect is read-only and runs only queries ({QUERIES}); `{s}` is not one, so nothing ran. Use eval to change the drawing, or tx with dry=true to try it."), true);
        }
        let out = cmd::run_ro(doc, q);
        err = !out.ok;
        content.push(json!({ "type": "text", "text": if out.text.is_empty() { "ok".to_string() } else { out.text } }));
    }
    if let Some((v, d, w, h, _)) = image {
        match rustcad_core::png::render(doc, w, h, v, d) {
            Ok(png) => content.push(json!({ "type": "image", "data": b64(&png), "mimeType": "image/png" })),
            Err(e) => {
                err = true;
                content.push(json!({ "type": "text", "text": format!("! {e}") }));
            }
        }
    }
    json!({ "content": content, "isError": err })
}

/// Write the drawing to `args.path`; a relative path is taken from `dir`,
/// the served drawing's folder (absolute).
fn export(doc: &Doc, args: &Value, dir: &Path) -> Value {
    let Some(p) = args["path"].as_str().filter(|p| !p.trim().is_empty()) else {
        return text("! missing string argument 'path'", true);
    };
    // absolute, so replies and errors say where the file went (or did not)
    let path = dir.join(p);
    let ext = match io::format_of(&path) {
        Ok(ext) => ext,
        Err(e) => return text(format!("! {e}"), true),
    };
    let (view, dims, w, h, capped) = match image_opts(args, 1600) {
        Ok(o) => o,
        Err(e) => return text(format!("! {e}; nothing written"), true),
    };
    let r = if ext == "png" {
        rustcad_core::png::render(doc, w, h, view, dims).and_then(|png| io::write_atomic(&path, &png))
    } else {
        io::save(doc, &path).map(drop)
    };
    match r {
        // say so when the picture is not the size asked for
        Ok(()) if ext == "png" && capped => text(format!("saved {} ({w}x{h} px: sides are 64..2048)", path.display()), false),
        Ok(()) => text(format!("saved {}", path.display()), false),
        Err(e) => text(format!("! {e}"), true),
    }
}

/// Refuse arguments that are not an object, and keys the tool does not
/// take: ignored, a misspelled `dryRun` would commit what was meant as a
/// check, and a misspelled query would quietly answer INFO instead.
fn check_keys(name: &str, args: &Value) -> Result<(), String> {
    // the old names take what the new ones do
    let tool = match name {
        "cad" => "eval",
        "cad_view" => "inspect",
        n => n,
    };
    let list = tools();
    let Some(props) = list["tools"].as_array().into_iter().flatten().find(|t| t["name"] == tool).and_then(|t| t["inputSchema"]["properties"].as_object()) else {
        return Ok(());
    };
    let keys = props.keys().map(String::as_str).collect::<Vec<_>>().join(", ");
    match args {
        Value::Null => Ok(()),
        Value::Object(o) => match o.keys().find(|k| !props.contains_key(*k) && !(tool == "eval" && *k == "dry")) {
            // eval's dry is refused below with a pointer to tx
            Some(k) => Err(format!("unknown argument '{k}' ({name} takes {keys})")),
            None => Ok(()),
        },
        v => Err(format!("arguments must be an object ({name} takes {keys}), not {}", short(v))),
    }
}

/// Run one tool on the drawing, whose folder is `dir`; returns the result
/// and whether the drawing changed.
fn call(doc: &mut Doc, name: &str, args: &Value, dir: &Path) -> (Value, bool) {
    if let Err(e) = check_keys(name, args) {
        let what = if name == "export" { "nothing written" } else { "nothing ran" };
        return (text(format!("! {e}; {what}"), true), false);
    }
    match name {
        // cad and cad_view are what older clients of this server call eval and inspect
        "eval" | "cad" | "tx" => {
            let Some(src) = args["cmds"].as_str() else {
                return (text("! missing string argument 'cmds'", true), false);
            };
            let dry = match opt(args, "dry", BOOL, Value::as_bool) {
                Ok(d) => d.unwrap_or(false),
                Err(e) => return (text(format!("! {e}; nothing ran"), true), false),
            };
            // eval has no dry run: running for real what was meant as a check
            // could not be taken back by the caller, who expects nothing changed
            if dry && name != "tx" {
                return (text("! eval has no dry run, so nothing ran: use tx with dry=true to check statements without applying them", true), false);
            }
            // OPEN would put another file's drawing in place of this one,
            // autosave it over the served file and clear the undo history
            if let Some(s) = find_statement(src, |head, _| head == "OPEN").filter(|_| name != "tx") {
                return (text(format!("! `{s}`: OPEN is not available here, so nothing ran: it would replace the served drawing for good. Use IMPORT f.rcad (or .dxf) to merge a file as one undo step (NEW first to start from it alone)."), true), false);
            }
            let out = if name == "tx" { cmd::run_tx(doc, src, dry) } else { cmd::run(doc, src) };
            (text(out.text, !out.ok), out.changed)
        }
        "inspect" | "cad_view" => (inspect(doc, args, name == "cad_view"), false),
        "export" => (export(doc, args, dir), false),
        _ => (text(format!("! unknown tool {name}"), true), false),
    }
}

/// The initialize result; `path` is the served drawing (absolute).
fn initialize(params: &Value, path: &Path) -> Value {
    let asked = params["protocolVersion"].as_str().unwrap_or_default();
    let version = PROTOCOLS.into_iter().find(|v| *v == asked).unwrap_or(PROTOCOLS[0]);
    let dir = path.parent().unwrap_or(path).display();
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": { "name": "rustcad", "title": "RustCAD", "version": env!("CARGO_PKG_VERSION") },
        "instructions": format!(
            "{INSTRUCTIONS}\nDrawing: {} (saved after every change). Relative file paths (export, SAVE, EXPORT, IMPORT) are relative to its folder, {dir}.\n\n{}",
            path.display(),
            cmd::HELP
        )
    })
}

/// The drawing being served and the file it lives in.
pub struct Server {
    doc: Doc,
    path: PathBuf,
    /// The file as this server last read or wrote it.
    seen: Stamp,
}

impl Server {
    pub fn open(path: PathBuf) -> Result<Server, String> {
        // Every change is autosaved in the format the extension names: a
        // .dxf would drop the solids, names and dimensions on each save, and
        // .stl/.png/... cannot be read back at all.
        if io::ext(&path) != "rcad" {
            return Err(format!(
                "{}: the served drawing must be a .rcad file (every change is saved there); \
                 to start from a DXF: rustcad part.dxf -o part.rcad, then rustcad mcp part.rcad",
                path.display()
            ));
        }
        // absolute: the folder relative paths are taken from, and what the
        // instructions name, must not depend on a later working directory
        let path = std::path::absolute(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        // and its folder as the system names it (no `..`), as replies show it
        let path = match (path.parent().and_then(|d| d.canonicalize().ok()), path.file_name()) {
            (Some(dir), Some(name)) => dir.join(name),
            _ => path,
        };
        // only "not found" starts a new drawing: a file that exists but
        // can't be reached must not be taken for an empty one
        let doc = if io::present(&path)? {
            let (d, rep) = io::load(&path)?;
            if !rep.is_empty() {
                eprintln!("rustcad mcp: {}: {rep}", path.display());
            }
            d
        } else {
            let mut d = Doc::new();
            d.path = Some(path.clone());
            d
        };
        Ok(Server { seen: stamp(&path), doc, path })
    }

    /// The served drawing's folder (absolute).
    fn dir(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("/"))
    }

    /// Make the drawing's folder the working directory, so the file
    /// commands run through eval (SAVE, EXPORT, IMPORT) resolve relative
    /// paths there, as export does: MCP clients start servers in any folder,
    /// often a read-only `/`. Refuses to serve where no change could ever be
    /// saved: checks what the autosave (io::write_atomic) writes, which
    /// follows a symlinked drawing to its target, so the folder that must be
    /// writable is the target's, and an existing target must be writable too.
    fn enter_folder(&self) -> Result<(), String> {
        // a path the OS can't resolve (a link loop, a folder that may not be
        // searched) is never saved to
        match std::fs::metadata(&self.path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{}: {e}", self.path.display())),
            _ => {}
        }
        let target = save_target(&self.path);
        let save_dir = target.parent().unwrap_or(Path::new("/"));
        let fail = |dir: &Path, e: std::io::Error| {
            format!(
                "{}: can't save the drawing in this folder ({e}); serve a FILE.rcad in a writable folder, \
                 given as an absolute path (an MCP client may start the server in any folder)",
                dir.display()
            )
        };
        let probe = save_dir.join(format!(".rustcad-mcp-{}.probe", std::process::id()));
        std::fs::File::create_new(&probe).map_err(|e| fail(save_dir, e))?;
        let _ = std::fs::remove_file(&probe);
        if let Ok(m) = std::fs::metadata(&target) {
            // the same test write_atomic makes; opening without truncate
            // changes nothing
            let denied = match std::fs::OpenOptions::new().write(true).open(&target) {
                Ok(_) => false,
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => true,
                Err(e) => return Err(format!("{}: {e}", self.path.display())),
            };
            if m.is_file() && (denied || m.permissions().readonly()) {
                let shown = if target == self.path { String::new() } else { format!(" (via the link to {})", target.display()) };
                return Err(format!(
                    "{}: file is read-only{shown}, so no change could be saved; make it writable or serve another FILE.rcad",
                    self.path.display()
                ));
            }
        }
        std::env::set_current_dir(self.dir()).map_err(|e| fail(self.dir(), e))
    }

    /// Handle one line of input; returns the reply to send, if one is due.
    pub fn line(&mut self, line: &str) -> Option<Value> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }
        match serde_json::from_str::<Value>(line) {
            Err(e) => Some(error(Value::Null, -32700, format!("parse error: {e}"))),
            Ok(Value::Array(batch)) if batch.is_empty() => Some(error(Value::Null, -32600, "invalid request: empty batch".into())),
            // a JSON-RPC batch (MCP 2025-03-26 allowed them): one array of replies
            Ok(Value::Array(batch)) => {
                let replies: Vec<Value> = batch.iter().filter_map(|m| self.message(m)).collect();
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            Ok(msg) => self.message(&msg),
        }
    }

    /// Handle one JSON-RPC message; returns the reply, if one is due.
    pub fn message(&mut self, msg: &Value) -> Option<Value> {
        let Some(m) = msg.as_object() else {
            return Some(error(Value::Null, -32600, "invalid request: not an object".into()));
        };
        let id = m.get("id").cloned();
        if id.as_ref().is_some_and(|id| !(id.is_string() || id.is_number() || id.is_null())) {
            return Some(error(Value::Null, -32600, "invalid request: id must be a string or a number".into()));
        }
        let Some(method) = m.get("method").and_then(Value::as_str) else {
            // a reply to a request: this server sends none, so nothing to do
            if m.contains_key("result") || m.contains_key("error") {
                return None;
            }
            return Some(error(id.unwrap_or(Value::Null), -32600, "invalid request: no method".into()));
        };
        let params = m.get("params").unwrap_or(&Value::Null);
        let res = match method {
            "initialize" => Ok(initialize(params, &self.path)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(tools()),
            "tools/call" => self.tool_call(params),
            _ => Err((-32601, format!("method not found: {method}"))),
        };
        let id = id?; // a notification: never answered
        Some(match res {
            Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
            Err((code, message)) => error(id, code, message),
        })
    }

    fn tool_call(&mut self, params: &Value) -> Result<Value, (i64, String)> {
        let Some(name) = params["name"].as_str() else {
            return Err((-32602, "invalid params: tools/call needs a tool name".into()));
        };
        if !matches!(name, "eval" | "tx" | "inspect" | "export" | "cad" | "cad_view") {
            return Err((-32602, format!("unknown tool: {name} (tools: eval tx inspect export)")));
        }
        let reload = self.sync_from_disk();
        let clean = !self.doc.is_dirty();
        let dir = self.dir().to_path_buf();
        let (mut r, changed) = call(&mut self.doc, name, &params["arguments"], &dir);
        if changed {
            match io::save(&self.doc, &self.path) {
                Ok(_) => {
                    self.doc.saved_rev = self.doc.rev;
                    self.seen = stamp(&self.path);
                }
                Err(e) => note(&mut r, &format!("! autosave: {e}"), false),
            }
        } else if clean {
            // Queries, failed statements and dry runs bump the revision
            // counter without changing the drawing, so it still matches the
            // file. Left "dirty", it would block reloading outside edits and
            // the next autosave would overwrite them.
            self.doc.saved_rev = self.doc.rev;
        }
        if let Some(n) = reload {
            note(&mut r, &n, true);
        }
        Ok(r)
    }

    /// Pick up a save by another program (e.g. the RustCAD window) since this
    /// server last read or wrote the file. Returns a note for the reply.
    fn sync_from_disk(&mut self) -> Option<String> {
        let now = stamp(&self.path);
        if now.is_none() || now == self.seen {
            return None;
        }
        self.seen = now;
        let f = self.path.display();
        if self.doc.is_dirty() {
            return Some(format!("! {f} changed on disk, but this session has unsaved changes (autosave failed); kept them, the next save overwrites the file"));
        }
        match io::load_unnamed(&self.path) {
            // our own save touched again, or no real change: keep the ids
            Ok((d, _)) if io::to_rcad(&d) == io::to_rcad(&self.doc) => None,
            Ok((d, _)) => {
                self.doc = d;
                Some(format!("↻ reloaded after an outside edit; ids renumbered, names kept (n={})", self.doc.len()))
            }
            Err(e) => Some(format!("! {f} changed on disk but does not load ({e}); kept the drawing in memory, the next change overwrites the file")),
        }
    }
}

pub fn serve(path: PathBuf) -> i32 {
    let mut srv = match Server::open(path).and_then(|s| s.enter_folder().map(|_| s)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("rustcad mcp: {e}");
            return 1;
        }
    };
    eprintln!("rustcad mcp: serving {}", srv.path.display());
    let mut input = std::io::stdin().lock();
    let mut out = std::io::stdout().lock();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match input.read_until(b'\n', &mut buf) {
            Ok(0) => return 0,
            Ok(_) => {}
            Err(e) => {
                eprintln!("rustcad mcp: {e}");
                return 1;
            }
        }
        let reply = match std::str::from_utf8(&buf) {
            Ok(line) => srv.line(line),
            Err(_) => Some(error(Value::Null, -32700, "parse error: input is not UTF-8".into())),
        };
        if let Some(r) = reply {
            // one line per message: serde_json escapes newlines inside strings
            if writeln!(out, "{r}").and_then(|_| out.flush()).is_err() {
                return 0; // the client went away
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A server on `d.rcad` in a fresh temp dir, removed again on drop.
    struct T {
        s: Server,
        dir: PathBuf,
        id: i64,
    }

    impl T {
        fn new(name: &str) -> T {
            let dir = std::env::temp_dir().join(format!("rustcad-mcp-unit-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            T { s: Server::open(dir.join("d.rcad")).unwrap(), dir, id: 0 }
        }

        fn file(&self) -> PathBuf {
            self.dir.join("d.rcad")
        }

        fn disk(&self) -> String {
            std::fs::read_to_string(self.file()).unwrap_or_default()
        }

        /// Send a request; returns the whole reply.
        fn rpc(&mut self, method: &str, params: Value) -> Value {
            self.id += 1;
            let r = self.s.message(&json!({ "jsonrpc": "2.0", "id": self.id, "method": method, "params": params })).expect("a request gets a reply");
            assert_eq!((&r["jsonrpc"], &r["id"]), (&json!("2.0"), &json!(self.id)));
            r
        }

        /// Call a tool; returns its result.
        fn call(&mut self, tool: &str, args: Value) -> Value {
            let r = self.rpc("tools/call", json!({ "name": tool, "arguments": args }));
            assert!(r.get("error").is_none(), "{r}");
            r["result"].clone()
        }
    }

    impl Drop for T {
        fn drop(&mut self) {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o755));
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// All the text of a tool result.
    fn txt(r: &Value) -> String {
        r["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n")
    }

    fn failed(r: &Value) -> bool {
        r["isError"].as_bool().expect("isError is a bool")
    }

    /// Write `src` the way another program would, with its own timestamp.
    fn edit_outside(p: &Path, src: &str) {
        std::fs::write(p, src).unwrap();
        let f = std::fs::File::options().write(true).open(p).unwrap();
        f.set_modified(SystemTime::now() + Duration::from_secs(5)).unwrap();
    }

    fn unb64(s: &str) -> Vec<u8> {
        let val = |c: u8| match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => panic!("not base64: {:?}", c as char),
        } as u32;
        assert_eq!(s.len() % 4, 0, "base64 comes in groups of 4");
        let mut out = Vec::new();
        for g in s.as_bytes().chunks(4) {
            let pad = g.iter().rev().take_while(|&&c| c == b'=').count();
            let n = g[..4 - pad].iter().fold(0u32, |n, &c| n << 6 | val(c)) << (6 * pad);
            out.extend_from_slice(&[(n >> 16) as u8, (n >> 8) as u8, n as u8][..3 - pad]);
        }
        out
    }

    /// Width and height of a complete PNG file.
    fn png_size(png: &[u8]) -> (u32, u32) {
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "PNG signature");
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND", "the file is complete");
        let be = |i: usize| u32::from_be_bytes(png[i..i + 4].try_into().unwrap());
        (be(16), be(20))
    }

    #[test]
    fn base64_matches_the_rfc_vectors() {
        for (raw, enc) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")] {
            assert_eq!(b64(raw.as_bytes()), enc);
            assert_eq!(unb64(enc), raw.as_bytes());
        }
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(unb64(&b64(&all)), all);
    }

    #[test]
    fn initialize_negotiates_the_version_and_carries_the_language() {
        let mut t = T::new("init");
        for (asked, got) in [("2025-06-18", "2025-06-18"), ("2025-03-26", "2025-03-26"), ("2024-11-05", "2024-11-05"), ("2025-11-25", "2025-11-25"), ("1999-01-01", PROTOCOLS[0]), ("2099-12-31", PROTOCOLS[0])] {
            let r = t.rpc("initialize", json!({ "protocolVersion": asked, "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } }));
            assert_eq!(r["result"]["protocolVersion"], got, "asked for {asked}");
        }
        let r = t.rpc("initialize", Value::Null);
        let res = &r["result"];
        assert_eq!(res["protocolVersion"], PROTOCOLS[0]);
        assert!(res["capabilities"]["tools"].is_object());
        assert_eq!(res["serverInfo"]["name"], "rustcad");
        assert!(res["serverInfo"]["version"].is_string());
        let ins = res["instructions"].as_str().unwrap();
        assert!(ins.starts_with(INSTRUCTIONS) && ins.ends_with(cmd::HELP), "the instructions carry the whole language");
        let dir = t.dir.canonicalize().unwrap();
        let want = format!("Drawing: {} (saved after every change). Relative file paths (export, SAVE, EXPORT, IMPORT) are relative to its folder, {}.", dir.join("d.rcad").display(), dir.display());
        assert!(ins.contains(&want), "the agent learns where the drawing is: {ins}");
    }

    #[test]
    fn the_served_path_is_made_absolute() {
        // what replies and instructions name must not depend on the
        // working directory, which serve() changes
        let s = Server::open(PathBuf::from("no-such-test-drawing.rcad")).unwrap();
        assert_eq!(s.path, std::env::current_dir().unwrap().canonicalize().unwrap().join("no-such-test-drawing.rcad"));
        assert!(!s.path.exists(), "opening writes nothing");
        let t = T::new("abs");
        std::fs::create_dir_all(t.dir.join("x")).unwrap();
        let s = Server::open(t.dir.join("x/../d.rcad")).unwrap();
        assert_eq!(s.path, t.dir.canonicalize().unwrap().join("d.rcad"), "no `..` left");
    }

    #[test]
    fn relative_export_paths_land_next_to_the_drawing() {
        // the test process works elsewhere (the crate folder), so this shows
        // export resolves against the drawing's folder, not the cwd
        let mut t = T::new("relexport");
        t.call("eval", json!({ "cmds": "BOX 0,0 10,10 5 =b" }));
        let dir = t.dir.canonicalize().unwrap();
        for f in ["rel.svg", "rel.stl", "rel.png"] {
            let r = t.call("export", json!({ "path": f, "w": 100 }));
            assert_eq!((failed(&r), txt(&r)), (false, format!("saved {}", dir.join(f).display())), "{f}");
            assert!(t.dir.join(f).exists() && !Path::new(f).exists(), "{f} is next to the drawing");
        }
        let r = t.call("export", json!({ "path": "no/such/x.stl" }));
        let want = format!("! {}: ", dir.join("no/such/x.stl").display());
        assert!(failed(&r) && txt(&r).starts_with(&want), "the error names the absolute path: {}", txt(&r));
        let abs = t.dir.join("abs.obj");
        assert_eq!(txt(&t.call("export", json!({ "path": abs }))), format!("saved {}", abs.display()), "an absolute path is kept");
    }

    #[test]
    fn wrong_typed_arguments_are_refused_and_nothing_runs() {
        let mut t = T::new("types");
        t.call("eval", json!({ "cmds": "BOX 0,0 10,10 5 =b" }));
        let (disk, st) = (t.disk(), stamp(&t.file()));
        // a dry run asked for with the wrong type must never commit
        for dry in [json!("true"), json!(1), json!("false"), json!(0), json!([true]), json!({})] {
            let r = t.call("tx", json!({ "cmds": "C 0,0 5 =c; NEW", "dry": dry }));
            let s = txt(&r);
            assert!(failed(&r) && s.starts_with("! 'dry' must be true or false, not ") && s.ends_with("; nothing ran"), "{dry}: {s}");
        }
        let r = t.call("eval", json!({ "cmds": "NEW", "dry": true }));
        assert!(failed(&r) && txt(&r).contains("eval has no dry run, so nothing ran"), "{}", txt(&r));
        assert!(failed(&t.call("eval", json!({ "cmds": "NEW", "dry": "yes" }))));
        assert_eq!((t.s.doc.len(), t.disk(), stamp(&t.file())), (1, disk.clone(), st), "nothing ran, nothing saved");
        let bad = [
            (json!({ "w": "300" }), "'w' must be a number of pixels (64..2048), not \"300\""),
            (json!({ "h": true }), "'h' must be a number"),
            (json!({ "dims": "yes" }), "'dims' must be true or false, not \"yes\""),
            (json!({ "dims": "true", "w": 300 }), "'dims' must be true or false"),
            (json!({ "q": 5 }), "'q' must be a string, not 5"),
            (json!({ "q": ["LS"] }), "'q' must be a string, not [\"LS\"]"),
            (json!({ "q": "INFO", "view": 5 }), "view 5: use auto plan iso four"),
            (json!({ "q": "INFO", "view": "up" }), "view 'up': use auto plan iso four"),
        ];
        for (args, msg) in bad {
            let r = t.call("inspect", args.clone());
            let c = r["content"].as_array().unwrap();
            assert!(failed(&r) && c.len() == 1 && txt(&r).contains(msg) && txt(&r).ends_with("; nothing ran"), "{args}: {r}");
        }
        let r = t.call("inspect", json!({ "q": ["x".repeat(100)] }));
        assert!(txt(&r).contains("...; nothing ran") && txt(&r).len() < 120, "long values are shortened: {}", txt(&r));
        for (args, msg) in [
            (json!({ "path": "o.png", "w": "300" }), "'w' must be a number"),
            (json!({ "path": "o.png", "dims": "true" }), "'dims' must be true or false"),
            (json!({ "path": "o.stl", "w": [1] }), "'w' must be a number"),
        ] {
            let r = t.call("export", args.clone());
            assert!(failed(&r) && txt(&r).contains(msg) && txt(&r).ends_with("; nothing written"), "{args}: {}", txt(&r));
        }
        assert!(!t.dir.join("o.png").exists() && !t.dir.join("o.stl").exists());
        // the right types still work, null counts as absent
        let r = t.call("tx", json!({ "cmds": "C 0,0 5", "dry": Value::Null }));
        assert!(!failed(&r) && t.s.doc.len() == 2, "{}", txt(&r));
        assert_eq!(txt(&t.call("eval", json!({ "cmds": "C 0,0 6", "dry": false }))), "+3");
        let r = t.call("inspect", json!({ "q": Value::Null, "dims": false, "w": Value::Null }));
        assert!(!failed(&r) && txt(&r).starts_with("n=3 ") && r["content"].as_array().unwrap().len() == 1, "INFO alone: {r}");
    }

    #[test]
    fn unknown_keys_and_non_object_arguments_are_refused_and_nothing_runs() {
        // ignored, a misspelled dry flag committed what was meant as a check,
        // and a misspelled query quietly answered INFO
        let mut t = T::new("keys");
        t.call("eval", json!({ "cmds": "BOX 0,0 10,10 5 =b" }));
        let (disk, st) = (t.disk(), stamp(&t.file()));
        let bad = [
            ("tx", json!({ "cmds": "E #b", "dryRun": true }), "! unknown argument 'dryRun' (tx takes cmds, dry); nothing ran"),
            ("tx", json!({ "cmds": "E #b", "dry_run": true }), "! unknown argument 'dry_run' (tx takes cmds, dry); nothing ran"),
            ("eval", json!({ "cmds": "E #b", "dryrun": true }), "! unknown argument 'dryrun' (eval takes cmds); nothing ran"),
            ("cad", json!({ "cmds": "E #b", "x": 1 }), "! unknown argument 'x' (cad takes cmds); nothing ran"),
            ("inspect", json!({ "query": "LS #nope" }), "! unknown argument 'query' (inspect takes dims, h, q, view, w); nothing ran"),
            ("cad_view", json!({ "w": 64, "width": 64 }), "! unknown argument 'width' (cad_view takes dims, h, q, view, w); nothing ran"),
            ("inspect", json!("LS #b"), "! arguments must be an object (inspect takes dims, h, q, view, w), not \"LS #b\"; nothing ran"),
            ("inspect", json!(["LS"]), "! arguments must be an object (inspect takes dims, h, q, view, w), not [\"LS\"]; nothing ran"),
            ("tx", json!("E #b"), "! arguments must be an object (tx takes cmds, dry), not \"E #b\"; nothing ran"),
            ("eval", json!(5), "! arguments must be an object (eval takes cmds), not 5; nothing ran"),
            ("export", json!({ "path": "o.png", "width": 200 }), "! unknown argument 'width' (export takes dims, h, path, view, w); nothing written"),
            ("export", json!("o.png"), "! arguments must be an object (export takes dims, h, path, view, w), not \"o.png\"; nothing written"),
        ];
        for (tool, args, msg) in bad {
            let r = t.call(tool, args.clone());
            assert_eq!((failed(&r), txt(&r).as_str()), (true, msg), "{tool} {args}");
            assert_eq!(r["content"].as_array().unwrap().len(), 1, "{tool} {args}: no image either");
        }
        assert_eq!((t.s.doc.len(), t.disk(), stamp(&t.file())), (1, disk, st), "nothing ran, nothing saved");
        assert!(!t.dir.join("o.png").exists());
        // known keys, absent or null arguments still work
        assert_eq!(txt(&t.call("tx", json!({ "cmds": "E #b", "dry": true }))), "-1\n(dry run: nothing applied)");
        assert!(txt(&t.call("inspect", Value::Null)).starts_with("n=1 "));
        let r = t.rpc("tools/call", json!({ "name": "inspect" }));
        assert!(txt(&r["result"]).starts_with("n=1 "), "{r}");
    }

    #[test]
    fn large_images_are_scaled_down_keeping_their_shape() {
        let mut t = T::new("aspect");
        t.call("eval", json!({ "cmds": "BOX 0,0 100,60 10" }));
        let dir = t.dir.canonicalize().unwrap();
        let cases = [
            (json!({ "w": 4000, "h": 3000 }), (2048, 1536), true),
            (json!({ "w": 4000 }), (2048, 1536), true),
            (json!({ "w": 1000, "h": 3000 }), (683, 2048), true),
            (json!({ "w": 9000, "h": 100 }), (2048, 64), true),
            (json!({ "w": -100, "h": -75 }), (64, 64), true),
            (json!({ "w": 2048, "h": 2048 }), (2048, 2048), false),
            (json!({ "w": 640 }), (640, 480), false),
        ];
        for (args, size, capped) in cases {
            let mut a = args.clone();
            a["path"] = json!("big.png");
            let r = t.call("export", a);
            let note = if capped { format!(" ({}x{} px: sides are 64..2048)", size.0, size.1) } else { String::new() };
            assert_eq!((failed(&r), txt(&r)), (false, format!("saved {}{note}", dir.join("big.png").display())), "{args}");
            assert_eq!(png_size(&std::fs::read(t.dir.join("big.png")).unwrap()), size, "{args}: export");
            let r = t.call("inspect", args.clone());
            assert_eq!(png_size(&unb64(r["content"][0]["data"].as_str().unwrap())), size, "{args}: inspect");
        }
    }

    #[test]
    fn a_blank_query_counts_as_none() {
        let mut t = T::new("blank");
        t.call("eval", json!({ "cmds": "C 0,0 5" }));
        for q in ["", "   ", "\n"] {
            let r = t.call("inspect", json!({ "q": q }));
            let info = txt(&t.call("inspect", json!({})));
            assert_eq!((failed(&r), txt(&r)), (false, info), "{q:?}: INFO, not an empty reply");
            let r = t.call("inspect", json!({ "q": q, "view": "plan", "w": 64 }));
            let types: Vec<&str> = r["content"].as_array().unwrap().iter().map(|c| c["type"].as_str().unwrap()).collect();
            assert_eq!(types, ["image"], "{q:?}: with an image, the image alone");
        }
    }

    #[test]
    fn tool_schemas_are_valid() {
        let list = T::new("list").rpc("tools/list", json!({}));
        let tools = list["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["eval", "tx", "inspect", "export"]);
        for t in tools {
            let name = t["name"].as_str().unwrap();
            assert!(name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'), "{name}");
            assert!(t["description"].as_str().is_some_and(|d| d.len() > 40), "{name} has a description");
            let s = &t["inputSchema"];
            assert_eq!(s["type"], "object", "{name}");
            let props = s["properties"].as_object().unwrap_or_else(|| panic!("{name} has properties"));
            for (k, p) in props {
                assert!(matches!(p["type"].as_str(), Some("string" | "boolean" | "integer")), "{name}.{k} has a type");
                for v in p["enum"].as_array().into_iter().flatten() {
                    assert!(View::parse(v.as_str().unwrap()).is_some(), "{name}.{k}: {v}");
                }
            }
            assert_eq!(s["additionalProperties"], false, "{name}: unknown keys are refused, and the schema says so");
            for r in s["required"].as_array().into_iter().flatten() {
                assert!(props.contains_key(r.as_str().unwrap()), "{name}: required {r} is a property");
            }
        }
        assert_eq!(tools[2]["annotations"]["readOnlyHint"], true);
        let insp = &tools[2]["inputSchema"]["properties"];
        assert!(insp["dims"]["description"].as_str().unwrap().contains("plan with its own DIMs shows just those"), "the rule png applies is stated");
        assert!(tools[3]["inputSchema"]["properties"]["w"]["description"].as_str().unwrap().contains("64..2048"), "export states the cap");
    }

    #[test]
    fn eval_flags_errors_and_keeps_earlier_statements() {
        let mut t = T::new("eval");
        let r = t.call("eval", json!({ "cmds": "R 0,0 100,60 =plate; C 50,30 10" }));
        assert!(!failed(&r));
        assert_eq!(txt(&r), "+1\n+2");
        let r = t.call("eval", json!({ "cmds": "C 0,0 5\nE #99\nC 1,1 1" }));
        assert!(failed(&r));
        assert_eq!(txt(&r), "+3\n! E #99: no #99");
        assert_eq!(t.s.doc.len(), 3, "the statement before the error stays, the one after never ran");
        for bad in [json!({}), json!({ "cmds": 5 }), Value::Null] {
            let r = t.call("eval", bad.clone());
            assert!(failed(&r) && txt(&r).contains("'cmds'"), "{bad}");
        }
        let r = t.call("eval", json!("R 0,0 1,1"));
        assert!(failed(&r) && txt(&r).starts_with("! arguments must be an object (eval takes cmds)"), "{}", txt(&r));
        let r = t.call("eval", json!({ "cmds": "// a comment only" }));
        assert_eq!((failed(&r), txt(&r)), (false, "ok".to_string()));
        assert_eq!(txt(&t.call("cad", json!({ "cmds": "LS #plate" }))), "#1 PL 0,0 100,0 100,60 0,60 c =plate", "the old name works");
    }

    #[test]
    fn tx_is_all_or_nothing_and_dry_runs_apply_nothing() {
        let mut t = T::new("tx");
        t.call("eval", json!({ "cmds": "R 0,0 10,10 =a" }));
        let disk = t.disk();
        let r = t.call("tx", json!({ "cmds": "C 0,0 1; C 0,0 2; E #99" }));
        assert!(failed(&r) && txt(&r).ends_with("! nothing applied (all-or-nothing)"), "{}", txt(&r));
        assert_eq!(t.s.doc.len(), 1);
        let r = t.call("tx", json!({ "cmds": "C 0,0 1; C 0,0 2", "dry": true }));
        assert!(!failed(&r) && txt(&r) == "+2\n+3\n(dry run: nothing applied)", "{}", txt(&r));
        assert_eq!(t.s.doc.len(), 1);
        assert_eq!(t.disk(), disk, "nothing applied, nothing saved");
        let r = t.call("tx", json!({ "cmds": "C 0,0 1; C 0,0 2 =b; M #a 5,0" }));
        assert!(!failed(&r), "{}", txt(&r));
        assert_eq!(t.s.doc.len(), 3);
        assert!(t.disk().contains("C 0,0 2 =b"), "autosaved");
        assert_eq!(txt(&t.call("eval", json!({ "cmds": "U" }))), "undo 1");
        assert_eq!(txt(&t.call("eval", json!({ "cmds": "LS" }))), "#1 PL 0,0 10,0 10,10 0,10 c =a", "one undo step took it all back");
        for refused in ["SAVE x.rcad", "U", "OPEN x.rcad"] {
            assert!(failed(&t.call("tx", json!({ "cmds": refused }))), "{refused}");
        }
    }

    #[test]
    fn inspect_defaults_to_info_and_answers_queries() {
        let mut t = T::new("inspect");
        t.call("eval", json!({ "cmds": "R 0,0 100,60 =plate; LA walls 3; LA 0" }));
        let r = t.call("inspect", json!({}));
        assert!(!failed(&r));
        assert_eq!(txt(&r), "n=1 PL=1 layers=2 cur=0 bb=0,0 100,60");
        assert_eq!(r["content"].as_array().unwrap().len(), 1, "no image unless asked for");
        let r = t.call("inspect", json!({ "q": "LS #plate; BB; AREA #plate; D 0,0 3,4; LA; HELP", "dims": false }));
        let s = txt(&r);
        assert!(!failed(&r), "{s}");
        assert!(s.contains("=plate") && s.contains("a=6000") && s.contains("d=5") && s.contains("walls 3 n=0") && s.ends_with(cmd::HELP), "{s}");
        assert_eq!(r["content"].as_array().unwrap().len(), 1, "dims=false alone asks for no image");
        let r = t.call("inspect", json!({ "q": "LS #nope" }));
        assert!(failed(&r) && txt(&r).contains("no #nope"));
    }

    #[test]
    fn inspect_renders_png_images() {
        let mut t = T::new("image");
        t.call("eval", json!({ "cmds": "BOX 0,0 100,60 10 =plate; T 5,70 6 \"PLATE\"" }));
        let cases = [
            (json!({ "view": "plan", "w": 200, "h": 150 }), (200, 150)),
            (json!({ "view": "four", "dims": true, "w": 640 }), (640, 480)),
            (json!({ "dims": true }), (1000, 750)),
            (json!({ "w": 10, "h": 99999 }), (64, 2048)),
            (json!({ "view": "iso", "w": 300.4 }), (300, 225)),
        ];
        for (args, size) in cases {
            let r = t.call("inspect", args.clone());
            assert!(!failed(&r), "{args}: {}", txt(&r));
            let c = r["content"].as_array().unwrap();
            assert_eq!(c.len(), 1, "{args}: the image alone");
            assert_eq!((&c[0]["type"], &c[0]["mimeType"]), (&json!("image"), &json!("image/png")));
            assert_eq!(png_size(&unb64(c[0]["data"].as_str().unwrap())), size, "{args}");
        }
        let r = t.call("inspect", json!({ "q": "INFO", "view": "iso" }));
        let types: Vec<&str> = r["content"].as_array().unwrap().iter().map(|c| c["type"].as_str().unwrap()).collect();
        assert_eq!(types, ["text", "image"]);
        for bad in [json!({ "view": "sideways" }), json!({ "view": 3 })] {
            let r = t.call("inspect", bad);
            assert!(failed(&r) && txt(&r).contains("use auto plan iso four"), "{}", txt(&r));
        }
        assert_eq!(t.call("cad_view", json!({ "w": 100 }))["content"][0]["type"], "image", "the old name works");
    }

    #[test]
    fn inspect_refuses_edits_and_never_changes_anything() {
        let mut t = T::new("readonly");
        t.call("eval", json!({ "cmds": "R 0,0 10,10 =a; C 0,0 5" }));
        t.call("eval", json!({ "cmds": "U" })); // leaves a step to redo
        let (disk, st, before) = (t.disk(), stamp(&t.file()), io::to_rcad(&t.s.doc));
        let save = format!("SAVE {}", t.dir.join("x.rcad").display());
        let edits = ["C 0,0 5", "LS; E #a", "LA walls", "N #a b", "CO 3", "U", "REDO", "NEW", &save, "BOX 0,0 1,1 1; AREA #$", "FOO"];
        for q in edits {
            let r = t.call("inspect", json!({ "q": q, "view": "plan", "w": 64 }));
            let s = txt(&r);
            assert!(failed(&r) && s.starts_with("! inspect is read-only") && s.contains("nothing ran"), "{q}: {s}");
            assert_eq!(r["content"].as_array().unwrap().len(), 1, "{q}: no image either");
            assert!(!s.contains("PL 0,0"), "{q}: LS did not run");
        }
        assert!(txt(&t.call("inspect", json!({ "q": "LS; E #a" }))).contains("`E #a` is not one"));
        let long = format!("S {}", "box(0,0,0 1,1,1) + ".repeat(20));
        assert!(txt(&t.call("inspect", json!({ "q": long }))).contains("...` is not one"), "long statements are shortened");
        assert_eq!(io::to_rcad(&t.s.doc), before);
        assert_eq!((t.disk(), stamp(&t.file())), (disk, st), "the file is not even rewritten");
        assert!(!t.dir.join("x.rcad").exists());
        assert!(!t.s.doc.is_dirty());
        assert_eq!(txt(&t.call("eval", json!({ "cmds": "REDO" }))), "redo 1", "the redo history is intact");
    }

    #[test]
    fn inspect_runs_every_query_in_help() {
        // keeps the list inspect runs in step with the language reference
        let line = cmd::HELP.lines().find(|l| l.starts_with("Query:")).expect("HELP has a Query: line");
        for part in line["Query:".len()..].split('|') {
            let head = part.split_whitespace().next().unwrap();
            assert!(QUERIES.split(' ').any(|q| q == head), "{head} is missing from QUERIES");
        }
        for q in QUERIES.split(' ').chain(["ls", "Info", "?", "LIST", "ls! #*", "LIST! #1", "BBOX", "DIST 0,0 1,1", "ISECT #*"]) {
            assert_eq!(not_a_query(q), None, "{q}");
        }
        assert_eq!(not_a_query("LS // list\nINFO;; BB #1 // box"), None);
        assert_eq!(not_a_query("LS; LA x; INFO").as_deref(), Some("LA x"));
        assert_eq!(not_a_query("T 0,0 1 \"LS\"").as_deref(), Some("T 0,0 1 \"LS\""));
    }

    #[test]
    fn export_writes_every_format() {
        let mut t = T::new("export");
        let r = t.call("eval", json!({ "cmds": "BOX 0,0 100,60 10 =plate; CYL 50,30 8 12 -1 =hole; SUB #plate #hole; R 0,0 100,60; DIM 0,-10 100,-10" }));
        assert!(!failed(&r), "{}", txt(&r));
        for ext in io::FORMATS {
            let p = t.dir.join(format!("part.{ext}"));
            let r = t.call("export", json!({ "path": p, "w": 320 }));
            assert_eq!((failed(&r), txt(&r)), (false, format!("saved {}", p.display())), "{ext}");
            let b = std::fs::read(&p).unwrap();
            let s = String::from_utf8_lossy(&b);
            match ext {
                "rcad" => assert!(s.starts_with("// rcad 1") && s.contains("=plate") && s.contains("DIM 0,-10 100,-10")),
                "dxf" => assert!(s.starts_with("0\nSECTION") && s.trim_end().ends_with("EOF"), "{}", &s[..40]),
                "svg" => assert!(s.contains("<svg") && s.trim_end().ends_with("</svg>")),
                "png" => assert_eq!(png_size(&b), (320, 240)),
                "stl" => {
                    let n = u32::from_le_bytes(b[80..84].try_into().unwrap()) as usize;
                    assert!(n >= 12 && b.len() == 84 + 50 * n, "binary STL: {n} triangles in {} bytes", b.len());
                }
                "obj" => assert!(s.contains("o plate") && s.contains("\nv ") && s.contains("\nf ")),
                _ => unreachable!(),
            }
        }
        let bad = [
            (json!({ "path": t.dir.join("part.step") }), "can't write .step"),
            (json!({ "path": t.dir.join("part") }), "without extension"),
            (json!({}), "missing string argument 'path'"),
            (json!({ "path": " " }), "missing string argument 'path'"),
            (json!({ "path": t.dir.join("v.png"), "view": "up" }), "use auto plan iso four"),
            (json!({ "path": t.dir.join("no/such/dir/x.stl") }), "x.stl"),
        ];
        for (args, msg) in bad {
            let r = t.call("export", args.clone());
            assert!(failed(&r) && txt(&r).contains(msg), "{args}: {}", txt(&r));
        }
        assert!(["part.step", "part", "v.png"].iter().all(|f| !t.dir.join(f).exists()));
        t.call("eval", json!({ "cmds": "E #:S" }));
        let r = t.call("export", json!({ "path": t.dir.join("none.stl") }));
        assert!(failed(&r) && txt(&r).contains("no visible solids"), "{}", txt(&r));
    }

    #[test]
    fn protocol_errors() {
        let mut t = T::new("protocol");
        let r = t.rpc("tools/call", json!({ "name": "nope", "arguments": {} }));
        assert_eq!(r["error"]["code"], -32602, "unknown tools are protocol errors");
        assert!(r["error"]["message"].as_str().unwrap().contains("nope"));
        assert_eq!(t.rpc("tools/call", json!({ "arguments": {} }))["error"]["code"], -32602);
        assert_eq!(t.rpc("tools/call", Value::Null)["error"]["code"], -32602);
        assert_eq!(t.rpc("resources/list", json!({}))["error"]["code"], -32601);
        assert_eq!(t.rpc("ping", Value::Null)["result"], json!({}));
        let r = t.s.line("{not json").unwrap();
        assert_eq!((&r["id"], &r["error"]["code"]), (&Value::Null, &json!(-32700)));
        for bad in ["\"hi\"", "42", "[]", "{}", r#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#, r#"{"jsonrpc":"2.0","id":1,"method":7}"#] {
            assert_eq!(t.s.line(bad).unwrap()["error"]["code"], -32600, "{bad}");
        }
        assert!(t.s.line("  \r").is_none(), "blank lines are skipped");
        let r = t.s.line(r#"[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/initialized"},{"jsonrpc":"2.0","id":2,"method":"nope"}]"#).unwrap();
        assert_eq!(r.as_array().map(Vec::len), Some(2), "a batch gets one reply per request");
        assert_eq!((&r[0]["result"], &r[1]["error"]["code"]), (&json!({}), &json!(-32601)));
        assert!(t.s.line(r#"[{"jsonrpc":"2.0","method":"notifications/initialized"}]"#).is_none());
    }

    #[test]
    fn notifications_get_no_reply_and_ids_are_echoed() {
        let mut t = T::new("notify");
        let quiet = [
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 1 } }),
            json!({ "jsonrpc": "2.0", "method": "no/such/method" }),
            json!({ "jsonrpc": "2.0", "method": "tools/list" }),
            // a reply from the client, to a request this server never sends
            json!({ "jsonrpc": "2.0", "id": 9, "result": {} }),
        ];
        for m in quiet {
            assert!(t.s.message(&m).is_none(), "{m}");
        }
        let r = t.s.message(&json!({ "jsonrpc": "2.0", "id": 3, "method": "notifications/initialized" })).unwrap();
        assert_eq!(r["error"]["code"], -32601, "a request always gets a reply, whatever its name");
        for id in [json!("abc"), json!(""), json!(7), json!(0), json!(-1), json!(u64::MAX), json!(1.5), Value::Null] {
            let r = t.s.message(&json!({ "jsonrpc": "2.0", "id": id, "method": "ping" })).unwrap();
            assert_eq!((&r["id"], &r["result"]), (&id, &json!({})));
        }
    }

    #[test]
    fn outside_edits_reload_with_names_kept() {
        let mut t = T::new("reload");
        t.call("eval", json!({ "cmds": "R 0,0 100,60 =plate; C 50,30 10 =hole; E #hole; C 1,1 1 =dot" }));
        edit_outside(&t.file(), "R 0,0 50,50 =plate\nC 5,5 3 =outside\nC 1,1 1 =dot\n");
        let s = txt(&t.call("inspect", json!({ "q": "LS #plate,outside" })));
        assert_eq!(s, "↻ reloaded after an outside edit; ids renumbered, names kept (n=3)\n#1 PL 0,0 50,0 50,50 0,50 c =plate\n#2 C 5,5 3 =outside");
        assert_eq!(txt(&t.call("inspect", json!({ "q": "LS #dot" }))), "#3 C 1,1 1 =dot", "no second note");
        // the note reaches image-only replies too
        edit_outside(&t.file(), "R 0,0 50,50 =plate\n");
        let r = t.call("inspect", json!({ "view": "plan", "w": 64 }));
        let c = r["content"].as_array().unwrap();
        assert!(c[0]["text"].as_str().unwrap().starts_with("↻ reloaded") && c[1]["type"] == "image", "{r}");
        // the same drawing saved again (e.g. by the window) keeps the ids
        t.call("eval", json!({ "cmds": "C 9,9 1 =c9; E #plate" }));
        let same = t.disk();
        edit_outside(&t.file(), &same);
        assert_eq!(txt(&t.call("inspect", json!({ "q": "LS #2" }))), "#2 C 9,9 1 =c9");
        // a broken outside save is reported, not silently dropped
        edit_outside(&t.file(), "C 0,0\n");
        let s = txt(&t.call("inspect", json!({})));
        assert!(s.contains("changed on disk but does not load") && s.contains("n=1 C=1"), "{s}");
    }

    #[test]
    fn reload_still_works_after_queries_errors_and_dry_runs() {
        // These move the doc's revision counter without changing the drawing.
        // Taken for unsaved changes, that used to block the reload below and
        // let the next autosave overwrite the outside edit.
        let mut t = T::new("dirty");
        t.call("eval", json!({ "cmds": "R 0,0 10,10 =a" }));
        let calls = [
            ("inspect", json!({ "q": "LS" })),
            ("inspect", json!({ "q": "LS #99" })),
            ("eval", json!({ "cmds": "E #99" })),
            ("eval", json!({ "cmds": "LS" })),
            ("tx", json!({ "cmds": "C 0,0 1", "dry": true })),
            ("tx", json!({ "cmds": "C 0,0 1; E #99" })),
            ("export", json!({ "path": t.dir.join("a.svg") })),
        ];
        for (tool, args) in calls {
            t.call(tool, args.clone());
            assert!(!t.s.doc.is_dirty(), "{tool} {args}");
        }
        edit_outside(&t.file(), "C 5,5 3 =outside\n");
        let s = txt(&t.call("eval", json!({ "cmds": "C 50,30 10 =hole" })));
        assert!(s.starts_with("↻ reloaded"), "{s}");
        let disk = t.disk();
        assert!(disk.contains("=outside") && disk.contains("=hole") && !disk.contains("=a"), "{disk}");
    }

    #[test]
    fn eval_refuses_open_and_import_merges_instead() {
        let mut t = T::new("open");
        t.call("eval", json!({ "cmds": "R 0,0 10,10 =mine" }));
        let other = t.dir.join("other.rcad");
        std::fs::write(&other, "BOX 0,0 5,5 5 =theirs\nC 1,1 1 =dot\n").unwrap();
        let disk = t.disk();
        let r = t.call("eval", json!({ "cmds": format!("C 0,0 1; OPEN {}", other.display()) }));
        let s = txt(&r);
        assert!(failed(&r) && s.contains("OPEN is not available here, so nothing ran") && s.contains("IMPORT"), "{s}");
        assert_eq!((t.s.doc.len(), t.disk()), (1, disk), "nothing ran, nothing saved");
        let r = t.call("eval", json!({ "cmds": format!("IMPORT {}", other.display()) }));
        assert!(!failed(&r), "{}", txt(&r));
        assert_eq!(t.s.doc.len(), 3, "merged");
        assert_eq!(txt(&t.call("eval", json!({ "cmds": "U" }))), "undo 1");
        assert_eq!(t.s.doc.len(), 1, "one undo step");
        assert!(txt(&t.call("tx", json!({ "cmds": "OPEN x.rcad" }))).contains("not allowed inside a transaction"));
    }

    #[test]
    fn serves_only_rcad_files() {
        let t = T::new("ext");
        for f in ["d.dxf", "d.stl", "d.obj", "d.png", "d.svg", "drawing"] {
            let e = Server::open(t.dir.join(f)).err().unwrap_or_else(|| panic!("{f} is refused"));
            assert!(e.contains("must be a .rcad file") && e.contains("rustcad part.dxf -o part.rcad"), "{e}");
        }
        assert!(Server::open(t.dir.join("UPPER.RCAD")).is_ok());
        std::fs::write(t.dir.join("bad.rcad"), "C 0,0\n").unwrap();
        assert!(Server::open(t.dir.join("bad.rcad")).is_err(), "a file that does not load is refused, not overwritten");
    }

    #[test]
    fn autosaves_changes_and_only_changes() {
        let mut t = T::new("autosave");
        t.call("inspect", json!({}));
        assert!(!t.file().exists(), "queries write nothing");
        t.call("eval", json!({ "cmds": "C 0,0 5 =c" }));
        assert!(t.disk().contains("\nC 0,0 5 =c\n"), "{}", t.disk());
        let st = stamp(&t.file());
        t.call("eval", json!({ "cmds": "E #99" }));
        t.call("eval", json!({ "cmds": "LS" }));
        t.call("tx", json!({ "cmds": "E #c", "dry": true }));
        t.call("export", json!({ "path": t.dir.join("c.svg") }));
        assert_eq!(stamp(&t.file()), st, "nothing changed, nothing saved");
        t.call("eval", json!({ "cmds": "U" }));
        assert!(!t.disk().contains("C 0,0"), "an undo is saved too");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_autosave_is_reported_and_the_work_kept() {
        use std::os::unix::fs::PermissionsExt;
        let mut t = T::new("nosave");
        t.call("eval", json!({ "cmds": "C 0,0 5 =c" }));
        let perm = |dir: &Path, mode| std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
        perm(&t.dir, 0o555);
        let r = t.call("eval", json!({ "cmds": "C 9,9 1 =d" }));
        if !txt(&r).contains("! autosave") {
            return; // permissions do not bind (e.g. root)
        }
        assert!(!failed(&r) && t.s.doc.is_dirty(), "the statement worked; the save did not");
        edit_outside(&t.file(), "C 1,1 1 =outside\n"); // the file itself is still writable
        let s = txt(&t.call("inspect", json!({ "q": "LS #d" })));
        assert!(s.contains("unsaved changes") && s.ends_with("#2 C 9,9 1 =d"), "{s}");
        perm(&t.dir, 0o755);
        let s = txt(&t.call("eval", json!({ "cmds": "C 2,2 1 =e" })));
        assert_eq!(s, "+3");
        assert!(t.disk().contains("=d") && !t.s.doc.is_dirty());
    }
}
