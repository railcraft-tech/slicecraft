//! FDM project use cases: arrange objects on the bed, put objects and parts
//! on filament slots, paint triangles, and add a thumbnail to G-code.

pub mod check;
pub mod edit;
pub mod settings;
pub mod spec;

use std::io::{BufRead, Write};

use anyhow::{bail, Result};
use base64::Engine as _;
use serde::Serialize;
use slicecraft_domain::fdm::paint::{paint_triangle, Coverage, PaintTree};
use slicecraft_domain::fdm::Filament;
use slicecraft_domain::geometry::{cross, length, sub, widen, Bounds, Transform, Vec3};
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
    let margin = 5.0;
    let mut order: Vec<usize> = (0..scene.objects.len()).collect();
    let sizes: Vec<Bounds> = scene.objects.iter().map(Object::bounds).collect();
    order.sort_by(|a, b| sizes[*b].size()[1].total_cmp(&sizes[*a].size()[1]));
    let mut placed: Vec<Keepout> = keepouts.to_vec();
    let mut missing = Vec::new();
    for i in order {
        let b = sizes[i];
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
                let o = &mut scene.objects[i];
                o.transform = o.transform.then(&Transform::translation([
                    r[0] - b.min[0],
                    r[1] - b.min[1],
                    -b.min[2],
                ]));
            }
            None => missing.push(scene.objects[i].name.clone()),
        }
    }
    center_group(scene, bed, keepouts, &placed[keepouts.len()..]);
    missing
}

/// Move the placed group to the middle of the bed when it stays clear of
/// the keep-outs there.
fn center_group(scene: &mut Scene, bed: [f64; 2], keepouts: &[Keepout], placed: &[Keepout]) {
    if placed.is_empty() {
        return;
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
        for o in &mut scene.objects {
            o.transform = o.transform.then(&Transform::translation([dx, dy, 0.0]));
        }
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
pub fn find_object(scene: &Scene, key: &str) -> Result<usize> {
    if let Ok(i) = key.parse::<usize>() {
        if i < scene.objects.len() {
            return Ok(i);
        }
    }
    let hits: Vec<usize> = (0..scene.objects.len())
        .filter(|&i| scene.objects[i].name == key)
        .collect();
    match hits.as_slice() {
        [one] => Ok(*one),
        [] => bail!(
            "no object '{key}'. Objects: {}",
            scene
                .objects
                .iter()
                .enumerate()
                .map(|(i, o)| format!("{i} {}", o.name))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => bail!("{} objects are named '{key}'; use the index", hits.len()),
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

/// Which triangles to paint.
#[derive(Debug, Clone, Default)]
pub struct Selection {
    pub z: Option<[f64; 2]>,
    pub boxed: Option<[f64; 6]>,
    pub facing: Facing,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Facing {
    #[default]
    Any,
    Up,
    Down,
    Side,
}

impl Facing {
    pub fn parse(text: &str) -> Result<Self> {
        Ok(match text {
            "any" => Self::Any,
            "up" => Self::Up,
            "down" => Self::Down,
            "side" => Self::Side,
            other => bail!("facing '{other}': use up, down, side, or any"),
        })
    }

    fn accepts(self, normal_z: f64) -> bool {
        match self {
            Self::Any => true,
            Self::Up => normal_z > 0.7,
            Self::Down => normal_z < -0.7,
            Self::Side => normal_z.abs() <= 0.7,
        }
    }
}

impl Selection {
    /// How much of the triangle `p` the region covers. The region (a band, a
    /// box, or both) is convex, so every corner inside means all of it is.
    pub fn classify(&self, p: &[Vec3; 3]) -> Coverage {
        let lo = |i: usize| p.iter().map(|v| v[i]).fold(f64::INFINITY, f64::min);
        let hi = |i: usize| p.iter().map(|v| v[i]).fold(f64::NEG_INFINITY, f64::max);
        let mut all = true;
        if let Some([zlo, zhi]) = self.z {
            if hi(2) < zlo || lo(2) >= zhi {
                return Coverage::Outside;
            }
            all &= lo(2) >= zlo && hi(2) < zhi;
        }
        if let Some(b) = self.boxed {
            for i in 0..3 {
                if hi(i) < b[i] || lo(i) > b[i + 3] {
                    return Coverage::Outside;
                }
                all &= lo(i) >= b[i] && hi(i) <= b[i + 3];
            }
        }
        if all {
            Coverage::Inside
        } else {
            Coverage::Partial
        }
    }

    /// How finely to split edge triangles when the caller does not say: a
    /// quarter of the region's smallest extent, between 0.2 and 2 mm.
    pub fn default_edge(&self) -> f64 {
        let mut extent = f64::INFINITY;
        if let Some([lo, hi]) = self.z {
            extent = extent.min(hi - lo);
        }
        if let Some(b) = self.boxed {
            for i in 0..3 {
                extent = extent.min(b[i + 3] - b[i]);
            }
        }
        if extent.is_finite() {
            (extent / 4.0).clamp(0.2, 2.0)
        } else {
            1.0
        }
    }
}

/// What `fdm_paint` changed.
#[derive(Debug, Clone, Default, Serialize, schemars::JsonSchema)]
pub struct PaintReport {
    /// Triangles painted whole.
    pub whole: usize,
    /// Triangles split at the region's edge.
    pub split: usize,
    /// Triangles crossing the edge that already had split paint, left alone.
    pub kept: usize,
}

/// Paint the selected triangles of `objects` with `slot`. `max_edge` is how
/// fine edge triangles are split, in mm; `None` paints whole triangles by
/// their centre.
pub fn paint(
    scene: &mut Scene,
    objects: &[usize],
    slot: u32,
    sel: &Selection,
    max_edge: Option<f64>,
) -> PaintReport {
    let mut report = PaintReport::default();
    for &i in objects {
        let object = &mut scene.objects[i];
        let outer = object.transform;
        for part in object.parts.iter_mut().filter(|p| p.kind.is_solid()) {
            let t = part.transform.then(&outer);
            let mut paint: std::collections::BTreeMap<u32, Box<str>> =
                std::mem::take(&mut part.paint).into_iter().collect();
            for (k, tri) in part.mesh.triangles.iter().enumerate() {
                let p = tri.map(|v| t.apply(widen(part.mesh.vertices[v as usize])));
                let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
                let l = length(n);
                if l == 0.0 || !sel.facing.accepts(n[2] / l) {
                    continue;
                }
                let coverage = sel.classify(&p);
                let existing = paint
                    .get(&(k as u32))
                    .and_then(|c| PaintTree::decode(c).ok());
                let outside = match &existing {
                    None => Some(0),
                    Some(PaintTree::Leaf(s)) => Some(*s),
                    Some(_) => None,
                };
                let tree = match (coverage, outside) {
                    (Coverage::Outside, _) => continue,
                    (Coverage::Inside, _) => {
                        report.whole += 1;
                        PaintTree::Leaf(slot)
                    }
                    (Coverage::Partial, Some(outside)) => {
                        report.split += 1;
                        let edge = max_edge.unwrap_or_else(|| sel.default_edge());
                        paint_triangle(p, slot, outside, &|q| sel.classify(q), edge, 8)
                    }
                    (Coverage::Partial, None) => {
                        report.kept += 1;
                        continue;
                    }
                };
                match tree.encode() {
                    Some(code) => {
                        paint.insert(k as u32, code.into());
                    }
                    None => {
                        paint.remove(&(k as u32));
                    }
                }
            }
            part.paint = paint.into_iter().collect();
        }
    }
    report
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

/// The plate as one mesh with a colour per triangle: paint, then the part's
/// filament, then the object's.
pub fn colored_mesh(scene: &Scene, filaments: &[Filament]) -> (Mesh, Vec<[u8; 3]>) {
    let color = |slot: u32| -> [u8; 3] {
        filaments.iter().find(|f| f.slot == slot).map_or_else(
            || SLOT_PALETTE[(slot.max(1) as usize - 1) % SLOT_PALETTE.len()],
            |f| f.color.0,
        )
    };
    let mut mesh = Mesh::default();
    let mut colors = Vec::new();
    for o in &scene.objects {
        for (k, part) in o
            .parts
            .iter()
            .enumerate()
            .filter(|(_, p)| p.kind.is_solid())
        {
            let base = color(o.part_slot(k));
            let mut m = part.mesh.clone();
            m.transform(&part.transform.then(&o.transform));
            let mut painted = part.paint.iter().peekable();
            for t in 0..m.triangles.len() {
                let mut c = base;
                if let Some((_, code)) = painted.next_if(|(i, _)| *i as usize == t) {
                    if let Ok(tree) = PaintTree::decode(code) {
                        let mut states = Vec::new();
                        tree.states(&mut states);
                        if let Some(s) = states.into_iter().find(|s| *s > 0) {
                            c = color(s);
                        }
                    }
                }
                colors.push(c);
            }
            mesh.append(&m);
        }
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
        let sel = Selection {
            z: Some([12.0, 20.0]),
            ..Selection::default()
        };
        // The cube spans z 7..17: top faces inside, sides cross the band.
        let r = paint(&mut s, &[0], 2, &sel, Some(1.0));
        assert_eq!(r.whole, 2);
        assert_eq!(r.split, 8);
        let up = Selection {
            facing: Facing::Up,
            ..Selection::default()
        };
        let r = paint(&mut s, &[2], 4, &up, None);
        assert_eq!(r.whole, 2);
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
    fn a_band_narrower_than_the_triangles_still_paints_every_wall() {
        // A 40 x 30 x 20 box: each wall is two triangles from z 0 to 20, so no
        // corner and no centre is in the band 4..6.
        let mut s = Scene {
            objects: vec![Object::from_mesh(
                "box",
                Mesh::cuboid([0.0; 3], [40.0, 30.0, 20.0]),
            )],
            ..Scene::default()
        };
        let sel = Selection {
            z: Some([4.0, 6.0]),
            ..Selection::default()
        };
        let r = paint(&mut s, &[0], 2, &sel, None);
        assert_eq!((r.whole, r.split), (0, 8), "{r:?}");
        let painted: Vec<u32> = s.objects[0].parts[0]
            .paint
            .iter()
            .map(|(t, _)| *t)
            .collect();
        assert_eq!(painted.len(), 8);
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
