use std::io::Cursor;

use slicecraft_domain::geometry::Transform;
use slicecraft_domain::mesh::Mesh;
use slicecraft_domain::scene::{Object, Scene};

use super::*;

fn sample() -> Package {
    let mut a = Object::from_mesh("Cube", Mesh::cuboid([0.0; 3], [10.0; 3]));
    a.transform = Transform::translation([5.0, 6.0, 0.0]);
    a.unprintable = true;
    a.parts[0].paint.push((3, "4".into()));
    a.parts[0].other_paint.push((
        "paint_supports".into(),
        vec![(1, "4".into()), (3, "8".into())],
    ));
    let mut b = Object::from_mesh("Pin", Mesh::cylinder([0.0, 0.0], 2.0, 0.0, 8.0, 16));
    b.parts.push(slicecraft_domain::scene::Part {
        name: "Cap".into(),
        mesh: Mesh::cuboid([-2.0, -2.0, 8.0], [2.0, 2.0, 9.0]),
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
        assert_eq!(scene.objects[0].parts[0].paint, vec![(3, "4".into())]);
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
