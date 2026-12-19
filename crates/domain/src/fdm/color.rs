//! `#RRGGBB` colours.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color(pub [u8; 3]);

const NAMES: &[(&str, [u8; 3])] = &[
    ("black", [0, 0, 0]),
    ("white", [255, 255, 255]),
    ("red", [220, 30, 30]),
    ("green", [40, 170, 60]),
    ("blue", [30, 90, 220]),
    ("yellow", [245, 210, 30]),
    ("orange", [245, 130, 30]),
    ("grey", [128, 128, 128]),
    ("gray", [128, 128, 128]),
];

impl Color {
    /// `#RRGGBB`, `RRGGBB`, `#RRGGBBAA` (alpha dropped), or a colour name.
    pub fn parse(text: &str) -> Result<Self, String> {
        let t = text.trim();
        if let Some((_, rgb)) = NAMES.iter().find(|(n, _)| n.eq_ignore_ascii_case(t)) {
            return Ok(Self(*rgb));
        }
        let hex = t.strip_prefix('#').unwrap_or(t);
        if (hex.len() == 6 || hex.len() == 8) && hex.is_ascii() {
            let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16);
            if let (Ok(r), Ok(g), Ok(b)) = (byte(0), byte(2), byte(4)) {
                return Ok(Self([r, g, b]));
            }
        }
        Err(format!("'{text}' is not a colour: use #RRGGBB or a name"))
    }

    pub fn hex(&self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.0[0], self.0[1], self.0[2])
    }
}

impl schemars::JsonSchema for Color {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Color".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "description": "#RRGGBB, upper-case hex. Input also takes #RRGGBBAA and names such as white or red.",
            "pattern": "^#[0-9A-Fa-f]{6}$"
        })
    }
}

impl Serialize for Color {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.hex())
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_parse_hex_and_names() {
        assert_eq!(Color::parse("#ff8000").unwrap().hex(), "#FF8000");
        assert_eq!(Color::parse("FF8000FF").unwrap().0, [255, 128, 0]);
        assert_eq!(Color::parse("White").unwrap().0, [255; 3]);
        assert!(Color::parse("#12").is_err());
    }
}
