//! File load/save. The native .rcad format is simply a command script.

use crate::doc::Doc;
use crate::{cmd, dxf, fmt, svg};
use std::path::Path;

pub fn ext(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// Load a .rcad or .dxf file. Returns the document and an import report.
pub fn load(path: &Path) -> Result<(Doc, String), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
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

/// Save by extension: .rcad (default), .dxf, .svg, .png (with the `png`
/// feature), and the solids alone as .stl or .obj.
pub fn save(doc: &Doc, path: &Path) -> Result<String, String> {
    let bytes: Vec<u8> = match ext(path).as_str() {
        "stl" | "obj" => {
            let parts = solid_meshes(doc);
            if parts.is_empty() {
                return Err("no visible solids to export".into());
            }
            if ext(path) == "stl" {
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
        _ => to_rcad(doc).into_bytes(),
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
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let target = follow_links(path);
    let old = match std::fs::metadata(&target) {
        Ok(m) if m.is_dir() => return Err(format!("{}: is a directory", path.display())),
        Ok(m) if !m.is_file() => return Err(format!("{}: not a regular file", path.display())),
        Ok(m) => {
            // rename only needs the directory, so check the file itself
            let denied = match std::fs::OpenOptions::new().write(true).open(&target) {
                Ok(_) => false,
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => true,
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
    let (tmp, mut f) = create_temp(&target, old.is_some()).map_err(err)?;
    let res = (|| {
        f.write_all(bytes)?;
        if let Some(m) = &old {
            keep_mode(&f, m)?;
        }
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, &target)?;
        sync_dir(&target);
        Ok(())
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res.map_err(err)
}

/// The path a write to `path` lands in: symlinks in the last component are
/// followed (a dangling one names the file to create). Directory components
/// need no resolving, since the temp file and the rename share them.
fn follow_links(path: &Path) -> std::path::PathBuf {
    let mut p = path.to_path_buf();
    for _ in 0..40 {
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

/// A new, empty temp file beside `target`, named `.<name>.<pid>.<random>.tmp`
/// and opened with O_EXCL. An existing target's data is never exposed under
/// wider bits than the target's own (they are set before the rename).
fn create_temp(target: &Path, existing: bool) -> std::io::Result<(std::path::PathBuf, std::fs::File)> {
    let name = target.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "out".into());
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
/// files that are not drawings (callers add their own "! " and file name).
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
