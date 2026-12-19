//! `skills install`: write the bundled agent skills.

use std::path::{Path, PathBuf};

use clap::Args;
use serde::Deserialize;

use super::output::{place, written, Outcome};

include!(concat!(env!("OUT_DIR"), "/skills_bundle.rs"));

#[derive(Debug, Clone, Default, Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallArgs {
    /// Target directory. Defaults to .claude/skills.
    #[arg(long)]
    pub directory: Option<PathBuf>,
}

pub fn install(cwd: &Path, args: &InstallArgs) -> Outcome {
    Outcome::from_result((|| {
        let root = place(
            cwd,
            args.directory
                .as_deref()
                .unwrap_or(Path::new(".claude/skills")),
        );
        let mut notes = String::new();
        for file in SKILLS {
            let path = root.join(file.path);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let replaced = path.exists();
            std::fs::write(&path, file.bytes)?;
            notes.push_str(&written(&path, replaced));
        }
        Ok(Outcome::text(format!("{} skill file(s)\n", SKILLS.len())).after(&notes))
    })())
}
