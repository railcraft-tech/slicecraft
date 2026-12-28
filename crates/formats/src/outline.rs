//! Sizes without meshes: an [`Outline`] of an STL or 3MF, read without
//! welding vertices, keeping triangles, or decoding paint.

use std::fs::File;
use std::path::Path;

use anyhow::{Context, Result};
use slicecraft_domain::geometry::{widen, Bounds, Transform};
use slicecraft_domain::scene::{ObjectOutline, Outline, PartKind, PartOutline};

use crate::mesh_file::MeshFormat;

/// An outline read from a file.
#[derive(Debug, Clone, Default)]
pub struct OutlineFile {
    pub outline: Outline,
    /// A project with slicer settings (`Metadata/project_settings.config`).
    pub project: bool,
    /// The slicer's `printer_model` in those settings.
    pub printer_model: Option<String>,
    /// The slicer's printer preset in those settings.
    pub printer_preset: Option<String>,
}

/// The outline of the STL or 3MF at `path`.
pub fn read(path: &Path) -> Result<OutlineFile> {
    match MeshFormat::of_path(path)? {
        MeshFormat::Stl => {
            let file =
                File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
            let (bounds, triangles) =
                crate::stl::bounds(file).with_context(|| format!("in {}", path.display()))?;
            let name = |p: Option<&std::ffi::OsStr>| {
                p.map_or_else(|| "Object".into(), |s| s.to_string_lossy().into_owned())
            };
            Ok(OutlineFile {
                outline: Outline {
                    objects: vec![ObjectOutline {
                        name: name(path.file_stem()),
                        transform: Transform::IDENTITY,
                        parts: vec![PartOutline {
                            name: name(path.file_name()),
                            kind: PartKind::Normal,
                            transform: Transform::IDENTITY,
                            bounds,
                            triangles,
                        }],
                        unprintable: false,
                        supports: false,
                        slots: vec![1],
                    }],
                },
                ..OutlineFile::default()
            })
        }
        MeshFormat::ThreeMf => {
            let shallow = crate::orca::read_shallow(path)?;
            Ok(OutlineFile {
                project: shallow
                    .project
                    .package
                    .attachment(crate::orca::PROJECT_SETTINGS)
                    .is_some(),
                outline: of_shallow(&shallow),
                printer_model: shallow.project.printer_model.clone(),
                printer_preset: shallow.project.printer_preset.clone(),
            })
        }
    }
}

/// The outline of a project read without triangles.
pub fn of_shallow(shallow: &crate::orca::Shallow) -> Outline {
    Outline {
        objects: shallow
            .project
            .package
            .scene
            .objects
            .iter()
            .zip(&shallow.counts)
            .map(|(o, counts)| ObjectOutline {
                name: o.name.clone(),
                transform: o.transform,
                unprintable: o.unprintable,
                supports: o.is_supports(),
                // A light part's paint lists its distinct codes.
                slots: o.printed_slots(),
                parts: o
                    .parts
                    .iter()
                    .zip(counts)
                    .map(|(p, &triangles)| PartOutline {
                        name: p.name.clone(),
                        kind: p.kind,
                        transform: p.transform,
                        bounds: plate_bounds(&p.mesh.vertices, &p.transform.then(&o.transform)),
                        triangles,
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// The box around `vertices` after `t`, measured on every core.
pub fn plate_bounds(vertices: &[[f32; 3]], t: &Transform) -> Bounds {
    let measure = |part: &[[f32; 3]]| {
        let mut b = Bounds::EMPTY;
        for v in part {
            b.add(t.apply(widen(*v)));
        }
        b
    };
    let threads = slicecraft_application::parallel::threads();
    if vertices.len() < 200_000 || threads < 2 {
        return measure(vertices);
    }
    let size = vertices.len().div_ceil(threads);
    std::thread::scope(|scope| {
        let jobs: Vec<_> = vertices
            .chunks(size)
            .map(|part| scope.spawn(move || measure(part)))
            .collect();
        jobs.into_iter().fold(Bounds::EMPTY, |b, j| {
            b.union(&j.join().expect("measuring bounds does not panic"))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use slicecraft_domain::mesh::Mesh;
    use slicecraft_domain::scene::{Object, Part, Scene};

    /// A directory of its own for one test, removed when it is dropped.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("slicecraft-outline-{label}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self, name: &str) -> std::path::PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_outline_matches_the_full_read() {
        let scratch = Scratch::new("read");
        let temp = |name: &str| scratch.path(name);
        let mut o = Object::from_mesh("base", Mesh::cuboid([0.0; 3], [40.0, 20.0, 10.0]));
        o.parts.push(Part {
            name: "logo".into(),
            mesh: Mesh::cuboid([10.0, 5.0, 10.0], [20.0, 15.0, 11.0]).into(),
            transform: Transform::scale([1.5; 3]),
            filament: Some(3),
            ..Part::default()
        });
        o.parts.push(Part {
            name: "blocker".into(),
            mesh: Mesh::cuboid([0.0; 3], [5.0; 3]).into(),
            kind: PartKind::SupportBlocker,
            ..Part::default()
        });
        o.transform = Transform::rotation_deg([0.0, 0.0, 30.0])
            .then(&Transform::translation([100.0, 50.0, 0.0]));
        let mut painted = Object::from_mesh("painted", Mesh::cuboid([0.0; 3], [5.0; 3]));
        painted.parts[0].paint = std::sync::Arc::new(vec![(0, "8".into()), (3, "8".into())]);
        painted.transform = Transform::translation([10.0, 10.0, 0.0]);
        let scene = Scene {
            objects: vec![o, painted],
            ..Scene::default()
        };
        for layout in [
            crate::threemf::Layout::Single,
            crate::threemf::Layout::Split,
        ] {
            let path = temp(&format!("{layout:?}.3mf"));
            let project = crate::orca::Project {
                package: crate::threemf::Package {
                    scene: scene.clone(),
                    ..Default::default()
                },
                ..Default::default()
            };
            match layout {
                crate::threemf::Layout::Split => crate::orca::write(
                    &project,
                    &path,
                    None,
                    crate::orca::DEFAULT_APPLICATION,
                    crate::threemf::Compression::Fast,
                ),
                _ => crate::mesh_file::write_package(&project.package, layout, &path),
            }
            .unwrap();
            let full = crate::mesh_file::read_package(&path)
                .unwrap()
                .scene
                .outline();
            let light = read(&path).unwrap().outline;
            assert_eq!(light.objects.len(), 2);
            for (a, b) in light.objects.iter().zip(&full.objects) {
                assert_eq!(a.name, b.name);
                assert_eq!(a.slots, b.slots, "{layout:?}");
                for (p, q) in a.parts.iter().zip(&b.parts) {
                    assert_eq!(
                        (&p.name, p.kind, p.triangles),
                        (&q.name, q.kind, q.triangles)
                    );
                    assert_eq!(p.bounds, q.bounds);
                }
            }
        }
        let stl = temp("cube.stl");
        crate::mesh_file::write_package(
            &crate::threemf::Package {
                scene: scene.clone(),
                ..Default::default()
            },
            crate::threemf::Layout::Single,
            &stl,
        )
        .unwrap();
        let light = read(&stl).unwrap().outline;
        let full = crate::mesh_file::read_package(&stl)
            .unwrap()
            .scene
            .outline();
        assert_eq!(light.bounds(), full.bounds());
        assert_eq!(light.objects[0].name, "cube");
    }

    #[test]
    fn a_shallow_project_writes_back_with_its_meshes_copied() {
        let scratch = Scratch::new("shallow");
        let temp = |name: &str| scratch.path(name);
        let mut o = Object::from_mesh("base", Mesh::cuboid([0.0; 3], [40.0, 20.0, 10.0]));
        o.parts[0].paint = std::sync::Arc::new(vec![(1, "8".into())]);
        o.parts.push(Part {
            name: "logo".into(),
            mesh: Mesh::cuboid([10.0, 5.0, 10.0], [20.0, 15.0, 11.0]).into(),
            filament: Some(2),
            ..Part::default()
        });
        o.settings.push(("enable_support".into(), "1".into()));
        let other = Object::from_mesh("other", Mesh::cuboid([50.0, 0.0, 0.0], [60.0, 10.0, 10.0]));
        let mut project = crate::orca::Project {
            package: crate::threemf::Package {
                scene: Scene {
                    objects: vec![o, other],
                    ..Scene::default()
                },
                ..Default::default()
            },
            ..Default::default()
        };
        project
            .package
            .set_attachment("Metadata/custom.json", b"{\"keep\": 1}".to_vec());
        let path = temp("shallow-in.3mf");
        crate::orca::write(
            &project,
            &path,
            None,
            crate::orca::DEFAULT_APPLICATION,
            crate::threemf::Compression::Fast,
        )
        .unwrap();
        let mut shallow = crate::orca::read_shallow(&path).unwrap();
        let reuse = shallow.reuse.clone().expect("our own layout is reused");
        assert!(reuse.entries.contains(&"Metadata/custom.json".to_string()));
        let t = Transform::scale([2.0; 3]);
        let scene = &mut shallow.project.package.scene;
        scene.objects[0].transform = scene.objects[0].transform.then(&t);
        scene.objects[1].parts[0].transform = t;
        let out = temp("shallow-out.3mf");
        crate::orca::write_reusing(
            &shallow.project,
            &out,
            crate::orca::DEFAULT_APPLICATION,
            crate::threemf::Compression::Fast,
            &reuse,
        )
        .unwrap();
        let back = crate::orca::read(&out).unwrap();
        let mut expected = project.package.scene.clone();
        expected.objects[0].transform = t;
        expected.objects[1].parts[0].transform = t;
        for (a, b) in back.package.scene.objects.iter().zip(&expected.objects) {
            assert_eq!(
                (&a.name, a.transform, &a.settings),
                (&b.name, b.transform, &b.settings)
            );
            for (p, q) in a.parts.iter().zip(&b.parts) {
                assert_eq!(p.mesh, q.mesh);
                assert_eq!(p.paint, q.paint);
                assert_eq!((p.transform, p.filament), (q.transform, q.filament));
            }
        }
        assert_eq!(
            back.package.attachment("Metadata/custom.json"),
            Some(&b"{\"keep\": 1}"[..])
        );
        // The mesh entries are the input's bytes.
        let crc = |p: &Path, name: &str| {
            let mut z = zip::ZipArchive::new(File::open(p).unwrap()).unwrap();
            let e = z.by_name(name).unwrap();
            (e.crc32(), e.compressed_size())
        };
        let name = crate::threemf::object_path(0);
        assert_eq!(crc(&path, &name), crc(&out, &name));
    }
}
