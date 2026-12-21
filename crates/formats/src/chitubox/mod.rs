//! CHITUBOX projects (`.chitubox`), as CHITUBOX Basic 2.0's
//! `ProjectSerializer` writes them ("version I"), and CHITUBOX print
//! profiles ([`profile`]).
//!
//! Little-endian, offsets absolute `u32`:
//!
//! - `ProjectHead`, 412 bytes: magic 0xAB231243, model count, model heads'
//!   offset, thumbnail offset, software info offset; the rest zero.
//! - `SoftwareInfo`, 8 bytes: software (0 as Basic 2.0 writes it), version
//!   (0x02000000, "v2.0").
//! - Thumbnail head, 32 bytes: width, height, data offset, data size, then
//!   zeros; the data is CHITUBOX's RGB15 run-length picture.
//! - `ModelHead` per model, 680 bytes: name (256 bytes), X, Y, Z offset
//!   (f32), support group offset (-1 for none), data offset, data size low
//!   half, colour, data size high half; the rest zero.
//! - Per model with supports: `SupportGroupHead` (416 bytes: count, heads'
//!   offset, data offset, data size), `SupportGridInfo` (20 bytes: the raft's
//!   X and Y range and thickness), then a 72-byte `SupportHead` per support
//!   (magic 0xEA342389, type, top and bottom point, top and bottom radius,
//!   data offset, data size, two touch depths, zeros).
//! - The model's mesh, then each support's, as triangle soups: nine f32 a
//!   triangle.
//!
//! A model's mesh is stored centred on its bounding box: X and Y offset
//! place that centre on the plate (centre of the LCD at 0, 0), Z offset is
//! the height of its bottom. Its supports are in the same frame.

pub mod profile;

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use anyhow::{bail, ensure, Context, Result};
use slicecraft_application::ports::ResinProjects;
use slicecraft_domain::geometry::{widen, Vec3};
use slicecraft_domain::mesh::Mesh;
use slicecraft_domain::resin::project::{PieceKind, ProjectModel, ResinProject, SupportPiece};
use slicecraft_domain::resin::Preview;

use crate::bytes::{In, Order, Out};
use crate::mesh_file::{create_parent, temp_beside};
use crate::resin::preview::{from_rgb15_rle, rgb15_rle};

pub const MAGIC: u32 = 0xAB23_1243;
pub const SUPPORT_MAGIC: u32 = 0xEA34_2389;
const PROJECT_HEAD: u64 = 412;
const SOFTWARE_INFO: u64 = 8;
const THUMBNAIL_HEAD: u64 = 32;
const MODEL_HEAD: u64 = 680;
const NAME: usize = 256;
const GROUP_HEAD: u64 = 416;
const GRID_INFO: u64 = 20;
const SUPPORT_HEAD: u64 = 72;
const TRIANGLE: u64 = 36;
/// CHITUBOX Basic 2.0 writes software 0 and version "v2.0".
const SOFTWARE: u32 = 0;
const VERSION: u32 = 0x0200_0000;
/// The points CHITUBOX gives a raft's head, which has no axis.
const RAFT_TOP: Vec3 = [0.0, 0.0, -1e8];
const RAFT_BOTTOM: Vec3 = [0.0, 0.0, -1e9];
/// The largest thumbnail read, pixels a side.
const MAX_THUMBNAIL: u32 = 4096;

/// CHITUBOX's support type for a piece.
pub fn support_type(kind: PieceKind) -> u32 {
    match kind {
        PieceKind::Tip => 1,
        PieceKind::StandTip => 2,
        PieceKind::Pillar | PieceKind::Other => 3,
        PieceKind::Base => 4,
        PieceKind::Pad => 6,
        PieceKind::Joint => 9,
    }
}

/// The piece a CHITUBOX support type is: 5 (a square base) is a base, 7 (a
/// contact ball) a joint, 12 (a brace) a pillar.
pub fn piece_kind(support_type: u32) -> PieceKind {
    match support_type {
        1 => PieceKind::Tip,
        2 => PieceKind::StandTip,
        3 | 12 => PieceKind::Pillar,
        4 | 5 => PieceKind::Base,
        6 => PieceKind::Pad,
        7 | 9 => PieceKind::Joint,
        _ => PieceKind::Other,
    }
}

/// `name` cut to fit the 256-byte field with its NUL, on a character edge.
fn fit_name(name: &str) -> &str {
    let mut end = name.len().min(NAME - 1);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    &name[..end]
}

/// A model's frame: the centre of its box, and its bottom.
fn frame(m: &ProjectModel) -> (Vec3, f64) {
    let b = m.bounds();
    if b.is_empty() {
        return ([0.0; 3], 0.0);
    }
    (b.center(), b.min[2])
}

fn soup_bytes(m: &Mesh) -> u64 {
    m.triangles.len() as u64 * TRIANGLE
}

/// Where everything of one model goes.
struct ModelPlan {
    group: Option<u64>,
    data: u64,
    supports: Vec<u64>,
}

fn u32_at(v: u64, what: &str) -> Result<u32> {
    u32::try_from(v).map_err(|_| {
        anyhow::anyhow!("{what} is {v} bytes into the file: a CHITUBOX project holds at most 4 GiB")
    })
}

/// Lay the file out: every offset, and the total size.
fn plan(project: &ResinProject, thumbnail: u64) -> (Vec<ModelPlan>, u64, u64) {
    let models_at = PROJECT_HEAD + SOFTWARE_INFO + THUMBNAIL_HEAD + thumbnail;
    let mut at = models_at + MODEL_HEAD * project.models.len() as u64;
    let mut plans = Vec::with_capacity(project.models.len());
    for m in &project.models {
        let group = (!m.supports.is_empty()).then(|| {
            let g = at;
            at += GROUP_HEAD + GRID_INFO + SUPPORT_HEAD * m.supports.len() as u64;
            g
        });
        let data = at;
        at += soup_bytes(&m.mesh);
        let mut supports = Vec::with_capacity(m.supports.len());
        for p in &m.supports {
            supports.push(at);
            at += soup_bytes(&p.mesh);
        }
        plans.push(ModelPlan {
            group,
            data,
            supports,
        });
    }
    (plans, models_at, at)
}

/// Write `m`'s triangles less `centre` as a soup.
fn write_soup(w: &mut impl Write, m: &Mesh, centre: Vec3) -> Result<()> {
    let mut buf = Vec::with_capacity(TRIANGLE as usize * 1024);
    for chunk in m.triangles.chunks(1024) {
        buf.clear();
        for t in chunk {
            for &i in t {
                let v = widen(m.vertices[i as usize]);
                for k in 0..3 {
                    buf.extend_from_slice(&((v[k] - centre[k]) as f32).to_le_bytes());
                }
            }
        }
        w.write_all(&buf)?;
    }
    Ok(())
}

/// The raft's X and Y range and thickness, in the model's frame, from its
/// pads; none: CHITUBOX's empty range and 0.
fn grid_info(m: &ProjectModel, centre: Vec3) -> [f64; 5] {
    let mut b = slicecraft_domain::geometry::Bounds::EMPTY;
    for p in m.supports.iter().filter(|p| p.kind == PieceKind::Pad) {
        b = b.union(&p.bounds());
    }
    if b.is_empty() {
        let max = f64::from(f32::MAX);
        return [max, -max, max, -max, 0.0];
    }
    [
        b.min[0] - centre[0],
        b.max[0] - centre[0],
        b.min[1] - centre[1],
        b.max[1] - centre[1],
        b.max[2] - b.min[2],
    ]
}

fn point(out: &mut Out, p: Vec3) {
    out.f32(p[0]).f32(p[1]).f32(p[2]);
}

/// Write `project` to `w`. Returns the bytes written.
pub fn write_to(project: &ResinProject, picture: &Preview, w: &mut impl Write) -> Result<u64> {
    ensure!(!project.models.is_empty(), "a project needs a model");
    let thumbnail = rgb15_rle(picture);
    let (plans, models_at, total) = plan(project, thumbnail.len() as u64);
    u32_at(total, "the end of the last mesh")?;
    let count = u32::try_from(project.models.len()).context("too many models")?;
    let mut head = Out::with_capacity(Order::Little, 512);
    head.u32(MAGIC)
        .u32(count)
        .u32(models_at as u32)
        .u32((PROJECT_HEAD + SOFTWARE_INFO) as u32)
        .u32(PROJECT_HEAD as u32);
    head.zeros(PROJECT_HEAD as usize - head.len());
    head.u32(SOFTWARE).u32(VERSION);
    let thumbnail_at = PROJECT_HEAD + SOFTWARE_INFO + THUMBNAIL_HEAD;
    head.u32(picture.width)
        .u32(picture.height)
        .u32(thumbnail_at as u32)
        .u32(thumbnail.len() as u32)
        .zeros(16);
    w.write_all(&head.data)?;
    w.write_all(&thumbnail)?;
    let frames: Vec<(Vec3, f64)> = project.models.iter().map(frame).collect();
    for ((m, p), (centre, bottom)) in project.models.iter().zip(&plans).zip(&frames) {
        let size = soup_bytes(&m.mesh);
        let mut h = Out::with_capacity(Order::Little, MODEL_HEAD as usize);
        h.fixed(fit_name(&m.name), NAME);
        h.f32(centre[0]).f32(centre[1]).f32(*bottom);
        h.u32(p.group.map_or(u32::MAX, |g| g as u32));
        h.u32(p.data as u32);
        h.u32(size as u32);
        h.u32(0);
        h.u32((size >> 32) as u32);
        h.zeros(MODEL_HEAD as usize - h.len());
        w.write_all(&h.data)?;
    }
    for ((m, p), (centre, _)) in project.models.iter().zip(&plans).zip(&frames) {
        if let Some(group) = p.group {
            let heads = group + GROUP_HEAD + GRID_INFO;
            let data = p.data + soup_bytes(&m.mesh);
            let data_size: u64 = m.supports.iter().map(|s| soup_bytes(&s.mesh)).sum();
            let mut g = Out::with_capacity(
                Order::Little,
                (GROUP_HEAD + GRID_INFO + SUPPORT_HEAD * m.supports.len() as u64) as usize,
            );
            g.u32(m.supports.len() as u32)
                .u32(heads as u32)
                .u32(data as u32)
                .u32(data_size as u32);
            g.zeros(GROUP_HEAD as usize - g.len());
            for v in grid_info(m, *centre) {
                g.f32(v);
            }
            for (s, at) in m.supports.iter().zip(&p.supports) {
                let local = |q: Vec3| [0, 1, 2].map(|i| q[i] - centre[i]);
                // A head's first point is the end that touches the model:
                // the top of a tip, the bottom of one standing on the model.
                let (top, bottom, rt, rb) = match s.kind {
                    PieceKind::Pad => (RAFT_TOP, RAFT_BOTTOM, 1.0, 1.0),
                    PieceKind::StandTip => {
                        (local(s.bottom), local(s.top), s.bottom_radius, s.top_radius)
                    }
                    _ => (local(s.top), local(s.bottom), s.top_radius, s.bottom_radius),
                };
                g.u32(SUPPORT_MAGIC).u32(support_type(s.kind));
                point(&mut g, top);
                point(&mut g, bottom);
                g.f32(rt).f32(rb);
                g.u32(*at as u32).u32(soup_bytes(&s.mesh) as u32);
                g.f32(0.0).f32(0.0).zeros(16);
            }
            w.write_all(&g.data)?;
        }
        write_soup(w, &m.mesh, *centre)?;
        for s in &m.supports {
            write_soup(w, &s.mesh, *centre)?;
        }
    }
    Ok(total)
}

/// Write `project` to `path`, beside it first and renamed into place.
pub fn write(project: &ResinProject, picture: &Preview, path: &Path) -> Result<u64> {
    create_parent(path)?;
    let temp = temp_beside(path);
    let result = (|| {
        let file =
            File::create(&temp).with_context(|| format!("cannot write {}", path.display()))?;
        let mut w = BufWriter::with_capacity(1 << 20, file);
        let n = write_to(project, picture, &mut w)?;
        w.flush()?;
        drop(w);
        std::fs::rename(&temp, path).with_context(|| format!("cannot write {}", path.display()))?;
        Ok(n)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// Reads fixed blocks and soups at offsets, checked against the length.
struct Reader<R: Read + Seek> {
    r: R,
    len: u64,
    /// Soup bytes read so far. Meshes never share bytes, so more than the
    /// file holds means heads pointing at the same data again and again.
    soups: u64,
}

impl<R: Read + Seek> Reader<R> {
    fn block(&mut self, at: u64, n: u64, what: &str) -> Result<Vec<u8>> {
        ensure!(
            at.checked_add(n).is_some_and(|end| end <= self.len),
            "{what} at {at}, {n} bytes, runs past the end of the file ({} bytes)",
            self.len
        );
        self.r.seek(SeekFrom::Start(at))?;
        let mut b = vec![0; n as usize];
        self.r.read_exact(&mut b)?;
        Ok(b)
    }

    /// A soup of `n` bytes at `at` as a mesh.
    fn soup(&mut self, at: u64, n: u64, what: &str) -> Result<Mesh> {
        ensure!(
            n.is_multiple_of(TRIANGLE),
            "{what}: {n} bytes is not whole triangles"
        );
        ensure!(
            at.checked_add(n).is_some_and(|end| end <= self.len),
            "{what} at {at}, {n} bytes, runs past the end of the file ({} bytes)",
            self.len
        );
        self.soups += n;
        ensure!(
            self.soups <= self.len,
            "{what}: the meshes add up to more than the file holds; heads point at the same data"
        );
        ensure!(
            n / TRIANGLE * 3 <= u64::from(u32::MAX),
            "{what}: too many triangles for one mesh"
        );
        self.r.seek(SeekFrom::Start(at))?;
        let count = (n / TRIANGLE) as usize;
        let mut mesh = Mesh {
            vertices: Vec::with_capacity(count * 3),
            triangles: Vec::with_capacity(count),
        };
        let mut buf = vec![0u8; TRIANGLE as usize * 4096];
        let mut left = count;
        while left > 0 {
            let take = left.min(4096);
            let b = &mut buf[..take * TRIANGLE as usize];
            self.r.read_exact(b)?;
            for t in b.chunks_exact(TRIANGLE as usize) {
                let base = mesh.vertices.len() as u32;
                for c in t.chunks_exact(12) {
                    let f = |k: usize| f32::from_le_bytes(c[k * 4..k * 4 + 4].try_into().unwrap());
                    mesh.vertices.push([f(0), f(1), f(2)]);
                }
                mesh.triangles.push([base, base + 1, base + 2]);
            }
            left -= take;
        }
        Ok(mesh)
    }
}

/// Read a project from `r`, `len` bytes long, into plate coordinates.
pub fn read_from<R: Read + Seek>(r: R, len: u64) -> Result<(ResinProject, Preview)> {
    let mut r = Reader { r, len, soups: 0 };
    let head = r.block(0, PROJECT_HEAD, "the project head")?;
    let mut h = In::new(&head, Order::Little);
    let magic = h.u32()?;
    if magic != MAGIC {
        bail!("not a CHITUBOX project: magic {magic:#010x}, expected {MAGIC:#010x}");
    }
    let count = u64::from(h.u32()?);
    let models_at = u64::from(h.u32()?);
    let thumbnail_at = u64::from(h.u32()?);
    ensure!(
        count.saturating_mul(MODEL_HEAD) <= len,
        "{count} models do not fit in {len} bytes"
    );
    let t = r.block(thumbnail_at, THUMBNAIL_HEAD, "the thumbnail head")?;
    let mut t = In::new(&t, Order::Little);
    let (width, height) = (t.u32()?, t.u32()?);
    let (data_at, data_size) = (u64::from(t.u32()?), u64::from(t.u32()?));
    let picture = if width == 0 || height == 0 {
        Preview::blank(0, 0)
    } else {
        ensure!(
            width <= MAX_THUMBNAIL && height <= MAX_THUMBNAIL,
            "a {width} x {height} thumbnail is too big"
        );
        // A run of up to 4096 pixels takes 4 bytes.
        ensure!(
            u64::from(width) * u64::from(height) <= data_size.saturating_mul(1024),
            "a {width} x {height} thumbnail cannot come from {data_size} bytes"
        );
        let data = r.block(data_at, data_size, "the thumbnail")?;
        from_rgb15_rle(&data, width, height)?
    };
    let heads = r.block(models_at, count * MODEL_HEAD, "the model heads")?;
    let mut models = Vec::with_capacity(count as usize);
    for k in 0..count as usize {
        let mut m = In::new(&heads[k * MODEL_HEAD as usize..], Order::Little);
        let name = m.fixed(NAME)?;
        let (x, y, z) = (m.f32()?, m.f32()?, m.f32()?);
        let group = m.u32()?;
        let data = u64::from(m.u32()?);
        let low = u64::from(m.u32()?);
        let _color = m.u32()?;
        let size = low | (u64::from(m.u32()?) << 32);
        if size == 0 && group == u32::MAX {
            // CHITUBOX leaves heads of deleted models: no mesh, no supports.
            continue;
        }
        let mut mesh = r.soup(data, size, &format!("model {k}'s mesh"))?;
        // The frame: local points are on the plate at + (x, y, z - lowest).
        let lowest = if mesh.is_empty() {
            0.0
        } else {
            mesh.bounds().min[2]
        };
        let offset = [x, y, z - lowest];
        mesh.translate(offset);
        let mut supports = Vec::new();
        if group != u32::MAX {
            let g = r.block(u64::from(group), GROUP_HEAD + GRID_INFO, "a support group")?;
            let mut g = In::new(&g, Order::Little);
            let n = u64::from(g.u32()?);
            let heads_at = u64::from(g.u32()?);
            let list = r.block(
                heads_at,
                n.saturating_mul(SUPPORT_HEAD),
                "the support heads",
            )?;
            for s in list.chunks_exact(SUPPORT_HEAD as usize) {
                let mut s = In::new(s, Order::Little);
                if s.u32()? != SUPPORT_MAGIC {
                    continue;
                }
                let kind = piece_kind(s.u32()?);
                let top = [s.f32()?, s.f32()?, s.f32()?];
                let bottom = [s.f32()?, s.f32()?, s.f32()?];
                let (rt, rb) = (s.f32()?, s.f32()?);
                let (at, size) = (u64::from(s.u32()?), u64::from(s.u32()?));
                if at == 0 || size == 0 {
                    continue;
                }
                let mut mesh = r.soup(at, size, "a support's mesh")?;
                mesh.translate(offset);
                let plate = |p: Vec3| [0, 1, 2].map(|i| p[i] + offset[i]);
                let (top, bottom, rt, rb) = match kind {
                    PieceKind::Pad => {
                        let b = mesh.bounds();
                        let c = b.center();
                        ([c[0], c[1], b.max[2]], [c[0], c[1], b.min[2]], 0.0, 0.0)
                    }
                    // Braces may run upward, and a head standing on the
                    // model starts at its contact below: top goes on top.
                    _ if top[2] < bottom[2] => (plate(bottom), plate(top), rb, rt),
                    _ => (plate(top), plate(bottom), rt, rb),
                };
                supports.push(SupportPiece {
                    kind,
                    top,
                    bottom,
                    top_radius: rt,
                    bottom_radius: rb,
                    mesh,
                });
            }
        }
        models.push(ProjectModel {
            name,
            mesh,
            supports,
        });
    }
    Ok((ResinProject { models }, picture))
}

/// Read a project file.
pub fn read(path: &Path) -> Result<(ResinProject, Preview)> {
    let file = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let len = file.metadata()?.len();
    read_from(BufReader::with_capacity(1 << 20, file), len)
        .with_context(|| format!("in {}", path.display()))
}

/// `.chitubox` files on disk.
pub struct ChituboxFiles;

impl ResinProjects for ChituboxFiles {
    fn write(&self, project: &ResinProject, picture: &Preview, path: &Path) -> Result<u64> {
        write(project, picture, path)
    }

    fn read(&self, path: &Path) -> Result<(ResinProject, Preview)> {
        read(path)
    }
}

#[cfg(test)]
mod tests;
