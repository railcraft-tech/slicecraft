//! Writing a [`Package`] as a 3MF.

use std::io::{Seek, Write};

use anyhow::{Context, Result};
use slicecraft_domain::geometry::Transform;
use slicecraft_domain::mesh::Mesh;
use slicecraft_domain::scene::{Part, Scene};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::xml::escape;
use super::{ObjectIds, Package, CORE_NS, MODEL_PATH, MODEL_REL, PRODUCTION_NS, THUMBNAIL_REL};

/// Where meshes go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    /// Every mesh in `3D/3dmodel.model`. Any 3MF reader opens it.
    #[default]
    Single,
    /// One `3D/Objects/object_N.model` per object, joined by the production
    /// extension, as OrcaSlicer, BambuStudio, and ElegooSlicer write.
    Split,
}

/// The 3MF ids [`write`] gives `scene`, as BambuStudio and OrcaSlicer
/// number them: an object's parts take the next ids, then the object.
pub fn assign_ids(scene: &Scene) -> Vec<ObjectIds> {
    let mut next = 1u32;
    scene
        .objects
        .iter()
        .map(|o| {
            let parts: Vec<u32> = (next..next + o.parts.len() as u32).collect();
            next += o.parts.len() as u32;
            let object = next;
            next += 1;
            ObjectIds { object, parts }
        })
        .collect()
}

/// The file an object's meshes go to with [`Layout::Split`].
pub fn object_path(index: usize) -> String {
    format!("3D/Objects/object_{}.model", index + 1)
}

pub fn write<W: Write + Seek>(package: &Package, layout: Layout, out: W) -> Result<()> {
    let mut zip = ZipWriter::new(out);
    let [y, mo, d, h, mi, sec] = crate::bytes::now_utc();
    let now = zip::DateTime::from_date_and_time(
        y as u16, mo as u8, d as u8, h as u8, mi as u8, sec as u8,
    )
    .unwrap_or_default();
    let deflate = SimpleFileOptions::default()
        .last_modified_time(now)
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(6))
        .large_file(false);
    let scene = &package.scene;
    let ids = assign_ids(scene);

    zip.start_file("[Content_Types].xml", deflate)?;
    zip.write_all(content_types(package).as_bytes())?;
    zip.start_file("_rels/.rels", deflate)?;
    zip.write_all(root_rels(package).as_bytes())?;

    if layout == Layout::Split {
        let mut rels = String::from(RELS_HEAD);
        for (i, object) in scene.objects.iter().enumerate() {
            let path = object_path(i);
            zip.start_file(&path, deflate)?;
            let mut w = std::io::BufWriter::with_capacity(1 << 20, &mut zip);
            write!(
                w,
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<model unit=\"millimeter\" xml:lang=\"en-US\" xmlns=\"{CORE_NS}\" xmlns:p=\"{PRODUCTION_NS}\" requiredextensions=\"p\">\n <resources>\n"
            )?;
            for (k, (part, id)) in object.parts.iter().zip(&ids[i].parts).enumerate() {
                let uuid = format!(
                    " p:UUID=\"{:08x}-81cb-4c03-9d28-80fed5dfa1dc\"",
                    k as u32 + ((i as u32 + 1) << 16)
                );
                write_mesh_object(&mut w, *id, part, &uuid)?;
            }
            w.write_all(b" </resources>\n <build/>\n</model>\n")?;
            w.flush()?;
            drop(w);
            rels.push_str(&format!(
                " <Relationship Target=\"/{path}\" Id=\"rel-{}\" Type=\"{MODEL_REL}\"/>\n",
                i + 1
            ));
        }
        rels.push_str("</Relationships>\n");
        zip.start_file("3D/_rels/3dmodel.model.rels", deflate)?;
        zip.write_all(rels.as_bytes())?;
    }

    zip.start_file(MODEL_PATH, deflate)?;
    let mut w = std::io::BufWriter::with_capacity(1 << 20, &mut zip);
    let production = if layout == Layout::Split {
        format!(" xmlns:BambuStudio=\"http://schemas.bambulab.com/package/2021\" xmlns:p=\"{PRODUCTION_NS}\" requiredextensions=\"p\"")
    } else {
        String::new()
    };
    write!(
        w,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<model unit=\"millimeter\" xml:lang=\"en-US\" xmlns=\"{CORE_NS}\"{production}>\n"
    )?;
    for (key, value) in &scene.metadata {
        writeln!(
            w,
            " <metadata name=\"{}\">{}</metadata>",
            escape(key),
            escape(value)
        )?;
    }
    w.write_all(b" <resources>\n")?;
    for (i, object) in scene.objects.iter().enumerate() {
        if layout == Layout::Single {
            for (part, id) in object.parts.iter().zip(&ids[i].parts) {
                write_mesh_object(&mut w, *id, part, "")?;
            }
        }
        let uuid = match layout {
            Layout::Split => format!(" p:UUID=\"{:08x}-61cb-4c03-9d28-80fed5dfa1dc\"", i + 1),
            Layout::Single => String::new(),
        };
        writeln!(
            w,
            "  <object id=\"{}\"{uuid} name=\"{}\" type=\"model\">\n   <components>",
            ids[i].object,
            escape(&object.name)
        )?;
        for (part, id) in object.parts.iter().zip(&ids[i].parts) {
            let path = match layout {
                Layout::Split => format!(
                    " p:path=\"/{}\" p:UUID=\"{:08x}-b206-40ff-9872-83e8017abed1\"",
                    object_path(i),
                    id + ((i as u32 + 1) << 16)
                ),
                Layout::Single => String::new(),
            };
            writeln!(
                w,
                "    <component{path} objectid=\"{id}\"{}/>",
                transform_attr(&part.transform)
            )?;
        }
        w.write_all(b"   </components>\n  </object>\n")?;
    }
    match layout {
        Layout::Split => w.write_all(
            b" </resources>\n <build p:UUID=\"2c7c17d8-22b5-4d84-8835-1976022ea369\">\n",
        )?,
        Layout::Single => w.write_all(b" </resources>\n <build>\n")?,
    }
    for (i, object) in scene.objects.iter().enumerate() {
        let uuid = match layout {
            Layout::Split => format!(
                " p:UUID=\"{:08x}-b1ec-4553-aec9-835e5b724bb4\"",
                ids[i].object
            ),
            Layout::Single => String::new(),
        };
        writeln!(
            w,
            "  <item objectid=\"{}\"{uuid}{} printable=\"{}\"/>",
            ids[i].object,
            transform_attr(&object.transform),
            u8::from(!object.unprintable)
        )?;
    }
    w.write_all(b" </build>\n</model>\n")?;
    w.flush()?;
    drop(w);

    for (name, bytes) in &package.attachments {
        let options = if name.ends_with(".png") || name.ends_with(".jpg") {
            SimpleFileOptions::default()
                .last_modified_time(now)
                .compression_method(CompressionMethod::Stored)
        } else {
            deflate
        };
        zip.start_file(name, options)
            .with_context(|| format!("cannot add {name}"))?;
        zip.write_all(bytes)?;
    }
    zip.finish()?;
    Ok(())
}

fn transform_attr(t: &Transform) -> String {
    if t.is_identity() {
        String::new()
    } else {
        format!(" transform=\"{}\"", t.to_3mf())
    }
}

fn write_mesh_object(w: &mut impl Write, id: u32, part: &Part, uuid: &str) -> Result<()> {
    writeln!(
        w,
        "  <object id=\"{id}\"{uuid} name=\"{}\" type=\"model\">\n   <mesh>\n    <vertices>",
        escape(&part.name)
    )?;
    let Mesh {
        vertices,
        triangles,
    } = &part.mesh;
    for v in vertices {
        writeln!(
            w,
            "     <vertex x=\"{}\" y=\"{}\" z=\"{}\"/>",
            v[0], v[1], v[2]
        )?;
    }
    w.write_all(b"    </vertices>\n    <triangles>\n")?;
    let mut paint = part.paint.iter().peekable();
    let mut others: Vec<_> = part
        .other_paint
        .iter()
        .map(|(_, l)| l.iter().peekable())
        .collect();
    for (t, tri) in triangles.iter().enumerate() {
        write!(
            w,
            "     <triangle v1=\"{}\" v2=\"{}\" v3=\"{}\"",
            tri[0], tri[1], tri[2]
        )?;
        while paint.peek().is_some_and(|(i, _)| (*i as usize) < t) {
            paint.next();
        }
        if let Some((_, code)) = paint.next_if(|(i, _)| *i as usize == t) {
            write!(w, " paint_color=\"{}\"", escape(code))?;
        }
        for ((name, _), at) in part.other_paint.iter().zip(others.iter_mut()) {
            while at.peek().is_some_and(|(i, _)| (*i as usize) < t) {
                at.next();
            }
            if let Some((_, code)) = at.next_if(|(i, _)| *i as usize == t) {
                write!(w, " {name}=\"{}\"", escape(code))?;
            }
        }
        w.write_all(b"/>\n")?;
    }
    w.write_all(b"    </triangles>\n   </mesh>\n  </object>\n")?;
    Ok(())
}

const RELS_HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\n";

fn root_rels(package: &Package) -> String {
    let mut rels = String::from(RELS_HEAD);
    rels.push_str(&format!(
        " <Relationship Target=\"/{MODEL_PATH}\" Id=\"rel-1\" Type=\"{MODEL_REL}\"/>\n"
    ));
    for name in ["Metadata/plate_1.png", "Metadata/thumbnail.png"] {
        if package.attachment(name).is_some() {
            rels.push_str(&format!(
                " <Relationship Target=\"/{name}\" Id=\"rel-2\" Type=\"{THUMBNAIL_REL}\"/>\n"
            ));
            if name == "Metadata/plate_1.png" {
                rels.push_str(&format!(
                    " <Relationship Target=\"/{name}\" Id=\"rel-4\" Type=\"http://schemas.bambulab.com/package/2021/cover-thumbnail-middle\"/>\n"
                ));
                if package.attachment("Metadata/plate_1_small.png").is_some() {
                    rels.push_str(" <Relationship Target=\"/Metadata/plate_1_small.png\" Id=\"rel-5\" Type=\"http://schemas.bambulab.com/package/2021/cover-thumbnail-small\"/>\n");
                }
            }
            break;
        }
    }
    rels.push_str("</Relationships>\n");
    rels
}

fn content_types(package: &Package) -> String {
    let mut text = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\n <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\n <Default Extension=\"model\" ContentType=\"application/vnd.ms-package.3dmanufacturing-3dmodel+xml\"/>\n <Default Extension=\"png\" ContentType=\"image/png\"/>\n",
    );
    let has = |ext: &str| package.attachments.iter().any(|(n, _)| n.ends_with(ext));
    if has(".gcode") {
        text.push_str(" <Default Extension=\"gcode\" ContentType=\"text/x.gcode\"/>\n");
    }
    if has(".jpg") {
        text.push_str(" <Default Extension=\"jpg\" ContentType=\"image/jpeg\"/>\n");
    }
    text.push_str("</Types>\n");
    text
}
