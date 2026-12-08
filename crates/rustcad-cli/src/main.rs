//! `rustcad` — headless CLI, REPL and MCP server for the RustCAD CAD kernel.

mod mcp;

use rustcad_core::{cmd, io, png, Doc};
use std::io::{BufRead, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};

const USAGE: &str = "rustcad — tiny 2D/3D CAD driven by text commands

USAGE
  rustcad [FILE] [-e CMDS].. [-f SCRIPT].. [-o OUT].. [-w] [-q] [--size WxH] [--view V] [--dims]
  rustcad repl [FILE]      interactive / piped command loop
  rustcad mcp [FILE.rcad]  MCP stdio server editing FILE, autosaved after
                           every change (default: drawing.rcad); it works in
                           FILE's folder, so relative paths land next to FILE
  rustcad help             this text + command language

  FILE     .rcad or .dxf to load first (a missing FILE starts empty)
  -e       run commands (';' or newline separated); repeatable
  -f       run a script file; '-' reads stdin. Piped stdin runs automatically
  -o       write by extension; repeatable:
             .rcad  everything, lossless (2D, 3D solids, names, dimensions)
             .dxf   2D, plus solids as 3DFACE meshes
             .svg   2D, solids as their plan outline
             .png   picture (see --size --view --dims)
             .stl (binary) .obj   the 3D solids only
  -w       write back to FILE, .rcad only (after a successful run)
  -q       quiet: print errors only
  --size   PNG size, default 1600x1200
  --view   PNG view: plan | iso | four (top, front, right + iso) |
           auto (default: four if there are solids, else plan)
  --dims   PNG: overall dimensions on the plan, front and right views
           (iso gets none; a plan with its own DIMs keeps just those)

  Stops at the first failing command and writes nothing; exit 1. Bad flags: 2.

EXAMPLES
  rustcad -e 'R 0,0 100,60; C 50,30 20; T 5,5 4 \"plate\"' -o plate.dxf -o plate.png
  rustcad -e 'BOX 0,0 100,60 10 =plate; CYL 50,30 8 12 -1 =hole; SUB #plate #hole' \\
          -o plate.stl -o plate.png --view four --dims
  rustcad plate.rcad -e 'MZ #plate 5' -w      edit a saved drawing in place
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        Some(sub @ ("mcp" | "repl")) if args.len() > 2 || args.get(1).is_some_and(|a| a.starts_with('-')) => {
            eprintln!("rustcad: usage: rustcad {sub} [FILE] (rustcad help)");
            2
        }
        Some("mcp") => mcp::serve(args.get(1).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("drawing.rcad"))),
        Some("repl") => repl(args.get(1)),
        Some("help" | "-h" | "--help") => {
            println!("{USAGE}\n{}", cmd::HELP);
            0
        }
        Some("-V" | "--version") => {
            println!("rustcad {}", env!("CARGO_PKG_VERSION"));
            0
        }
        _ => batch(&args),
    };
    std::process::exit(code);
}

fn open(path: Option<&String>) -> Result<Doc, String> {
    match path {
        // an unreadable FILE (a link loop, a closed folder) fails here, never
        // opens as an empty drawing that a write-back would put in its place
        Some(p) if io::present(Path::new(p))? => {
            let (d, rep) = io::load(Path::new(p))?;
            if !rep.is_empty() {
                eprintln!("{p}: {rep}");
            }
            Ok(d)
        }
        Some(p) => {
            let mut d = Doc::new();
            d.path = Some(PathBuf::from(p));
            Ok(d)
        }
        None => Ok(Doc::new()),
    }
}

pub fn write_out(doc: &Doc, path: &Path, size: (u32, u32), view: png::View, dims: bool) -> Result<String, String> {
    if io::ext(path) == "png" {
        let bytes = png::render(doc, size.0, size.1, view, dims)?;
        io::write_atomic(path, &bytes)?;
        Ok(format!("saved {}", path.display()))
    } else {
        io::save(doc, path)
    }
}

/// Standard input read as a drawing file is: a byte order mark dropped,
/// Windows-1252 accepted where the bytes are not UTF-8.
fn read_stdin() -> std::io::Result<String> {
    let mut b = Vec::new();
    std::io::stdin().read_to_end(&mut b)?;
    Ok(io::decode(&b))
}

struct Opts {
    file: Option<String>,
    scripts: Vec<String>,
    outs: Vec<PathBuf>,
    writeback: bool,
    quiet: bool,
    size: (u32, u32),
    view: png::View,
    dims: bool,
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts { file: None, scripts: vec![], outs: vec![], writeback: false, quiet: false, size: (1600, 1200), view: png::View::Auto, dims: false };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |flag: &str| -> Result<String, String> { it.next().cloned().ok_or(format!("{flag} needs a value")) };
        match a.as_str() {
            "-e" => o.scripts.push(val("-e")?),
            "-f" => {
                let f = val("-f")?;
                let s = if f == "-" { read_stdin().map_err(|e| e.to_string())? } else { std::fs::read(&f).map(|b| io::decode(&b)).map_err(|e| format!("{f}: {e}"))? };
                o.scripts.push(s);
            }
            "-o" => {
                // a format nothing writes exits 2 before any statement runs
                let p = PathBuf::from(val("-o")?);
                io::format_of(&p).map_err(|e| format!("-o {}: {e}", p.display()))?;
                o.outs.push(p);
            }
            "-w" => o.writeback = true,
            "-q" => o.quiet = true,
            "--dims" => o.dims = true,
            "--view" => {
                let v = val("--view")?;
                o.view = png::View::parse(&v).ok_or(format!("--view {v}: use auto plan iso four"))?;
            }
            "--size" => {
                let v = val("--size")?;
                let (w, h) = v.split_once('x').ok_or("--size WxH")?;
                o.size = (w.parse().map_err(|_| "--size WxH")?, h.parse().map_err(|_| "--size WxH")?);
            }
            s if s.starts_with('-') => return Err(format!("unknown flag {s} (rustcad help)")),
            s => {
                if o.file.is_some() {
                    return Err(format!("unexpected argument {s}"));
                }
                o.file = Some(s.to_string());
            }
        }
    }
    match (&o.file, o.writeback) {
        (None, true) => return Err("-w needs FILE".into()),
        // only .rcad keeps everything: a write-back in any other format
        // would quietly destroy what it cannot hold (the MCP server refuses
        // such files too)
        (Some(f), true) if io::ext(Path::new(f)) != "rcad" => {
            return Err(format!(
                "-w writes back only to a .rcad FILE: saving {f} would drop the 3D solids, names, dimensions \
                 and anything skipped on load; use -o {} instead (lossless), or -o {f} to export on purpose",
                Path::new(f).with_extension("rcad").display()
            ));
        }
        _ => {}
    }
    Ok(o)
}

fn batch(args: &[String]) -> i32 {
    let mut o = match parse(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("rustcad: {e}");
            return 2;
        }
    };
    if o.scripts.is_empty() && !std::io::stdin().is_terminal() {
        let s = read_stdin().unwrap_or_default();
        if !s.trim().is_empty() {
            o.scripts.push(s);
        }
    }
    if o.scripts.is_empty() && o.outs.is_empty() && o.file.is_none() {
        eprint!("{USAGE}");
        return 2;
    }
    let mut doc = match open(o.file.as_ref()) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("! {e}");
            return 1;
        }
    };
    let mut ok = true;
    for s in &o.scripts {
        let out = cmd::run(&mut doc, s);
        for line in out.text.lines() {
            if !o.quiet || line.starts_with('!') {
                println!("{line}");
            }
        }
        if !out.ok {
            ok = false;
            break;
        }
    }
    if ok {
        for p in &o.outs {
            match write_out(&doc, p, o.size, o.view, o.dims) {
                Ok(m) if !o.quiet => println!("{m}"),
                Ok(_) => {}
                Err(e) => {
                    println!("! {e}");
                    ok = false;
                }
            }
        }
    }
    // write back only when every command and output succeeded
    if let (true, true, Some(f)) = (ok, o.writeback, &o.file) {
        match write_out(&doc, Path::new(f), o.size, o.view, o.dims) {
            Ok(m) if !o.quiet => println!("{m}"),
            Ok(_) => {}
            Err(e) => {
                println!("! {e}");
                ok = false;
            }
        }
    }
    if ok {
        0
    } else {
        1
    }
}

fn repl(file: Option<&String>) -> i32 {
    let mut doc = match open(file) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("! {e}");
            return 1;
        }
    };
    let tty = std::io::stdin().is_terminal();
    if tty {
        println!("rustcad {} — HELP for commands, Ctrl-D to quit", env!("CARGO_PKG_VERSION"));
    }
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    loop {
        if tty {
            print!("> ");
            let _ = stdout.flush();
        }
        // each line read as a drawing file is: UTF-8, or Windows-1252 where
        // it is not, and a byte order mark dropped
        let mut bytes = Vec::new();
        match stdin.lock().read_until(b'\n', &mut bytes) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                eprintln!("! standard input: {e}");
                return 1;
            }
        }
        let line = io::decode(&bytes);
        let out = cmd::run(&mut doc, &line);
        if !out.text.is_empty() {
            println!("{}", out.text);
        }
        let _ = stdout.flush();
    }
    if tty && doc.is_dirty() {
        eprintln!("(unsaved changes discarded — use SAVE file.rcad)");
    }
    0
}
