//! Saving and loading files safely: links, permissions, temp files, and
//! load errors that do not repeat the file's contents.

use rustcad_core::{cmd, io, Doc};
use std::path::{Path, PathBuf};

fn out_dir(tag: &str) -> PathBuf {
    let base = std::env::var_os("RUSTCAD_TEST_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let d = base.join(format!("rustcad-io-safety-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn doc(src: &str) -> Doc {
    let mut d = Doc::new();
    let o = cmd::run(&mut d, src);
    assert!(o.ok, "{}", o.text);
    d
}

/// The error of a load that must fail (Doc has no Debug for unwrap_err).
fn fails<T>(r: Result<T, String>) -> String {
    match r {
        Err(e) => e,
        Ok(_) => panic!("expected the load to fail"),
    }
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap()
}

/// Names in `dir` that look like a leftover temp file.
fn strays(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.starts_with('.') && n.ends_with(".tmp")).collect()
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn mode(p: &Path) -> u32 {
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    fn is_link(p: &Path) -> bool {
        std::fs::symlink_metadata(p).unwrap().file_type().is_symlink()
    }

    #[test]
    fn saving_through_a_symlink_updates_the_real_file() {
        let d = out_dir("symlink");
        std::fs::create_dir_all(d.join("real")).unwrap();
        let real = d.join("real/d.rcad");
        std::fs::write(&real, "// rcad 1\nC 0,0 5 =c\n").unwrap();
        let link = d.join("link.rcad");
        symlink("real/d.rcad", &link).unwrap(); // relative, as `ln -s` makes them
        let chain = d.join("chain.rcad");
        symlink(&link, &chain).unwrap();

        let (mut dd, _) = io::load(&link).unwrap();
        cmd::run(&mut dd, "C 9,9 1 =d");
        io::save(&dd, &link).unwrap();
        assert!(is_link(&link), "the link was replaced by a regular file");
        assert!(read(&real).contains("=d"), "the real file did not get the save: {}", read(&real));
        assert_eq!(read(&link), read(&real));

        io::write_atomic(&chain, b"// rcad 1\n").unwrap();
        assert!(is_link(&chain) && is_link(&link));
        assert_eq!(read(&real), "// rcad 1\n");
        assert!(strays(&d).is_empty() && strays(&d.join("real")).is_empty());

        // a dangling link names the file to create
        let dang = d.join("dangling.rcad");
        symlink("real/new.rcad", &dang).unwrap();
        io::write_atomic(&dang, b"x").unwrap();
        assert!(is_link(&dang));
        assert_eq!(read(&d.join("real/new.rcad")), "x");
    }

    #[test]
    fn saving_keeps_permissions_and_refuses_read_only_files() {
        let d = out_dir("perm");
        let private = d.join("priv.rcad");
        std::fs::write(&private, "// rcad 1\n").unwrap();
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o600)).unwrap();
        io::save(&doc("C 0,0 1"), &private).unwrap();
        assert_eq!(mode(&private), 0o600, "a private drawing was widened");
        assert!(read(&private).contains("C 0,0 1"));

        let shared = d.join("shared.rcad");
        std::fs::write(&shared, "").unwrap();
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o664)).unwrap();
        io::write_atomic(&shared, b"y").unwrap();
        assert_eq!(mode(&shared), 0o664);

        let ro = d.join("ro.rcad");
        std::fs::write(&ro, "// rcad 1\nC 0,0 5\n").unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o444)).unwrap();
        let e = io::save(&doc("C 1,1 1"), &ro).unwrap_err();
        assert!(e.contains("read-only") && e.contains("ro.rcad"), "{e}");
        assert_eq!(read(&ro), "// rcad 1\nC 0,0 5\n", "a read-only file was overwritten");
        assert_eq!(mode(&ro), 0o444);
        // the same through a link to it
        let rl = d.join("ro-link.rcad");
        symlink("ro.rcad", &rl).unwrap();
        assert!(io::write_atomic(&rl, b"z").unwrap_err().contains("read-only"));
        assert!(is_link(&rl));
        assert!(strays(&d).is_empty(), "{:?}", strays(&d));

        // brand-new files still get the usual default (not the 0600 temp mode)
        let fresh = d.join("fresh.rcad");
        io::write_atomic(&fresh, b"n").unwrap();
        assert_ne!(mode(&fresh), 0o600);
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    #[test]
    fn a_planted_temp_symlink_is_never_written_through() {
        let d = out_dir("planted");
        let victim = d.join("victim.txt");
        std::fs::write(&victim, "precious data").unwrap();
        let target = d.join("d.rcad");
        std::fs::write(&target, "// rcad 1\n").unwrap();
        // the temp name the old code used, and a few guesses around it
        let pid = std::process::id();
        let planted = [format!(".d.rcad.{pid}.tmp"), format!(".d.rcad.{pid}.0000000000000000.tmp")];
        for n in &planted {
            symlink(&victim, d.join(n)).unwrap();
        }
        for i in 0..20 {
            io::save(&doc(&format!("C {i},0 1")), &target).unwrap();
        }
        assert_eq!(read(&victim), "precious data", "the save wrote through a planted symlink");
        assert!(!is_link(&target), "the served path became a symlink");
        assert!(read(&target).contains("C 19,0 1"));
        for n in &planted {
            assert!(is_link(&d.join(n)), "a planted link was moved or replaced: {n}");
        }
        let left: Vec<String> = strays(&d).into_iter().filter(|n| !planted.contains(n)).collect();
        assert!(left.is_empty(), "{left:?}");
    }
}

#[test]
fn a_directory_target_is_refused_cleanly() {
    let d = out_dir("dir");
    std::fs::create_dir_all(d.join("sub.rcad")).unwrap();
    let e = io::write_atomic(&d.join("sub.rcad"), b"x").unwrap_err();
    assert!(e.contains("directory"), "{e}");
    assert!(strays(&d).is_empty());
}

#[test]
fn loading_a_non_drawing_does_not_echo_its_contents() {
    let d = out_dir("secret");
    let f = d.join("fake_secret.env");
    std::fs::write(&f, "C 0,0 1\nsecret_token=abc123XYZ\n").unwrap();
    let e = fails(io::load(&f));
    assert!(e.contains("line 2"), "{e}");
    let low = e.to_lowercase();
    assert!(!low.contains("abc123") && !low.contains("secret") && !low.contains("token"), "file text leaked: {e}");

    // through the command language too (OPEN and IMPORT, as MCP eval runs them)
    let mut dd = Doc::new();
    for c in ["IMPORT", "OPEN"] {
        let o = cmd::run_with(&mut dd, &format!("{c} {}", f.display()), true);
        assert!(!o.ok);
        let low = o.text.to_lowercase();
        assert!(low.contains("line 2") && !low.contains("abc123"), "{c}: {}", o.text);
    }

    // a line that starts like a command but carries text in its arguments
    let e = fails(io::from_rcad("// rcad 1\n\nR 0,0 hunter2pass\n"));
    assert!(e.starts_with("line 3: ") && !e.to_lowercase().contains("hunter2pass"), "{e}");
    let e = fails(io::from_rcad("C 0,0 1 =bad-name!sekrit\n"));
    assert!(e.starts_with("line 1: ") && !e.contains("sekrit"), "{e}");
}

#[test]
fn load_errors_still_point_at_the_problem() {
    // the line number counts comments, blank lines, ';' and multi-line text
    let e = fails(io::from_rcad("// rcad 1\nC 0,0 1; L 0,0 1,1\n\nT 0,0 1 \"a\nb\"\nR 0,0\n"));
    assert!(e.starts_with("line 6: usage: R"), "{e}");
    let e = fails(io::from_rcad("C 0,0 1\nnot a drawing\n"));
    assert_eq!(e, "line 2: not a RustCAD command (is this a .rcad file?)");
    // a long statement (quoted back cut short) still gets its real error
    let pts: Vec<String> = (0..80).map(|i| format!("{i},{i}")).collect();
    let e = fails(io::from_rcad(&format!("// rcad 1\nPL {} bogus\n", pts.join(" "))));
    assert_eq!(e, "line 2: bad point (use x,y @dx,dy r<a)");
    // nothing is applied from a file that fails to load, and good files still load
    assert_eq!(io::from_rcad("C 0,0 1\nC 1,1 1 =c\nCO 3\n").unwrap().len(), 2);
}
