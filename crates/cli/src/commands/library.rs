//! `library providers`, `library search`, `library files`, and `library
//! fetch`: models from online libraries (Printables, MakerWorld,
//! Thingiverse, Cults3D, Meshy, PrintStash).

use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::Args;
use serde::Deserialize;
use slicecraft_application::config::Config;
use slicecraft_application::library::{
    self, Credentials, FetchReport, FetchedFile, DEFAULT_CACHE_HOURS, DEFAULT_OUTPUT,
    DEFAULT_SECRETS, SECRETS_ENV,
};
use slicecraft_application::ports::{ModelLibrary, PrintDetails, RemoteModel, RemoteSummary};
use slicecraft_application::task::Task;
use slicecraft_library::Cache;

use super::args::OutputFormat;
use super::files::Files;
use super::load_config;
use super::output::{place, refuse_overwrite, written, Outcome};

#[derive(Debug, Clone, Default, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProvidersArgs {
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchArgs {
    /// Words to look for.
    pub query: String,
    /// Providers to ask; defaults to every one whose search has what it
    /// needs.
    #[arg(long)]
    #[serde(default)]
    pub provider: Vec<String>,
    /// Hits per provider, 1 to 50; defaults to 10.
    #[arg(long)]
    pub limit: Option<usize>,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilesArgs {
    /// A model page URL, or PROVIDER:ID (meshy:TASK_ID, printstash:42).
    pub model: String,
    /// Ask the provider again instead of using a cached reply.
    #[arg(long)]
    #[serde(default)]
    pub refresh: bool,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FetchArgs {
    /// A model page URL, or PROVIDER:ID.
    pub model: String,
    /// Directory for the files. Defaults to <library.output>/<provider>-<id>.
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    /// Name patterns (* and ?) of the files to take; defaults to every model
    /// file (STL, 3MF, OBJ, STEP, ...).
    #[arg(long)]
    #[serde(default)]
    pub file: Vec<String>,
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

/// The libraries with their credentials, and what reading them noted.
struct Libraries {
    config: Config,
    all: Vec<Box<dyn ModelLibrary>>,
    credentials: Arc<Credentials>,
    /// Files the command read: no download may replace them.
    read: Vec<PathBuf>,
    notes: String,
}

/// How a command uses the cache of provider replies.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cached {
    /// Recent replies answer; new ones are kept.
    Read,
    /// Always ask; keep the new replies.
    Refresh,
    /// No cache.
    Off,
}

fn libraries(cwd: &Path, cached: Cached) -> Result<Libraries> {
    let config = load_config(cwd)?;
    let hours = config.library.cache_hours.unwrap_or(DEFAULT_CACHE_HOURS);
    let cache = Cache::user_dir()
        .filter(|_| cached != Cached::Off && hours > 0.0)
        .map(|dir| {
            Cache::new(
                dir,
                Duration::from_secs_f64(hours * 3600.0),
                cached == Cached::Read,
            )
        });
    let mut read = vec![cwd.join("slicecraft.yaml")];
    let secrets = secrets_path(std::env::var_os(SECRETS_ENV), std::env::var_os("HOME"))?;
    let (text, notes) = match secrets.as_deref().map(fs::read_to_string) {
        Some(Ok(text)) => (Some(text), exposed(secrets.as_deref().unwrap_or(cwd))),
        None => (None, String::new()),
        Some(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => (None, String::new()),
        Some(Err(e)) => {
            let path = secrets.unwrap_or_default();
            return Err(e).with_context(|| format!("cannot read {}", path.display()));
        }
    };
    let shown = secrets
        .as_ref()
        .map_or(format!("~/{DEFAULT_SECRETS}"), |p| p.display().to_string());
    read.extend(secrets);
    let credentials = Arc::new(Credentials::new(&shown, text.as_deref(), |name| {
        std::env::var(name).ok()
    })?);
    Ok(Libraries {
        config,
        all: slicecraft_library::libraries(credentials.clone(), cache),
        credentials,
        read,
        notes,
    })
}

/// `SLICECRAFT_SECRETS`, else the default under the home directory; none
/// without either. The variable must be absolute: relative to a project,
/// a cloned project could bring its own file and with it a provider `url`.
fn secrets_path(
    given: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> Result<Option<PathBuf>> {
    Ok(match (given.filter(|g| !g.is_empty()), home) {
        (Some(given), _) => {
            let path = PathBuf::from(given);
            if !path.is_absolute() {
                anyhow::bail!(
                    "{SECRETS_ENV} must be an absolute path, not {}",
                    path.display()
                );
            }
            Some(path)
        }
        (None, Some(home)) => Some(PathBuf::from(home).join(DEFAULT_SECRETS)),
        (None, None) => None,
    })
}

/// A warning when users other than the owner may read the secrets file.
fn exposed(path: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o077 != 0) {
            return format!(
                "Warning: other users can read {0}; chmod 600 {0}\n",
                path.display()
            );
        }
    }
    let _ = path;
    String::new()
}

pub fn providers(cwd: &Path, files: &Files, args: &ProvidersArgs) -> Outcome {
    Outcome::from_result((|| {
        let libs = libraries(cwd, Cached::Off)?;
        let report = library::providers(&libs.all, &libs.credentials);
        let outcome = files.report(&report, args.format.is_json(), || {
            report
                .iter()
                .map(|p| {
                    let credentials: Vec<_> = p
                        .credentials
                        .iter()
                        .map(|c| format!("{} {}", c.env, if c.set { "set" } else { "not set" }))
                        .collect();
                    let site = if p.site.is_empty() { "no url" } else { &p.site };
                    format!(
                        "{:<12} {site}\n             {}\n             {}\n",
                        p.name,
                        p.about,
                        credentials.join(", ")
                    )
                })
                .collect()
        })?;
        Ok(outcome.after(&libs.notes))
    })())
}

pub fn search(cwd: &Path, files: &Files, args: &SearchArgs) -> Outcome {
    Outcome::from_result((|| {
        let libs = libraries(cwd, Cached::Off)?;
        let report = library::search(
            &libs.all,
            &libs.credentials,
            &args.query,
            &args.provider,
            args.limit,
        )?;
        let failed = report.none_answered();
        let outcome = files.report(&report, args.format.is_json(), || {
            let mut out: String = report.hits.iter().map(summary_text).collect();
            if failed {
                out += "No provider answered.\n";
            } else if report.hits.is_empty() {
                out += &format!("Nothing found for \"{}\".\n", report.query);
            }
            for note in &report.skipped {
                out += &format!("skipped {}: {}\n", note.provider, note.message);
            }
            for note in &report.errors {
                out += &format!("failed {}: {}\n", note.provider, note.message);
            }
            out
        })?;
        Ok(Outcome {
            code: if failed { 1 } else { 0 },
            ..outcome.after(&libs.notes)
        })
    })())
}

pub fn files(cwd: &Path, files: &Files, args: &FilesArgs) -> Outcome {
    Outcome::from_result((|| {
        let cached = if args.refresh {
            Cached::Refresh
        } else {
            Cached::Read
        };
        let libs = libraries(cwd, cached)?;
        let (library, id) = library::resolve(&libs.all, &args.model)?;
        let model = library.model(&id)?;
        let outcome = files.report(&model, args.format.is_json(), || {
            let mut out = model_text(&model);
            for f in &model.files {
                out += &format!(
                    "  {}{}{}\n",
                    f.name,
                    size_text(f.size),
                    dimensions(f.size_mm)
                );
                if !f.print.is_empty() {
                    out += &format!("    {}\n", print_text(&f.print));
                }
            }
            out
        })?;
        Ok(outcome.after(&libs.notes))
    })())
}

pub fn fetch(cwd: &Path, files: &Files, args: &FetchArgs) -> Outcome {
    let task = files.task();
    Outcome::from_result((|| {
        // Links and counts must be fresh; the reply is kept for later.
        let libs = libraries(cwd, Cached::Refresh)?;
        let (library, id) = library::resolve(&libs.all, &args.model)?;
        let model = library.model(&id)?;
        let chosen = library::select(&model, &args.file)?;
        let directory = match &args.output {
            Some(dir) => place(cwd, dir),
            None => place(
                cwd,
                Path::new(
                    libs.config
                        .library
                        .output
                        .as_deref()
                        .unwrap_or(DEFAULT_OUTPUT),
                ),
            )
            .join(library::model_directory(&model)),
        };
        let created = !directory.exists();
        fs::create_dir_all(&directory)
            .with_context(|| format!("cannot make {}", directory.display()))?;
        let read: Vec<&Path> = libs.read.iter().map(PathBuf::as_path).collect();
        let mut notes = libs.notes.clone();
        let mut downloaded = Vec::new();
        for (file, name) in chosen.iter().zip(library::file_names(&chosen)) {
            let path = directory.join(&name);
            let replaced = path.exists();
            task.stage(&format!("downloading {name}{}", size_text(file.size)));
            let fetched = refuse_overwrite(&path, &read)
                .and_then(|()| download(&path, task, |to| library.download(file, to)));
            let bytes = match fetched {
                Ok(bytes) => bytes,
                // What was written stays, and its notes with the error.
                Err(e) => {
                    if created && downloaded.is_empty() {
                        let _ = fs::remove_dir(&directory);
                    }
                    return Ok(Outcome::error(1, format!("slicecraft: {e:#}\n")).after(&notes));
                }
            };
            notes += &written(&path, replaced);
            if file.size.is_some_and(|size| size != bytes) {
                notes += &format!(
                    "Warning: {} has {bytes} bytes; {} listed {}\n",
                    path.display(),
                    model.summary.provider,
                    file.size.unwrap_or_default()
                );
            }
            downloaded.push(FetchedFile {
                name: file.name.clone(),
                path: path.display().to_string(),
                bytes,
                replaced,
                readable: library::readable(&name),
            });
        }
        let report = FetchReport {
            directory: directory.display().to_string(),
            model,
            files: downloaded,
        };
        let outcome = files.report(&report, args.format.is_json(), || {
            let mut out = model_text(&report.model);
            for f in &report.files {
                let reads = if f.readable {
                    ""
                } else {
                    ", not read by slicecraft"
                };
                out += &format!("  {}{}{reads}\n", f.path, size_text(Some(f.bytes)));
            }
            out
        })?;
        Ok(outcome.after(&notes))
    })())
}

/// A file that takes no more once its task should stop, which ends the
/// download writing to it.
struct Stoppable<'a> {
    to: BufWriter<fs::File>,
    task: &'a Task,
}

impl Write for Stoppable<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.task.check().map_err(std::io::Error::other)?;
        self.to.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.to.flush()
    }
}

/// Stream into a `.part` file beside `path` and rename it into place, so a
/// failed download leaves no half-written file.
fn download(
    path: &Path,
    task: &Task,
    write: impl FnOnce(&mut dyn Write) -> Result<u64>,
) -> Result<u64> {
    // A new file of this process's own: never one a project planted (a
    // link elsewhere), nor one a concurrent download writes.
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let part = path.with_file_name(format!(".{name}.{}-{n}.part", std::process::id()));
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part)
        .with_context(|| format!("cannot write {}", part.display()))?;
    let result = (|| {
        let mut out = Stoppable {
            to: BufWriter::new(file),
            task,
        };
        let bytes = write(&mut out)?;
        out.flush()?;
        drop(out);
        fs::rename(&part, path).with_context(|| format!("cannot write {}", path.display()))?;
        Ok(bytes)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

/// `Title (provider:id) by author, licence, size, counts, price` and the
/// page.
fn summary_text(s: &RemoteSummary) -> String {
    let mut out = format!("{} ({}:{})", s.title, s.provider, s.id);
    if let Some(author) = &s.author {
        out += &format!(" by {author}");
    }
    let mut facts: Vec<String> = s.license.iter().cloned().collect();
    if let Some([x, y, z]) = s.size_mm {
        facts.push(format!("{x:.0} x {y:.0} x {z:.0} mm"));
    }
    facts.extend(s.likes.map(|n| format!("{n} likes")));
    facts.extend(s.downloads.map(|n| format!("{n} downloads")));
    facts.extend(s.price.clone());
    if !facts.is_empty() {
        out += &format!(", {}", facts.join(", "));
    }
    out.push('\n');
    for line in [&s.url, &s.thumbnail].into_iter().flatten() {
        out += &format!("  {line}\n");
    }
    out
}

fn model_text(model: &RemoteModel) -> String {
    let mut out = summary_text(&model.summary);
    if let Some(remixes) = model.remixes {
        out += match remixes {
            true => "  the license allows changed versions\n",
            false => "  the license forbids changed versions\n",
        };
    }
    if let Some(description) = &model.description {
        out += &format!("  {description}\n");
    }
    if !model.tags.is_empty() {
        out += &format!("  tags: {}\n", model.tags.join(", "));
    }
    if !model.print.is_empty() {
        out += &format!("  {}\n", print_text(&model.print));
    }
    if let Some(note) = &model.note {
        out += &format!("  {note}\n");
    }
    out
}

/// `print: 0.2 mm layers, 0.4 mm nozzle, ...` in one line.
fn print_text(p: &PrintDetails) -> String {
    let mm = |v: Option<f64>, what: &str| v.map(|v| format!("{v} mm {what}"));
    let yes =
        |v: Option<bool>, what: &str| v.map(|v| format!("{what} {}", if v { "yes" } else { "no" }));
    let mut facts: Vec<String> = [
        mm(p.layer_height_mm, "layers"),
        mm(p.nozzle_mm, "nozzle"),
        p.infill_percent.map(|v| format!("{v}% infill")),
        yes(p.supports, "supports"),
        yes(p.rafts, "raft"),
        p.parts.map(|n| format!("{n} parts")),
        p.print_time_s
            .map(|s| format!("{}h{:02}", s / 3600, s % 3600 / 60)),
        p.filament_g.map(|g| format!("{g:.0} g")),
        p.printer.clone(),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !p.materials.is_empty() {
        facts.push(p.materials.join("/"));
    }
    facts.extend(p.other.iter().map(|(k, v)| format!("{k}: {v}")));
    format!("print: {}", facts.join(", "))
}

fn dimensions(size_mm: Option<[f64; 3]>) -> String {
    size_mm.map_or(String::new(), |[x, y, z]| {
        format!(", {x:.0} x {y:.0} x {z:.0} mm")
    })
}

fn size_text(bytes: Option<u64>) -> String {
    match bytes {
        Some(b) if b >= 1 << 20 => format!(" ({:.1} MB)", b as f64 / (1 << 20) as f64),
        Some(b) if b >= 1 << 10 => format!(" ({:.1} kB)", b as f64 / 1024.0),
        Some(b) => format!(" ({b} B)"),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_download_leaves_nothing_behind() {
        let dir = crate::commands::output::ScratchDir::new("library-download");
        let path = dir.join("a.stl");
        let e = download(&path, &Task::FREE, |to| {
            to.write_all(b"half")?;
            anyhow::bail!("connection lost")
        });
        assert!(e.is_err());
        assert_eq!(fs::read_dir(&*dir).unwrap().count(), 0);
        let solid = |to: &mut dyn Write| Ok(to.write(b"solid")? as u64);
        let given_up = Task::default().cancelled_by(Arc::new(|| true));
        let e = download(&path, &given_up, solid).unwrap_err();
        assert!(format!("{e:#}").contains("cancelled"), "{e:#}");
        assert_eq!(fs::read_dir(&*dir).unwrap().count(), 0);
        assert_eq!(download(&path, &Task::FREE, solid).unwrap(), 5);
        assert_eq!(fs::read(&path).unwrap(), b"solid");
    }

    #[test]
    fn the_secrets_file_is_named_by_the_environment_or_at_home() {
        let path = |given: Option<&str>, home: Option<&str>| {
            secrets_path(given.map(Into::into), home.map(Into::into))
        };
        assert_eq!(
            path(Some("/etc/s.json"), None).unwrap(),
            Some("/etc/s.json".into())
        );
        assert_eq!(
            path(Some(""), Some("/h")).unwrap(),
            Some("/h/.slicecraft/secrets.json".into())
        );
        assert_eq!(path(None, None).unwrap(), None);
        // Relative to a project, a cloned project could name its own file.
        let e = path(Some("s.json"), Some("/h")).unwrap_err().to_string();
        assert!(e.contains("absolute"), "{e}");
    }

    #[cfg(unix)]
    #[test]
    fn a_secrets_file_others_can_read_is_reported() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::commands::output::ScratchDir::new("library-secrets");
        let file = dir.join("s.json");
        fs::write(&file, "{}").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(exposed(&file).contains("chmod 600"));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(exposed(&file), "");
    }
}
