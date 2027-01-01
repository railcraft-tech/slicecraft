//! Rhai scripts that call the command registry.
//!
//! Every name a script can use is on the allowlist in [`api`], and each one
//! is documented in `docs/user-guide/scripting-api/`.

mod api;
mod convert;
mod engine;
mod helpers;
pub mod reference;
mod tools;
mod values;

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use rhai::{Dynamic, EvalAltResult, Position, Scope};
use slicecraft_application::task::Task;

use crate::commands::files::Memory;
use crate::commands::output::{
    write_file, written, Artifact, Frontend, Outcome, Product, ScratchDir, Target, Written,
};

pub use api::describe;
pub use engine::Limits;

/// One script run.
pub struct Request {
    pub source: String,
    /// `import "x"` reads `x.rhai` from here.
    pub imports: PathBuf,
    pub args: serde_json::Map<String, serde_json::Value>,
    pub limits: Limits,
    /// Emitted files are also written here.
    pub output_dir: Option<PathBuf>,
    pub frontend: Frontend,
    /// Who the run is for: it hears a line after each tool call, and can
    /// stop the script and the tool it is in.
    pub task: Task,
}

/// Rhai recurses on the native stack; an MCP blocking thread has 2 MiB.
const SCRIPT_STACK: usize = 256 << 20;

/// Run `request` in `cwd` on a thread of its own. Compile errors are code 2;
/// runtime errors, a failed tool, and the time limit are code 1.
pub fn run(cwd: &Path, request: Request) -> Outcome {
    let cwd = cwd.to_path_buf();
    let worker = std::thread::Builder::new()
        .name("slicecraft-script".into())
        .stack_size(SCRIPT_STACK)
        .spawn(move || run_here(&cwd, request));
    match worker {
        Ok(handle) => handle.join().unwrap_or_else(|panic| {
            let why = panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(ToString::to_string))
                .unwrap_or_else(|| "no message".into());
            Outcome::error(1, format!("slicecraft: script: the run crashed: {why}\n"))
        }),
        Err(err) => Outcome::error(1, format!("slicecraft: script: cannot start: {err}\n")),
    }
}

fn run_here(cwd: &Path, request: Request) -> Outcome {
    let args = match rhai::serde::to_dynamic(serde_json::Value::Object(request.args)) {
        Ok(args) => args,
        Err(err) => return Outcome::error(2, format!("slicecraft: script: ARGS: {err}\n")),
    };
    // The tools a script calls end with it: the time limit is theirs too.
    let task = request.task.within(request.limits.timeout);
    let session = Rc::new(Session::new(
        cwd,
        request.frontend,
        request.output_dir,
        task,
    ));
    let outcome = {
        let engine = engine::build(&session, &request.limits, &request.imports);
        match engine.compile(&request.source) {
            Err(err) => return Outcome::error(2, format!("slicecraft: script: {err}\n")),
            Ok(ast) => {
                let mut scope = Scope::new();
                scope.push_constant(api::constant("ARGS"), args);
                engine.eval_ast_with_scope::<Dynamic>(&mut scope, &ast)
            }
        }
    };
    let code = match outcome.and_then(|value| session.emit(value)) {
        Ok(()) => 0,
        Err(err) => {
            session.note(&error_text(&err, &request.source, &request.limits));
            1
        }
    };
    session.finish(code)
}

/// What one run shares between the functions registered for it.
pub struct Session {
    cwd: PathBuf,
    frontend: Frontend,
    spent: Cell<usize>,
    output_dir: Option<PathBuf>,
    scratch: ScratchDir,
    next_file: Cell<u32>,
    printed: RefCell<String>,
    notes: RefCell<String>,
    emitted: RefCell<Vec<Product>>,
    names: RefCell<BTreeSet<String>>,
    /// Projects the run holds under `mem:` names.
    pub memory: Memory,
    /// Hears a line after each tool call, and says when to stop.
    pub task: Task,
    /// Tool calls so far.
    pub calls: Cell<u32>,
}

/// What a run may make in files and collected output.
const OUTPUT_BUDGET: usize = 512 << 20;

impl Session {
    fn new(cwd: &Path, frontend: Frontend, output_dir: Option<PathBuf>, task: Task) -> Self {
        Self {
            cwd: cwd.to_path_buf(),
            frontend,
            spent: Cell::new(0),
            output_dir,
            scratch: ScratchDir::new("script"),
            next_file: Cell::new(0),
            printed: RefCell::new(String::new()),
            notes: RefCell::new(String::new()),
            emitted: RefCell::new(Vec::new()),
            names: RefCell::new(BTreeSet::new()),
            memory: Memory::default(),
            task,
            calls: Cell::new(0),
        }
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// A path a script names, inside the project directory. An absolute path,
    /// one that climbs out with `..`, or one that leaves through a symbolic
    /// link is refused.
    pub fn path(&self, path: &str) -> Result<PathBuf, String> {
        let relative = Path::new(path);
        let escapes = relative.components().any(|part| {
            !matches!(
                part,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        });
        if escapes || path.is_empty() {
            return Err(format!(
                "'{path}' is not a path inside the project directory"
            ));
        }
        let joined = self.cwd.join(relative);
        // A symbolic link inside the directory may point out of it: check
        // where the deepest existing part of the path really is.
        let root =
            std::fs::canonicalize(&self.cwd).map_err(|e| format!("{}: {e}", self.cwd.display()))?;
        let mut existing = joined.as_path();
        while !existing.exists() {
            match existing.parent() {
                Some(p) => existing = p,
                None => break,
            }
        }
        let real = std::fs::canonicalize(existing).map_err(|e| format!("{path}: {e}"))?;
        if !real.starts_with(&root) {
            return Err(format!(
                "'{path}' leads out of the project directory through a link"
            ));
        }
        Ok(joined)
    }

    pub fn charge(&self, bytes: usize) -> Result<(), String> {
        let spent = self.spent.get().saturating_add(bytes);
        if spent > OUTPUT_BUDGET {
            return Err(format!(
                "the run made more than {} MiB of files and output",
                OUTPUT_BUDGET >> 20
            ));
        }
        self.spent.set(spent);
        Ok(())
    }

    fn print(&self, line: &str) {
        if self.frontend == Frontend::Cli {
            println!("{line}");
        } else if self.charge(line.len() + 1).is_ok() {
            let mut printed = self.printed.borrow_mut();
            printed.push_str(line);
            printed.push('\n');
        }
    }

    fn note(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut notes = self.notes.borrow_mut();
        notes.push_str(text);
        if !text.ends_with('\n') {
            notes.push('\n');
        }
    }

    /// Write `artifact` into the run's scratch directory and return its path,
    /// so a command that takes a path can read it.
    fn materialize(&self, artifact: &Artifact) -> Result<PathBuf, String> {
        let n = self.next_file.get();
        self.next_file.set(n + 1);
        let dir = self.scratch.join(n.to_string());
        let path = dir.join(file_name(&artifact.name));
        std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::write(&path, &artifact.bytes))
            .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
        Ok(path)
    }

    fn emit(&self, value: Dynamic) -> Result<(), Box<EvalAltResult>> {
        if convert::holds_files(&value) {
            // A map's data first, then its files.
            let items = if value.is_map() {
                let (files, data): (rhai::Map, rhai::Map) = value
                    .cast::<rhai::Map>()
                    .into_iter()
                    .partition(|(_, v)| v.is::<Artifact>());
                std::iter::once(data.into())
                    .chain(files.into_values())
                    .collect()
            } else {
                value.cast::<rhai::Array>()
            };
            for item in items {
                self.emit(item)?;
            }
            return Ok(());
        }
        let fail = |err: String| runtime(err, Position::NONE);
        let product = match convert::emitted(value, self.frontend).map_err(fail)? {
            Product::Nothing => return Ok(()),
            Product::File { mut artifact, .. } => {
                self.charge(artifact.bytes.len()).map_err(fail)?;
                artifact.name = self.unique_name(&artifact.name);
                Product::File {
                    target: self.emitted_target(&artifact).map_err(fail)?,
                    artifact,
                }
            }
            other => other,
        };
        self.emitted.borrow_mut().push(product);
        Ok(())
    }

    fn emitted_target(&self, artifact: &Artifact) -> Result<Target, String> {
        let Some(dir) = &self.output_dir else {
            return Ok(Target::Inline);
        };
        let path = dir.join(&artifact.name);
        if self.frontend == Frontend::Cli {
            return Ok(Target::Given(path));
        }
        if let Written::Path(path, replaced) =
            write_file(artifact, &Target::Given(path.clone())).map_err(|err| format!("{err:#}"))?
        {
            self.note(&written(&path, replaced));
        }
        Ok(Target::Inline)
    }

    fn unique_name(&self, name: &str) -> String {
        let mut names = self.names.borrow_mut();
        let name = file_name(name);
        let path = Path::new(&name);
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let ext = path
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default();
        let mut candidate = name.clone();
        let mut n = 2;
        while names.contains(&candidate) {
            candidate = format!("{stem}-{n}{ext}");
            n += 1;
        }
        names.insert(candidate.clone());
        candidate
    }

    fn finish(&self, code: i32) -> Outcome {
        let unsaved = self.memory.unsaved();
        if !unsaved.is_empty() {
            self.note(&format!(
                "warning: memory projects not saved, now gone: {}. fdm_save writes one to a file\n",
                unsaved.join(", ")
            ));
        }
        let mut products = Vec::new();
        let printed = self.printed.take();
        if !printed.is_empty() {
            products.push(Product::Text(printed));
        }
        products.extend(self.emitted.take());
        Outcome {
            product: Product::Many(products),
            notes: self.notes.take(),
            code,
        }
    }
}

/// The last part of `name`, so a file name never names a directory.
pub fn file_name(name: &str) -> String {
    Path::new(name)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "file".into())
}

pub fn fail(message: impl std::fmt::Display) -> Box<EvalAltResult> {
    runtime(message.to_string(), Position::NONE)
}

pub fn runtime(message: impl Into<String>, position: Position) -> Box<EvalAltResult> {
    EvalAltResult::ErrorRuntime(Dynamic::from(message.into()), position).into()
}

fn error_text(outer: &EvalAltResult, source: &str, limits: &Limits) -> String {
    let mut err = outer;
    while let EvalAltResult::ErrorInFunctionCall(_, _, inner, _)
    | EvalAltResult::ErrorInModule(_, inner, _) = err
    {
        err = inner;
    }
    let message = match err {
        // The engine stops a script only when its task is stopped.
        EvalAltResult::ErrorTerminated(why, _) => {
            format!("stopped: {why} (limit {} s)", limits.timeout.as_secs())
        }
        EvalAltResult::ErrorRuntime(value, _) => match value.read_lock::<rhai::Map>() {
            Some(map) if map.contains_key("message") => map["message"].to_string(),
            _ => value.to_string(),
        },
        other => {
            let text = other.to_string();
            let suffix = format!(" ({})", other.position());
            text.strip_suffix(&suffix).unwrap_or(&text).to_string()
        }
    };
    let position = outer.position();
    let mut text = format!("slicecraft: script: {}", message.trim_end());
    if let Some(line) = position.line() {
        text.push_str(&format!(" (line {line})"));
        if let Some(code) = source.lines().nth(line - 1) {
            text.push_str(&format!("\n  {}", code.trim_end()));
        }
    }
    text.push('\n');
    text
}

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(300);

#[cfg(test)]
mod tests;
