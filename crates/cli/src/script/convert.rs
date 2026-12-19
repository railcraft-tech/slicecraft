//! The only conversions between Rust values and script values.

use rhai::{Dynamic, Map};
use serde_json::Value;

use crate::commands::output::{write_file, written, Artifact, Product, Target, Written};

use super::Session;

/// A command's product as a script value. A file sent to a path the script
/// asked for is written there too.
pub fn into_script(session: &Session, product: Product) -> Result<Dynamic, String> {
    match product {
        Product::Nothing => Ok(Dynamic::UNIT),
        Product::Text(text) => Ok(text.into()),
        Product::Data { value, .. } => {
            rhai::serde::to_dynamic(value).map_err(|err| err.to_string())
        }
        Product::File { artifact, target } => {
            session.charge(artifact.bytes.len())?;
            if let Target::Given(_) | Target::Default(_) = target {
                if let Written::Path(path, replaced) =
                    write_file(&artifact, &target).map_err(|err| format!("{err:#}"))?
                {
                    session.note(&written(&path, replaced));
                }
            }
            Ok(Dynamic::from(*artifact))
        }
        Product::Many(items) => items
            .into_iter()
            .map(|item| into_script(session, item))
            .collect::<Result<rhai::Array, _>>()
            .map(Dynamic::from),
    }
}

/// Tool arguments as JSON. An `Artifact` inside becomes the path of a file
/// holding it, so every argument that takes a path also takes data.
pub fn from_script(session: &Session, value: Dynamic) -> Result<Value, String> {
    let materialized = materialize(session, value)?;
    to_json(&materialized)
}

pub fn to_json(value: &Dynamic) -> Result<Value, String> {
    rhai::serde::from_dynamic(value).map_err(|err| err.to_string())
}

fn materialize(session: &Session, value: Dynamic) -> Result<Dynamic, String> {
    if value.is::<Artifact>() {
        let path = session.materialize(&value.cast::<Artifact>())?;
        return Ok(path.display().to_string().into());
    }
    if value.is_map() {
        let map = value
            .cast::<Map>()
            .into_iter()
            .map(|(key, item)| Ok((key, materialize(session, item)?)))
            .collect::<Result<Map, String>>()?;
        return Ok(map.into());
    }
    if value.is_array() {
        let array = value
            .cast::<rhai::Array>()
            .into_iter()
            .map(|item| materialize(session, item))
            .collect::<Result<rhai::Array, String>>()?;
        return Ok(array.into());
    }
    Ok(value)
}

pub fn holds_files(value: &Dynamic) -> bool {
    value
        .read_lock::<rhai::Array>()
        .is_some_and(|array| array.iter().any(|item| item.is::<Artifact>()))
}

/// What `emit` turns a script value into.
pub fn emitted(value: Dynamic) -> Result<Product, String> {
    if value.is_unit() {
        return Ok(Product::Nothing);
    }
    if value.is::<Artifact>() {
        return Ok(Product::File {
            artifact: Box::new(value.cast::<Artifact>()),
            target: Target::Inline,
        });
    }
    if value.is_string() {
        let mut text = value.into_string().map_err(|kind| kind.to_string())?;
        if !text.ends_with('\n') {
            text.push('\n');
        }
        return Ok(Product::Text(text));
    }
    let value = to_json(&value)?;
    let mut text = serde_json::to_string_pretty(&value).map_err(|err| err.to_string())?;
    text.push('\n');
    Ok(Product::Data { value, text })
}
