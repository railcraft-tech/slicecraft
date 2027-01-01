//! The one way commands read and write projects and meshes.
//!
//! On the CLI and over MCP every path is a file. Inside a script run, a path
//! beginning `mem:` names a project the run holds in memory: a tool that
//! writes one stores the project as the command left it (no pictures, no
//! XML, no zip), and the next tool reads it back without parsing. Only
//! `fdm_save` (and `fdm_slice`, for the slicer) turns one into a file.
//!
//! A memory name may be both a command's input and its output: the command
//! works on a copy (meshes and paint are shared, so the copy is cheap) and
//! the name takes the result only when the command succeeds.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use slicecraft_application::fdm::paint::PaintCache;
use slicecraft_application::task::Task;
use slicecraft_domain::scene::{Change, Outline, Scene};
use slicecraft_formats::mesh_file::{self, MeshFormat};
use slicecraft_formats::orca::{self, Project};
use slicecraft_formats::outline::OutlineFile;
use slicecraft_formats::threemf::Layout;
use slicecraft_formats::threemf::Reuse;

use super::output::{place, refuse_overwrite, written, Frontend, Outcome, ReportTarget};

/// The prefix of a memory project's name.
pub const MEM: &str = "mem:";

/// What memory projects may hold in a run, counted as mesh and paint bytes.
pub const MEMORY_BUDGET: usize = 2 << 30;

/// Disk projects a run keeps after reading or writing them, so the same
/// file is not parsed twice.
const CACHED_FILES: usize = 2;

pub use slicecraft_formats::threemf::Compression;

/// `normal`, `fast`, or `stored`.
/// What identifies a file's contents: device, inode, length, and mtime.
type FileKey = (u64, u64, u64, i128);

fn file_key(path: &Path) -> Option<FileKey> {
    let m = std::fs::metadata(path).ok()?;
    let mtime = m
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos() as i128;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((m.dev(), m.ino(), m.len(), mtime))
    }
    #[cfg(not(unix))]
    {
        Some((0, 0, m.len(), mtime))
    }
}

/// Bytes a project holds in memory, roughly: meshes and paint codes.
pub fn project_bytes(p: &Project) -> usize {
    let parts: usize = p
        .package
        .scene
        .objects
        .iter()
        .flat_map(|o| &o.parts)
        .map(|part| part.mesh.heap_bytes() + part.paint.len() * 40)
        .sum();
    parts
        + p.package
            .attachments
            .iter()
            .map(|(_, b)| b.len())
            .sum::<usize>()
}

/// The projects one script run holds.
#[derive(Default)]
pub struct Memory {
    projects: RefCell<BTreeMap<String, Project>>,
    /// Names written since they were last saved.
    unsaved: RefCell<BTreeSet<String>>,
    /// Disk projects recently read or written, newest last.
    cache: RefCell<Vec<(PathBuf, FileKey, Project)>>,
    /// What painting worked out about the run's meshes.
    paint: PaintCache,
}

/// One memory project, as `mem_list` reports it.
#[derive(Debug, Clone)]
pub struct Held {
    pub name: String,
    pub objects: usize,
    pub triangles: usize,
    pub bytes: usize,
    pub saved: bool,
}

impl Memory {
    pub fn list(&self) -> Vec<Held> {
        let unsaved = self.unsaved.borrow();
        self.projects
            .borrow()
            .iter()
            .map(|(name, p)| Held {
                name: format!("{MEM}{name}"),
                objects: p.package.scene.objects.len(),
                triangles: p.package.scene.triangles(),
                bytes: project_bytes(p),
                saved: !unsaved.contains(name),
            })
            .collect()
    }

    /// Forget a memory project. Returns whether there was one.
    pub fn drop_project(&self, name: &str) -> bool {
        let name = name.strip_prefix(MEM).unwrap_or(name);
        self.unsaved.borrow_mut().remove(name);
        self.projects.borrow_mut().remove(name).is_some()
    }

    /// Memory projects written after their last save, as `mem:` names.
    pub fn unsaved(&self) -> Vec<String> {
        self.unsaved
            .borrow()
            .iter()
            .map(|n| format!("{MEM}{n}"))
            .collect()
    }

    fn held_bytes(&self, except: &str) -> usize {
        let projects: usize = self
            .projects
            .borrow()
            .iter()
            .filter(|(n, _)| n.as_str() != except)
            .map(|(_, p)| project_bytes(p))
            .sum();
        projects
    }

    fn cached(&self, path: &Path) -> Option<Project> {
        let key = file_key(path)?;
        let canonical = std::fs::canonicalize(path).ok()?;
        self.cache
            .borrow()
            .iter()
            .find(|(p, k, _)| *p == canonical && *k == key)
            .map(|(_, _, project)| project.clone())
    }

    fn remember(&self, path: &Path, project: &Project) {
        let (Some(key), Ok(canonical)) = (file_key(path), std::fs::canonicalize(path)) else {
            return;
        };
        let mut cache = self.cache.borrow_mut();
        cache.retain(|(p, _, _)| *p != canonical);
        cache.push((canonical, key, project.clone()));
        if cache.len() > CACHED_FILES {
            cache.remove(0);
        }
    }
}

/// A model read for a command that changes transforms only, to be written
/// with [`Files::write_transformed`]. Large files are read without their
/// triangles when the output lets them be copied as they are.
pub struct Transforming {
    outline: Outline,
    how: How,
}

enum How {
    /// A project as commands hold it, or read without triangles with the
    /// entries to copy (`reuse`); the latter is only ever written that way.
    Project {
        project: Box<Project>,
        reuse: Option<Reuse>,
    },
    /// A binary STL, copied through the object's transform record by record.
    Stl { source: PathBuf },
}

impl Transforming {
    /// The model's outline, as changed so far.
    pub fn outline(&self) -> &Outline {
        &self.outline
    }

    /// The project, unless the model is an STL copied record by record.
    pub fn project(&self) -> Option<&Project> {
        match &self.how {
            How::Project { project, .. } => Some(project),
            How::Stl { .. } => None,
        }
    }

    pub fn project_mut(&mut self) -> Option<&mut Project> {
        match &mut self.how {
            How::Project { project, .. } => Some(project),
            How::Stl { .. } => None,
        }
    }

    /// Change transforms.
    pub fn apply(&mut self, change: &Change) -> Result<()> {
        self.outline.apply(change).map_err(anyhow::Error::msg)?;
        if let How::Project { project, .. } = &mut self.how {
            project
                .package
                .scene
                .apply(change)
                .map_err(anyhow::Error::msg)?;
        }
        Ok(())
    }
}

/// The memory name in `path`, without `mem:`.
pub fn memory_name(path: &Path) -> Option<&str> {
    path.to_str()?.strip_prefix(MEM)
}

/// Reads and writes projects and meshes: files, and in a script run, memory.
/// It carries the caller's [`Task`] for cancellation and progress, and
/// the report target for this call.
#[derive(Clone)]
pub struct Files<'a> {
    memory: Option<&'a Memory>,
    task: Task,
    reports: ReportTarget,
}

impl<'a> Files<'a> {
    /// Files on disk only, for a caller that never stops the work and hears
    /// no progress.
    pub const DISK: Files<'static> = Files {
        memory: None,
        task: Task::FREE,
        reports: ReportTarget::Display(Frontend::Cli),
    };

    pub const MCP: Files<'static> = Files {
        reports: ReportTarget::Display(Frontend::Mcp),
        ..Self::DISK
    };

    pub fn with_memory(memory: &'a Memory) -> Self {
        Self {
            memory: Some(memory),
            task: Task::FREE,
            reports: ReportTarget::Script,
        }
    }

    /// The same, working for `task`.
    pub fn for_task(mut self, task: Task) -> Self {
        self.task = task;
        self
    }

    /// The caller's hold on the work: commands check it and tell it their
    /// progress.
    pub fn task(&self) -> &Task {
        &self.task
    }

    pub fn report(
        &self,
        data: &impl serde::Serialize,
        json: bool,
        human: impl FnOnce() -> String,
    ) -> Result<Outcome> {
        self.reports.report(data, json, human)
    }

    fn name<'p>(&self, path: &'p Path) -> Result<Option<&'p str>> {
        let Some(name) = memory_name(path) else {
            return Ok(None);
        };
        if self.memory.is_none() {
            bail!(
                "{}: memory projects exist only inside script_run; give a file",
                path.display()
            );
        }
        if name.is_empty() || name.contains('/') {
            bail!("'{}' is not a memory name: use mem:NAME", path.display());
        }
        Ok(Some(name))
    }

    /// Whether `path` names a memory project.
    pub fn is_memory(path: &Path) -> bool {
        memory_name(path).is_some()
    }

    /// The path as reports show it: a memory name as given, a file joined
    /// onto `cwd`.
    pub fn shown(cwd: &Path, path: &Path) -> String {
        if Self::is_memory(path) {
            path.display().to_string()
        } else {
            place(cwd, path).display().to_string()
        }
    }

    /// A project: a memory project, a 3MF read as a project, or a mesh file
    /// as a project of its objects.
    pub fn project(&self, cwd: &Path, path: &Path) -> Result<Project> {
        if let Some(name) = self.name(path)? {
            let memory = self.memory.expect("checked in name");
            return memory
                .projects
                .borrow()
                .get(name)
                .cloned()
                .with_context(|| {
                    let held: Vec<String> = memory.list().into_iter().map(|h| h.name).collect();
                    format!(
                        "no memory project {}{}",
                        path.display(),
                        if held.is_empty() {
                            ". None is held yet: write one with output mem:NAME".to_string()
                        } else {
                            format!(". Held: {}", held.join(", "))
                        }
                    )
                });
        }
        let file = place(cwd, path);
        if let Some(project) = self.memory.and_then(|m| m.cached(&file)) {
            return Ok(project);
        }
        let project = if MeshFormat::of_path(&file)? == MeshFormat::ThreeMf {
            orca::read(&file)?
        } else {
            Project {
                package: mesh_file::read_package(&file)?,
                ..Project::default()
            }
        };
        if let Some(m) = self.memory {
            m.remember(&file, &project);
        }
        Ok(project)
    }

    /// The outline of a project or mesh: from memory, or the run's copy of
    /// the file, when there is one; otherwise read without meshes.
    pub fn outline(&self, cwd: &Path, path: &Path) -> Result<OutlineFile> {
        let held = |p: Project| OutlineFile {
            outline: p.package.scene.outline(),
            project: p.package.attachment(orca::PROJECT_SETTINGS).is_some(),
            printer_model: p.printer_model,
            printer_preset: p.printer_preset,
        };
        if self.name(path)?.is_some() {
            return Ok(held(self.project(cwd, path)?));
        }
        let file = place(cwd, path);
        if let Some(project) = self.memory.and_then(|m| m.cached(&file)) {
            return Ok(held(project));
        }
        slicecraft_formats::outline::read(&file)
    }

    /// Read `input` for a command that changes only transforms and writes
    /// `output`. Disk to disk, a binary STL to an STL is copied record by
    /// record, and a project 3MF whose meshes are where the writer puts
    /// them is read without triangles, its meshes copied compressed.
    pub fn for_transforms(&self, cwd: &Path, input: &Path, output: &Path) -> Result<Transforming> {
        let disk = self.name(input)?.is_none() && self.name(output)?.is_none();
        let file = place(cwd, input);
        let held = self.memory.and_then(|m| m.cached(&file)).is_some();
        if disk && !held {
            let to = MeshFormat::of_path(&place(cwd, output))?;
            match (MeshFormat::of_path(&file)?, to) {
                (MeshFormat::Stl, MeshFormat::Stl) => {
                    let mut f = std::fs::File::open(&file)
                        .with_context(|| format!("cannot open {}", file.display()))?;
                    if slicecraft_formats::stl::binary_count(&mut f)?.is_some() {
                        return Ok(Transforming {
                            outline: slicecraft_formats::outline::read(&file)?.outline,
                            how: How::Stl { source: file },
                        });
                    }
                }
                (MeshFormat::ThreeMf, MeshFormat::ThreeMf) if orca::may_reuse(&file)? => {
                    let shallow = orca::read_shallow(&file)?;
                    if let Some(reuse) = shallow.reuse.clone() {
                        return Ok(Transforming {
                            outline: slicecraft_formats::outline::of_shallow(&shallow),
                            how: How::Project {
                                project: Box::new(shallow.project),
                                reuse: Some(reuse),
                            },
                        });
                    }
                }
                _ => {}
            }
        }
        let project = self.project(cwd, input)?;
        Ok(Transforming {
            outline: project.package.scene.outline(),
            how: How::Project {
                project: Box::new(project),
                reuse: None,
            },
        })
    }

    /// Write what [`Self::for_transforms`] read, changed, to `output`.
    /// Returns the note for the report.
    pub fn write_transformed(
        &self,
        cwd: &Path,
        model: Transforming,
        output: &Path,
        compression: Compression,
    ) -> Result<String> {
        let file = place(cwd, output);
        match model.how {
            How::Stl { source } => {
                let o = &model.outline.objects[0];
                let t = o.parts[0].transform.then(&o.transform);
                let replaced = file.exists();
                mesh_file::transform_stl(&source, &file, &t)?;
                Ok(written(&file, replaced))
            }
            How::Project {
                mut project,
                reuse: Some(reuse),
            } => {
                let replaced = file.exists();
                let warning = super::fdm::record_changes(&mut project, &self.task)?;
                orca::write_reusing(
                    &project,
                    &file,
                    &super::fdm::application()?,
                    compression,
                    &reuse,
                )?;
                Ok(format!(
                    "{}plate pictures are left out; the slicer draws them when it saves\n{warning}",
                    written(&file, replaced)
                ))
            }
            How::Project {
                project,
                reuse: None,
            } => self.write(cwd, *project, output, compression),
        }
    }

    /// The scene of a project or mesh file.
    pub fn scene(&self, cwd: &Path, path: &Path) -> Result<Scene> {
        Ok(self.project(cwd, path)?.package.scene)
    }

    /// Refuse an output that is a file the command reads. A memory name
    /// may be its own input.
    pub fn guard(&self, cwd: &Path, output: &Path, inputs: &[&Path]) -> Result<()> {
        if self.name(output)?.is_some() {
            return Ok(());
        }
        let files: Vec<PathBuf> = inputs
            .iter()
            .filter(|p| !Self::is_memory(p))
            .map(|p| place(cwd, p))
            .collect();
        refuse_overwrite(
            &place(cwd, output),
            &files.iter().map(PathBuf::as_path).collect::<Vec<_>>(),
        )
    }

    /// Write `project` to `output`: into memory, as a project 3MF, or as an
    /// STL of its printed parts. Returns the note for the report.
    pub fn write(
        &self,
        cwd: &Path,
        mut project: Project,
        output: &Path,
        compression: Compression,
    ) -> Result<String> {
        if let Some(name) = self.name(output)? {
            let memory = self.memory.expect("checked in name");
            let bytes = project_bytes(&project);
            let others = memory.held_bytes(name);
            if bytes + others > MEMORY_BUDGET {
                let held: Vec<String> = memory
                    .list()
                    .into_iter()
                    .map(|h| format!("{} ({} MB)", h.name, h.bytes >> 20))
                    .collect();
                bail!(
                    "memory projects would hold {} MB, over the run's {} MB: save and drop some with fdm_save and mem_drop. Held: {}",
                    (bytes + others) >> 20,
                    MEMORY_BUDGET >> 20,
                    held.join(", ")
                );
            }
            let replaced = memory
                .projects
                .borrow_mut()
                .insert(name.to_string(), project)
                .is_some();
            memory.unsaved.borrow_mut().insert(name.to_string());
            return Ok(format!(
                "{} {} in memory ({:.1} MB)\n",
                if replaced { "Replaced" } else { "Kept" },
                output.display(),
                bytes as f64 / 1048576.0
            ));
        }
        let file = place(cwd, output);
        match MeshFormat::of_path(&file)? {
            MeshFormat::ThreeMf => {
                let warning = super::fdm::record_changes(&mut project, &self.task)?;
                let note = super::fdm::write_project(&project, &file, compression)?;
                // Read back, an STL is one merged object: only projects are kept.
                if let Some(m) = self.memory {
                    m.remember(&file, &project);
                }
                Ok(format!("{note}{warning}"))
            }
            MeshFormat::Stl => {
                let replaced = file.exists();
                mesh_file::write_package(&project.package, Layout::Single, &file)?;
                Ok(written(&file, replaced))
            }
        }
    }

    /// The run's paint cache, when there is a run.
    pub fn paint_cache(&self) -> Option<&'a PaintCache> {
        self.memory.map(|m| &m.paint)
    }

    /// Mark a memory project saved (after `fdm_save` wrote it).
    pub fn saved(&self, input: &Path) {
        if let (Some(m), Some(name)) = (self.memory, memory_name(input)) {
            m.unsaved.borrow_mut().remove(name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::output::ScratchDir;
    use slicecraft_domain::mesh::Mesh;
    use slicecraft_domain::scene::Object;

    fn project() -> Project {
        let mut p = Project::default();
        p.package
            .scene
            .objects
            .push(Object::from_mesh("cube", Mesh::cuboid([0.0; 3], [10.0; 3])));
        p
    }

    #[test]
    fn memory_names_hold_projects_and_only_in_a_run() {
        let dir = ScratchDir::new("files");
        let memory = Memory::default();
        let files = Files::with_memory(&memory);
        let name = Path::new("mem:a");
        assert!(files.project(&dir, name).is_err());
        files
            .write(&dir, project(), name, Compression::Normal)
            .unwrap();
        assert_eq!(
            files.project(&dir, name).unwrap().package.scene.triangles(),
            12
        );
        assert!(files.guard(&dir, name, &[name]).is_ok(), "in place");
        assert_eq!(memory.unsaved(), vec!["mem:a".to_string()]);
        files.saved(name);
        assert!(memory.unsaved().is_empty());
        assert!(memory.drop_project("mem:a"));
        assert!(Files::DISK.project(&dir, name).is_err());
        assert!(Files::DISK
            .write(&dir, project(), name, Compression::Normal)
            .is_err());
    }

    #[test]
    fn disk_reads_are_cached_until_the_file_changes() {
        let dir = ScratchDir::new("files-cache");
        let memory = Memory::default();
        let files = Files::with_memory(&memory);
        let stl = Path::new("cube.stl");
        files
            .write(&dir, project(), stl, Compression::Normal)
            .unwrap();
        assert!(memory.cached(&dir.join("cube.stl")).is_none());
        assert_eq!(files.scene(&dir, stl).unwrap().triangles(), 12);
        assert!(memory.cached(&dir.join("cube.stl")).is_some(), "read once");
        assert!(files.guard(&dir, stl, &[stl]).is_err());
        std::fs::write(dir.join("cube.stl"), b"solid x\nendsolid x\n").unwrap();
        assert!(memory.cached(&dir.join("cube.stl")).is_none(), "changed");
    }
}
