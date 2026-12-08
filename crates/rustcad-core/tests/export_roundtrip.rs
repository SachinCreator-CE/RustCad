use rustcad_core::{cmd, dxf, fmt, io, solid::{v3, V3}, svg, Doc, Shape};
use std::collections::BTreeMap;

fn drawing() -> Doc {
    let mut d = Doc::new();
    let out = cmd::run(&mut d, r#"
        LA profiles 3; CO 2; L 1,2 4,6 =edge; C 8,3 0.001234567890123 =pin
        A 5,4 3 10 135 =arc; PL 7,3 8,6 9,2 c =outline
        H 0,0 5,0 5,2 0,2 =fill; DIM 2,3 5,7 2 1 =dim
        T 2,2 1 "A&B" 20 =label; LA bodies 5; CO 0
        BOX 0,0 6,4 3 =plate; BOX 1,1 2,3 5 -1 =cut; SUB #plate #cut
        BOX 8,0 10,2 2 =boss; LA hidden 1; T 1,1 1 "hidden-note"; LAOFF hidden
    "#);
    assert!(out.ok, "{}", out.text);
    d
}

#[test]
fn native_text_is_stable() {
    let dir = std::env::temp_dir().join(format!("rustcad-roundtrip-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let first = dir.join("first.rcad");
    let second = dir.join("second.rcad");
    io::save(&drawing(), &first).unwrap();
    let (loaded, _) = io::load(&first).unwrap();
    io::save(&loaded, &second).unwrap();
    assert_eq!(std::fs::read(&first).unwrap(), std::fs::read(&second).unwrap());
    std::fs::remove_file(first).unwrap();
    std::fs::remove_file(second).unwrap();
    std::fs::remove_dir(dir).unwrap();
    for name in ["edge", "pin", "arc", "outline", "fill", "dim", "label", "plate", "boss"] {
        assert!(loaded.id_by_name(name).is_some(), "{name}");
    }
}

// Compare the primitive kind, topology, text and every numeric argument.
fn same_shape(actual: &Shape, expected: &Shape) {
    let a = fmt::shape(actual, fmt::EXACT);
    let b = fmt::shape(expected, fmt::EXACT);
    let tokens = |s: &str| s.replace(',', " ");
    let (a, b) = (tokens(&a), tokens(&b));
    let mut got = a.split_whitespace();
    for word in b.split_whitespace() {
        let next = got.next().unwrap();
        if let Ok(value) = word.parse::<f64>() {
            let error = (next.parse::<f64>().unwrap() - value).abs();
            assert!(error <= 1e-9 * value.abs().max(1e-12), "{a} vs {b}");
        } else {
            assert_eq!(next, word);
        }
    }
    assert!(got.next().is_none());
}

#[test]
fn dxf_preserves_drawn_parts_and_attributes() {
    let original = drawing();
    let (loaded, _) = dxf::read(&dxf::write(&original)).unwrap();
    let mut entities = loaded.ents();
    for e in original.ents().filter(|e| !matches!(e.shape, Shape::Solid(_))) {
        let parts = e.shape.flat().unwrap_or_else(|| vec![e.shape.clone()]);
        for part in parts {
            let next = entities.next().unwrap();
            assert_eq!(loaded.layers[next.layer], original.layers[e.layer]);
            assert_eq!(next.color, e.color);
            same_shape(&next.shape, &part);
        }
    }
    assert!(entities.next().is_none());
}

#[test]
fn mesh_files_agree_on_topology_and_volume() {
    let mut d = drawing();
    let expected: f64 = ["plate", "boss"].iter().map(|name| {
        let out = cmd::run(&mut d, &format!("AREA #{name}"));
        assert!(out.ok);
        out.text.split_whitespace().find_map(|word| word.strip_prefix("vol=")).unwrap().parse::<f64>().unwrap()
    }).sum();
    assert_eq!(expected, 74.);
    let parts = io::solid_meshes(&d);
    let obj = rustcad_core::solid::to_obj(&parts);
    let meshes: Vec<_> = parts.into_iter().map(|(_, mesh)| mesh).collect();
    let bytes = rustcad_core::solid::to_stl(&meshes);
    assert!(bytes[..80].starts_with(b"RustCAD binary STL"));
    let count = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize;
    assert_eq!(bytes.len(), 84 + 50 * count);
    let mut edges = BTreeMap::new();
    let mut volume = 0.;
    let (records, remainder) = bytes[84..].as_chunks::<50>();
    assert!(remainder.is_empty());
    for record in records {
        let point = |offset: usize| {
            let coord = |i| f32::from_le_bytes(record[i..i+4].try_into().unwrap()) as f64;
            v3(coord(offset), coord(offset + 4), coord(offset + 8))
        };
        let (a, b, c) = (point(12), point(24), point(36));
        assert!((b - a).cross(c - a).dot(point(0)) > 0.);
        volume += a.dot(b.cross(c)) / 6.;
        for (from, to) in [(a,b), (b,c), (c,a)] {
            let key = |p: V3| [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()];
            let (a, b) = (key(from), key(to));
            let uses = edges.entry((a.min(b), a.max(b))).or_insert([0, 0]);
            uses[usize::from(a > b)] += 1;
        }
    }
    assert!(edges.values().all(|uses| *uses == [1, 1]));
    assert!((volume - expected).abs() < 1e-6 * expected);
    let mut vertices = Vec::new();
    let mut faces = 0;
    let mut volume = 0.;
    let mut names = Vec::new();
    for line in obj.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields.as_slice() {
            ["v", x, y, z] => vertices.push(v3(x.parse().unwrap(), y.parse().unwrap(), z.parse().unwrap())),
            ["f", a, b, c] => {
                let vertex = |s: &str| vertices[s.parse::<usize>().unwrap() - 1];
                volume += vertex(a).dot(vertex(b).cross(vertex(c))) / 6.;
                faces += 1;
            }
            ["o", name] => names.push(*name),
            ["#", ..] => {}
            _ => panic!("unexpected OBJ record {line}"),
        }
    }
    assert_eq!(names, ["plate", "boss"]);
    assert_eq!(faces, count);
    assert!((volume - expected).abs() < 1e-6 * expected);
}

#[test]
fn svg_balances_tags_and_hides_invisible_layer() {
    let xml = svg::to_svg(&drawing());
    assert!(xml.contains("A&amp;B") && !xml.contains("hidden-note") && !xml.contains("id=\"hidden\""));
    let mut stack = Vec::new();
    for tag in xml.split('<').skip(1) {
        let (tag, _) = tag.split_once('>').unwrap();
        if let Some(close) = tag.strip_prefix('/') {
            assert_eq!(stack.pop(), Some(close));
        } else if !tag.ends_with('/') {
            stack.push(tag.split_whitespace().next().unwrap());
        }
    }
    assert!(stack.is_empty());
}
