//! FDM project use cases: arrange objects on the bed, put objects and parts
//! on filament slots, paint triangles, and add a thumbnail to G-code.

pub mod check;
pub mod edit;
pub mod paint;
pub mod settings;
pub mod spec;

pub use paint::{Facing, PaintReport};

use std::io::{BufRead, Write};

use anyhow::{bail, Result};
use base64::Engine as _;
use slicecraft_domain::fdm::paint::PaintTree;
use slicecraft_domain::fdm::Filament;
use slicecraft_domain::geometry::{Bounds, Transform};
use slicecraft_domain::mesh::Mesh;
use slicecraft_domain::scene::{Object, Scene};

/// A rectangle on the bed objects must avoid, `[x0, y0, x1, y1]` mm.
pub type Keepout = [f64; 4];

/// Arrange objects in rows from the front-left, biggest first, inside the
/// bed and around `keepouts`. Returns the objects that did not fit.
pub fn arrange(
    scene: &mut Scene,
    bed: [f64; 2],
    spacing: f64,
    keepouts: &[Keepout],
) -> Vec<String> {
    let boxes: Vec<Bounds> = scene.objects.iter().map(Object::bounds).collect();
    let (moves, missing) = placements(&boxes, bed, spacing, keepouts);
    for (o, d) in scene.objects.iter_mut().zip(moves) {
        o.transform = o.transform.then(&Transform::translation(d));
    }
    missing
        .into_iter()
        .map(|i| scene.objects[i].name.clone())
        .collect()
}

/// Where [`arrange`] moves objects whose printed parts have these plate
/// bounds: a move per object, and the objects that did not fit.
pub fn placements(
    boxes: &[Bounds],
    bed: [f64; 2],
    spacing: f64,
    keepouts: &[Keepout],
) -> (Vec<[f64; 3]>, Vec<usize>) {
    let margin = 5.0;
    let mut order: Vec<usize> = (0..boxes.len()).collect();
    order.sort_by(|a, b| boxes[*b].size()[1].total_cmp(&boxes[*a].size()[1]));
    let mut placed: Vec<Keepout> = keepouts.to_vec();
    let mut moves = vec![[0.0; 3]; boxes.len()];
    let mut missing = Vec::new();
    for i in order {
        let b = boxes[i];
        if b.is_empty() {
            continue;
        }
        let [w, d, _] = b.size();
        let mut spot = None;
        let mut y = margin;
        'rows: while y + d <= bed[1] - margin {
            let mut x = margin;
            while x + w <= bed[0] - margin {
                let r = [x, y, x + w, y + d];
                let grown = [
                    r[0] - spacing,
                    r[1] - spacing,
                    r[2] + spacing,
                    r[3] + spacing,
                ];
                match placed.iter().find(|p| overlaps(p, &grown)) {
                    None => {
                        spot = Some(r);
                        break 'rows;
                    }
                    Some(p) => x = p[2] + spacing,
                }
            }
            y += 1.0;
        }
        match spot {
            Some(r) => {
                placed.push(r);
                moves[i] = [r[0] - b.min[0], r[1] - b.min[1], -b.min[2]];
            }
            None => missing.push(i),
        }
    }
    let [dx, dy] = center_group(bed, keepouts, &placed[keepouts.len()..]);
    for m in &mut moves {
        m[0] += dx;
        m[1] += dy;
    }
    (moves, missing)
}

/// How far to move the placed group to the middle of the bed, when it stays
/// clear of the keep-outs there.
fn center_group(bed: [f64; 2], keepouts: &[Keepout], placed: &[Keepout]) -> [f64; 2] {
    if placed.is_empty() {
        return [0.0; 2];
    }
    let group = placed
        .iter()
        .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |g, r| {
            [
                g[0].min(r[0]),
                g[1].min(r[1]),
                g[2].max(r[2]),
                g[3].max(r[3]),
            ]
        });
    let dx = (bed[0] - (group[2] - group[0])) / 2.0 - group[0];
    let dy = (bed[1] - (group[3] - group[1])) / 2.0 - group[1];
    let clear = placed
        .iter()
        .map(|r| [r[0] + dx, r[1] + dy, r[2] + dx, r[3] + dy])
        .all(|r| !keepouts.iter().any(|k| overlaps(k, &r)));
    if clear {
        [dx, dy]
    } else {
        [0.0; 2]
    }
}

fn overlaps(a: &Keepout, b: &Keepout) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// Up to `n` of `candidates`, closest to `name` first (edit distance,
/// ignoring case).
pub fn closest(name: &str, candidates: &[String], n: usize) -> Vec<String> {
    let distance = |a: &str, b: &str| -> usize {
        let (a, b): (Vec<char>, Vec<char>) = (
            a.to_lowercase().chars().collect(),
            b.to_lowercase().chars().collect(),
        );
        let mut row: Vec<usize> = (0..=b.len()).collect();
        for (i, ca) in a.iter().enumerate() {
            let mut prev = row[0];
            row[0] = i + 1;
            for (j, cb) in b.iter().enumerate() {
                let next = (prev + usize::from(ca != cb))
                    .min(row[j] + 1)
                    .min(row[j + 1] + 1);
                prev = row[j + 1];
                row[j + 1] = next;
            }
        }
        row[b.len()]
    };
    let mut ranked: Vec<(usize, &String)> =
        candidates.iter().map(|c| (distance(name, c), c)).collect();
    ranked.sort();
    ranked.into_iter().take(n).map(|(_, c)| c.clone()).collect()
}

/// Find an object by index or name.
pub fn find_object(scene: &(impl Names + ?Sized), key: &str) -> Result<usize> {
    let names = scene.object_names();
    if let Ok(i) = key.parse::<usize>() {
        if i < names.len() {
            return Ok(i);
        }
    }
    let hits: Vec<usize> = (0..names.len()).filter(|&i| names[i] == key).collect();
    match hits.as_slice() {
        [one] => Ok(*one),
        [] => bail!(
            "no object '{key}'. Objects: {}",
            names
                .iter()
                .enumerate()
                .map(|(i, n)| format!("{i} {n}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => bail!("{} objects are named '{key}'; use the index", hits.len()),
    }
}

/// Object and part names, of a scene or of its outline, for finding targets.
pub trait Names {
    fn object_names(&self) -> Vec<&str>;
    fn part_names(&self, object: usize) -> Vec<&str>;
}

impl Names for Scene {
    fn object_names(&self) -> Vec<&str> {
        self.objects.iter().map(|o| o.name.as_str()).collect()
    }

    fn part_names(&self, object: usize) -> Vec<&str> {
        self.objects[object]
            .parts
            .iter()
            .map(|p| p.name.as_str())
            .collect()
    }
}

impl Names for slicecraft_domain::scene::Outline {
    fn object_names(&self) -> Vec<&str> {
        self.objects.iter().map(|o| o.name.as_str()).collect()
    }

    fn part_names(&self, object: usize) -> Vec<&str> {
        self.objects[object]
            .parts
            .iter()
            .map(|p| p.name.as_str())
            .collect()
    }
}

/// `OBJECT=SLOT` or `OBJECT/PART=SLOT`.
pub fn assign(scene: &mut Scene, spec: &str, slots: u32) -> Result<String> {
    let (target, slot) = spec
        .rsplit_once('=')
        .ok_or_else(|| anyhow::anyhow!("'{spec}' is not OBJECT=SLOT"))?;
    let slot: u32 = slot
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("'{slot}' is not a slot number"))?;
    if slot == 0 || slot > slots {
        bail!("slot {slot} is outside 1..{slots}");
    }
    let (object, part) = match target.split_once('/') {
        Some((o, p)) => (o, Some(p)),
        None => (target, None),
    };
    let i = find_object(scene, object.trim())?;
    let o = &mut scene.objects[i];
    match part {
        None => {
            o.filament = Some(slot);
            if o.parts.len() == 1 {
                o.parts[0].filament = None;
            }
            Ok(format!("{} on slot {slot}", o.name))
        }
        Some(p) => {
            let p = p.trim();
            let k = match p.parse::<usize>() {
                Ok(k) if k < o.parts.len() => k,
                _ => o
                    .parts
                    .iter()
                    .position(|x| x.name == p)
                    .ok_or_else(|| anyhow::anyhow!("{} has no part '{p}'", o.name))?,
            };
            o.parts[k].filament = Some(slot);
            Ok(format!("{}/{} on slot {slot}", o.name, o.parts[k].name))
        }
    }
}

/// Colours for slots with no known filament, so slots still differ.
pub const SLOT_PALETTE: [[u8; 3]; 8] = [
    [235, 235, 235],
    [60, 60, 60],
    [220, 40, 40],
    [40, 100, 225],
    [245, 200, 30],
    [40, 170, 70],
    [240, 130, 30],
    [150, 70, 200],
];

/// The colour of a slot: its filament's, or the palette's.
pub fn slot_color(filaments: &[Filament], slot: u32) -> [u8; 3] {
    filaments.iter().find(|f| f.slot == slot).map_or_else(
        || SLOT_PALETTE[(slot.max(1) as usize - 1) % SLOT_PALETTE.len()],
        |f| f.color.0,
    )
}

/// How a solid part is drawn in slot colours.
pub struct PartPicture {
    pub object: usize,
    pub part: usize,
    /// A colour per triangle of the part's mesh.
    pub colors: Vec<[u8; 3]>,
    /// Triangles drawn by `overlay` instead (split paint); empty when none.
    pub hidden: Vec<bool>,
    /// The leaves of split paint, in the part's own coordinates.
    pub overlay: Mesh,
    /// A colour per overlay triangle.
    pub overlay_colors: Vec<[u8; 3]>,
}

/// What a picture of a project shows.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Show {
    /// Slot colours and colour paint.
    #[default]
    Colors,
    /// Support paint: enforced green, blocked red, the rest grey.
    Supports,
    /// Seam paint, in the same colours.
    Seam,
    /// Downward faces flatter than this many degrees from horizontal in
    /// orange, above the object's bottom.
    Overhangs(f64),
}

const GREY: [u8; 3] = [200, 200, 200];
const ENFORCED: [u8; 3] = [40, 170, 70];
const BLOCKED: [u8; 3] = [220, 40, 40];
const OVERHANG: [u8; 3] = [240, 130, 30];

/// Every solid part in slot colours: the part's slot, paint over it, and
/// the pieces of split paint as their own triangles.
pub fn part_pictures(scene: &Scene, filaments: &[Filament]) -> Vec<PartPicture> {
    part_pictures_as(scene, filaments, Show::Colors)
}

/// Every solid part as `show` says.
pub fn part_pictures_as(scene: &Scene, filaments: &[Filament], show: Show) -> Vec<PartPicture> {
    use slicecraft_domain::fdm::paint::split4;
    fn leaves(
        tree: &PaintTree,
        p: [slicecraft_domain::geometry::Vec3; 3],
        out: &mut Vec<([slicecraft_domain::geometry::Vec3; 3], u32)>,
    ) -> bool {
        match tree {
            PaintTree::Leaf(s) => {
                out.push((p, *s));
                true
            }
            PaintTree::Split4(c) => c
                .iter()
                .zip(split4(&p))
                .all(|(child, q)| leaves(child, q, out)),
            PaintTree::Other { .. } => false,
        }
    }
    let mut out = Vec::new();
    for (i, o) in scene.objects.iter().enumerate() {
        for (k, part) in o.parts.iter().enumerate() {
            if !part.kind.is_solid() {
                continue;
            }
            let base = o.part_slot(k);
            let color = |s: u32| slot_color(filaments, if s == 0 { base } else { s });
            let state_color = |s: u32| match s {
                paint::ENFORCE => ENFORCED,
                paint::BLOCK => BLOCKED,
                _ => GREY,
            };
            let (painting, fill) = match show {
                Show::Colors => (part.paint.clone(), slot_color(filaments, base)),
                Show::Supports => (paint::layer_paint(part, paint::Layer::Supports), GREY),
                Show::Seam => (paint::layer_paint(part, paint::Layer::Seam), GREY),
                Show::Overhangs(_) => (Default::default(), GREY),
            };
            let mut picture = PartPicture {
                object: i,
                part: k,
                colors: vec![fill; part.mesh.triangles.len()],
                hidden: Vec::new(),
                overlay: Mesh::default(),
                overlay_colors: Vec::new(),
            };
            if let Show::Overhangs(angle) = show {
                use slicecraft_domain::geometry::{cross, length, sub, widen};
                let min_cos = angle.clamp(0.0, 90.0).to_radians().cos();
                let bottom = o.bounds().min[2];
                let t = part.transform.then(&o.transform);
                let world: Vec<_> = part
                    .mesh
                    .vertices
                    .iter()
                    .map(|v| t.apply(widen(*v)))
                    .collect();
                for (c, tri) in picture.colors.iter_mut().zip(&part.mesh.triangles) {
                    let p = tri.map(|v| world[v as usize]);
                    let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
                    let l = length(n);
                    if l > 0.0 && n[2] / l < -min_cos && p.iter().any(|q| q[2] - bottom >= 0.05) {
                        *c = OVERHANG;
                    }
                }
            }
            let color = |s: u32| {
                if show == Show::Colors {
                    color(s)
                } else {
                    state_color(s)
                }
            };
            let mut pieces = Vec::new();
            for (t, code) in painting.iter() {
                let t = *t as usize;
                let Ok(tree) = PaintTree::decode(code) else {
                    continue;
                };
                if t >= picture.colors.len() {
                    continue;
                }
                picture.colors[t] = color(tree.dominant());
                if matches!(tree, PaintTree::Leaf(_)) {
                    continue;
                }
                pieces.clear();
                if leaves(&tree, part.mesh.corners(t), &mut pieces) {
                    if picture.hidden.is_empty() {
                        picture.hidden = vec![false; part.mesh.triangles.len()];
                    }
                    picture.hidden[t] = true;
                    for (q, s) in &pieces {
                        let base = picture.overlay.vertices.len() as u32;
                        for v in q {
                            picture
                                .overlay
                                .vertices
                                .push([v[0] as f32, v[1] as f32, v[2] as f32]);
                        }
                        picture.overlay.triangles.push([base, base + 1, base + 2]);
                        picture.overlay_colors.push(color(*s));
                    }
                }
            }
            out.push(picture);
        }
    }
    out
}

/// A colour per triangle of every solid part, as `(object, part, colours)`:
/// the slot covering most of a painted triangle, else the part's slot.
pub fn part_colors(scene: &Scene, filaments: &[Filament]) -> Vec<(usize, usize, Vec<[u8; 3]>)> {
    let mut out = Vec::new();
    for (i, o) in scene.objects.iter().enumerate() {
        for (k, part) in o.parts.iter().enumerate() {
            if !part.kind.is_solid() {
                continue;
            }
            let base = o.part_slot(k);
            let mut colors = vec![slot_color(filaments, base); part.mesh.triangles.len()];
            for (t, code) in part.paint.iter() {
                if let (Some(c), Ok(tree)) = (colors.get_mut(*t as usize), PaintTree::decode(code))
                {
                    let s = tree.dominant();
                    *c = slot_color(filaments, if s == 0 { base } else { s });
                }
            }
            out.push((i, k, colors));
        }
    }
    out
}

/// The plate as one mesh with a colour per triangle: paint, then the part's
/// filament, then the object's.
pub fn colored_mesh(scene: &Scene, filaments: &[Filament]) -> (Mesh, Vec<[u8; 3]>) {
    let mut mesh = Mesh::default();
    let mut colors = Vec::new();
    for (i, k, c) in part_colors(scene, filaments) {
        let o = &scene.objects[i];
        let mut m = Mesh::clone(&o.parts[k].mesh);
        m.transform(&o.parts[k].transform.then(&o.transform));
        mesh.append(&m);
        colors.extend(c);
    }
    (mesh, colors)
}

/// Copy G-code from `input` to `out` with one PNG thumbnail block after the
/// header block, replacing any thumbnail blocks. The Centauri Carbon shows
/// the last PNG block and looks for the slicer name in the first 30 lines,
/// so the header stays first.
pub fn add_thumbnail(
    input: impl BufRead,
    mut out: impl Write,
    png: &[u8],
    size: (u32, u32),
) -> Result<bool> {
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    let mut block = format!(
        "\n; THUMBNAIL_BLOCK_START\n\n;\n; thumbnail begin {}x{} {}\n",
        size.0,
        size.1,
        data.len()
    );
    for chunk in data.as_bytes().chunks(78) {
        block.push_str("; ");
        block.push_str(std::str::from_utf8(chunk).expect("base64 is ASCII"));
        block.push('\n');
    }
    block.push_str("; thumbnail end\n; THUMBNAIL_BLOCK_END\n\n");
    let mut placed = false;
    let mut skipping = false;
    let mut line_no = 0;
    for line in input.lines() {
        let line = line?;
        line_no += 1;
        let trimmed = line.trim();
        if trimmed == "; THUMBNAIL_BLOCK_START" {
            skipping = true;
            continue;
        }
        if skipping {
            if trimmed == "; THUMBNAIL_BLOCK_END" {
                skipping = false;
            }
            continue;
        }
        if !placed && line_no > 1 && !trimmed.starts_with(';') && !trimmed.is_empty() {
            // No header block: put it before the first command.
            out.write_all(block.as_bytes())?;
            placed = true;
        }
        out.write_all(line.as_bytes())?;
        out.write_all(b"\n")?;
        if !placed && trimmed == "; HEADER_BLOCK_END" {
            out.write_all(block.as_bytes())?;
            placed = true;
        }
    }
    if !placed {
        out.write_all(block.as_bytes())?;
    }
    Ok(placed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene() -> Scene {
        let mut s = Scene::default();
        for i in 0..4 {
            let mut o =
                Object::from_mesh(format!("c{i}"), Mesh::cuboid([0.0; 3], [40.0, 30.0, 10.0]));
            o.transform = Transform::translation([-100.0, 50.0 * f64::from(i), 7.0]);
            s.objects.push(o);
        }
        s
    }

    #[test]
    fn arranged_objects_stay_on_the_bed_apart_and_out_of_keepouts() {
        let mut s = scene();
        let keepout = [246.0, 0.0, 256.0, 20.0];
        let missing = arrange(&mut s, [256.0, 256.0], 5.0, &[keepout]);
        assert!(missing.is_empty());
        let boxes: Vec<Bounds> = s.objects.iter().map(Object::bounds).collect();
        for (i, a) in boxes.iter().enumerate() {
            assert!(a.min[0] >= 0.0 && a.max[0] <= 256.0 && a.min[1] >= 0.0 && a.max[1] <= 256.0);
            assert!(a.min[2].abs() < 1e-9);
            assert!(!overlaps(
                &[a.min[0], a.min[1], a.max[0], a.max[1]],
                &keepout
            ));
            for b in &boxes[i + 1..] {
                assert!(!overlaps(
                    &[a.min[0], a.min[1], a.max[0], a.max[1]],
                    &[b.min[0], b.min[1], b.max[0], b.max[1]]
                ));
            }
        }
        let mut big = Scene::default();
        big.objects.push(Object::from_mesh(
            "huge",
            Mesh::cuboid([0.0; 3], [300.0, 10.0, 10.0]),
        ));
        assert_eq!(
            arrange(&mut big, [256.0, 256.0], 5.0, &[]),
            vec!["huge".to_string()]
        );
    }

    #[test]
    fn assign_and_paint_set_slots() {
        let mut s = scene();
        assign(&mut s, "c1=3", 4).unwrap();
        assert_eq!(s.objects[1].filament, Some(3));
        assert!(assign(&mut s, "c1=5", 4).is_err());
        assert!(assign(&mut s, "nope=1", 4).is_err());
        let (mesh, colors) = colored_mesh(&s, &[]);
        assert_eq!(mesh.triangles.len(), colors.len());
    }

    #[test]
    fn the_closest_preset_comes_first() {
        let names: Vec<String> = [
            "0.12mm Fine @Elegoo CC2 0.4 nozzle",
            "0.16mm Optimal @Elegoo CC2 0.4 nozzle",
            "0.20mm Standard @Elegoo CC2 0.4 nozzle",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let near = closest("0.12mm Fine @Elegoo CC2 0.4 nozle", &names, 2);
        assert_eq!(near, vec![names[0].clone(), names[1].clone()]);
    }

    #[test]
    fn a_thumbnail_goes_after_the_header_and_replaces_old_ones() {
        let gcode = "; HEADER_BLOCK_START\n; generated by ElegooSlicer\n; HEADER_BLOCK_END\n\n; THUMBNAIL_BLOCK_START\n; thumbnail begin 1x1 4\n; AAAA\n; thumbnail end\n; THUMBNAIL_BLOCK_END\nG28\n";
        let mut out = Vec::new();
        assert!(add_thumbnail(gcode.as_bytes(), &mut out, &[1, 2, 3], (144, 144)).unwrap());
        let text = String::from_utf8(out).unwrap();
        assert_eq!(text.matches("thumbnail begin").count(), 1);
        assert!(text.contains("; thumbnail begin 144x144 4\n; AQID\n"));
        assert!(text.find("HEADER_BLOCK_END").unwrap() < text.find("thumbnail begin").unwrap());
        assert!(text.ends_with("G28\n"));
    }
}
