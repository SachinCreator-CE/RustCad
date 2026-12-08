//! End-to-end checks of `rustcad mcp FILE` over real stdin/stdout: what a
//! client sees on the wire, byte for byte.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, SystemTime};

const BIN: &str = env!("CARGO_BIN_EXE_rustcad");

/// A fresh scratch directory, removed again on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("rustcad-mcp-e2e-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    fn join(&self, f: &str) -> PathBuf {
        self.0.join(f)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn spawn(args: &[&str], cwd: &Path) -> Child {
    Command::new(BIN).args(args).current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
}

/// Feed all of `input` at once, then read everything the server says.
fn run_all(file: &Path, input: &str) -> (Vec<String>, String, i32) {
    let mut c = spawn(&["mcp", file.to_str().unwrap()], file.parent().unwrap());
    c.stdin.take().unwrap().write_all(input.as_bytes()).unwrap(); // dropped here: EOF
    let out = c.wait_with_output().unwrap();
    let stdout = String::from_utf8(out.stdout).expect("stdout is UTF-8");
    assert!(stdout.is_empty() || stdout.ends_with('\n'), "every message ends its line");
    (stdout.lines().map(str::to_string).collect(), String::from_utf8_lossy(&out.stderr).into_owned(), out.status.code().unwrap())
}

/// A running server driven one request at a time.
struct Live {
    child: Child,
    tx: ChildStdin,
    rx: BufReader<ChildStdout>,
    id: i64,
}

impl Live {
    fn new(file: &Path) -> Live {
        let mut child = spawn(&["mcp", file.to_str().unwrap()], file.parent().unwrap());
        let (tx, rx) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
        Live { child, tx, rx, id: 0 }
    }

    fn call(&mut self, tool: &str, args: Value) -> Value {
        self.id += 1;
        let msg = json!({ "jsonrpc": "2.0", "id": self.id, "method": "tools/call", "params": { "name": tool, "arguments": args } });
        writeln!(self.tx, "{msg}").unwrap();
        let mut line = String::new();
        self.rx.read_line(&mut line).unwrap();
        let r: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"));
        assert_eq!(r["id"], self.id);
        r["result"].clone()
    }

    fn close(mut self) -> String {
        drop(self.tx);
        let mut rest = String::new();
        self.rx.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "", "nothing unasked on stdout");
        assert!(self.child.wait().unwrap().success());
        let mut err = String::new();
        self.child.stderr.take().unwrap().read_to_string(&mut err).unwrap();
        err
    }
}

fn txt(r: &Value) -> String {
    r["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n")
}

#[test]
fn a_whole_session_over_stdio() {
    let d = Dir::new("session");
    let file = d.join("part.rcad");
    let stl = d.join("part.stl");
    let lines = [
        json!({ "jsonrpc": "2.0", "id": "init-1", "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "e2e", "version": "1" } } }).to_string(),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string(),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }).to_string(),
        "{\"jsonrpc\": \"2.0\", \"id\": 3, \"method\": ".to_string(), // cut short
        String::new(),
        json!({ "jsonrpc": "2.0", "method": "no/such/notification" }).to_string(),
        json!({ "jsonrpc": "2.0", "id": 4, "method": "no/such/method" }).to_string(),
        json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": { "name": "eval", "arguments": { "cmds": "BOX 0,0 100,60 10 =plate\nCYL 50,30 8 12 -1 =hole; SUB #plate #hole" } } }).to_string(),
        json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": { "name": "tx", "arguments": { "cmds": "C 0,0 1; E #nope" } } }).to_string(),
        json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": "inspect", "arguments": { "q": "LS", "view": "iso", "w": 200 } } }).to_string(),
        json!({ "jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": { "name": "export", "arguments": { "path": "part.stl" } } }).to_string(),
        json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": { "name": "nope", "arguments": {} } }).to_string(),
        json!({ "jsonrpc": "2.0", "id": 0, "method": "ping" }).to_string(),
    ];
    let (out, err, code) = run_all(&file, &(lines.join("\n") + "\n"));
    assert_eq!(code, 0, "EOF ends the server cleanly");
    let replies: Vec<Value> = out.iter().map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("stdout holds only JSON lines: {e}: {l}"))).collect();
    let ids: Vec<Value> = replies.iter().map(|r| r["id"].clone()).collect();
    assert_eq!(ids, [json!("init-1"), json!(2), Value::Null, json!(4), json!(5), json!(6), json!(7), json!(8), json!(9), json!(0)], "one reply per request, in order; none for notifications");
    assert!(replies.iter().all(|r| r["jsonrpc"] == "2.0" && (r.get("result").is_some() != r.get("error").is_some())));

    let init = &replies[0]["result"];
    assert_eq!(init["protocolVersion"], "2025-06-18");
    assert!(init["instructions"].as_str().unwrap().contains("Query: LS"));
    assert_eq!(replies[1]["result"]["tools"].as_array().unwrap().len(), 4);
    assert_eq!(replies[2]["error"]["code"], -32700);
    assert_eq!(replies[3]["error"]["code"], -32601);
    let r = &replies[4]["result"];
    assert_eq!((txt(r), &r["isError"]), ("+1\n+2\n~1 -2".to_string(), &json!(false)));
    let r = &replies[5]["result"];
    assert!(r["isError"] == true && txt(r).contains("nothing applied"), "{r}");
    let c = replies[6]["result"]["content"].as_array().unwrap();
    assert_eq!(c[0]["text"], "#1 S box(0,0,0 100,60,10) - cyl(50,30,-1 8 12) =plate");
    assert_eq!(c[1]["mimeType"], "image/png");
    assert!(c[1]["data"].as_str().unwrap().starts_with("iVBORw0KGgo"), "base64 of the PNG signature");
    assert_eq!(txt(&replies[7]["result"]), format!("saved {}", std::fs::canonicalize(&stl).unwrap().display()), "a relative path is resolved against the drawing's folder");
    assert_eq!(replies[8]["error"]["code"], -32602);
    assert_eq!(replies[9]["result"], json!({}));

    assert_eq!(std::fs::read_to_string(&file).unwrap().lines().find(|l| l.starts_with("S ")), Some("S box(0,0,0 100,60,10) - cyl(50,30,-1 8 12) =plate"), "autosaved");
    let b = std::fs::read(&stl).unwrap();
    assert_eq!(b.len(), 84 + 50 * u32::from_le_bytes(b[80..84].try_into().unwrap()) as usize);
    assert!(err.starts_with("rustcad mcp: serving ") && err.contains("part.rcad"), "logs go to stderr: {err}");
}

#[test]
fn picks_up_a_save_by_another_program_between_calls() {
    let d = Dir::new("reload");
    let file = d.join("d.rcad");
    let mut s = Live::new(&file);
    assert_eq!(txt(&s.call("eval", json!({ "cmds": "R 0,0 10,10 =a; C 5,5 2 =b" }))), "+1\n+2");
    std::fs::write(&file, "C 1,1 1 =first\nR 0,0 10,10 =a\n").unwrap();
    let f = std::fs::File::options().write(true).open(&file).unwrap();
    f.set_modified(SystemTime::now() + Duration::from_secs(5)).unwrap();
    let s1 = txt(&s.call("eval", json!({ "cmds": "M #a 5,0" })));
    assert_eq!(s1, "↻ reloaded after an outside edit; ids renumbered, names kept (n=2)\n~2", "#a is #2 in the new file");
    assert_eq!(txt(&s.call("inspect", json!({ "q": "LS #first; LS #b" }))), "#1 C 1,1 1 =first\n! LS #b: no #b");
    let disk = std::fs::read_to_string(&file).unwrap();
    assert!(disk.contains("=first") && disk.contains("PL 5,0 15,0 15,10 5,10 c =a"), "{disk}");
    s.close();
}

#[test]
fn refuses_files_it_cannot_autosave_and_bad_arguments() {
    let d = Dir::new("args");
    std::fs::write(d.join("in.dxf"), "0\nEOF\n").unwrap();
    for (args, code, msg) in [
        (vec!["mcp", "in.dxf"], 1, "must be a .rcad file"),
        (vec!["mcp", "out.stl"], 1, "must be a .rcad file"),
        (vec!["mcp", "a.rcad", "b.rcad"], 2, "usage: rustcad mcp [FILE]"),
        (vec!["mcp", "--help"], 2, "usage: rustcad mcp [FILE]"),
        (vec!["repl", "-q"], 2, "usage: rustcad repl [FILE]"),
    ] {
        let out = Command::new(BIN).args(&args).current_dir(&d.0).stdin(Stdio::null()).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(code), "{args:?}: {err}");
        assert!(err.contains(msg), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}: nothing on stdout");
    }
    assert_eq!(std::fs::read_to_string(d.join("in.dxf")).unwrap(), "0\nEOF\n", "left alone");
    assert!(!d.join("out.stl").exists());
}

#[test]
fn relative_paths_resolve_against_the_drawings_folder() {
    // MCP clients start servers in any folder (often a read-only `/`): what
    // the agent writes or reads by a relative name must be next to the drawing
    let d = Dir::new("relpath");
    std::fs::create_dir_all(d.join("sub")).unwrap();
    std::fs::create_dir_all(d.join("elsewhere")).unwrap();
    let sub = d.join("sub").canonicalize().unwrap();
    let mut c = spawn(&["mcp", "../sub/p.rcad"], &d.join("elsewhere"));
    let lines = [
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "e2e", "version": "1" } } }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "eval", "arguments": { "cmds": "BOX 0,0 10,10 5 =b" } } }),
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "export", "arguments": { "path": "part.stl" } } }),
        json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "eval", "arguments": { "cmds": "EXPORT part.png; EXPORT part.svg" } } }),
        json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": { "name": "eval", "arguments": { "cmds": "IMPORT p.rcad" } } }),
        json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": { "name": "export", "arguments": { "path": "out/x.stl" } } }),
    ];
    let input: String = lines.iter().map(|l| format!("{l}\n")).collect();
    c.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = c.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let r: Vec<Value> = String::from_utf8(out.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let ins = r[0]["result"]["instructions"].as_str().unwrap();
    assert!(ins.contains(&format!("Drawing: {}", sub.join("p.rcad").display())) && ins.contains("relative to its folder"), "{ins}");
    assert_eq!(txt(&r[1]["result"]), "+1");
    assert_eq!(txt(&r[2]["result"]), format!("saved {}", sub.join("part.stl").display()));
    let s = txt(&r[3]["result"]);
    // SAVE/EXPORT statements name the absolute file written
    assert!(r[3]["result"]["isError"] == false && s.starts_with("saved /") && s.contains("/part.png\nsaved /") && s.ends_with("/part.svg"), "{s}");
    let s = txt(&r[4]["result"]);
    assert!(r[4]["result"]["isError"] == false && s.starts_with("+2"), "IMPORT finds the drawing by its own name: {s}");
    let s = txt(&r[5]["result"]);
    assert!(r[5]["result"]["isError"] == true && s.starts_with(&format!("! {}: ", sub.join("out/x.stl").display())), "{s}");
    for f in ["p.rcad", "part.stl", "part.png", "part.svg"] {
        assert!(sub.join(f).exists(), "{f} is next to the drawing");
        assert!(!d.join("elsewhere").join(f).exists(), "{f} is not in the client's folder");
    }
    assert!(std::fs::read_dir(d.join("elsewhere")).unwrap().next().is_none(), "nothing at all written where the client started it");
    assert!(std::fs::read_dir(&sub).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().contains("probe")), "the write check leaves nothing behind");
}

#[test]
fn refuses_a_folder_where_nothing_could_be_saved() {
    let d = Dir::new("nofolder");
    let o = Command::new(BIN).args(["mcp", "no/such/dir/d.rcad"]).current_dir(&d.0).stdin(Stdio::null()).output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(err.contains("can't save the drawing in this folder") && err.contains("absolute path"), "{err}");
    assert!(o.stdout.is_empty());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let ro = d.join("ro");
        std::fs::create_dir_all(&ro).unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
        // the default drawing.rcad, as a client starting the server in a read-only folder gets
        let o = Command::new(BIN).arg("mcp").current_dir(&ro).stdin(Stdio::null()).output().unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
        if o.status.code() != Some(0) {
            // (permissions do not bind for root, which then serves normally)
            let err = String::from_utf8_lossy(&o.stderr);
            assert_eq!(o.status.code(), Some(1), "{err}");
            assert!(err.contains("can't save the drawing in this folder"), "{err}");
        }
        assert!(std::fs::read_dir(&ro).unwrap().next().is_none(), "nothing written");
    }
}

/// The startup check tests what the autosave writes: a symlinked drawing's
/// target and the target's folder, and an existing file's own mode.
#[cfg(unix)]
#[test]
fn refuses_a_drawing_it_could_never_save_and_follows_links() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let d = Dir::new("rofile");
    let mode = |p: &Path, m| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
    for f in ["real", "ro", "rodir"] {
        std::fs::create_dir_all(d.join(f)).unwrap();
    }
    std::fs::write(d.join("real/t.rcad"), "C 1,1 1 =o\n").unwrap();
    std::fs::write(d.join("rodir/t.rcad"), "C 1,1 1 =o\n").unwrap();
    std::fs::write(d.join("ro.rcad"), "C 1,1 1 =o\n").unwrap();
    symlink("../real/t.rcad", d.join("ro/l.rcad")).unwrap();
    symlink("rodir/t.rcad", d.join("into-ro.rcad")).unwrap();
    symlink("ro.rcad", d.join("to-ro-file.rcad")).unwrap();
    mode(&d.join("ro.rcad"), 0o444);
    mode(&d.join("ro"), 0o555);
    mode(&d.join("rodir"), 0o555);
    let binds = std::fs::OpenOptions::new().write(true).open(d.join("ro.rcad")).is_err();
    let serve = |f: &str| {
        let eval = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "eval", "arguments": { "cmds": "C 5,5 5 =z" } } });
        run_all(&d.join(f), &format!("{eval}\n"))
    };
    // a link in a read-only folder to a file in a writable one: every save works
    let (out, err, code) = serve("ro/l.rcad");
    assert_eq!(code, 0, "{err}");
    let r: Value = serde_json::from_str(&out[0]).unwrap();
    assert_eq!(txt(&r["result"]), "+2", "saved through the link, no autosave note");
    assert!(std::fs::read_to_string(d.join("real/t.rcad")).unwrap().contains("=z"));
    if binds {
        let rodir = d.join("rodir").canonicalize().unwrap();
        let refused = [
            ("ro.rcad", "ro.rcad: file is read-only, so no change could be saved".to_string()),
            ("to-ro-file.rcad", "to-ro-file.rcad: file is read-only (via the link to ".to_string()),
            ("into-ro.rcad", format!("{}: can't save the drawing in this folder", rodir.display())),
        ];
        for (f, msg) in refused {
            let (out, err, code) = serve(f);
            assert_eq!(code, 1, "{f}: {err}");
            assert!(err.contains(&msg) && !err.contains("serving"), "{f}: {err}");
            assert!(out.is_empty(), "{f}: nothing on stdout");
        }
        assert_eq!(std::fs::read_to_string(d.join("ro.rcad")).unwrap(), "C 1,1 1 =o\n");
        assert_eq!(std::fs::read_to_string(d.join("rodir/t.rcad")).unwrap(), "C 1,1 1 =o\n");
    }
    for f in ["ro.rcad", "ro", "rodir"] {
        mode(&d.join(f), 0o755);
    }
}

#[test]
fn invalid_utf8_gets_a_parse_error_and_the_server_carries_on() {
    let d = Dir::new("utf8");
    let mut c = spawn(&["mcp", "d.rcad"], &d.0);
    let mut stdin = c.stdin.take().unwrap();
    stdin.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\xff\"}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n").unwrap();
    drop(stdin);
    let out = c.wait_with_output().unwrap();
    let lines: Vec<Value> = String::from_utf8(out.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 2);
    assert_eq!((&lines[0]["id"], &lines[0]["error"]["code"]), (&Value::Null, &json!(-32700)));
    assert_eq!((&lines[1]["id"], &lines[1]["result"]), (&json!(2), &json!({})));
}
