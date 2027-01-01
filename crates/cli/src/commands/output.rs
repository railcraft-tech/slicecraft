//! What a command produces, and how a front end delivers it.
//!
//! A command returns an [`Outcome`]: a [`Product`] that is not yet written,
//! notes for stderr, and an exit code. [`Outcome::deliver`] is the only code
//! that writes a product, so the CLI and MCP print and save it the same way.
//!
//! Large files (sliced prints, meshes) are not products: the commands that
//! make them stream them straight to disk and return a report.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use serde_json::Value;

/// What a front end prints or hands to MCP.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandOutput {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
    /// PNGs MCP returns as image content. The CLI writes them instead.
    pub images: Vec<Artifact>,
}

impl CommandOutput {
    pub fn error(code: i32, stderr: impl Into<String>) -> Self {
        Self {
            stdout: String::new(),
            stderr: stderr.into(),
            code,
            images: Vec::new(),
        }
    }

    fn take(&mut self, product: Product, frontend: Frontend, image_budget: &mut Option<usize>) {
        match product {
            Product::Nothing => {}
            Product::Text(text) | Product::Data { text, .. } => {
                if self.stdout.is_empty() {
                    self.stdout = text;
                } else {
                    self.print(&text);
                }
            }
            Product::Pictured { data, picture } => {
                self.take(*data, frontend, image_budget);
                self.take(*picture, frontend, image_budget);
            }
            Product::Many(items) => {
                for item in items {
                    self.take(item, frontend, image_budget);
                }
            }
            Product::File {
                artifact,
                target: Target::Inline,
            } if frontend == Frontend::Mcp => self.attach(*artifact, image_budget),
            Product::File { artifact, target } => match write_file(&artifact, &target) {
                Ok(Written::Stdout(text)) => self.print(&text),
                Ok(Written::Path(path, replaced)) => {
                    self.stderr.push_str(&written(&path, replaced))
                }
                Err(err) => self.fail(&format!("{err:#}")),
            },
        }
    }

    fn fail(&mut self, message: &str) {
        self.stderr.push_str(&format!("slicecraft: {message}\n"));
        if self.code == 0 {
            self.code = 1;
        }
    }

    fn print(&mut self, text: &str) {
        if !self.stdout.is_empty() && !self.stdout.ends_with('\n') {
            self.stdout.push('\n');
        }
        self.stdout.push_str(text);
    }

    fn attach(&mut self, artifact: Artifact, image_budget: &mut Option<usize>) {
        if artifact.media == MediaType::Png {
            let Some(remaining) = *image_budget else {
                return;
            };
            *image_budget = remaining.checked_sub(artifact.bytes.len());
            if image_budget.is_some() {
                self.images.push(artifact);
            } else {
                self.images.clear();
                self.fail(&format!(
                    "the images come to more than {} MiB. Ask for smaller ones (size, step) or save them instead",
                    MCP_IMAGE_BYTES >> 20
                ));
            }
        } else if let Some(text) = artifact.text() {
            self.print(text);
        } else {
            self.stderr.push_str(&format!(
                "{} ({} bytes) is not returned over MCP. Give an output path instead.\n",
                artifact.name,
                artifact.bytes.len()
            ));
        }
    }
}

/// MCP refuses images that add up to more than this.
const MCP_IMAGE_BYTES: usize = 8 << 20;

/// The `output` that returns a file in the response instead of writing it.
/// `./inline` names a file called inline.
pub const INLINE: &str = "inline";

/// Which front end receives a product and formats JSON for display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frontend {
    Cli,
    Mcp,
}

impl Frontend {
    /// Serialize in the report type's field order.
    pub fn json(self, data: &impl serde::Serialize) -> Result<String> {
        match self {
            Self::Cli => {
                let mut text = serde_json::to_string_pretty(data)?;
                text.push('\n');
                Ok(text)
            }
            Self::Mcp => Ok(serde_json::to_string(data)?),
        }
    }
}

/// Who uses a command's report.
#[derive(Clone, Copy)]
pub enum ReportTarget {
    Display(Frontend),
    Script,
}

impl ReportTarget {
    pub fn report(
        self,
        data: &impl serde::Serialize,
        json: bool,
        human: impl FnOnce() -> String,
    ) -> Result<Outcome> {
        let text = |frontend: Frontend| {
            if json {
                frontend.json(data)
            } else {
                Ok(human())
            }
        };
        match self {
            Self::Display(frontend) => Ok(Outcome::text(text(frontend)?)),
            Self::Script => Ok(Outcome::new(
                Product::Data {
                    value: serde_json::to_value(data)?,
                    // A failed script tool includes its report text in ToolError.
                    text: text(Frontend::Cli)?,
                },
                "",
                0,
            )),
        }
    }
}

/// What one command made, before anything is written.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub product: Product,
    /// What goes to stderr: progress, reports, warnings.
    pub notes: String,
    /// 0 ok, 1 failure, 2 usage or setup error.
    pub code: i32,
}

#[derive(Debug, Clone)]
pub enum Product {
    Nothing,
    /// Display text, including serialized JSON.
    Text(String),
    /// A script tool's data and the report text used in errors.
    Data {
        value: Value,
        text: String,
    },
    /// A file the command made but did not write.
    File {
        artifact: Box<Artifact>,
        target: Target,
    },
    /// Data and a picture of it. A front end delivers both; a script gets
    /// the data with the picture in its `picture`.
    Pictured {
        data: Box<Product>,
        picture: Box<Product>,
    },
    /// What a script emitted, in order.
    Many(Vec<Product>),
}

/// File contents in memory.
#[derive(Debug, Clone, PartialEq)]
pub struct Artifact {
    pub name: String,
    pub media: MediaType,
    pub bytes: Arc<[u8]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaType {
    Json,
    Text,
    Png,
    Binary,
}

impl MediaType {
    pub fn of_name(name: &str) -> Self {
        let ext = Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        match ext.as_str() {
            "json" => Self::Json,
            "png" => Self::Png,
            "txt" | "md" | "csv" | "yaml" | "yml" | "gcode" | "rhai" => Self::Text,
            _ => Self::Binary,
        }
    }

    pub fn is_text(self) -> bool {
        matches!(self, Self::Json | Self::Text)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Text => "text",
            Self::Png => "png",
            Self::Binary => "binary",
        }
    }
}

/// Where a file product goes when a front end writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// The command's default path, because `output` was not given.
    Default(PathBuf),
    /// `output` was given.
    Given(PathBuf),
    /// `output` was `-`.
    Stdout,
    /// Emitted by a script, or `output` was `inline`. MCP returns it; the
    /// CLI writes it under its name.
    Inline,
}

impl Target {
    /// [`Target::of`], refusing a path that is one of `inputs`.
    pub fn guarded(
        cwd: &Path,
        output: Option<&Path>,
        default: impl AsRef<Path>,
        inputs: &[&Path],
    ) -> Result<Self> {
        let target = Self::of(cwd, output, default);
        if let Self::Default(path) | Self::Given(path) = &target {
            refuse_overwrite(path, inputs)?;
        }
        Ok(target)
    }

    pub fn of(cwd: &Path, output: Option<&Path>, default: impl AsRef<Path>) -> Self {
        match output {
            Some(path) if path == Path::new("-") => Self::Stdout,
            Some(path) if path == Path::new(INLINE) => Self::Inline,
            Some(path) => Self::Given(place(cwd, path)),
            None => Self::Default(place(cwd, default.as_ref())),
        }
    }
}

impl Outcome {
    fn new(product: Product, notes: impl Into<String>, code: i32) -> Self {
        Self {
            product,
            notes: notes.into(),
            code,
        }
    }

    pub fn text(stdout: impl Into<String>) -> Self {
        let stdout = stdout.into();
        let product = if stdout.is_empty() {
            Product::Nothing
        } else {
            Product::Text(stdout)
        };
        Self::new(product, "", 0)
    }

    pub fn error(code: i32, stderr: impl Into<String>) -> Self {
        Self::new(Product::Nothing, stderr, code)
    }

    pub fn file(
        name: impl Into<String>,
        media: MediaType,
        bytes: impl Into<Arc<[u8]>>,
        target: Target,
    ) -> Self {
        let artifact = Artifact {
            name: name.into(),
            media,
            bytes: bytes.into(),
        };
        Self::new(
            Product::File {
                artifact: Box::new(artifact),
                target,
            },
            "",
            0,
        )
    }

    /// This data with a picture of it.
    pub fn with_picture(
        mut self,
        name: impl Into<String>,
        bytes: impl Into<Arc<[u8]>>,
        target: Target,
    ) -> Self {
        self.product = Product::Pictured {
            data: Box::new(self.product),
            picture: Box::new(Self::file(name, MediaType::Png, bytes, target).product),
        };
        self
    }

    /// Notes that come before the ones this outcome already has.
    pub fn after(mut self, notes: &str) -> Self {
        self.notes.insert_str(0, notes);
        self
    }

    pub fn from_result(result: Result<Self>) -> Self {
        result.unwrap_or_else(|err| Self::error(1, format!("slicecraft: {err:#}\n")))
    }

    /// Write or print the product. A file that cannot be written is exit code 1.
    pub fn deliver(self, frontend: Frontend) -> CommandOutput {
        let mut output = CommandOutput {
            stdout: String::new(),
            stderr: self.notes,
            code: self.code,
            images: Vec::new(),
        };
        output.take(self.product, frontend, &mut Some(MCP_IMAGE_BYTES));
        output
    }
}

impl Artifact {
    pub fn text(&self) -> Option<&str> {
        if self.media.is_text() {
            std::str::from_utf8(&self.bytes).ok()
        } else {
            None
        }
    }
}

pub enum Written {
    Stdout(String),
    /// The path, and whether a file was there before.
    Path(PathBuf, bool),
}

/// Write `artifact` to `target`. An inline artifact goes under its own name
/// in the current directory, which is the project directory on the CLI.
pub fn write_file(artifact: &Artifact, target: &Target) -> Result<Written> {
    let inline;
    let path = match target {
        Target::Stdout => {
            if !artifact.media.is_text() {
                bail!("{} output cannot be stdout", artifact.media.label());
            }
            let text = std::str::from_utf8(&artifact.bytes)
                .with_context(|| format!("{} is not UTF-8", artifact.name))?;
            return Ok(Written::Stdout(text.to_string()));
        }
        Target::Default(path) | Target::Given(path) => path,
        Target::Inline => {
            inline = std::env::current_dir()?.join(&artifact.name);
            &inline
        }
    };
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let replaced = path.exists();
    fs::write(path, &artifact.bytes).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(Written::Path(path.clone(), replaced))
}

/// The note for a written file, the same wherever a file is written.
pub fn wrote(path: &Path) -> String {
    format!("Wrote {}\n", path.display())
}

/// The note for a file written over `replaced` (whether one was there
/// before): `Replaced <path>` says an earlier file is gone.
pub fn written(path: &Path, replaced: bool) -> String {
    if replaced {
        format!("Replaced {}\n", path.display())
    } else {
        wrote(path)
    }
}

/// Refuse to write `output` over any file the command reads. Paths are
/// compared as the files they name, so `a/../x`, a symbolic link, or a hard
/// link to an input are caught as well as the same text.
pub fn refuse_overwrite(output: &Path, inputs: &[&Path]) -> Result<()> {
    let out = same_file_key(output);
    for input in inputs {
        let hit = match (&out, same_file_key(input)) {
            (Some(a), Some(b)) => *a == b,
            _ => false,
        } || canonical(output).is_some_and(|o| canonical(input).is_some_and(|i| o == i));
        if hit {
            bail!(
                "the output {} is {}, which this command reads: write to a new file",
                output.display(),
                input.display()
            );
        }
    }
    Ok(())
}

/// What makes two paths the same file: device and inode on Unix.
fn same_file_key(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = fs::metadata(path).ok()?;
        Some((m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// The canonical path, also for a file that does not exist yet.
fn canonical(path: &Path) -> Option<PathBuf> {
    if let Ok(p) = fs::canonicalize(path) {
        return Some(p);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    Some(fs::canonicalize(parent).ok()?.join(path.file_name()?))
}

/// Join `path` onto `cwd` when it is relative. `-` stays `-`.
pub fn place(cwd: &Path, path: &Path) -> PathBuf {
    if path == Path::new("-") || path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

/// A fresh directory that is removed when it goes out of scope.
pub struct ScratchDir(PathBuf);

impl ScratchDir {
    pub fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("slicecraft-{label}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).ok();
        Self(path)
    }

    pub fn join(&self, name: impl AsRef<Path>) -> PathBuf {
        self.0.join(name)
    }
}

impl std::ops::Deref for ScratchDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_input_cannot_be_the_output_by_any_name() {
        let dir = ScratchDir::new("overwrite");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.3mf"), b"x").unwrap();
        let input = dir.join("a.3mf");
        assert!(refuse_overwrite(&dir.join("sub/../a.3mf"), &[&input]).is_err());
        assert!(refuse_overwrite(&dir.join("b.3mf"), &[&input]).is_ok());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&input, dir.join("link.3mf")).unwrap();
            assert!(refuse_overwrite(&dir.join("link.3mf"), &[&input]).is_err());
            fs::hard_link(&input, dir.join("hard.3mf")).unwrap();
            assert!(refuse_overwrite(&dir.join("hard.3mf"), &[&input]).is_err());
        }
    }

    #[test]
    fn reports_keep_typed_field_order_in_cli_and_mcp_json() {
        #[derive(serde::Serialize)]
        struct Report {
            z: &'static str,
            a: [f64; 1],
        }
        let data = Report {
            z: "x \" { , \\",
            a: [1.5],
        };
        let print = |frontend| {
            ReportTarget::Display(frontend)
                .report(&data, true, || unreachable!())
                .unwrap()
                .deliver(frontend)
                .stdout
        };
        let (cli, mcp) = (print(Frontend::Cli), print(Frontend::Mcp));
        assert_eq!(
            cli,
            format!("{}\n", serde_json::to_string_pretty(&data).unwrap())
        );
        assert_eq!(mcp, r#"{"z":"x \" { , \\","a":[1.5]}"#);
        let script = ReportTarget::Script
            .report(&data, true, || unreachable!())
            .unwrap();
        let Product::Data { value, text } = script.product else {
            panic!("expected structured data");
        };
        assert_eq!(value, serde_json::from_str::<Value>(&mcp).unwrap());
        assert_eq!(text, cli);
    }

    #[test]
    fn files_go_to_their_target_and_binary_refuses_stdout() {
        let dir = ScratchDir::new("deliver");
        let target = Target::of(&dir, Some(Path::new("out/x.json")), "d.json");
        let out =
            Outcome::file("d.json", MediaType::Json, b"{}".to_vec(), target).deliver(Frontend::Cli);
        assert_eq!(out.code, 0, "{}", out.stderr);
        assert_eq!(fs::read(dir.join("out/x.json")).unwrap(), b"{}");
        let png = Outcome::file("x.png", MediaType::Png, vec![1, 2], Target::Stdout)
            .deliver(Frontend::Cli);
        assert_eq!(png.code, 1);
        let inline = Outcome::file("x.png", MediaType::Png, vec![1, 2], Target::Inline)
            .deliver(Frontend::Mcp);
        assert_eq!(inline.images.len(), 1);
    }

    #[test]
    fn exceeding_the_inline_image_budget_discards_all_images_once() {
        let png = |len| {
            Outcome::file("preview.png", MediaType::Png, vec![0; len], Target::Inline).product
        };
        let exact =
            Outcome::new(Product::Many(vec![png(MCP_IMAGE_BYTES)]), "", 0).deliver(Frontend::Mcp);
        assert_eq!(exact.images.len(), 1);

        let items = vec![
            png(MCP_IMAGE_BYTES),
            Product::Many(vec![png(1), png(MCP_IMAGE_BYTES + 1)]),
            png(1),
            Product::Text("report".into()),
        ];
        let exceeded = Outcome::new(Product::Many(items), "", 0).deliver(Frontend::Mcp);
        assert_eq!(exceeded.code, 1);
        assert!(exceeded.images.is_empty());
        assert_eq!(exceeded.stderr.lines().count(), 1);
        assert!(exceeded.stderr.contains("more than 8 MiB"));
        assert_eq!(exceeded.stdout, "report");
    }
}
