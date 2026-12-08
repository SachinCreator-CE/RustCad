//! The `rustcad` command line: flags, outputs and exit codes.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_rustcad");

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("rustcad-cli-test-{}-{name}", std::process::id()));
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

fn run(args: &[&str], cwd: &Path) -> Output {
    Command::new(BIN).args(args).current_dir(cwd).stdin(Stdio::null()).output().unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn png_size(png: &[u8]) -> (u32, u32) {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(&png[12..16], b"IHDR");
    let be = |i: usize| u32::from_be_bytes(png[i..i + 4].try_into().unwrap());
    (be(16), be(20))
}

const PART: &str = "BOX 0,0 100,60 10 =plate; CYL 50,30 8 12 -1 =hole; SUB #plate #hole; DIM 0,-10 100,-10";

#[test]
fn help_describes_the_flags_and_the_language() {
    for flag in ["help", "-h", "--help"] {
        let o = run(&[flag], Path::new("."));
        assert!(o.status.success());
        let s = out(&o);
        for want in ["rustcad mcp [FILE.rcad]", "--view", "plan | iso | four", "--dims", "iso gets none", ".stl (binary) .obj", "3D:   BOX", "Query: LS"] {
            assert!(s.contains(want), "{flag}: {want}");
        }
    }
    let o = run(&["--version"], Path::new("."));
    assert_eq!(out(&o), format!("rustcad {}\n", env!("CARGO_PKG_VERSION")));
}

#[test]
fn writes_png_stl_obj_and_the_rest() {
    let d = Dir::new("outs");
    let outs = ["p.png", "p.stl", "p.obj", "p.rcad", "p.dxf", "p.svg"];
    let mut args = vec!["-e", PART, "--size", "320x200", "--view", "four", "--dims"];
    for f in outs {
        args.extend(["-o", f]);
    }
    let o = run(&args, &d.0);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let s = out(&o);
    assert!(s.starts_with("+1\n+2\n~1 -2\n+3\n"), "{s}");
    for f in outs {
        assert!(s.contains(&format!("saved {f}\n")), "{f}: {s}");
    }
    assert_eq!(png_size(&std::fs::read(d.join("p.png")).unwrap()), (320, 200));
    let stl = std::fs::read(d.join("p.stl")).unwrap();
    let n = u32::from_le_bytes(stl[80..84].try_into().unwrap()) as usize;
    assert!(n > 12 && stl.len() == 84 + 50 * n, "binary STL with {n} triangles");
    let obj = std::fs::read_to_string(d.join("p.obj")).unwrap();
    assert!(obj.contains("o plate") && obj.contains("\nv ") && obj.contains("\nf "));
    let rcad = std::fs::read_to_string(d.join("p.rcad")).unwrap();
    assert!(rcad.contains("S box(0,0,0 100,60,10) - cyl(50,30,-1 8 12) =plate") && rcad.contains("DIM 0,-10 100,-10"));
    assert!(std::fs::read_to_string(d.join("p.dxf")).unwrap().contains("3DFACE"));
    assert!(std::fs::read_to_string(d.join("p.svg")).unwrap().contains("<circle cx=\"50\" cy=\"-30\" r=\"8\""));

    // every view renders, at the asked size
    for v in ["plan", "iso", "four", "auto"] {
        let o = run(&["p.rcad", "-o", "v.png", "--view", v, "--size", "200x150", "-q"], &d.0);
        assert!(o.status.success() && out(&o).is_empty(), "{v}: -q prints nothing on success");
        assert_eq!(png_size(&std::fs::read(d.join("v.png")).unwrap()), (200, 150), "{v}");
    }
}

#[test]
fn solids_only_formats_need_solids() {
    let d = Dir::new("nosolid");
    for f in ["x.stl", "x.obj"] {
        let o = run(&["-e", "R 0,0 10,10", "-o", f], &d.0);
        assert_eq!(o.status.code(), Some(1), "{f}");
        assert!(out(&o).contains("! no visible solids to export"), "{f}: {}", out(&o));
        assert!(!d.join(f).exists());
    }
}

#[test]
fn a_failing_command_writes_nothing() {
    let d = Dir::new("fail");
    let o = run(&["-e", "C 0,0 5; E #nope; C 1,1 1", "-o", "x.rcad", "-o", "x.png"], &d.0);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(out(&o), "+1\n! E #nope: no #nope\n");
    assert!(!d.join("x.rcad").exists() && !d.join("x.png").exists());
    let o = run(&["-q", "-e", "C 0,0 5; FOO"], &d.0);
    assert_eq!((o.status.code(), out(&o).starts_with("! ")), (Some(1), true), "-q keeps errors");
}

#[test]
fn bad_flags_exit_2() {
    let d = Dir::new("flags");
    for args in [&["--view", "side", "-e", "C 0,0 1"][..], &["--size", "100"], &["--size", "ax2"], &["--bogus"], &["-e"], &["-w", "-e", "C 0,0 1"], &["a.rcad", "b.rcad"]] {
        let o = run(args, &d.0);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert!(o.stdout.is_empty() && !o.stderr.is_empty(), "{args:?}");
    }
    let o = run(&[], &d.0);
    assert_eq!(o.status.code(), Some(2), "nothing to do prints the usage");
    assert!(String::from_utf8_lossy(&o.stderr).contains("USAGE"));
}

#[test]
fn write_back_refuses_formats_that_would_lose_the_drawing() {
    // a .dxf cannot hold solids, names or dimensions, and drops what its
    // reader skipped: -w must not quietly destroy them
    let d = Dir::new("lossy");
    assert!(run(&["-e", "R 0,0 100,60 =plate; BOX 0,0 10,10 5", "-o", "w.dxf", "-q"], &d.0).status.success());
    let before = std::fs::read(d.join("w.dxf")).unwrap();
    for f in ["w.dxf", "x.svg", "drawing", "x.stl"] {
        let o = run(&[f, "-e", "BOX 0,0 10,10 5 =blk; N #1 plate", "-w"], &d.0);
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(2), "{f}: {err}");
        assert!(o.stdout.is_empty(), "{f}: nothing ran");
        let rcad = Path::new(f).with_extension("rcad");
        assert!(err.contains("-w writes back only to a .rcad FILE") && err.contains(&format!("use -o {}", rcad.display())), "{f}: {err}");
    }
    assert_eq!(std::fs::read(d.join("w.dxf")).unwrap(), before, "left alone");
    assert!(!d.join("x.svg").exists() && !d.join("drawing").exists() && !d.join("x.stl").exists());
    // the way out the message gives works, and keeps everything
    let o = run(&["w.dxf", "-e", "BOX 0,0 10,10 5 =blk", "-o", "w.rcad", "-q"], &d.0);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(run(&["w.rcad", "-e", "N #blk part", "-w", "-q"], &d.0).status.success());
    assert!(std::fs::read_to_string(d.join("w.rcad")).unwrap().contains("box(0,0,0 10,10,5) =part"));
    assert!(run(&["UP.RCAD", "-e", "C 0,0 1", "-w", "-q"], &d.0).status.success(), "the extension is case-blind");
}

#[test]
fn write_back_scripts_and_piped_stdin() {
    let d = Dir::new("writeback");
    assert!(run(&["plate.rcad", "-e", "BOX 0,0 10,10 2 =plate", "-w", "-q"], &d.0).status.success());
    assert!(run(&["plate.rcad", "-e", "MZ #plate 5", "-w"], &d.0).status.success());
    let s = std::fs::read_to_string(d.join("plate.rcad")).unwrap();
    assert!(s.contains("box(0,0,5 10,10,7) =plate"), "{s}");

    std::fs::write(d.join("s.txt"), "C 0,0 5 =c\n// comment\nAREA #c\n").unwrap();
    let o = run(&["-f", "s.txt"], &d.0);
    assert!(o.status.success() && out(&o).contains("a=78.5398"), "{}", out(&o));

    let mut c = Command::new(BIN).args(["plate.rcad", "-q", "-o", "piped.stl"]).current_dir(&d.0).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    c.stdin.take().unwrap().write_all(b"CYL 5,5 2 20 =pin\nUN #plate #pin\n").unwrap();
    let o = c.wait_with_output().unwrap();
    assert!(o.status.success() && o.stdout.is_empty());
    assert!(d.join("piped.stl").exists(), "piped stdin ran before the outputs");
}

#[test]
fn every_example_runs() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "rcad")).collect();
    files.sort();
    assert!(files.len() >= 5, "{} examples in {}", files.len(), dir.display());
    let d = Dir::new("examples");
    for f in &files {
        let name = f.file_stem().unwrap().to_string_lossy().to_string();
        // a checkout may turn line endings into CRLF: both must give the same drawing
        let lf = std::fs::read_to_string(f).unwrap().replace("\r\n", "\n");
        assert!(lf.contains("//") && lf.contains(" ="), "{name}: a tutorial explains its steps and names its parts");
        std::fs::write(d.join(&format!("{name}.lf.rcad")), &lf).unwrap();
        std::fs::write(d.join(&format!("{name}.crlf.rcad")), lf.replace('\n', "\r\n")).unwrap();

        // as a script: every statement succeeds
        let o = run(&["-f", &format!("{name}.lf.rcad")], &d.0);
        let s = out(&o);
        assert!(o.status.success() && !s.lines().any(|l| l.starts_with('!')), "{name}: {s}");

        // as a drawing: it loads and exports
        let outs = [format!("{name}.out.rcad"), format!("{name}.png"), format!("{name}.dxf"), format!("{name}.svg")];
        let mut args = vec![format!("{name}.lf.rcad"), "-q".into(), "--size".into(), "200x150".into()];
        for p in &outs {
            args.extend(["-o".into(), p.clone()]);
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let o = run(&args, &d.0);
        assert!(o.status.success() && o.stdout.is_empty(), "{name}: {}{}", out(&o), String::from_utf8_lossy(&o.stderr));
        assert_eq!(png_size(&std::fs::read(d.join(&outs[1])).unwrap()), (200, 150), "{name}");
        let o = run(&[&format!("{name}.crlf.rcad"), "-q", "-o", &format!("{name}.crlf.out.rcad")], &d.0);
        assert!(o.status.success(), "{name} with CRLF: {}{}", out(&o), String::from_utf8_lossy(&o.stderr));
        let a = std::fs::read(d.join(&outs[0])).unwrap();
        assert_eq!(a, std::fs::read(d.join(&format!("{name}.crlf.out.rcad"))).unwrap(), "{name}: CRLF changed the drawing");
        if lf.contains("CYL ") || lf.contains("EXT ") || lf.contains("BOX ") {
            let o = run(&[&format!("{name}.lf.rcad"), "-q", "-o", &format!("{name}.stl")], &d.0);
            assert!(o.status.success(), "{name}: {}", out(&o));
        }
    }
}

/// An entity as `LS` lists it: its points (x,y tokens), plain numbers and name.
struct Part {
    pts: Vec<(f64, f64)>,
    nums: Vec<f64>,
    name: String,
}

/// The entities `sel` picks in an example.
fn example_parts(example: &str, sel: &str) -> Vec<Part> {
    let f = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples").join(example);
    let o = Command::new(BIN).arg(&f).args(["-e", &format!("LS {sel}")]).stdin(Stdio::null()).output().unwrap();
    assert!(o.status.success(), "{example}: {}", String::from_utf8_lossy(&o.stderr));
    out(&o)
        .lines()
        .map(|l| {
            let t: Vec<&str> = l.split_whitespace().collect();
            let pts = t.iter().filter_map(|w| w.split_once(',')).map(|(x, y)| (x.parse().unwrap(), y.parse().unwrap())).collect();
            let nums = t[2..].iter().filter_map(|w| w.parse().ok()).collect();
            let name = t.iter().find_map(|w| w.strip_prefix('=')).unwrap_or("").to_string();
            Part { pts, nums, name }
        })
        .collect()
}

#[test]
fn examples_draw_what_their_comments_say() {
    let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1) < 1e-6;
    // sheetmetal: the fold line runs from one relief hole's centre to the other's
    let fold = &example_parts("sheetmetal.rcad", "#fold")[0].pts;
    let reliefs: Vec<(f64, f64)> = example_parts("sheetmetal.rcad", "#relief*").iter().map(|p| p.pts[0]).collect();
    assert!(near(fold[0], reliefs[0]) && near(fold[1], reliefs[1]), "fold {fold:?}, reliefs {reliefs:?}");
    // and "the tab width" measures the tab's end edge, both ends on the outline
    let tab = &example_parts("sheetmetal.rcad", "#tab")[0].pts;
    let blank = &example_parts("sheetmetal.rcad", "#blank")[0].pts;
    assert!(tab.iter().all(|p| blank.iter().any(|q| near(*p, *q))) && tab[0].0 == tab[1].0, "tab {tab:?}");
    let reach = blank.iter().map(|p| p.0).fold(f64::MIN, f64::max);
    assert_eq!(tab[0].0, reach, "the dimension sits on the tab's end");

    // floorplan: each door is an open leaf from the swing's centre to one end
    // of its quarter arc, and the arc's other end lies on the wall the leaf
    // stands square to
    for i in 1..=2 {
        let leaf = &example_parts("floorplan.rcad", &format!("#door.{i}"))[0].pts;
        let arc = &example_parts("floorplan.rcad", &format!("#swing.{i}"))[0];
        let (c, r, a0, a1) = (arc.pts[0], arc.nums[0], arc.nums[1].to_radians(), arc.nums[2].to_radians());
        let at = |a: f64| (c.0 + r * a.cos(), c.1 + r * a.sin());
        assert!(near(leaf[0], c), "door {i}: the leaf starts at the hinge {leaf:?}");
        let (open, shut) = if near(leaf[1], at(a0)) { (at(a0), at(a1)) } else { (at(a1), at(a0)) };
        assert!(near(leaf[1], open), "door {i}: the leaf ends where the swing starts {leaf:?} {:?}", arc.nums);
        let (lx, ly) = (open.0 - c.0, open.1 - c.1);
        let (sx, sy) = (shut.0 - c.0, shut.1 - c.1);
        assert!((lx * sx + ly * sy).abs() < 1e-6, "door {i}: a quarter swing back to the wall");
    }
    // the chairs carry names a reader would guess, never a doubled suffix
    for Part { name, .. } in example_parts("floorplan.rcad", "#chair*") {
        let tail: Vec<&str> = name.split('.').skip(1).collect();
        assert!(tail.iter().filter(|t| t.parse::<u32>().is_ok()).count() <= 1, "{name}");
    }
}

#[test]
fn scripts_read_like_drawings_whatever_the_editor_saved() {
    // Windows editors save scripts with a byte order mark, CRLF line ends,
    // or in Windows-1252: -f, -f -, piped stdin and repl read them as FILE does
    let d = Dir::new("encodings");
    let script = b"\xEF\xBB\xBFC 0,0 5 =c\r\nT 0,0 2 \"90\xB0\"\r\nLS\r\n";
    let utf8 = "\u{FEFF}C 0,0 5 =c\r\nT 0,0 2 \"90°\"\r\nLS\r\n";
    let want = "#1 C 0,0 5 =c\n#2 T 0,0 2 \"90°\"\n";
    for (name, bytes) in [("cp1252.txt", &script[..]), ("bom.txt", utf8.as_bytes())] {
        std::fs::write(d.join(name), bytes).unwrap();
        let o = run(&["-f", name], &d.0);
        assert!(o.status.success() && out(&o).ends_with(want), "-f {name}: {}{}", out(&o), String::from_utf8_lossy(&o.stderr));
        for args in [&["-f", "-"][..], &[], &["repl"]] {
            let mut c = Command::new(BIN).args(args).current_dir(&d.0).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
            c.stdin.take().unwrap().write_all(bytes).unwrap();
            let o = c.wait_with_output().unwrap();
            assert!(o.status.success() && out(&o).ends_with(want), "{args:?} < {name}: {}{}", out(&o), String::from_utf8_lossy(&o.stderr));
        }
    }
}

#[cfg(unix)]
#[test]
fn repl_reports_input_it_cannot_read() {
    // a folder as standard input opens but can't be read: an error, not a
    // quiet end of the session that looks like success
    let d = Dir::new("repl-unreadable");
    let o = Command::new(BIN).arg("repl").current_dir(&d.0).stdin(std::fs::File::open(&d.0).unwrap()).output().unwrap();
    let e = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success() && e.contains("standard input"), "{:?} {e}", o.status);
}
