use std::io::Cursor;

use slicecraft_domain::geometry::Transform;
use slicecraft_domain::mesh::Mesh;
use slicecraft_domain::scene::{Object, Scene};

use super::*;

fn sample() -> Package {
    let mut a = Object::from_mesh("Cube", Mesh::cuboid([0.0; 3], [10.0; 3]));
    a.transform = Transform::translation([5.0, 6.0, 0.0]);
    a.unprintable = true;
    std::sync::Arc::make_mut(&mut a.parts[0].paint).push((3, "4".into()));
    a.parts[0].other_paint.push((
        "paint_supports".into(),
        vec![(1, "4".into()), (3, "8".into())],
    ));
    let mut b = Object::from_mesh("Pin", Mesh::cylinder([0.0, 0.0], 2.0, 0.0, 8.0, 16));
    b.parts.push(slicecraft_domain::scene::Part {
        name: "Cap".into(),
        mesh: Mesh::cuboid([-2.0, -2.0, 8.0], [2.0, 2.0, 9.0]).into(),
        transform: Transform::translation([0.0, 0.0, 1.0]),
        ..Default::default()
    });
    let mut scene = Scene {
        objects: vec![a, b],
        ..Scene::default()
    };
    scene.set_metadata("Title", "A & B");
    Package {
        scene,
        attachments: vec![("Metadata/notes.txt".into(), b"hello".to_vec())],
        ids: Vec::new(),
    }
}

#[test]
fn both_layouts_round_trip() {
    for layout in [Layout::Single, Layout::Split] {
        let package = sample();
        let mut bytes = Cursor::new(Vec::new());
        write(&package, layout, &mut bytes).unwrap();
        bytes.set_position(0);
        let back = read(bytes).unwrap();
        let scene = &back.scene;
        assert_eq!(scene.objects.len(), 2, "{layout:?}");
        assert_eq!(scene.objects[0].name, "Cube");
        assert!(scene.objects[0].unprintable && !scene.objects[1].unprintable);
        assert_eq!(scene.objects[1].parts.len(), 2);
        assert_eq!(scene.objects[1].parts[1].name, "Cap");
        assert_eq!(scene.metadata("Title"), Some("A & B"));
        assert_eq!(*scene.objects[0].parts[0].paint, vec![(3, "4".into())]);
        assert_eq!(
            scene.objects[0].parts[0].other_paint,
            vec![(
                "paint_supports".to_string(),
                vec![(1, "4".into()), (3, "8".into())]
            )]
        );
        assert_eq!(back.attachment("Metadata/notes.txt"), Some(&b"hello"[..]));
        assert_eq!(scene.bounds(), package.scene.bounds(), "{layout:?}");
        assert_eq!(back.ids, write::assign_ids(&package.scene));
    }
}

#[test]
fn units_scale_vertices() {
    let xml = r#"<model unit="centimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources><object id="1"><mesh><vertices><vertex x="1" y="0" z="0"/></vertices><triangles/></mesh></object></resources><build/></model>"#;
    assert_eq!(read::parse_for_test(xml).unwrap(), 1);
}

#[test]
fn a_missing_output_folder_is_made() {
    let dir = std::env::temp_dir().join(format!("slicecraft-folder-{}", std::process::id()));
    let path = dir.join("a/b/out.stl");
    let package = sample();
    crate::mesh_file::write_package(&package, Layout::Single, &path).unwrap();
    assert!(path.is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two objects, one of two parts, with paint and other paint on many
/// triangles, awkward coordinates, and names that need escaping.
fn painted() -> Package {
    let mut mesh = Mesh::cylinder([1.5, -2.0], 7.25, -0.001, 12.0, 300);
    for (i, v) in mesh.vertices.iter_mut().enumerate() {
        v[0] = v[0] / 3.0 + i as f32 * 1e-7;
        v[2] *= -1e-3;
    }
    let mut a = Object::from_mesh("Vase & <lid> \"one\" 'two'", mesh);
    let part = &mut a.parts[0];
    part.name = "Bödy & co".into();
    let count = part.mesh.triangles.len() as u32;
    let mut paint: Vec<(u32, Box<str>)> = (0..count)
        .filter(|t| t % 3 == 0)
        .map(|t| (t, format!("{:X}C", t % 16).into()))
        .collect();
    paint[1].1 = "8&<>\"'".into();
    part.paint = paint.into();
    part.other_paint = vec![
        (
            "paint_supports".into(),
            (0..count)
                .filter(|t| t % 5 == 1)
                .map(|t| (t, "4".into()))
                .collect(),
        ),
        (
            "paint_seam".into(),
            (0..count)
                .filter(|t| t % 7 == 2)
                .map(|t| (t, "8".into()))
                .collect(),
        ),
    ];
    a.transform = Transform::translation([10.5, -3.25, 0.0]);
    let mut b = Object::from_mesh("Pin", Mesh::cuboid([0.0; 3], [1.0, 2.0, 3.0]));
    b.parts.push(slicecraft_domain::scene::Part {
        name: "Cap".into(),
        mesh: Mesh::cuboid([-2.0, -2.0, 8.0], [2.0, 2.0, 9.0]).into(),
        transform: Transform::translation([0.0, 0.0, 1.0]),
        paint: vec![(0, "4".into()), (11, "8".into())].into(),
        ..Default::default()
    });
    let mut scene = Scene {
        objects: vec![a, b],
        ..Scene::default()
    };
    scene.set_metadata("Title", "A & B <c>");
    Package {
        scene,
        attachments: vec![
            ("Metadata/notes.txt".into(), b"hello".to_vec()),
            (
                "Metadata/plate_1.png".into(),
                b"\x89PNG not really".to_vec(),
            ),
        ],
        ids: Vec::new(),
    }
}

fn assert_same(a: &Package, b: &Package) {
    assert_eq!(a.scene.metadata, b.scene.metadata);
    assert_eq!(a.attachments, b.attachments);
    assert_eq!(a.scene.objects.len(), b.scene.objects.len());
    for (x, y) in a.scene.objects.iter().zip(&b.scene.objects) {
        assert_eq!(x.name, y.name);
        assert_eq!(x.transform, y.transform);
        assert_eq!(x.unprintable, y.unprintable);
        assert_eq!(x.parts.len(), y.parts.len());
        for (p, q) in x.parts.iter().zip(&y.parts) {
            assert_eq!(p.name, q.name);
            assert_eq!(p.transform, q.transform);
            assert!(p.mesh == q.mesh, "{}: meshes differ", p.name);
            assert_eq!(p.paint, q.paint);
            assert_eq!(p.other_paint, q.other_paint);
        }
    }
}

#[test]
fn painted_meshes_round_trip_in_any_pieces() {
    let package = painted();
    for layout in [Layout::Single, Layout::Split] {
        for compression in [Compression::Normal, Compression::Fast, Compression::Stored] {
            let mut expected: Option<Vec<u8>> = None;
            // One piece, and many tiny ones on several threads.
            for (write_items, read_bytes) in [(1 << 16, 2 << 20), (7, 64), (1, 16)] {
                let mut bytes = Cursor::new(Vec::new());
                write::write_chunked(&package, layout, &mut bytes, compression, write_items)
                    .unwrap();
                let bytes = bytes.into_inner();
                let back = read::read_chunked(Cursor::new(&bytes), read_bytes).unwrap();
                assert_same(&back, &package);
                assert_eq!(back.ids, write::assign_ids(&package.scene));

                // Every entry inflates to the same text however it was cut.
                let mut archive = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
                let mut all = Vec::new();
                for i in 0..archive.len() {
                    let mut entry = archive.by_index(i).unwrap();
                    let stored = entry.compression() == zip::CompressionMethod::Stored;
                    assert_eq!(
                        stored,
                        compression == Compression::Stored || entry.name().ends_with(".png"),
                        "{}",
                        entry.name()
                    );
                    all.extend(entry.name().as_bytes());
                    std::io::Read::read_to_end(&mut entry, &mut all).unwrap();
                }
                match &expected {
                    None => expected = Some(all),
                    Some(e) => assert!(*e == all, "{layout:?} {compression:?} {write_items}"),
                }
            }
        }
    }
}

#[test]
fn compression_levels_order_by_size() {
    let package = painted();
    let size = |c| {
        let mut bytes = Cursor::new(Vec::new());
        write_with(&package, Layout::Split, &mut bytes, c).unwrap();
        bytes.into_inner().len()
    };
    let (normal, fast, stored) = (
        size(Compression::Normal),
        size(Compression::Fast),
        size(Compression::Stored),
    );
    assert!(normal <= fast && fast < stored, "{normal} {fast} {stored}");
}

/// A 3MF written by hand with the `zip` crate.
fn package_of(model: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file(MODEL_PATH, options).unwrap();
    std::io::Write::write_all(&mut zip, model.as_bytes()).unwrap();
    zip.finish().unwrap().into_inner()
}

#[test]
fn odd_but_valid_mesh_text_reads() {
    let model = r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- a comment with <vertices> in it -->
<m:model unit="millimeter" xmlns:m="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" xmlns:slic3rpe="http://schemas.slic3r.org/3mf/2017/06">
 <m:metadata name="Note">a &amp; b</m:metadata>
 <m:resources>
  <m:object id="1" name="It &amp; that" type="model">
   <m:mesh>
    <m:vertices >
     <m:vertex x="0" y="0" z="0" />
     <!-- </m:vertices> -->
     <m:vertex
        z='0' y='0'
        x='10'></m:vertex>
     <m:vertex x="0" y="1E1" z="0"/><m:vertex x="0" y="0" z="+10.0"/>
    </m:vertices>
    <m:triangles>
     <m:triangle v1="0" v2="2" v3="1" slic3rpe:mmu_segmentation="4" slic3rpe:custom_supports="8"/>
     <m:triangle v3="3" v2="2" v1="0" paint_color="1&amp;"/>
     <m:triangle v1="0" v2="1" v3="3"/>
     <![CDATA[ <m:triangle v1="9" v2="9" v3="9"/> ]]>
     <m:triangle v1=" 1 " v2="2" v3="3" paint_color="" mmu_segmentation="8"/>
    </m:triangles>
   </m:mesh>
  </m:object>
 </m:resources>
 <m:build><m:item objectid="1"/></m:build>
</m:model>"#;
    for chunk in [16, 40, 2 << 20] {
        let package = read::read_chunked(Cursor::new(package_of(model)), chunk).unwrap();
        let part = &package.scene.objects[0].parts[0];
        assert_eq!(part.name, "It & that");
        assert_eq!(package.scene.metadata("Note"), Some("a & b"));
        assert_eq!(
            part.mesh.vertices,
            vec![
                [0.0; 3],
                [10.0, 0.0, 0.0],
                [0.0, 10.0, 0.0],
                [0.0, 0.0, 10.0]
            ]
        );
        assert_eq!(
            part.mesh.triangles,
            vec![[0, 2, 1], [0, 2, 3], [0, 1, 3], [1, 2, 3]]
        );
        assert_eq!(*part.paint, vec![(0, "4".into()), (1, "1&".into())]);
        assert_eq!(
            part.other_paint,
            vec![("paint_supports".to_string(), vec![(0, "8".into())])]
        );
    }
}

#[test]
fn bad_mesh_text_is_refused() {
    let model = |vertices: &str, triangles: &str| {
        format!(
            r#"<model unit="centimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources><object id="1"><mesh><vertices>{vertices}</vertices><triangles>{triangles}</triangles></mesh></object></resources><build><item objectid="1"/></build></model>"#
        )
    };
    let read_err = |xml: String| {
        let err = read(Cursor::new(package_of(&xml))).unwrap_err();
        format!("{err:#}")
    };
    let three =
        r#"<vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="0" y="1" z="0"/>"#;
    assert!(
        read_err(model(three, r#"<triangle v1="0" v2="1" v3="3"/>"#))
            .contains("object 1: triangle names vertex 3 of 3")
    );
    assert!(read_err(model(
        r#"<vertex x="NaN" y="0" z="0"/>"#,
        r#"<triangle v1="0" v2="0" v3="0"/>"#
    ))
    .contains("a vertex coordinate is not a number"));
    assert!(read_err(model(three, r#"<triangle v1="0" v2="1"/>"#)).contains("triangle without v3"));
    // Units scale.
    let package = read(Cursor::new(package_of(&model(
        three,
        r#"<triangle v1="0" v2="1" v3="2"/>"#,
    ))))
    .unwrap();
    assert_eq!(
        package.scene.objects[0].parts[0].mesh.vertices[1],
        [10.0, 0.0, 0.0]
    );
}

#[test]
fn an_instanced_mesh_is_copied_and_a_single_one_moved() {
    let model = r#"<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources>
<object id="1"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="0" y="1" z="0"/></vertices><triangles><triangle v1="0" v2="1" v3="2" paint_color="4"/></triangles></mesh></object>
<object id="2"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="2" y="0" z="0"/><vertex x="0" y="2" z="0"/></vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object>
<object id="3"><components><component objectid="1"/><component objectid="2" transform="1 0 0 0 1 0 0 0 1 5 0 0"/></components></object>
</resources><build><item objectid="3"/><item objectid="1" transform="1 0 0 0 1 0 0 0 1 0 9 0"/></build></model>"#;
    let package = read(Cursor::new(package_of(model))).unwrap();
    let objects = &package.scene.objects;
    assert_eq!(objects.len(), 2);
    assert_eq!(objects[0].parts.len(), 2);
    let first = &objects[0].parts[0];
    let again = &objects[1].parts[0];
    assert_eq!(first.mesh, again.mesh);
    assert_eq!(first.mesh.vertices[1], [1.0, 0.0, 0.0]);
    assert_eq!(first.paint, again.paint);
    assert_eq!(*first.paint, vec![(0, "4".into())]);
    assert_eq!(objects[0].parts[1].mesh.vertices[1], [2.0, 0.0, 0.0]);
    assert_eq!(package.ids[1].parts, vec![1]);
}

/// A model whose build item is moved by `transform`, in `unit`.
fn moved(unit: &str, x: &str, transform: &str) -> String {
    format!(
        r#"<model unit="{unit}" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources><object id="1"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="{x}" y="0" z="0"/><vertex x="0" y="1" z="0"/></vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object></resources><build><item objectid="1" transform="{transform}"/></build></model>"#
    )
}

#[test]
fn a_place_that_is_not_a_number_is_refused() {
    let read_err = |xml: String| {
        let err = read(Cursor::new(package_of(&xml))).unwrap_err();
        format!("{err:#}")
    };
    for number in ["NaN", "inf", "1e300"] {
        let transform = format!("1 0 0 0 1 0 0 0 1 {number} 0 0");
        let e = read_err(moved("millimeter", "1", &transform));
        assert!(e.contains("bad transform"), "{number}: {e}");
    }
    // Finite as written, not once the unit is applied.
    let e = read_err(moved("meter", "3e38", "1 0 0 0 1 0 0 0 1 0 0 0"));
    assert!(e.contains("not a number"), "{e}");
}

#[test]
fn components_that_multiply_are_refused() {
    // Ten of ten of ten ...: a few kB that would be 10^9 parts.
    let mut objects = String::from(
        r#"<object id="1"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="0" y="1" z="0"/></vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object>"#,
    );
    for id in 2..=10 {
        let component = format!(r#"<component objectid="{}"/>"#, id - 1);
        objects += &format!(
            r#"<object id="{id}"><components>{}</components></object>"#,
            component.repeat(10)
        );
    }
    // One item of all of it, and eleven of a thousand parts each.
    for build in [
        r#"<item objectid="10"/>"#.to_string(),
        r#"<item objectid="4"/>"#.repeat(11),
    ] {
        let model = format!(
            r#"<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources>{objects}</resources><build>{build}</build></model>"#
        );
        let err = read(Cursor::new(package_of(&model))).unwrap_err();
        assert!(
            format!("{err:#}").contains("more than 10000 parts"),
            "{err:#}"
        );
    }
}

#[test]
fn an_attachments_declared_size_reserves_nothing() {
    let mut bytes = Cursor::new(Vec::new());
    write(&sample(), Layout::Single, &mut bytes).unwrap();
    let mut bytes = bytes.into_inner();
    // The central directory says the attachment unpacks to 4 GB.
    let name = b"Metadata/notes.txt";
    let at = (0..bytes.len() - name.len())
        .rev()
        .find(|&i| &bytes[i..i + name.len()] == name)
        .unwrap();
    bytes[at - 46 + 24..at - 46 + 28].copy_from_slice(&0xFFFF_FFFE_u32.to_le_bytes());
    // Read or refused, but without asking for the 4 GB first.
    match read(Cursor::new(bytes)) {
        Ok(back) => assert_eq!(back.attachment("Metadata/notes.txt"), Some(&b"hello"[..])),
        Err(e) => assert!(format!("{e:#}").contains("notes.txt"), "{e:#}"),
    }
}
