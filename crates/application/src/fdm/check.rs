//! What is wrong with a plate before the slicer says so.

use slicecraft_domain::geometry::Bounds;
use slicecraft_domain::scene::Scene;

use super::settings::Config;
use super::Keepout;

/// A place on the bed objects must not take, and what it is.
pub type NamedKeepout = (Keepout, String);

fn number(config: &Config, key: &str) -> Option<f64> {
    let v = config.get(key)?;
    let text = match v {
        serde_json::Value::Array(a) => a.first()?.as_str()?.to_string(),
        other => other.as_str()?.to_string(),
    };
    text.trim_end_matches('%').trim().parse().ok()
}

/// Where the prime tower stands and how much bed it takes, estimated the
/// way the slicer sizes it: the purge volume of every change in a layer,
/// spread over the tower's width at the layer height, plus its brim. `None`
/// when there is no tower: it is off, or one slot prints alone.
pub fn prime_tower(config: &Config, slots_used: usize) -> Option<Keepout> {
    let off = config.get("enable_prime_tower").and_then(|v| v.as_str()) == Some("0");
    if off || slots_used < 2 {
        return None;
    }
    let x = number(config, "wipe_tower_x").unwrap_or(15.0);
    let y = number(config, "wipe_tower_y").unwrap_or(220.0);
    let (w, d) = tower_size(config, slots_used);
    Some([x, y, x + w, y + d])
}

/// Width and depth of the prime tower with its brim, mm.
fn tower_size(config: &Config, slots_used: usize) -> (f64, f64) {
    let width = number(config, "prime_tower_width").unwrap_or(35.0);
    let volume = number(config, "prime_volume").unwrap_or(45.0);
    let layer = number(config, "layer_height").unwrap_or(0.2).max(0.05);
    let brim = number(config, "prime_tower_brim_width")
        .unwrap_or(3.0)
        .max(0.0);
    let changes = (slots_used - 1) as f64;
    // Measured on ElegooSlicer 1.5 (CC2, 35 mm tower, 4 slots): 0.10 mm
    // layers need about 65 mm, 0.12 mm about 55 mm. The plain volume
    // formula undershoots by about this factor.
    const MEASURED: f64 = 1.55;
    let depth = (MEASURED * volume * changes / (layer * width)).max(width * 0.5);
    (width + 2.0 * brim, depth + 2.0 * brim)
}

/// Slots an object prints with: its parts' slots and its paint.
pub fn object_slots(o: &slicecraft_domain::scene::Object) -> Vec<u32> {
    let mut used: Vec<u32> = (0..o.parts.len())
        .filter(|&k| o.parts[k].kind.is_solid())
        .map(|k| o.part_slot(k))
        .collect();
    for part in o.parts.iter().filter(|p| p.kind.is_solid()) {
        for (_, code) in part.paint.iter() {
            if let Ok(tree) = slicecraft_domain::fdm::paint::PaintTree::decode(code) {
                let mut states = Vec::new();
                tree.states(&mut states);
                used.extend(states.into_iter().filter(|s| *s > 0));
            }
        }
    }
    used.sort_unstable();
    used.dedup();
    used
}

/// Slots any part of `scene` prints with, paint included.
pub fn slots_used(scene: &Scene) -> usize {
    let mut used: Vec<u32> = scene.objects.iter().flat_map(object_slots).collect();
    used.sort_unstable();
    used.dedup();
    used.len()
}

/// Move the prime tower to free bed when where `config` puts it is off the
/// bed, on an object, or on `fixed` (the purge area). Returns what moved.
pub fn fit_prime_tower(
    scene: &Scene,
    bed: [f64; 3],
    fixed: &[Keepout],
    config: &mut Config,
) -> Option<String> {
    let used = slots_used(scene);
    let tower = prime_tower(config, used)?;
    let margin = 5.0;
    let objects: Vec<Keepout> = scene
        .objects
        .iter()
        .map(|o| o.bounds())
        .filter(|b| !b.is_empty())
        .map(|b| {
            [
                b.min[0] - margin,
                b.min[1] - margin,
                b.max[0] + margin,
                b.max[1] + margin,
            ]
        })
        .collect();
    let free = |r: &Keepout| {
        r[0] >= 0.0
            && r[1] >= 0.0
            && r[2] <= bed[0]
            && r[3] <= bed[1]
            && !objects.iter().chain(fixed).any(|o| overlaps(o, r))
    };
    if free(&tower) {
        return None;
    }
    let (w, d) = (tower[2] - tower[0], tower[3] - tower[1]);
    // From the back-left corner, row by row towards the front.
    let mut y = bed[1] - d - margin;
    while y >= margin {
        let mut x = margin;
        while x + w <= bed[0] - margin {
            let r = [x, y, x + w, y + d];
            if free(&r) {
                let set = |config: &mut Config, key: &str, v: f64| {
                    let text = serde_json::Value::String(crate::fdm::settings::text(
                        &serde_json::json!(v.round()),
                    ));
                    match config.get_mut(key) {
                        Some(serde_json::Value::Array(a)) if !a.is_empty() => a[0] = text,
                        _ => {
                            config.insert(key.to_string(), serde_json::Value::Array(vec![text]));
                        }
                    }
                };
                set(config, "wipe_tower_x", x);
                set(config, "wipe_tower_y", y);
                return Some(format!(
                    "moved the prime tower to X {:.0} Y {:.0}: where the settings put it ({:.0}, {:.0}), its estimated {:.0} x {:.0} mm would leave the bed or meet an object",
                    x.round(), y.round(), tower[0], tower[1], w, d
                ));
            }
            x += 5.0;
        }
        y -= 5.0;
    }
    Some(format!(
        "no free place on the bed for the prime tower ({:.0} x {:.0} mm estimated); the slicer may refuse the plate. Move objects or turn the tower off",
        w, d
    ))
}

/// The Centauri Carbon 2's purge and wiper area, and the prime tower where
/// the project settings put it (or where the stock settings do).
pub fn cc2_keepouts(config: Option<&Config>, slots_used: usize) -> Vec<NamedKeepout> {
    let mut out = vec![(
        [246.0, 0.0, 256.0, 20.0],
        "the purge and wiper area".to_string(),
    )];
    let stock = Config::new();
    if let Some(tower) = prime_tower(config.unwrap_or(&stock), slots_used) {
        out.push((tower, "the prime tower".to_string()));
    }
    out
}

fn overlaps(a: &Keepout, b: &Keepout) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

fn rect(b: &Bounds) -> Keepout {
    [b.min[0], b.min[1], b.max[0], b.max[1]]
}

/// Problems that make the slicer refuse the plate, without saying which
/// object: a printed part off the bed or taller than the printer, or nothing
/// printed at all.
pub fn blocking(scene: &Scene, bed: [f64; 3]) -> Vec<String> {
    let mut out = Vec::new();
    let mut printed = 0;
    for (i, o) in scene.objects.iter().enumerate() {
        let b = o.bounds();
        if b.is_empty() || o.unprintable {
            continue;
        }
        printed += 1;
        let off = b.min[0] < -0.01
            || b.min[1] < -0.01
            || b.max[0] > bed[0] + 0.01
            || b.max[1] > bed[1] + 0.01;
        if off {
            out.push(format!(
                "[{i}] {} spans X {:.1}..{:.1}, Y {:.1}..{:.1}: off the {}x{} mm bed",
                o.name, b.min[0], b.max[0], b.min[1], b.max[1], bed[0], bed[1]
            ));
        }
        if b.max[2] > bed[2] + 0.01 {
            out.push(format!(
                "[{i}] {} is {:.1} mm tall; the printer builds {} mm",
                o.name, b.max[2], bed[2]
            ));
        }
        if b.min[2] < -0.05 {
            out.push(format!(
                "[{i}] {} goes {:.2} mm below the bed",
                o.name, -b.min[2]
            ));
        }
    }
    if printed == 0 {
        out.push("nothing on the plate prints: every object is empty, unprintable, or only modifiers and blockers".into());
    }
    out
}

/// Plate problems: objects off the bed or in a keep-out, floating, below
/// the bed, overlapping each other, with nothing to print, or on a slot the
/// project has no filament for.
pub fn warnings(
    scene: &Scene,
    bed: [f64; 3],
    keepouts: &[NamedKeepout],
    slots: Option<usize>,
) -> Vec<String> {
    let mut out = Vec::new();
    let boxes: Vec<Bounds> = scene.objects.iter().map(|o| o.bounds()).collect();
    for (i, (o, b)) in scene.objects.iter().zip(&boxes).enumerate() {
        let name = format!("[{i}] {}", o.name);
        if b.is_empty() {
            out.push(format!(
                "{name} has no printed part, only modifiers, blockers, or enforcers"
            ));
            continue;
        }
        if b.min[2] > 0.05 {
            out.push(format!(
                "{name} floats {:.2} mm above the bed: the slicer drops it or prints it in the air. Make it a part of the object it belongs to",
                b.min[2]
            ));
        } else if b.min[2] < -0.05 {
            out.push(format!("{name} goes {:.2} mm below the bed", -b.min[2]));
        }
        if b.min[0] < -0.01
            || b.min[1] < -0.01
            || b.max[0] > bed[0] + 0.01
            || b.max[1] > bed[1] + 0.01
        {
            out.push(format!(
                "{name} spans X {:.1}..{:.1}, Y {:.1}..{:.1}: off the {}x{} mm bed",
                b.min[0], b.max[0], b.min[1], b.max[1], bed[0], bed[1]
            ));
        }
        if b.max[2] > bed[2] + 0.01 {
            out.push(format!(
                "{name} is {:.1} mm tall; the printer builds {} mm",
                b.max[2], bed[2]
            ));
        }
        for (k, what) in keepouts {
            if overlaps(&rect(b), k) {
                out.push(format!("{name} is on {what}"));
            }
        }
        for (j, other) in boxes.iter().enumerate().skip(i + 1) {
            if !other.is_empty() && overlaps(&rect(b), &rect(other)) {
                out.push(format!(
                    "{name} and [{j}] {} overlap on the bed (their outlines' boxes). Co-registered meshes belong in one object as parts",
                    scene.objects[j].name
                ));
            }
        }
        if let Some(n) = slots {
            for s in object_slots(o).into_iter().filter(|s| *s as usize > n) {
                out.push(format!(
                    "{name} uses slot {s} but the project has {n} filament(s); the slicer puts it on slot 1"
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use slicecraft_domain::geometry::Transform;
    use slicecraft_domain::mesh::Mesh;
    use slicecraft_domain::scene::{Object, Part, PartKind};

    #[test]
    fn plate_problems_are_found() {
        let mut floating = Object::from_mesh(
            "inlay",
            Mesh::cuboid([10.0, 10.0, 12.6], [20.0, 20.0, 13.3]),
        );
        floating.filament = Some(5);
        let body = Object::from_mesh("lid", Mesh::cuboid([0.0, 0.0, 0.0], [30.0, 30.0, 13.3]));
        let mut off = Object::from_mesh("off", Mesh::cuboid([-20.0, 0.0, 0.0], [5.0, 5.0, 5.0]));
        off.transform = Transform::translation([0.0, 100.0, 0.0]);
        let mut only_blocker = Object::from_mesh("b", Mesh::cuboid([100.0; 3], [101.0; 3]));
        only_blocker.parts[0].kind = PartKind::SupportBlocker;
        let purge = Object::from_mesh("p", Mesh::cuboid([248.0, 2.0, 0.0], [250.0, 4.0, 1.0]));
        let scene = Scene {
            objects: vec![floating, body, off, only_blocker, purge],
            ..Scene::default()
        };
        let w = warnings(
            &scene,
            [256.0, 256.0, 256.0],
            &cc2_keepouts(None, 1),
            Some(4),
        );
        let has = |s: &str| w.iter().any(|x| x.contains(s));
        assert!(has("[0] inlay floats 12.60 mm"), "{w:?}");
        assert!(has("[0] inlay and [1] lid overlap"));
        assert!(has("uses slot 5"));
        assert!(has("[2] off spans X -20.0"));
        assert!(has("[3] b has no printed part"));
        assert!(has("[4] p is on the purge"));
        let _ = Part::default();
    }

    #[test]
    fn an_off_bed_plate_blocks_slicing_and_names_the_object() {
        let mut off = Object::from_mesh(
            "Pokrywa",
            Mesh::cuboid([-70.0, -15.0, 0.0], [203.0, 126.0, 13.5]),
        );
        off.filament = Some(1);
        let ok = Object::from_mesh("Spod", Mesh::cuboid([10.0, 10.0, 0.0], [50.0, 50.0, 10.0]));
        let scene = Scene {
            objects: vec![off, ok],
            ..Scene::default()
        };
        let b = blocking(&scene, [256.0; 3]);
        assert_eq!(b.len(), 1, "{b:?}");
        assert!(b[0].starts_with("[0] Pokrywa spans X -70.0..203.0"));
        let mut only_blocker = Object::from_mesh("b", Mesh::cuboid([1.0; 3], [2.0; 3]));
        only_blocker.parts[0].kind = PartKind::SupportBlocker;
        let empty = Scene {
            objects: vec![only_blocker],
            ..Scene::default()
        };
        assert!(blocking(&empty, [256.0; 3])[0].starts_with("nothing on the plate prints"));
    }

    #[test]
    fn a_prime_tower_off_the_bed_moves_to_free_space() {
        let mut config: Config = serde_json::from_value(serde_json::json!({
            "wipe_tower_x": ["15"], "wipe_tower_y": ["220"], "prime_tower_width": "35",
            "prime_volume": "45", "layer_height": "0.1", "prime_tower_brim_width": "3"
        }))
        .unwrap();
        let mut a = Object::from_mesh("a", Mesh::cuboid([50.0, 50.0, 0.0], [200.0, 90.0, 10.0]));
        a.filament = Some(1);
        let mut b = Object::from_mesh("b", Mesh::cuboid([50.0, 100.0, 0.0], [200.0, 140.0, 10.0]));
        b.filament = Some(4);
        let mut c = Object::from_mesh("c", Mesh::cuboid([50.0, 150.0, 0.0], [90.0, 160.0, 10.0]));
        c.filament = Some(2);
        let mut d = Object::from_mesh("d", Mesh::cuboid([100.0, 150.0, 0.0], [140.0, 160.0, 10.0]));
        d.filament = Some(3);
        // Four slots: three changes a layer make the tower about 45 mm deep,
        // so at Y 220 it would leave the 256 mm bed.
        let scene = Scene {
            objects: vec![a, b, c, d],
            ..Scene::default()
        };
        assert_eq!(slots_used(&scene), 4);
        let moved = fit_prime_tower(
            &scene,
            [256.0; 3],
            &[[246.0, 0.0, 256.0, 20.0]],
            &mut config,
        )
        .unwrap();
        assert!(moved.starts_with("moved the prime tower"), "{moved}");
        let t = prime_tower(&config, 4).unwrap();
        assert!(t[3] <= 256.0 && t[1] >= 0.0, "{t:?}");
        assert!(fit_prime_tower(&scene, [256.0; 3], &[], &mut config).is_none());
        let single = Scene {
            objects: vec![scene.objects[0].clone()],
            ..Scene::default()
        };
        assert!(prime_tower(&config, slots_used(&single)).is_none());
    }
}
