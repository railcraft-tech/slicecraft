//! Mesh files by extension, and writing any file beside its place first.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use anyhow::{bail, Context, Result};
use slicecraft_domain::scene::{Object, Scene};

use crate::stl;
use crate::threemf::{self, Compression, Layout, Package};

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

/// The whole 3MF package with the slicer's project metadata applied (names,
/// slots, part types, settings), or an STL as a one-object package. Every
/// 3MF read goes through here, so a support blocker is never taken for a
/// printed part.
pub fn read_package(path: &Path) -> Result<Package> {
    if MeshFormat::of_path(path)? == MeshFormat::ThreeMf {
        return Ok(crate::orca::read(path)?.package);
    }
    read_raw(path)
}

/// The file as stored, without the slicer's project metadata applied.
pub(crate) fn read_raw(path: &Path) -> Result<Package> {
    let file = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    match MeshFormat::of_path(path)? {
        MeshFormat::Stl => {
            let mesh = stl::read(std::io::BufReader::new(file))
                .with_context(|| format!("in {}", path.display()))?;
            Ok(Package {
                scene: Scene {
                    objects: vec![{
                        // As the slicers name them: the object after the
                        // file, the part after the file with its extension.
                        let mut o = Object::from_mesh(stem(path), mesh);
                        if let Some(file) = path.file_name() {
                            o.parts[0].name = file.to_string_lossy().into_owned();
                        }
                        o
                    }],
                    ..Scene::default()
                },
                ..Package::default()
            })
        }
        MeshFormat::ThreeMf => threemf::read(std::io::BufReader::new(file))
            .with_context(|| format!("in {}", path.display())),
    }
}

/// Write `package` to `path` by its extension. The file is written next to
/// `path` and renamed into place, so a failed write leaves any earlier file
/// as it was. STL gets the solid parts only.
pub fn write_package(package: &Package, layout: Layout, path: &Path) -> Result<()> {
    write_package_with(package, layout, path, Compression::Normal)
}

/// [`write_package`] with a choice of 3MF compression.
pub fn write_package_with(
    package: &Package,
    layout: Layout,
    path: &Path,
    compression: Compression,
) -> Result<()> {
    let format = MeshFormat::of_path(path)?;
    let (pending, file) = Pending::create(path)?;
    match format {
        MeshFormat::Stl => stl::write(&package.scene.world_mesh(), file),
        MeshFormat::ThreeMf => threemf::write_with(
            package,
            layout,
            BufWriter::with_capacity(1 << 20, file),
            compression,
        ),
    }?;
    pending.commit()
}

/// A project 3MF written with [`threemf::write_reusing`], beside `path` and
/// renamed into place.
pub fn write_reusing(
    package: &Package,
    path: &Path,
    compression: Compression,
    reuse: &threemf::Reuse,
) -> Result<()> {
    let (pending, file) = Pending::create(path)?;
    threemf::write_reusing(
        package,
        BufWriter::with_capacity(1 << 20, file),
        compression,
        reuse,
    )?;
    pending.commit()
}

/// A binary STL copied from `input` to `output` through `t` without
/// building its mesh ([`stl::transform_copy`]), beside `output` and renamed
/// into place. Returns the triangle count.
pub fn transform_stl(
    input: &Path,
    output: &Path,
    t: &slicecraft_domain::geometry::Transform,
) -> Result<usize> {
    let source = File::open(input).with_context(|| format!("cannot open {}", input.display()))?;
    let (pending, file) = Pending::create(output)?;
    let n =
        stl::transform_copy(source, file, t).with_context(|| format!("in {}", input.display()))?;
    pending.commit()?;
    Ok(n)
}

/// A file being written beside its place, so a write that fails or stops
/// half-way leaves an earlier file of that name as it was. [`Self::commit`]
/// renames it into place; dropped without that, it is removed.
#[must_use = "the file only takes its name on commit"]
pub struct Pending {
    path: PathBuf,
    temp: PathBuf,
    done: bool,
}

impl Pending {
    /// Make the folder when it is missing, and the empty file to write.
    pub fn create(path: &Path) -> Result<(Self, File)> {
        create_parent(path)?;
        let temp = temp_beside(path);
        let file =
            File::create(&temp).with_context(|| format!("cannot write {}", path.display()))?;
        let pending = Self {
            path: path.to_path_buf(),
            temp,
            done: false,
        };
        Ok((pending, file))
    }

    /// Give the finished file its name. Whatever wrote it must have flushed.
    pub fn commit(mut self) -> Result<()> {
        std::fs::rename(&self.temp, &self.path)
            .with_context(|| format!("cannot write {}", self.path.display()))?;
        self.done = true;
        Ok(())
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.done {
            let _ = std::fs::remove_file(&self.temp);
        }
    }
}

/// Make the folder `path` goes in, when it is missing.
fn create_parent(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot make {}", parent.display()))?;
    }
    Ok(())
}

/// A temporary name in the same directory, so the rename stays on one disk.
/// Unique in this process: an MCP server may write one file twice at once.
fn temp_beside(path: &Path) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let name = path
        .file_name()
        .map_or_else(|| "out".into(), |n| n.to_string_lossy().into_owned());
    path.with_file_name(format!(
        ".{name}.slicecraft-{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}
