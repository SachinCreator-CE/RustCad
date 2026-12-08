//! File load/save. The native .rcad format is simply a command script.

use crate::doc::Doc;
use crate::{cmd, dxf, fmt, svg};
use std::path::Path;

pub fn ext(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// The formats `save` writes, by extension.
pub const FORMATS: [&str; 6] = ["rcad", "dxf", "svg", "png", "stl", "obj"];

/// The lower-case extension of a path `save` can write, or why not:
/// "can't write .step: use .rcad .dxf .svg .png .stl .obj".
pub fn format_of(path: &Path) -> Result<String, String> {
    let e = ext(path);
    if FORMATS.contains(&e.as_str()) {
        return Ok(e);
    }
    let what = if e.is_empty() { "a file without extension".to_string() } else { format!(".{e}") };
    Err(format!("can't write {what}: use .rcad .dxf .svg .png .stl .obj"))
}

/// Whether `path` names an existing file, as the OS resolves it. Only "not
/// found" (a dangling symlink included) is `false`; any other failure, such
/// as too many levels of symbolic links or a folder that may not be read,
/// is an error, so a file that exists but can't be read is never taken for
/// a new, empty drawing (whose first save would replace it).
pub fn present(path: &Path) -> Result<bool, String> {
    match std::fs::metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Load a .rcad or .dxf file. Returns the document and an import report.
/// Every error starts with the file's name: "a.rcad: line 7: usage: R p1 p2".
pub fn load(path: &Path) -> Result<(Doc, String), String> {
    load_unnamed(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// `load` with errors that leave the file's name out, for replies that
/// already show it (such as the statement echo of OPEN and IMPORT).
pub fn load_unnamed(path: &Path) -> Result<(Doc, String), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = decode(&bytes);
    let (mut doc, rep) = match ext(path).as_str() {
        "dxf" => dxf::read(&text)?,
        _ => (from_rcad(&text)?, String::new()),
    };
    doc.path = Some(path.to_path_buf());
    doc.saved_rev = doc.rev;
    Ok((doc, rep))
}

/// Meshes of the visible solids, each with its name (or #id).
pub fn solid_meshes(doc: &Doc) -> Vec<(String, crate::solid::Mesh)> {
    doc.ents()
        .filter(|e| doc.visible(e))
        .filter_map(|e| match &e.shape {
            crate::geom::Shape::Solid(s) => Some((e.name.clone().unwrap_or_else(|| format!("s{}", e.id)), s.mesh())),
            _ => None,
        })
        .collect()
}

/// Save by extension: .rcad, .dxf, .svg, .png (with the `png` feature), and
/// the solids alone as .stl or .obj. Any other extension, or none, is
/// refused (it would get a file whose contents don't match its name).
pub fn save(doc: &Doc, path: &Path) -> Result<String, String> {
    let fmt = format_of(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let bytes: Vec<u8> = match fmt.as_str() {
        "stl" | "obj" => {
            let parts = solid_meshes(doc);
            if parts.is_empty() {
                return Err("no visible solids to export".into());
            }
            if fmt == "stl" {
                crate::solid::to_stl(&parts.into_iter().map(|p| p.1).collect::<Vec<_>>())
            } else {
                crate::solid::to_obj(&parts).into_bytes()
            }
        }
        "dxf" => dxf::write(doc).into_bytes(),
        "svg" => svg::to_svg(doc).into_bytes(),
        #[cfg(feature = "png")]
        "png" => crate::png::to_png(doc, 1600, 1200)?,
        #[cfg(not(feature = "png"))]
        "png" => return Err("PNG export not built in".into()),
        _ => to_rcad(doc).into_bytes(), // "rcad", the only one left
    };
    write_atomic(path, &bytes)?;
    Ok(format!("saved {}", path.display()))
}

/// UTF-8 when valid (BOM dropped), else Windows-1252, which older DXF
/// files use for °, ±, é and friends.
pub fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    const HI: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž', '\u{8F}', //
        '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}', 'ž', 'Ÿ',
    ];
    bytes.iter().map(|&b| if (0x80..0xA0).contains(&b) { HI[(b - 0x80) as usize] } else { b as char }).collect()
}

/// Write to a temp file next to the target, then rename it over the target,
/// so a crash or full disk mid-save leaves the old file intact.
///
/// - A symlink is followed: the file it points to gets the new bytes and the
///   link stays a link. (A hard link is split off, as with any rename save.)
/// - An existing target keeps its permission bits (and, on unix, its group
///   when allowed); a target this user may not write is refused, not replaced.
/// - The temp file has an unpredictable name and is created exclusively, so
///   a file or symlink planted under that name is never written through.
/// - A path the OS can't resolve (too many levels of symbolic links, a
///   folder that may not be searched) is refused, so a save never replaces
///   a file that loading the same path could not read.
///
/// Errors name `path` once and say what failed.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    // what the OS (and so `load`) makes of the path; "not found" includes a
    // dangling link, which names the file to create
    match std::fs::metadata(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{}; not saved", err(e))),
        _ => {}
    }
    let target = follow_links(path).map_err(|e| format!("{}; not saved", err(e)))?;
    let old = match std::fs::metadata(&target) {
        Ok(m) if m.is_dir() => return Err(format!("{}: is a directory", path.display())),
        Ok(m) if !m.is_file() => return Err(format!("{}: not a regular file", path.display())),
        Ok(m) => {
            // rename only needs the directory, so check the file itself
            let probe = || std::fs::OpenOptions::new().write(true).open(&target).map(drop);
            let denied = match may_write(probe, held, &RENAME_WAITS_MS) {
                Ok(w) => !w,
                Err(e) if held(&e) => return Err(format!("{}: in use by another program; not saved", path.display())),
                Err(e) => return Err(err(e)),
            };
            if denied || m.permissions().readonly() {
                return Err(format!("{}: file is read-only; not saved", path.display()));
            }
            Some(m)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(err(e)),
    };
    // the folder the temp file and the rename need (the real file's, when
    // `path` is a link)
    let dir = target.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let (tmp, mut f) = create_temp(&target, old.is_some()).map_err(|e| {
        let why = match e.kind() {
            std::io::ErrorKind::PermissionDenied => format!("folder {} is not writable", dir.display()),
            std::io::ErrorKind::NotFound => format!("folder {} does not exist", dir.display()),
            _ => format!("can't create a temp file in {} ({e})", dir.display()),
        };
        format!("{}: {why}; not saved", path.display())
    })?;
    let res: Result<(), (&str, std::io::Error)> = (|| {
        let step = |what: &'static str| move |e: std::io::Error| (what, e);
        f.write_all(bytes).map_err(step("writing failed"))?;
        if let Some(m) = &old {
            keep_mode(&f, m).map_err(step("can't keep the file's permissions"))?;
        }
        f.sync_all().map_err(step("writing failed"))?;
        drop(f);
        retry_busy(|| std::fs::rename(&tmp, &target), busy, &RENAME_WAITS_MS).map_err(step("can't replace the file"))?;
        sync_dir(&target);
        Ok(())
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    let unchanged = if old.is_some() { " (the old file is unchanged)" } else { "" };
    res.map_err(|(what, e)| format!("{}: {what}: {e}; not saved{unchanged}", path.display()))
}

/// Pauses between tries of a rename that finds the target busy: about a
/// second in all.
const RENAME_WAITS_MS: [u64; 8] = [10, 20, 40, 80, 120, 160, 250, 320];

/// Run `op`, and again after each pause in `waits_ms` while it fails with an
/// error `busy` accepts; the last try's result is returned as it is.
fn retry_busy(mut op: impl FnMut() -> std::io::Result<()>, busy: impl Fn(&std::io::Error) -> bool, waits_ms: &[u64]) -> std::io::Result<()> {
    for &ms in waits_ms {
        match op() {
            Err(e) if busy(&e) => std::thread::sleep(std::time::Duration::from_millis(ms)),
            r => return r,
        }
    }
    op()
}

/// A file another program holds open on Windows: access denied (5), a
/// sharing violation (32) or a lock violation (33). A viewer, a virus
/// scanner or a search indexer that opened the target without sharing
/// delete access blocks replacing it until it lets go. Never true
/// elsewhere, where a rename replaces an open file.
fn busy(e: &std::io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

/// Whether this user may write an existing file, by trying `open` (opening
/// it for writing): `false` when that is denied. While another program holds
/// the file (`held`), it is tried again after each pause in `waits_ms`; still
/// held after the last one, the error is returned, so a save never goes on
/// to the rename (which needs only the folder's rights) with the question
/// undecided.
fn may_write(open: impl FnMut() -> std::io::Result<()>, held: impl Fn(&std::io::Error) -> bool, waits_ms: &[u64]) -> std::io::Result<bool> {
    match retry_busy(open, &held, waits_ms) {
        Ok(()) => Ok(true),
        Err(e) if !held(&e) && e.kind() == std::io::ErrorKind::PermissionDenied => Ok(false),
        Err(e) => Err(e),
    }
}

/// A file another program holds open on Windows without sharing the access
/// asked for: a sharing violation (32) or a lock violation (33). Unlike
/// `busy`, access denied (5) is left out: opening a file says by it that
/// this user may not write it. Never true elsewhere.
fn held(e: &std::io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33))
}

/// The path a write to `path` lands in: symlinks in the last component are
/// followed (a dangling one names the file to create). Directory components
/// need no resolving, since the temp file and the rename share them. Never
/// returns a path that is still a link, so the rename can't replace one.
/// (`write_atomic` checks first that the OS resolves `path`, which bounds
/// the chain by the OS's own limit, at most 40.)
fn follow_links(path: &Path) -> std::io::Result<std::path::PathBuf> {
    let mut p = path.to_path_buf();
    for _ in 0..64 {
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_symlink() => {
                let to = std::fs::read_link(&p)?;
                p = p.parent().map(|d| d.join(&to)).unwrap_or(to);
            }
            _ => return Ok(p),
        }
    }
    Err(std::io::Error::other("too many levels of symbolic links"))
}

/// The most bytes of the target's name copied into a temp name, so that
/// `.<name>.<pid>.<16 hex>.tmp` (at most 33 bytes more) fits in the usual
/// 255-byte limit on a file name. The temp name only has to be unique.
const TEMP_NAME_PART: usize = 200;

/// A new, empty temp file beside `target`, named `.<name>.<pid>.<random>.tmp`
/// (a long name cut short) and opened with O_EXCL. An existing target's data
/// is never exposed under wider bits than the target's own (they are set
/// before the rename).
fn create_temp(target: &Path, existing: bool) -> std::io::Result<(std::path::PathBuf, std::fs::File)> {
    let mut name = target.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "out".into());
    if name.len() > TEMP_NAME_PART {
        let mut k = TEMP_NAME_PART;
        while !name.is_char_boundary(k) {
            k -= 1;
        }
        name.truncate(k);
    }
    let mut last = None;
    for _ in 0..16 {
        let tmp = target.with_file_name(format!(".{name}.{}.{:016x}.tmp", std::process::id(), nonce()));
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, if existing { 0o600 } else { 0o666 });
        #[cfg(not(unix))]
        let _ = existing;
        match o.open(&tmp) {
            Ok(f) => return Ok((tmp, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::ErrorKind::AlreadyExists.into()))
}

/// 64 unpredictable bits: std's per-process random hash keys over the time
/// and a counter, so no extra dependency is needed.
fn nonce() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(N.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    h.finish()
}

/// Give the temp file the replaced file's permission bits (setuid and
/// friends dropped, as a write would) and, where allowed, its group.
fn keep_mode(f: &std::fs::File, m: &std::fs::Metadata) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let _ = std::os::unix::fs::fchown(f, None, Some(m.gid()));
        f.set_permissions(std::fs::Permissions::from_mode(m.mode() & 0o777))
    }
    #[cfg(not(unix))]
    f.set_permissions(m.permissions())
}

/// Make the rename itself durable (best effort; unix only).
fn sync_dir(target: &Path) {
    #[cfg(unix)]
    {
        let dir = target.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = target;
}

pub fn to_rcad(doc: &Doc) -> String {
    let mut s = String::from("// rcad 1\n");
    for l in &doc.layers {
        s.push_str(&format!("LA {} {}\n", fmt::name(&l.name), l.color));
    }
    for l in &doc.layers {
        if !l.on {
            s.push_str(&format!("LAOFF {}\n", fmt::name(&l.name)));
        }
    }
    // the layer lines above leave the last layer current
    let mut cur = doc.layers.len().saturating_sub(1);
    let mut col = 0u8;
    for e in doc.ents() {
        if e.layer != cur {
            cur = e.layer;
            s.push_str(&format!("LA {}\n", fmt::name(&doc.layers[cur].name)));
        }
        if e.color != col {
            col = e.color;
            s.push_str(&format!("CO {col}\n"));
        }
        s.push_str(&fmt::shape(&e.shape, fmt::EXACT)); // lossless: save+load changes nothing
        if let Some(n) = &e.name {
            s.push_str(" =");
            s.push_str(n);
        }
        s.push('\n');
    }
    if doc.cur != cur {
        s.push_str(&format!("LA {}\n", fmt::name(&doc.layers[doc.cur].name)));
    }
    if doc.color != col {
        s.push_str(&format!("CO {}\n", doc.color));
    }
    s
}

/// Run a .rcad script into a new document. On failure the error names the
/// line and the kind of problem, but never repeats the file's text: OPEN and
/// IMPORT accept any path, and a load error must not become a way to read
/// files that are not drawings (`load` adds the file's name, callers "! ").
pub fn from_rcad(src: &str) -> Result<Doc, String> {
    let mut d = Doc::new();
    for (line, stmt) in numbered_statements(src) {
        let s = stmt.trim();
        if s.is_empty() {
            continue;
        }
        let out = cmd::run_with(&mut d, s, false);
        if !out.ok {
            let last = out.text.lines().last().unwrap_or("");
            return Err(load_error(line, s, command_error(last, s)));
        }
    }
    d.clear_history();
    d.last_new.clear();
    Ok(d)
}

/// `cmd::split_statements`, each with the 1-based line it starts on. A
/// statement is the source text between separators (`;`, a newline, or a
/// `//` comment through its newline), so walking the source alongside the
/// split recovers the positions.
fn numbered_statements(src: &str) -> Vec<(usize, String)> {
    let (mut rest, mut line) = (src, 1);
    let mut out = Vec::new();
    for s in cmd::split_statements(src) {
        let at = line;
        match rest.strip_prefix(s.as_str()) {
            Some(r) => rest = r,
            None => {
                debug_assert!(false, "statement is not a slice of the source");
                rest = "";
            }
        }
        line += s.matches('\n').count();
        if let Some(r) = rest.strip_prefix("//") {
            rest = r.find('\n').map_or("", |i| &r[i + 1..]);
            line += 1;
        } else if let Some(r) = rest.strip_prefix('\n') {
            rest = r;
            line += 1;
        } else if let Some(r) = rest.strip_prefix(';') {
            rest = r;
        }
        out.push((at, s));
    }
    out
}

/// The error part of a failed statement's reply, `! <stmt>: <error>`. A long
/// statement is quoted back cut short and ending in "...", so the echo is
/// matched as the longest prefix it shares with the statement.
fn command_error<'a>(reply: &'a str, stmt: &str) -> &'a str {
    let Some(r) = reply.strip_prefix("! ") else { return "" };
    if let Some(e) = r.strip_prefix(stmt).and_then(|r| r.strip_prefix(": ")) {
        return e;
    }
    let k: usize = r.chars().zip(stmt.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    r[k..].strip_prefix("...: ").unwrap_or("")
}

/// "line N: <hint>", where the hint is the command's error with everything
/// that came from the statement taken out: quoted parts, and any word that
/// occurs in the statement itself.
fn load_error(line: usize, stmt: &str, e: &str) -> String {
    if e.is_empty() || e.starts_with("unknown command") {
        return format!("line {line}: not a RustCAD command (is this a .rcad file?)");
    }
    let mut unquoted = String::new();
    let mut quoted = false;
    let cs: Vec<char> = e.chars().collect();
    for (i, &c) in cs.iter().enumerate() {
        // a quote mark, not the apostrophe in "can't"
        let inside_word = !quoted && i > 0 && cs[i - 1].is_alphabetic() && cs.get(i + 1).is_some_and(|n| n.is_alphabetic());
        if c == '\'' && !inside_word {
            quoted = !quoted;
        } else if !quoted {
            unquoted.push(c);
        }
    }
    let low = stmt.to_lowercase();
    let words: Vec<&str> = unquoted
        .split_whitespace()
        .filter(|w| w.chars().all(|c| c.is_ascii_graphic()))
        .filter(|w| {
            let core = w.trim_matches(|c: char| !c.is_ascii_alphanumeric());
            core.len() < 3 || !low.contains(&core.to_lowercase())
        })
        .collect();
    let mut hint = words.join(" ");
    if hint.len() > 80 {
        hint.truncate(77);
        hint.push_str("...");
    }
    if hint.trim_matches(|c: char| !c.is_ascii_alphanumeric()).is_empty() {
        hint = "invalid statement".into();
    }
    format!("line {line}: {hint}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rcad_roundtrip() {
        let mut d = Doc::new();
        cmd::run(&mut d, "LA \"my walls\" 3; R 0,0 10,10; LA 0; A 0,0 5 0 90; T 1,1 2.5 \"Hi \\\"there\\\"\" 45; LAOFF \"my walls\"");
        let s = to_rcad(&d);
        let d2 = from_rcad(&s).unwrap();
        assert_eq!(to_rcad(&d2), s);
        assert_eq!(d2.len(), 3);
    }

    #[test]
    fn decodes_cp1252_and_writes_atomically() {
        assert_eq!(decode(b"90\xB0 \xB110 caf\xE9 \x80"), "90° ±10 café €");
        assert_eq!(decode("\u{FEFF}ok é".as_bytes()), "ok é");
        let p = std::env::temp_dir().join(format!("rustcad-io-test-{}.rcad", std::process::id()));
        write_atomic(&p, b"first").unwrap();
        write_atomic(&p, b"second").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"second");
        let dir = p.parent().unwrap();
        let prefix = format!(".{}.", p.file_name().unwrap().to_string_lossy());
        let stray = std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()).any(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.starts_with(&prefix) && n.ends_with(".tmp")
        });
        assert!(!stray, "temp file left behind");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn busy_renames_are_retried_a_bounded_number_of_times() {
        let busy_err = || std::io::Error::from_raw_os_error(32);
        let is_busy = |e: &std::io::Error| e.raw_os_error() == Some(32);
        let mut calls = 0;
        let r = retry_busy(
            || {
                calls += 1;
                if calls < 3 {
                    Err(busy_err())
                } else {
                    Ok(())
                }
            },
            is_busy,
            &[0, 0, 0, 0],
        );
        assert!(r.is_ok() && calls == 3, "succeeds once the holder lets go");
        let mut calls = 0;
        let r = retry_busy(
            || {
                calls += 1;
                Err(busy_err())
            },
            is_busy,
            &[0, 0, 0],
        );
        assert!(r.is_err_and(|e| e.raw_os_error() == Some(32)) && calls == 4, "gives up after the last pause");
        let mut calls = 0;
        let r = retry_busy(
            || {
                calls += 1;
                Err(std::io::ErrorKind::NotFound.into())
            },
            is_busy,
            &[0, 0, 0],
        );
        assert!(r.is_err() && calls == 1, "other errors are not retried");
        assert_eq!(RENAME_WAITS_MS.iter().sum::<u64>(), 1000);
        assert_eq!(busy(&busy_err()), cfg!(windows));
    }

    #[test]
    fn a_held_file_gets_its_write_check_once_it_is_let_go() {
        let held_err = || std::io::Error::from_raw_os_error(32);
        let is_held = |e: &std::io::Error| e.raw_os_error() == Some(32);
        let denied = || std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        // held, then denied: the answer is the denial, not "may write"
        let mut calls = 0;
        let r = may_write(
            || {
                calls += 1;
                if calls < 3 {
                    Err(held_err())
                } else {
                    Err(denied())
                }
            },
            is_held,
            &[0, 0, 0, 0],
        );
        assert!(matches!(r, Ok(false)) && calls == 3, "{r:?}");
        // held, then opened: may write
        let mut calls = 0;
        let r = may_write(
            || {
                calls += 1;
                if calls < 2 {
                    Err(held_err())
                } else {
                    Ok(())
                }
            },
            is_held,
            &[0, 0, 0, 0],
        );
        assert!(matches!(r, Ok(true)) && calls == 2, "{r:?}");
        // held to the end: undecided, an error, never "may write"
        let mut calls = 0;
        let r = may_write(
            || {
                calls += 1;
                Err(held_err())
            },
            is_held,
            &[0, 0, 0],
        );
        assert!(r.is_err_and(|e| is_held(&e)) && calls == 4);
        assert!(matches!(may_write(|| Err(denied()), is_held, &[0]), Ok(false)));
        assert!(!held(&std::io::Error::from_raw_os_error(5)), "access denied is an answer, not a holder");
        assert_eq!(held(&held_err()), cfg!(windows));
    }

    #[cfg(windows)]
    #[test]
    fn a_held_file_this_user_may_not_write_is_not_replaced() {
        use std::os::windows::fs::OpenOptionsExt;
        let p = std::env::temp_dir().join(format!("rustcad-io-held-denied-{}.rcad", std::process::id()));
        let _ = std::fs::remove_file(&p);
        std::fs::write(&p, b"old").unwrap();
        // the file's ACL denies writing it (no read-only attribute); the
        // folder still lets this user create and delete
        let icacls = |args: &[&str]| std::process::Command::new("icacls").arg(&p).args(args).output().unwrap();
        let o = icacls(&["/deny", "*S-1-1-0:(W)"]);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
        // and a viewer holds it open, sharing reads only
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&p).unwrap();
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            drop(held);
        });
        let r = write_atomic(&p, b"new");
        t.join().unwrap();
        let after = std::fs::read(&p).unwrap();
        icacls(&["/reset"]);
        let _ = std::fs::remove_file(&p);
        assert!(r.is_err(), "saved over a file this user may not write");
        assert_eq!(after, b"old");
    }

    #[cfg(windows)]
    #[test]
    fn saves_over_a_file_another_program_holds_for_a_moment() {
        use std::os::windows::fs::OpenOptionsExt;
        let p = std::env::temp_dir().join(format!("rustcad-io-held-{}.rcad", std::process::id()));
        std::fs::write(&p, b"old").unwrap();
        // reading shared, writing and deleting not, as some viewers and scanners open files
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&p).unwrap();
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            drop(held);
        });
        let r = write_atomic(&p, b"new");
        t.join().unwrap();
        r.unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"new");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn temp_names_are_unpredictable() {
        let a: std::collections::HashSet<u64> = (0..1000).map(|_| nonce()).collect();
        assert_eq!(a.len(), 1000);
        let dir = std::env::temp_dir().join(format!("rustcad-io-tmpname-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let t = dir.join("d.rcad");
        let (p1, _f1) = create_temp(&t, false).unwrap();
        let (p2, _f2) = create_temp(&t, false).unwrap();
        assert_ne!(p1, p2);
        let n = p1.file_name().unwrap().to_string_lossy().to_string();
        assert!(n.starts_with(&format!(".d.rcad.{}.", std::process::id())) && n.ends_with(".tmp"), "{n}");
        // a name at the 255-byte limit still gets a temp name within it,
        // cut on a character boundary
        let long = dir.join(format!("{}.rcad", "é".repeat(125)));
        let (p3, _f3) = create_temp(&long, false).unwrap();
        let n = p3.file_name().unwrap().to_string_lossy().to_string();
        assert!(n.len() <= 255 && n.starts_with(".éé") && n.ends_with(".tmp"), "{} {n}", n.len());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn statements_know_their_lines() {
        let src = "// head\nC 0,0 1; L 0,0 1,1 // tail\n\nT 0,0 1 \"two\nlines\"\nR 0,0 1,1\r\nX";
        let got: Vec<(usize, String)> = numbered_statements(src).into_iter().filter(|(_, s)| !s.trim().is_empty()).map(|(l, s)| (l, s.trim().to_string())).collect();
        let want = [(2, "C 0,0 1"), (2, "L 0,0 1,1"), (4, "T 0,0 1 \"two\nlines\""), (6, "R 0,0 1,1"), (7, "X")];
        assert_eq!(got, want.iter().map(|&(l, s)| (l, s.to_string())).collect::<Vec<_>>());
    }

    #[test]
    fn load_errors_keep_file_text_out() {
        assert_eq!(load_error(3, "PASSWORD=hunter22", "unknown command 'PASSWORD=HUNTER22' (HELP lists all)"), "line 3: not a RustCAD command (is this a .rcad file?)");
        assert_eq!(load_error(1, "C 0,0 secret", "bad number 'secret'"), "line 1: bad number");
        assert_eq!(load_error(2, "SEL tok3n", "tok3n selects nothing"), "line 2: selects nothing");
        assert_eq!(load_error(4, "TRIM #1", "text can't be trimmed"), "line 4: text can't be trimmed");
        assert_eq!(load_error(5, "R 0,0", "usage: R p1 p2"), "line 5: usage: R p1 p2");
        assert_eq!(load_error(6, "abc", "abc"), "line 6: invalid statement");
        assert_eq!(command_error("! R 0,0: usage: R p1 p2", "R 0,0"), "usage: R p1 p2");
        let long = format!("PL {} q", "1,1 ".repeat(60));
        let echo = format!("! {}...: bad point 'q'", &long[..200]);
        assert_eq!(command_error(&echo, &long), "bad point 'q'");
        assert_eq!(command_error("+1", "C 0,0 1"), "");
    }
}
