//! Mesh files by extension: the [`MeshFiles`] port.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use anyhow::{bail, Context, Result};
use slicecraft_application::ports::MeshFiles;
use slicecraft_domain::scene::{Object, Scene};

use crate::stl;
use crate::threemf::{self, Layout, Package};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeshFormat {
    Stl,
    ThreeMf,
}

impl MeshFormat {
    pub fn of_path(path: &Path) -> Result<Self> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        match ext.as_str() {
            "stl" => Ok(Self::Stl),
            "3mf" => Ok(Self::ThreeMf),
            _ => bail!(
                "{}: unknown mesh format, expected .stl or .3mf",
                path.display()
            ),
        }
    }
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map_or_else(|| "Object".into(), |s| s.to_string_lossy().into_owned())
}

/// The whole 3MF package, or an STL as a one-object package.
pub fn read_package(path: &Path) -> Result<Package> {
    let file = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    match MeshFormat::of_path(path)? {
        MeshFormat::Stl => {
            let mesh = stl::read(std::io::BufReader::new(file))
                .with_context(|| format!("in {}", path.display()))?;
            Ok(Package {
                scene: Scene {
                    objects: vec![Object::from_mesh(stem(path), mesh)],
                    ..Scene::default()
                },
                ..Package::default()
            })
        }
        MeshFormat::ThreeMf => threemf::read(std::io::BufReader::new(file))
            .with_context(|| format!("in {}", path.display())),
    }
}

pub fn write_package(package: &Package, layout: Layout, path: &Path) -> Result<()> {
    let file = File::create(path).with_context(|| format!("cannot write {}", path.display()))?;
    match MeshFormat::of_path(path)? {
        MeshFormat::Stl => stl::write(&package.scene.world_mesh(), file),
        MeshFormat::ThreeMf => {
            threemf::write(package, layout, BufWriter::with_capacity(1 << 20, file))
        }
    }
}

/// STL and 3MF on disk.
pub struct MeshFileStore;

impl MeshFiles for MeshFileStore {
    fn read(&self, path: &Path) -> Result<Scene> {
        Ok(read_package(path)?.scene)
    }

    fn write(&self, scene: &Scene, path: &Path) -> Result<()> {
        let package = Package {
            scene: scene.clone(),
            ..Package::default()
        };
        write_package(&package, Layout::Single, path)
    }
}
