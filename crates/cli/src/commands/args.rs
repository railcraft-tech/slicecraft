//! Argument pieces shared by several commands.

use clap::builder::{PossibleValuesParser, TypedValueParser};
use clap::ValueEnum;
use serde::de::{value::Error as WordError, DeserializeOwned, IntoDeserializer};
use serde::Deserialize;

/// The words of arguments that take one of a few, for clap ([`one_of`]) and
/// for the MCP schemas. `every_tool_schema_matches_its_argument_struct`
/// checks that each list is exactly what its type reads.
pub const VIEWS: &[&str] = &["iso", "top", "bottom", "front", "back", "left", "right"];
pub const FACINGS: &[&str] = &["any", "up", "down", "side"];
pub const PIVOTS: &[&str] = &["bottom", "center"];
pub const FRAMES: &[&str] = &["object", "plate"];
pub const COMPRESSIONS: &[&str] = &["normal", "fast", "stored"];
pub const SUPPORT_KINDS: &[&str] = &["off", "normal", "tree", "normal-manual", "tree-manual"];
pub const RESIN_SUPPORTS: &[&str] = &["none", "light", "medium", "heavy"];
pub const RESIN_PRESETS: &[&str] = &["light", "medium", "heavy"];

/// A clap parser for one of `words`, read as serde reads them from MCP and
/// scripts, so every front end takes the same ones and `--help` lists them.
pub fn one_of<T>(words: &'static [&'static str]) -> impl TypedValueParser<Value = T>
where
    T: DeserializeOwned + Clone + Send + Sync + 'static,
{
    PossibleValuesParser::new(words)
        .try_map(|word| T::deserialize(IntoDeserializer::<WordError>::into_deserializer(word)))
}

/// How a command prints its result.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    /// A report for a person.
    #[default]
    Human,
    /// The same data as JSON.
    Json,
}

impl OutputFormat {
    pub fn is_json(self) -> bool {
        self == Self::Json
    }
}

/// `key=value` pairs; the value is JSON when it parses as JSON, else text.
pub fn parse_pairs(pairs: &[String]) -> anyhow::Result<Vec<(String, serde_json::Value)>> {
    pairs
        .iter()
        .map(|pair| {
            let (key, value) = pair
                .split_once('=')
                .ok_or_else(|| anyhow::anyhow!("'{pair}' is not key=value"))?;
            let value = value.trim();
            let json = serde_json::from_str(value)
                .unwrap_or_else(|_| serde_json::Value::String(value.to_string()));
            Ok((key.trim().to_string(), json))
        })
        .collect()
}

/// Text, also when JSON gives a number (`scale: 1.5` and `scale: "150%"`).
pub fn text_or_number<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        Text(String),
        Number(f64),
    }
    Ok(Option::<Either>::deserialize(d)?.map(|v| match v {
        Either::Text(t) => t,
        Either::Number(n) => n.to_string(),
    }))
}

/// Worker threads: the machine's cores unless the caller says otherwise, and
/// never more than a few per core, which only cost memory.
pub fn threads(requested: Option<usize>) -> usize {
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    requested
        .filter(|&n| n > 0)
        .map_or(cores, |n| n.min(cores * 4))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_take_json_or_text() {
        let p = parse_pairs(&["exposure=2.5".into(), "name = abc".into()]).unwrap();
        assert_eq!(p[0], ("exposure".into(), serde_json::json!(2.5)));
        assert_eq!(p[1], ("name".into(), serde_json::json!("abc")));
        assert!(parse_pairs(&["oops".into()]).is_err());
    }
}
