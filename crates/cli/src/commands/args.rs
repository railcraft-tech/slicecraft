//! Argument pieces shared by several commands.

use clap::ValueEnum;
use serde::Deserialize;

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

/// Worker threads: the machine's cores unless the caller says otherwise.
pub fn threads(requested: Option<usize>) -> usize {
    requested
        .filter(|&n| n > 0)
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()))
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
