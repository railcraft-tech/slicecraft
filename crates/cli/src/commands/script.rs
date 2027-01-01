//! `script run`, `script list`, `script api`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context};
use clap::Args;
use serde::Deserialize;
use slicecraft_application::task::Task;

use super::args::OutputFormat;
use super::files::Files;
use super::load_config;
use super::output::{place, Frontend, Outcome};
use crate::script;

#[derive(Debug, Clone, Default, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunArgs {
    /// Script source.
    #[arg(long)]
    pub code: Option<String>,
    /// A .rhai file.
    pub file: Option<PathBuf>,
    /// A script named under scripts in slicecraft.yaml.
    #[arg(long)]
    pub name: Option<String>,
    /// Values the script reads as ARGS (MCP and scripts).
    #[arg(skip)]
    #[serde(default)]
    pub args: Option<serde_json::Map<String, serde_json::Value>>,
    /// Values for ARGS as key=value; the value is JSON when it parses.
    #[arg(long = "arg", value_name = "KEY=VALUE")]
    #[serde(skip)]
    pub arg: Vec<String>,
    /// Seconds before the run stops. Defaults to 300.
    #[arg(long)]
    pub timeout: Option<u64>,
    /// Also write emitted files here.
    #[arg(long)]
    pub output_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, Default, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListArgs {
    /// human or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

/// One script named in `slicecraft.yaml`.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct ScriptEntry {
    /// What `script run --name` and `script_run` take.
    pub name: String,
    /// The .rhai file, relative to the working directory.
    pub file: String,
    /// What the script does, from slicecraft.yaml.
    pub description: String,
}

#[derive(Debug, Clone, Default, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReferenceArgs {
    /// One tool, function, type, data structure, or entry. None: the index.
    pub object: Option<String>,
    /// Every entry in full instead of the index.
    #[arg(long)]
    #[serde(default)]
    pub all: bool,
    /// Also list Rhai's built-in functions.
    #[arg(long)]
    #[serde(default)]
    pub builtins: bool,
    /// human (Markdown) or json.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Default, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiArgs {
    /// An entry from the index, or a tool name.
    pub object: Option<String>,
}

/// Run a script for `task`, which hears a line after each tool call.
pub fn run(cwd: &Path, args: &RunArgs, frontend: Frontend, task: &Task) -> Outcome {
    let request = (|| {
        let (source, imports) = match (&args.code, &args.file, &args.name) {
            (Some(code), None, None) => (code.clone(), cwd.to_path_buf()),
            (None, Some(file), None) => {
                let path = place(cwd, file);
                let text = std::fs::read_to_string(&path)
                    .with_context(|| format!("cannot read {}", path.display()))?;
                (text, path.parent().unwrap_or(cwd).to_path_buf())
            }
            (None, None, Some(name)) => {
                let config = load_config(cwd)?;
                let named = config.scripts.get(name).with_context(|| {
                    format!(
                        "no script '{name}' in slicecraft.yaml. Named: {}",
                        config
                            .scripts
                            .keys()
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })?;
                let path = place(cwd, Path::new(&named.file));
                let text = std::fs::read_to_string(&path)
                    .with_context(|| format!("cannot read {}", path.display()))?;
                (text, path.parent().unwrap_or(cwd).to_path_buf())
            }
            _ => bail!("give exactly one of code, file, or name"),
        };
        let mut limits = script::Limits::default();
        if let Some(t) = args.timeout {
            limits.timeout = Duration::from_secs(t.max(1));
        }
        let mut values = args.args.clone().unwrap_or_default();
        values.extend(super::args::parse_pairs(&args.arg)?);
        Ok(script::Request {
            source,
            imports,
            args: values,
            limits,
            output_dir: args.output_dir.as_ref().map(|d| place(cwd, d)),
            frontend,
            task: task.clone(),
        })
    })();
    match request {
        Ok(request) => script::run(cwd, request),
        Err(err) => Outcome::error(2, format!("slicecraft: script: {err:#}\n")),
    }
}

pub fn list(cwd: &Path, files: &Files, args: &ListArgs) -> Outcome {
    Outcome::from_result((|| {
        let config = load_config(cwd)?;
        let scripts: Vec<ScriptEntry> = config
            .scripts
            .iter()
            .map(|(name, s)| ScriptEntry {
                name: name.clone(),
                file: s.file.clone(),
                description: s.description.clone(),
            })
            .collect();
        files.report(&scripts, args.format.is_json(), || {
            if scripts.is_empty() {
                return "no scripts under scripts in slicecraft.yaml\n".into();
            }
            config
                .scripts
                .iter()
                .map(|(name, s)| format!("{name:<20} {} {}\n", s.file, s.description))
                .collect()
        })
    })())
}

pub fn api(_cwd: &Path, args: &ApiArgs) -> Outcome {
    Outcome::from_result(script::describe(args.object.as_deref()))
}

pub fn reference(cwd: &Path, files: &Files, args: &ReferenceArgs) -> Outcome {
    Outcome::from_result((|| {
        if args.all && args.object.is_some() {
            bail!("object names one entry, all prints every one: give one of them");
        }
        let mut reference = script::reference::build(cwd, args.object.as_deref(), args.builtins)?;
        if args.object.is_none() && !args.all {
            reference = script::reference::index(reference);
        }
        files.report(&reference, args.format.is_json(), || {
            script::reference::markdown(&reference)
        })
    })())
}
