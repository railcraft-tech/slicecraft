//! How callers describe objects made of parts.
//!
//! Text form: `[NAME=]PART + PART ...`, where `PART` is `FILE[@SLOT][:TYPE]`.
//! `Lid=lid.stl@1 + inlay.stl@2 + blocker.stl:support_blocker` is one object
//! called Lid with three parts. A file alone (`body.stl@2`) is one object per
//! object in the file.

use serde::Deserialize;
use slicecraft_domain::scene::PartKind;

/// One object to build.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectSpec {
    /// The object's name. Defaults to the first part's file name.
    #[serde(default)]
    pub name: Option<String>,
    pub parts: Vec<PartSpec>,
}

/// One part of an object: a file and what to do with it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartSpec {
    /// An STL or 3MF file. Every part of every object in a 3MF becomes a part.
    pub file: String,
    /// Filament slot, 1-based.
    #[serde(default)]
    pub slot: Option<u32>,
    /// normal, modifier, support_blocker, support_enforcer, or negative.
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    /// The part's name. Defaults to the file name.
    #[serde(default)]
    pub name: Option<String>,
}

impl PartSpec {
    pub fn part_kind(&self) -> Result<Option<PartKind>, String> {
        self.kind.as_deref().map(PartKind::parse).transpose()
    }
}

impl ObjectSpec {
    /// Whether this is a plain file: it keeps that file's objects as they are.
    pub fn is_plain_file(&self) -> bool {
        self.name.is_none() && self.parts.len() == 1 && self.parts[0].kind.is_none()
    }
}

fn is_mesh_file(text: &str) -> bool {
    let t = text.trim().to_ascii_lowercase();
    t.ends_with(".stl") || t.ends_with(".3mf")
}

/// `FILE[@SLOT][:TYPE]`.
pub fn parse_part(text: &str) -> Result<PartSpec, String> {
    let mut rest = text.trim();
    let mut kind = None;
    if let Some((head, tail)) = rest.rsplit_once(':') {
        if PartKind::parse(tail).is_ok() {
            kind = Some(tail.trim().to_string());
            rest = head.trim();
        } else if !is_mesh_file(rest) {
            return Err(PartKind::parse(tail).unwrap_err());
        }
    }
    let mut slot = None;
    if let Some((head, tail)) = rest.rsplit_once('@') {
        let tail = tail.trim();
        if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) {
            let n: u32 = tail
                .parse()
                .map_err(|_| format!("'{tail}' is not a slot"))?;
            if n == 0 {
                return Err(format!("{text}: slots start at 1"));
            }
            slot = Some(n);
            rest = head.trim();
        }
    }
    if rest.is_empty() {
        return Err(format!("'{text}' names no file"));
    }
    Ok(PartSpec {
        file: rest.to_string(),
        slot,
        kind,
        name: None,
    })
}

/// `[NAME=]PART + PART ...`.
pub fn parse(text: &str) -> Result<ObjectSpec, String> {
    let (name, parts) = match text.split_once('=') {
        Some((name, parts))
            if !name.contains('+') && !is_mesh_file(name) && !name.contains('@') =>
        {
            (
                Some(name.trim().to_string()).filter(|n| !n.is_empty()),
                parts,
            )
        }
        _ => (None, text),
    };
    let parts = parts
        .split('+')
        .map(parse_part)
        .collect::<Result<Vec<_>, _>>()?;
    if parts.is_empty() {
        return Err(format!("'{text}' names no file"));
    }
    Ok(ObjectSpec { name, parts })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs_parse() {
        let s = parse("Lid=Pokrywa.stl@1 + Pokrywa_wklad_bialy.stl@2 + blok.stl:blocker").unwrap();
        assert_eq!(s.name.as_deref(), Some("Lid"));
        assert_eq!(s.parts.len(), 3);
        assert_eq!(s.parts[1].slot, Some(2));
        assert_eq!(s.parts[2].kind.as_deref(), Some("blocker"));
        assert_eq!(
            s.parts[2].part_kind().unwrap(),
            Some(PartKind::SupportBlocker)
        );
        let plain = parse("body.stl@2").unwrap();
        assert!(plain.is_plain_file());
        assert_eq!(plain.parts[0].slot, Some(2));
        assert!(!parse("a.stl+b.stl").unwrap().is_plain_file());
        assert!(parse("a.stl@0").is_err());
        assert!(parse("a.stl:wobbly").is_err());
        let m = parse("a.3mf@3:modifier").unwrap();
        assert_eq!(
            (m.parts[0].slot, m.parts[0].kind.as_deref()),
            (Some(3), Some("modifier"))
        );
    }
}
