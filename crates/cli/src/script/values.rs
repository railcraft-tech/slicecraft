//! The `Artifact` type in scripts, as a Rhai plugin module. The `///`
//! comments are the documentation `script_reference` prints.

use rhai::plugin::*;

#[export_module]
pub mod artifact_api {
    use std::sync::Arc;

    use rhai::{Blob, INT};

    use crate::commands::output::{write_file, written, MediaType, Target, Written};
    use crate::script::helpers::session;
    use crate::script::{fail, file_name};

    /// A file a command made, held in memory: a PNG picture (`mesh_render`,
    /// `resin_layer`, `resin_preview`), JSON, or text. Pass it to a tool in
    /// place of a path, `save` it, or `emit` it.
    pub type Artifact = crate::commands::output::Artifact;

    /// The file name, for example `part-layer-12.png`.
    #[rhai_fn(get = "name", pure)]
    pub fn name(artifact: &mut Artifact) -> String {
        artifact.name.clone()
    }

    /// `png`, `json`, `text`, or `binary`, from the name's extension.
    #[rhai_fn(get = "media_type", pure)]
    pub fn media_type(artifact: &mut Artifact) -> String {
        artifact.media.label().to_string()
    }

    /// Size in bytes.
    #[rhai_fn(get = "size", pure)]
    pub fn size(artifact: &mut Artifact) -> INT {
        artifact.bytes.len() as INT
    }

    /// The contents as a string, when the media type is text or JSON.
    /// Throws for pictures.
    #[rhai_fn(return_raw, pure)]
    pub fn text(artifact: &mut Artifact) -> Result<String, Box<EvalAltResult>> {
        artifact.text().map(str::to_string).ok_or_else(|| {
            fail(format!(
                "{} is {}, not text",
                artifact.name,
                artifact.media.label()
            ))
        })
    }

    /// The contents as a Blob of bytes.
    #[rhai_fn(pure)]
    pub fn bytes(artifact: &mut Artifact) -> Blob {
        artifact.bytes.to_vec()
    }

    /// Write the file to `path` inside the run's directory and return the
    /// full path.
    #[rhai_fn(return_raw, pure)]
    pub fn save(
        ctx: NativeCallContext,
        artifact: &mut Artifact,
        path: &str,
    ) -> Result<String, Box<EvalAltResult>> {
        let s = session(&ctx);
        let path = s.path(path).map_err(fail)?;
        if let Written::Path(path, replaced) = write_file(artifact, &Target::Given(path.clone()))
            .map_err(|e| fail(format!("{e:#}")))?
        {
            s.note(&written(&path, replaced));
        }
        Ok(path.display().to_string())
    }

    /// A copy under the file name `name`; the media type follows the new
    /// extension.
    #[rhai_fn(pure)]
    pub fn rename(artifact: &mut Artifact, name: &str) -> Artifact {
        Artifact {
            name: file_name(name),
            media: MediaType::of_name(name),
            bytes: Arc::clone(&artifact.bytes),
        }
    }

    /// A new Artifact called `name` holding `text`. The media type comes
    /// from the name's extension, for example `report.json`.
    #[rhai_fn(name = "artifact", return_raw)]
    pub fn artifact_text(
        ctx: NativeCallContext,
        name: &str,
        text: &str,
    ) -> Result<Artifact, Box<EvalAltResult>> {
        session(&ctx).charge(text.len()).map_err(fail)?;
        Ok(Artifact {
            name: file_name(name),
            media: MediaType::of_name(name),
            bytes: Arc::from(text.as_bytes().to_vec()),
        })
    }

    /// A new Artifact called `name` holding `bytes`.
    #[rhai_fn(name = "artifact", return_raw)]
    pub fn artifact_blob(
        ctx: NativeCallContext,
        name: &str,
        bytes: Blob,
    ) -> Result<Artifact, Box<EvalAltResult>> {
        session(&ctx).charge(bytes.len()).map_err(fail)?;
        Ok(Artifact {
            name: file_name(name),
            media: MediaType::of_name(name),
            bytes: Arc::from(bytes),
        })
    }
}
