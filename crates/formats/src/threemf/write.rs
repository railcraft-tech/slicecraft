//! Writing a [`Package`] as a 3MF.

use std::io::{Seek, Write};
use std::ops::Range;

use anyhow::{Context, Result};
use slicecraft_domain::geometry::Transform;
use slicecraft_domain::scene::{Painted, Part, Scene};

use super::numbers::{push_f32, push_u32};
use super::xml::escape;
use super::{ObjectIds, Package, CORE_NS, MODEL_PATH, MODEL_REL, PRODUCTION_NS, THUMBNAIL_REL};
use crate::zip_out::{deflate, Method, ZipOut};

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

/// How hard [`write_with`] compresses. Pictures are always stored as they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Compression {
    /// Deflate level 5: on mesh XML as small as level 6, the slicers' level
    /// (0.1 % larger), in 60 % of the time.
    #[default]
    Normal,
    /// Deflate level 1: about twice the size, written several times faster.
    Fast,
    /// No compression.
    Stored,
}

impl Compression {
    fn method(self) -> Method {
        match self {
            Compression::Normal => Method::Deflate(5),
            Compression::Fast => Method::Deflate(1),
            Compression::Stored => Method::Stored,
        }
    }
}

/// Vertices or triangles per piece of a mesh entry formatted and compressed
/// on its own: about 3 MB of XML.
const CHUNK_ITEMS: usize = 1 << 16;

/// Write `package` as a 3MF with [`Compression::Normal`].
pub fn write<W: Write + Seek>(package: &Package, layout: Layout, out: W) -> Result<()> {
    write_with(package, layout, out, Compression::Normal)
}

/// Write `package` as a 3MF. Mesh entries are formatted and compressed in
/// pieces on every core.
pub fn write_with<W: Write + Seek>(
    package: &Package,
    layout: Layout,
    out: W,
    compression: Compression,
) -> Result<()> {
    write_chunked(package, layout, out, compression, CHUNK_ITEMS)
}

/// Entries of another 3MF to copy as they are stored there, compressed:
/// object `i`'s meshes (`3D/Objects/object_<i+1>.model`, which must hold
/// exactly the meshes [`assign_ids`] numbers for it) and other files.
#[derive(Debug, Clone)]
pub struct Reuse {
    pub source: std::path::PathBuf,
    pub entries: Vec<String>,
}

/// [`write_with`] in the split layout, copying `reuse`'s entries instead of
/// writing them: object meshes are not formatted, so their `Mesh`es may be
/// empty.
pub fn write_reusing<W: Write + Seek>(
    package: &Package,
    out: W,
    compression: Compression,
    reuse: &Reuse,
) -> Result<()> {
    write_inner(
        package,
        Layout::Split,
        out,
        compression,
        CHUNK_ITEMS,
        Some(reuse),
    )
}

pub(super) fn write_chunked<W: Write + Seek>(
    package: &Package,
    layout: Layout,
    out: W,
    compression: Compression,
    chunk_items: usize,
) -> Result<()> {
    write_inner(package, layout, out, compression, chunk_items, None)
}

fn write_inner<W: Write + Seek>(
    package: &Package,
    layout: Layout,
    out: W,
    compression: Compression,
    chunk_items: usize,
    reuse: Option<&Reuse>,
) -> Result<()> {
    let mut source = match reuse {
        Some(r) => Some(
            zip::ZipArchive::new(std::io::BufReader::new(
                std::fs::File::open(&r.source)
                    .with_context(|| format!("cannot open {}", r.source.display()))?,
            ))
            .with_context(|| format!("{} is not a zip file", r.source.display()))?,
        ),
        None => None,
    };
    let reused = |name: &str| reuse.is_some_and(|r| r.entries.iter().any(|e| e == name));
    let mut copy = |zip: &mut ZipOut<W>, name: &str| -> Result<()> {
        let source = source.as_mut().expect("reuse given");
        let index = source.index_for_name(name).with_context(|| {
            format!(
                "cannot copy {name}: {} has no such entry",
                reuse.expect("given").source.display()
            )
        })?;
        let mut entry = source
            .by_index_raw(index)
            .with_context(|| format!("cannot copy {name}"))?;
        let method = match entry.compression() {
            zip::CompressionMethod::Stored => 0,
            zip::CompressionMethod::Deflated => 8,
            other => anyhow::bail!("{name} is compressed with {other:?}, which cannot be copied"),
        };
        let (crc, size, csize) = (entry.crc32(), entry.size(), entry.compressed_size());
        zip.add_raw(name, method, crc, size, csize, &mut entry)
    };
    let mut zip = ZipOut::new(out, crate::bytes::now_utc());
    let method = compression.method();
    let scene = &package.scene;
    let ids = assign_ids(scene);

    let extra: &[String] = reuse.map_or(&[], |r| &r.entries);
    zip.add(
        "[Content_Types].xml",
        content_types(package, extra).as_bytes(),
        method,
    )?;
    zip.add("_rels/.rels", root_rels(package, extra).as_bytes(), method)?;

    if layout == Layout::Split {
        let mut rels = String::from(RELS_HEAD);
        for (i, object) in scene.objects.iter().enumerate() {
            let path = object_path(i);
            if reused(&path) {
                copy(&mut zip, &path)?;
                rels.push_str(&format!(
                    " <Relationship Target=\"/{path}\" Id=\"rel-{}\" Type=\"{MODEL_REL}\"/>\n",
                    i + 1
                ));
                continue;
            }
            let mut pieces = vec![Piece::Text(format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<model unit=\"millimeter\" xml:lang=\"en-US\" xmlns=\"{CORE_NS}\" xmlns:p=\"{PRODUCTION_NS}\" requiredextensions=\"p\">\n <resources>\n"
            ).into_bytes())];
            for (k, (part, id)) in object.parts.iter().zip(&ids[i].parts).enumerate() {
                let uuid = format!(
                    " p:UUID=\"{:08x}-81cb-4c03-9d28-80fed5dfa1dc\"",
                    k as u32 + ((i as u32 + 1) << 16)
                );
                mesh_object(&mut pieces, *id, part, &uuid);
            }
            pieces.push(Piece::Text(
                b" </resources>\n <build/>\n</model>\n".to_vec(),
            ));
            write_entry(&mut zip, &path, pieces, method, chunk_items)?;
            rels.push_str(&format!(
                " <Relationship Target=\"/{path}\" Id=\"rel-{}\" Type=\"{MODEL_REL}\"/>\n",
                i + 1
            ));
        }
        rels.push_str("</Relationships>\n");
        zip.add("3D/_rels/3dmodel.model.rels", rels.as_bytes(), method)?;
    }

    let mut pieces = Vec::new();
    let mut w = Vec::new();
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
    w.extend_from_slice(b" <resources>\n");
    for (i, object) in scene.objects.iter().enumerate() {
        if layout == Layout::Single {
            for (part, id) in object.parts.iter().zip(&ids[i].parts) {
                pieces.push(Piece::Text(std::mem::take(&mut w)));
                mesh_object(&mut pieces, *id, part, "");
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
        w.extend_from_slice(b"   </components>\n  </object>\n");
    }
    match layout {
        Layout::Split => w.extend_from_slice(
            b" </resources>\n <build p:UUID=\"2c7c17d8-22b5-4d84-8835-1976022ea369\">\n",
        ),
        Layout::Single => w.extend_from_slice(b" </resources>\n <build>\n"),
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
    w.extend_from_slice(b" </build>\n</model>\n");
    pieces.push(Piece::Text(w));
    write_entry(&mut zip, MODEL_PATH, pieces, method, chunk_items)?;

    for (name, bytes) in &package.attachments {
        let method = if name.ends_with(".png") || name.ends_with(".jpg") {
            Method::Stored
        } else {
            method
        };
        zip.add(name, bytes, method)
            .with_context(|| format!("cannot add {name}"))?;
    }
    if let Some(r) = reuse {
        let meshes: Vec<String> = (0..scene.objects.len()).map(object_path).collect();
        for name in r.entries.iter().filter(|e| !meshes.contains(e)) {
            if package.attachment(name).is_none() {
                copy(&mut zip, name)?;
            }
        }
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

/// A stretch of a mesh entry's text: written already, or to format.
enum Piece<'a> {
    Text(Vec<u8>),
    Vertices(&'a [[f32; 3]]),
    Triangles(&'a Part, Range<usize>),
}

impl Piece<'_> {
    fn items(&self) -> usize {
        match self {
            Piece::Text(_) => 0,
            Piece::Vertices(v) => v.len(),
            Piece::Triangles(_, r) => r.len(),
        }
    }

    /// The most bytes of text it can make.
    fn bound(&self) -> u64 {
        // `-0.000…01` is the longest f32 `{}` writes: 48 characters.
        const VERTEX: u64 = 32 + 3 * 48;
        const TRIANGLE: u64 = 40 + 3 * 10;
        // `&` escapes to `&amp;`, so an escaped code is at most five times longer.
        let painted = |l: &Painted, name: &str| {
            l.iter()
                .map(|(_, c)| 4 + name.len() as u64 + 5 * c.len() as u64)
                .sum::<u64>()
        };
        match self {
            Piece::Text(t) => t.len() as u64,
            Piece::Vertices(v) => v.len() as u64 * VERTEX,
            Piece::Triangles(part, r) => {
                r.len() as u64 * TRIANGLE
                    + painted(&part.paint, "paint_color")
                    + part
                        .other_paint
                        .iter()
                        .map(|(name, l)| painted(l, name))
                        .sum::<u64>()
            }
        }
    }

    fn format(&self, out: &mut Vec<u8>) {
        match self {
            Piece::Text(t) => out.extend_from_slice(t),
            Piece::Vertices(v) => format_vertices(out, v),
            Piece::Triangles(part, r) => format_triangles(out, part, r.clone()),
        }
    }
}

/// One mesh `<object>`: its head, vertices, and triangles.
fn mesh_object<'a>(pieces: &mut Vec<Piece<'a>>, id: u32, part: &'a Part, uuid: &str) {
    pieces.push(Piece::Text(
        format!(
            "  <object id=\"{id}\"{uuid} name=\"{}\" type=\"model\">\n   <mesh>\n    <vertices>\n",
            escape(&part.name)
        )
        .into_bytes(),
    ));
    pieces.push(Piece::Vertices(&part.mesh.vertices));
    pieces.push(Piece::Text(b"    </vertices>\n    <triangles>\n".to_vec()));
    pieces.push(Piece::Triangles(part, 0..part.mesh.triangles.len()));
    pieces.push(Piece::Text(
        b"    </triangles>\n   </mesh>\n  </object>\n".to_vec(),
    ));
}

/// Write an entry made of `pieces`: cut into jobs of about `chunk_items`
/// vertices or triangles, each formatted and compressed on a worker, and
/// joined in order.
fn write_entry<W: Write + Seek>(
    zip: &mut ZipOut<W>,
    name: &str,
    pieces: Vec<Piece<'_>>,
    method: Method,
    chunk_items: usize,
) -> Result<()> {
    let chunk_items = chunk_items.max(1);
    let text_bound: u64 = pieces.iter().map(Piece::bound).sum();
    let mut jobs: Vec<Vec<Piece<'_>>> = vec![Vec::new()];
    let mut items = 0;
    for mut piece in pieces {
        loop {
            if items >= chunk_items {
                jobs.push(Vec::new());
                items = 0;
            }
            let room = chunk_items - items;
            let job = jobs.last_mut().expect("never empty");
            if piece.items() <= room {
                items += piece.items();
                job.push(piece);
                break;
            }
            let (head, tail) = match piece {
                Piece::Vertices(v) => (Piece::Vertices(&v[..room]), Piece::Vertices(&v[room..])),
                Piece::Triangles(part, r) => (
                    Piece::Triangles(part, r.start..r.start + room),
                    Piece::Triangles(part, r.start + room..r.end),
                ),
                Piece::Text(_) => unreachable!("text has no items"),
            };
            job.push(head);
            items = chunk_items;
            piece = tail;
        }
    }
    let count = jobs.len();
    // Deflate adds at most a few bytes per stored block and per flush.
    let bound = text_bound + text_bound / 64 + 64 * count as u64 + 1024;
    zip.begin(name, method, bound)?;
    let threads = if count > 1 {
        slicecraft_application::parallel::threads()
    } else {
        1
    };
    let mut jobs = jobs.into_iter().enumerate();
    let mut crc = crc32fast::Hasher::new();
    let mut size = 0u64;
    slicecraft_application::parallel::ordered(
        threads,
        || Ok(jobs.next()),
        |(index, job): (usize, Vec<Piece<'_>>)| -> Result<(Vec<u8>, crc32fast::Hasher, usize)> {
            let bound: u64 = job.iter().map(Piece::bound).sum();
            let mut text = Vec::with_capacity((bound as usize).min(64 << 20) / 2);
            for piece in &job {
                piece.format(&mut text);
            }
            let mut crc = crc32fast::Hasher::new();
            crc.update(&text);
            let len = text.len();
            let data = match method {
                Method::Stored => text,
                Method::Deflate(level) => deflate(&text, level, index + 1 == count)?,
                Method::Raw(_) => anyhow::bail!("raw entries are copied, not formatted"),
            };
            Ok((data, crc, len))
        },
        |(data, piece_crc, len)| {
            zip.data(&data)?;
            crc.combine(&piece_crc);
            size += len as u64;
            Ok(())
        },
    )?;
    zip.end(crc.finalize(), size)
}

fn format_vertices(out: &mut Vec<u8>, vertices: &[[f32; 3]]) {
    for v in vertices {
        out.extend_from_slice(b"     <vertex x=\"");
        push_f32(out, v[0]);
        out.extend_from_slice(b"\" y=\"");
        push_f32(out, v[1]);
        out.extend_from_slice(b"\" z=\"");
        push_f32(out, v[2]);
        out.extend_from_slice(b"\"/>\n");
    }
}

/// Triangles `range` of `part` with their paint. Paint lists are in
/// triangle order, so each starts where its first triangle in range is.
fn format_triangles(out: &mut Vec<u8>, part: &Part, range: Range<usize>) {
    let triangles = &part.mesh.triangles[range.clone()];
    fn from(
        l: &Painted,
        first: usize,
    ) -> std::iter::Peekable<std::slice::Iter<'_, (u32, Box<str>)>> {
        let start = l.partition_point(|(i, _)| (*i as usize) < first);
        l[start..].iter().peekable()
    }
    let mut paint = from(&part.paint, range.start);
    let mut others: Vec<_> = part
        .other_paint
        .iter()
        .map(|(_, l)| from(l, range.start))
        .collect();
    for (tri, t) in triangles.iter().zip(range.clone()) {
        out.extend_from_slice(b"     <triangle v1=\"");
        push_u32(out, tri[0]);
        out.extend_from_slice(b"\" v2=\"");
        push_u32(out, tri[1]);
        out.extend_from_slice(b"\" v3=\"");
        push_u32(out, tri[2]);
        out.push(b'"');
        while paint.peek().is_some_and(|(i, _)| (*i as usize) < t) {
            paint.next();
        }
        if let Some((_, code)) = paint.next_if(|(i, _)| *i as usize == t) {
            out.extend_from_slice(b" paint_color=\"");
            out.extend_from_slice(escape(code).as_bytes());
            out.push(b'"');
        }
        for ((name, _), at) in part.other_paint.iter().zip(others.iter_mut()) {
            while at.peek().is_some_and(|(i, _)| (*i as usize) < t) {
                at.next();
            }
            if let Some((_, code)) = at.next_if(|(i, _)| *i as usize == t) {
                out.push(b' ');
                out.extend_from_slice(name.as_bytes());
                out.extend_from_slice(b"=\"");
                out.extend_from_slice(escape(code).as_bytes());
                out.push(b'"');
            }
        }
        out.extend_from_slice(b"/>\n");
    }
}

const RELS_HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\n";

fn root_rels(package: &Package, extra: &[String]) -> String {
    let mut rels = String::from(RELS_HEAD);
    rels.push_str(&format!(
        " <Relationship Target=\"/{MODEL_PATH}\" Id=\"rel-1\" Type=\"{MODEL_REL}\"/>\n"
    ));
    let has = |name: &str| package.attachment(name).is_some() || extra.iter().any(|e| e == name);
    for name in ["Metadata/plate_1.png", "Metadata/thumbnail.png"] {
        if has(name) {
            rels.push_str(&format!(
                " <Relationship Target=\"/{name}\" Id=\"rel-2\" Type=\"{THUMBNAIL_REL}\"/>\n"
            ));
            if name == "Metadata/plate_1.png" {
                rels.push_str(&format!(
                    " <Relationship Target=\"/{name}\" Id=\"rel-4\" Type=\"http://schemas.bambulab.com/package/2021/cover-thumbnail-middle\"/>\n"
                ));
                if has("Metadata/plate_1_small.png") {
                    rels.push_str(" <Relationship Target=\"/Metadata/plate_1_small.png\" Id=\"rel-5\" Type=\"http://schemas.bambulab.com/package/2021/cover-thumbnail-small\"/>\n");
                }
            }
            break;
        }
    }
    rels.push_str("</Relationships>\n");
    rels
}

fn content_types(package: &Package, extra: &[String]) -> String {
    let mut text = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\n <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\n <Default Extension=\"model\" ContentType=\"application/vnd.ms-package.3dmanufacturing-3dmodel+xml\"/>\n <Default Extension=\"png\" ContentType=\"image/png\"/>\n",
    );
    let has = |ext: &str| {
        package.attachments.iter().any(|(n, _)| n.ends_with(ext))
            || extra.iter().any(|n| n.ends_with(ext))
    };
    if has(".gcode") {
        text.push_str(" <Default Extension=\"gcode\" ContentType=\"text/x.gcode\"/>\n");
    }
    if has(".jpg") {
        text.push_str(" <Default Extension=\"jpg\" ContentType=\"image/jpeg\"/>\n");
    }
    text.push_str("</Types>\n");
    text
}
