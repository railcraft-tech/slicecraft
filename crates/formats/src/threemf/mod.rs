//! 3MF packages: the core mesh model, the production extension's split
//! object files, and the slicer metadata next to them.
//!
//! Reading keeps every entry it does not understand (thumbnails, slicer
//! configs, G-code), so a project read and written back loses nothing.

mod numbers;
mod read;
mod scan;
mod write;
mod xml;

pub use read::{read, read_light, Light};
pub use xml::{attr as xml_attr_cow, number as xml_number};

/// An attribute by local name, owned.
pub fn xml_attr(
    e: &quick_xml::events::BytesStart<'_>,
    name: &[u8],
) -> anyhow::Result<Option<String>> {
    Ok(xml::attr(e, name)?.map(|v| v.into_owned()))
}
pub use write::{
    assign_ids, object_path, write, write_reusing, write_with, Compression, Layout, Reuse,
};

use slicecraft_domain::scene::Scene;

pub const MODEL_PATH: &str = "3D/3dmodel.model";
pub const CORE_NS: &str = "http://schemas.microsoft.com/3dmanufacturing/core/2015/02";
pub const PRODUCTION_NS: &str = "http://schemas.microsoft.com/3dmanufacturing/production/2015/06";
pub const MODEL_REL: &str = "http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel";
pub const THUMBNAIL_REL: &str =
    "http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail";

/// A 3MF file in memory: the scene, and everything else verbatim.
#[derive(Debug, Clone, Default)]
pub struct Package {
    pub scene: Scene,
    /// Entries that are not models, content types, or relationships:
    /// `Metadata/*`, thumbnails, and so on. Name and bytes.
    pub attachments: Vec<(String, Vec<u8>)>,
    /// 3MF object ids as read: the build object of each scene object, and
    /// the mesh object of each of its parts. Slicer configs refer to these.
    pub ids: Vec<ObjectIds>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ObjectIds {
    pub object: u32,
    pub parts: Vec<u32>,
}

impl Package {
    pub fn attachment(&self, name: &str) -> Option<&[u8]> {
        self.attachments
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, b)| b.as_slice())
    }

    pub fn set_attachment(&mut self, name: &str, bytes: Vec<u8>) {
        match self.attachments.iter_mut().find(|(n, _)| n == name) {
            Some(slot) => slot.1 = bytes,
            None => self.attachments.push((name.to_string(), bytes)),
        }
    }

    pub fn remove_attachment(&mut self, name: &str) -> Option<Vec<u8>> {
        let at = self.attachments.iter().position(|(n, _)| n == name)?;
        Some(self.attachments.remove(at).1)
    }
}

#[cfg(test)]
mod tests;
