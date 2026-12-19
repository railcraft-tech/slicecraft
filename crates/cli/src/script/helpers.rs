//! `cwd`, `emit`, and the file functions, as a Rhai plugin module.
//!
//! The `///` comments here are the functions' documentation: Rhai keeps them
//! in its metadata, and `script_reference` prints them.

use std::rc::Rc;

use rhai::plugin::*;

use super::Session;

/// The run's session, which every run puts in the engine's tag.
pub fn session(ctx: &NativeCallContext) -> Rc<Session> {
    ctx.tag()
        .and_then(|tag| tag.read_lock::<Rc<Session>>().map(|s| Rc::clone(&s)))
        .expect("the engine tag holds the run's session")
}

#[export_module]
pub mod run_api {
    use super::session;
    use crate::commands::output::written;
    use crate::script::fail;
    use rhai::{Array, Blob};

    /// The directory the script runs in, as an absolute path. Tool calls and
    /// file functions resolve relative paths from it.
    pub fn cwd(ctx: NativeCallContext) -> String {
        session(&ctx).cwd().display().to_string()
    }

    /// Add `value` to what the run returns. An `Artifact` holding a PNG comes
    /// back over MCP as an image; maps and arrays as JSON; strings as text.
    /// An array of Artifacts emits each one. The script's last value is
    /// emitted too.
    #[rhai_fn(return_raw)]
    pub fn emit(ctx: NativeCallContext, value: Dynamic) -> Result<(), Box<EvalAltResult>> {
        session(&ctx).emit(value)
    }

    /// The UTF-8 file at `path`, relative to the run's directory. An absolute
    /// path or one that climbs out with `..` is refused.
    #[rhai_fn(return_raw)]
    pub fn read_text(ctx: NativeCallContext, path: &str) -> Result<String, Box<EvalAltResult>> {
        let path = session(&ctx).path(path).map_err(fail)?;
        std::fs::read_to_string(&path).map_err(|err| fail(format!("{}: {err}", path.display())))
    }

    /// The file at `path`, relative to the run's directory, as a Blob of bytes.
    #[rhai_fn(return_raw)]
    pub fn read_blob(ctx: NativeCallContext, path: &str) -> Result<Blob, Box<EvalAltResult>> {
        let path = session(&ctx).path(path).map_err(fail)?;
        std::fs::read(&path).map_err(|err| fail(format!("{}: {err}", path.display())))
    }

    /// Write `text` to `path` inside the run's directory, making folders as
    /// needed. Returns the full path. Counts against the run's 512 MiB.
    #[rhai_fn(return_raw)]
    pub fn write_text(
        ctx: NativeCallContext,
        path: &str,
        text: &str,
    ) -> Result<String, Box<EvalAltResult>> {
        let s = session(&ctx);
        let path = s.path(path).map_err(fail)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(fail)?;
        }
        s.charge(text.len()).map_err(fail)?;
        let replaced = path.exists();
        std::fs::write(&path, text).map_err(|err| fail(format!("{}: {err}", path.display())))?;
        s.note(&written(&path, replaced));
        Ok(path.display().to_string())
    }

    /// The projects the run holds in memory: maps of `name` (`mem:NAME`),
    /// `objects`, `triangles`, `mb` (megabytes held), and `saved` (whether
    /// `fdm_save` wrote it since it last changed).
    pub fn mem_list(ctx: NativeCallContext) -> Array {
        session(&ctx)
            .memory
            .list()
            .into_iter()
            .map(|h| {
                let mut m = rhai::Map::new();
                m.insert("name".into(), h.name.into());
                m.insert("objects".into(), Dynamic::from(h.objects as i64));
                m.insert("triangles".into(), Dynamic::from(h.triangles as i64));
                m.insert(
                    "mb".into(),
                    Dynamic::from((h.bytes as f64 / 1048576.0 * 10.0).round() / 10.0),
                );
                m.insert("saved".into(), Dynamic::from(h.saved));
                Dynamic::from(m)
            })
            .collect()
    }

    /// Forget the memory project `name` (`mem:NAME` or `NAME`) to free its
    /// memory. Returns whether there was one. Unsaved work in it is gone.
    pub fn mem_drop(ctx: NativeCallContext, name: &str) -> bool {
        session(&ctx).memory.drop_project(name)
    }

    /// Whether `path` exists inside the run's directory.
    #[rhai_fn(return_raw)]
    pub fn file_exists(ctx: NativeCallContext, path: &str) -> Result<bool, Box<EvalAltResult>> {
        Ok(session(&ctx).path(path).map_err(fail)?.exists())
    }

    /// File names in `dir` ("" or "." for the run's directory) whose
    /// extension is `extension` ("" for every file), sorted, each with
    /// `dir/` in front so it can be passed to a tool as it is.
    #[rhai_fn(return_raw)]
    pub fn list_files(
        ctx: NativeCallContext,
        dir: &str,
        extension: &str,
    ) -> Result<Array, Box<EvalAltResult>> {
        let s = session(&ctx);
        let here = dir.is_empty() || dir == ".";
        let path = if here {
            s.cwd().to_path_buf()
        } else {
            s.path(dir).map_err(fail)?
        };
        let wanted = format!(
            ".{}",
            extension.trim_start_matches('.').to_ascii_lowercase()
        );
        let mut names: Vec<String> = std::fs::read_dir(&path)
            .map_err(|err| fail(format!("{}: {err}", path.display())))?
            .filter_map(Result::ok)
            .filter(|e| e.path().is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| extension.is_empty() || n.to_ascii_lowercase().ends_with(&wanted))
            .collect();
        names.sort();
        let prefix = if here {
            String::new()
        } else {
            format!("{}/", dir.trim_end_matches('/'))
        };
        Ok(names
            .into_iter()
            .map(|n| Dynamic::from(format!("{prefix}{n}")))
            .collect())
    }
}
