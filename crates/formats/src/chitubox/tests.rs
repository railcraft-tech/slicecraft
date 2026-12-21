use std::io::Cursor;

use serde_json::json;
use slicecraft_domain::mesh::Mesh;
use slicecraft_domain::resin::project::{pieces, PieceKind, ProjectModel, ResinProject};
use slicecraft_domain::resin::{Preview, ResinSettings};

use super::*;

/// A frustum as slicecraft's support builder makes it: two rings of 8 and
/// their centres.
fn frustum(a: Vec3, b: Vec3, ra: f64, rb: f64) -> Mesh {
    let mut m = Mesh::default();
    let n = 8u32;
    for (c, r) in [(a, ra), (b, rb)] {
        for k in 0..n {
            let ang = std::f64::consts::TAU * f64::from(k) / f64::from(n);
            m.vertices.push([
                (c[0] + r * ang.cos()) as f32,
                (c[1] + r * ang.sin()) as f32,
                c[2] as f32,
            ]);
        }
    }
    m.vertices.push(a.map(|v| v as f32));
    m.vertices.push(b.map(|v| v as f32));
    let (ca, cb) = (2 * n, 2 * n + 1);
    for k in 0..n {
        let k1 = (k + 1) % n;
        m.triangles.push([k, n + k1, k1]);
        m.triangles.push([k, n + k, n + k1]);
        m.triangles.push([ca, k1, k]);
        m.triangles.push([cb, n + k, n + k1]);
    }
    m
}

fn project() -> ResinProject {
    let mut supports = Mesh::default();
    supports.append(&frustum([0.0, 0.0, 10.2], [0.0, 0.0, 8.0], 0.2, 0.5));
    supports.append(&frustum([0.0, 0.0, 8.0], [0.0, 0.0, 2.0], 0.5, 0.5));
    supports.append(&frustum([0.0, 0.0, 2.0], [0.0, 0.0, 1.0], 0.5, 1.5));
    supports.append(&Mesh::cuboid([-3.0, -3.0, 0.0], [3.0, 3.0, 1.2]));
    supports.append(&frustum([2.0, 0.0, 14.0], [2.0, 0.0, 9.8], 0.5, 0.2));
    let mut pieces = pieces(&supports);
    // The box is no shape of slicecraft's: call it the pad, as a pad is.
    pieces[3].kind = PieceKind::Pad;
    assert_eq!(pieces[4].kind, PieceKind::StandTip);
    ResinProject {
        models: vec![
            ProjectModel {
                name: "Ładna figurka".into(),
                mesh: Mesh::cuboid([-5.0, -4.0, 10.0], [5.0, 4.0, 20.0]),
                supports: pieces,
            },
            ProjectModel {
                name: "x".repeat(300),
                mesh: Mesh::cuboid([30.0, 10.0, 0.0], [40.0, 12.0, 3.0]),
                supports: Vec::new(),
            },
        ],
    }
}

fn picture() -> Preview {
    let mut p = Preview::blank(16, 8);
    for (i, px) in p.rgb.chunks_exact_mut(3).enumerate() {
        px.copy_from_slice(&if i % 16 < 6 { [248, 0, 0] } else { [0, 0, 248] });
    }
    p
}

fn written() -> Vec<u8> {
    let mut out = Vec::new();
    let n = write_to(&project(), &picture(), &mut out).unwrap();
    assert_eq!(n, out.len() as u64);
    out
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn f32_at(b: &[u8], at: usize) -> f32 {
    f32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

/// Triangles as sorted corner lists, rounded, to compare meshes whose
/// vertices are numbered differently.
fn shape(m: &Mesh) -> Vec<[i64; 9]> {
    let mut out: Vec<[i64; 9]> = m
        .triangles
        .iter()
        .map(|t| {
            let mut c = [0i64; 9];
            for (k, &i) in t.iter().enumerate() {
                for j in 0..3 {
                    c[k * 3 + j] = (f64::from(m.vertices[i as usize][j]) * 1000.0).round() as i64;
                }
            }
            c
        })
        .collect();
    out.sort();
    out
}

#[test]
fn the_layout_is_chitubox_s() {
    let b = written();
    assert_eq!(u32_at(&b, 0), MAGIC);
    assert_eq!(u32_at(&b, 4), 2);
    assert_eq!(u32_at(&b, 12), 420, "thumbnail head");
    assert_eq!(u32_at(&b, 16), 412, "software info");
    assert!(b[20..412].iter().all(|&c| c == 0));
    assert_eq!(&b[412..420], &[0, 0, 0, 0, 0, 0, 0, 2]);
    assert_eq!((u32_at(&b, 420), u32_at(&b, 424)), (16, 8));
    assert_eq!(u32_at(&b, 428), 452);
    let thumbnail = u32_at(&b, 432) as usize;
    let models = u32_at(&b, 8) as usize;
    assert_eq!(models, 452 + thumbnail);
    // The first model: name, centre, bottom, supports first.
    let m = &b[models..models + 680];
    assert_eq!(&m[..14], "Ładna figurka".as_bytes());
    assert_eq!(m[14], 0);
    assert_eq!(
        (f32_at(m, 256), f32_at(m, 260), f32_at(m, 264)),
        (0.0, 0.0, 10.0)
    );
    let group = u32_at(m, 268) as usize;
    assert_eq!(group, models + 2 * 680);
    let data = u32_at(m, 272) as usize;
    assert_eq!(u32_at(m, 276), 12 * 36);
    assert_eq!(u32_at(m, 284), 0, "high half of the size");
    // The second: a name cut on a character edge, no supports.
    let m2 = &b[models + 680..models + 1360];
    assert_eq!(m2[254], b'x');
    assert_eq!(m2[255], 0);
    assert_eq!(u32_at(m2, 268), u32::MAX);
    // Supports: count, heads after group and grid info, data after the model.
    assert_eq!(u32_at(&b, group), 5);
    let heads = u32_at(&b, group + 4) as usize;
    assert_eq!(heads, group + 436);
    assert_eq!(heads + 5 * 72, data, "the model's mesh follows the heads");
    assert_eq!(u32_at(&b, group + 8) as usize, data + 12 * 36);
    assert_eq!(u32_at(&b, group + 12), 4 * 32 * 36 + 12 * 36);
    // The raft, in the model's frame (centre 0, 0, 15).
    let grid: Vec<f32> = (0..5).map(|k| f32_at(&b, group + 416 + 4 * k)).collect();
    assert_eq!(grid, [-3.0, 3.0, -3.0, 3.0, 1.2]);
    let head = |k: usize| &b[heads + 72 * k..heads + 72 * (k + 1)];
    let types: Vec<u32> = (0..5).map(|k| u32_at(head(k), 4)).collect();
    assert_eq!(types, [1, 3, 4, 6, 2]);
    assert!((0..5).all(|k| u32_at(head(k), 0) == SUPPORT_MAGIC));
    // Standing on the model, as CHITUBOX's: the first point is the contact
    // below, with the thin radius.
    let stand = head(4);
    assert_eq!(
        (f32_at(stand, 16), f32_at(stand, 28)),
        (9.8 - 15.0, 14.0 - 15.0)
    );
    assert!((f32_at(stand, 32) - 0.2).abs() < 1e-5 && (f32_at(stand, 36) - 0.5).abs() < 1e-5);
    // The tip: from its contact 0.2 into the model down, local Z.
    let tip = head(0);
    assert_eq!(
        (f32_at(tip, 16), f32_at(tip, 28)),
        (10.2 - 15.0, 8.0 - 15.0)
    );
    assert_eq!((f32_at(tip, 32), f32_at(tip, 36)), (0.2, 0.5));
    assert_eq!(u32_at(tip, 40) as usize, data + 12 * 36);
    assert_eq!(u32_at(tip, 44), 32 * 36);
    assert!(tip[48..].iter().all(|&c| c == 0));
    let raft = head(3);
    assert_eq!((f32_at(raft, 16), f32_at(raft, 28)), (-1e8, -1e9));
    // The model's soup is centred on its box.
    let corner: Vec<f32> = (0..3).map(|k| f32_at(&b, data + 4 * k)).collect();
    assert!(
        corner
            .iter()
            .zip([5.0, 4.0, 5.0])
            .all(|(c, h)| c.abs() == h),
        "{corner:?}"
    );
}

#[test]
fn a_project_reads_back_as_it_was_written() {
    let b = written();
    let len = b.len() as u64;
    let (p, pic) = read_from(Cursor::new(b), len).unwrap();
    assert_eq!(pic, picture());
    let want = project();
    assert_eq!(p.models.len(), 2);
    assert_eq!(p.models[0].name, want.models[0].name);
    assert_eq!(p.models[1].name, "x".repeat(255));
    for (got, want) in p.models.iter().zip(&want.models) {
        assert_eq!(shape(&got.mesh), shape(&want.mesh));
        assert_eq!(got.supports.len(), want.supports.len());
        for (g, w) in got.supports.iter().zip(&want.supports) {
            assert_eq!(g.kind, w.kind);
            assert_eq!(shape(&g.mesh), shape(&w.mesh));
            if g.kind != PieceKind::Pad {
                assert!(g.top[2] >= g.bottom[2], "{g:?}");
                for k in 0..3 {
                    assert!((g.top[k] - w.top[k]).abs() < 1e-4, "{g:?}");
                    assert!((g.bottom[k] - w.bottom[k]).abs() < 1e-4, "{g:?}");
                }
                assert!((g.top_radius - w.top_radius).abs() < 1e-5);
            }
        }
    }
}

#[test]
fn damaged_files_are_refused() {
    let b = written();
    let mut bad = b.clone();
    bad[0] = 0;
    let e = read_from(Cursor::new(bad), b.len() as u64).unwrap_err();
    assert!(e.to_string().contains("not a CHITUBOX project"), "{e}");
    let cut = b[..b.len() - 10].to_vec();
    let n = cut.len() as u64;
    assert!(read_from(Cursor::new(cut), n).is_err());
    let mut huge = b.clone();
    huge[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(read_from(Cursor::new(huge), b.len() as u64).is_err());
    // Model heads all pointing at one big mesh: refused once the copies
    // add up to more than the file holds.
    let mut big = Mesh::default();
    for k in 0..200 {
        let x = f64::from(k) * 2.0;
        big.append(&Mesh::cuboid([x, 0.0, 0.0], [x + 1.0, 1.0, 1.0]));
    }
    let tiny = || ProjectModel {
        name: "tiny".into(),
        mesh: Mesh::cuboid([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]),
        supports: Vec::new(),
    };
    let shared = ResinProject {
        models: vec![
            ProjectModel {
                name: "big".into(),
                mesh: big,
                supports: Vec::new(),
            },
            tiny(),
            tiny(),
            tiny(),
        ],
    };
    let mut out = Vec::new();
    write_to(&shared, &picture(), &mut out).unwrap();
    let models = u32_at(&out, 8) as usize;
    let data = out[models + 272..models + 280].to_vec();
    for k in 1..4 {
        let at = models + 680 * k + 272;
        out[at..at + 8].copy_from_slice(&data);
    }
    let e = read_from(Cursor::new(out.clone()), out.len() as u64).unwrap_err();
    assert!(e.to_string().contains("more than the file holds"), "{e:#}");
    // A thumbnail far bigger than its data could make.
    let mut thumb = b.clone();
    thumb[420..424].copy_from_slice(&4000u32.to_le_bytes());
    thumb[424..428].copy_from_slice(&4000u32.to_le_bytes());
    let e = read_from(Cursor::new(thumb), b.len() as u64).unwrap_err();
    assert!(e.to_string().contains("thumbnail"), "{e}");
    assert!(super::u32_at(5_000_000_000, "x")
        .unwrap_err()
        .to_string()
        .contains("4 GiB"));
}

#[test]
fn support_types_go_both_ways() {
    use PieceKind::*;
    for k in [Tip, StandTip, Pillar, Base, Joint, Pad] {
        assert_eq!(piece_kind(support_type(k)), k);
    }
    assert_eq!(support_type(Other), 3);
    assert_eq!(piece_kind(5), Base);
    assert_eq!(piece_kind(7), Joint);
    assert_eq!(piece_kind(99), Other);
}

/// CHITUBOX's own projects, when `CHITUBOX_SAMPLES` names a folder of them.
#[test]
fn chitubox_s_own_projects_read() {
    let Some(dir) = std::env::var_os("CHITUBOX_SAMPLES") else {
        return;
    };
    for f in std::fs::read_dir(dir).unwrap().flatten() {
        let path = f.path();
        if path.extension().is_none_or(|e| e != "chitubox") {
            continue;
        }
        let (p, pic) = read(&path).unwrap();
        assert!(pic.width > 0 && pic.height > 0, "{}", path.display());
        for m in &p.models {
            assert!(!m.mesh.is_empty(), "{} {}", path.display(), m.name);
            for s in m.supports.iter().filter(|s| s.kind != PieceKind::Pad) {
                assert!(s.top[2] >= s.bottom[2] - 1e-4, "{} {s:?}", path.display());
            }
            let lowest = m
                .supports
                .iter()
                .fold(m.mesh.bounds().min[2], |z, s| z.min(s.bounds().min[2]));
            assert!(lowest > -0.01, "{} {}: {lowest}", path.display(), m.name);
            if !m.supports.is_empty() {
                assert!(
                    lowest < 0.01,
                    "{} {} stands on its supports: {lowest}",
                    path.display(),
                    m.name
                );
            }
        }
        // And written again, it reads the same.
        let mut out = Vec::new();
        write_to(&p, &pic, &mut out).unwrap();
        let n = out.len() as u64;
        let (q, _) = read_from(Cursor::new(out), n).unwrap();
        assert_eq!(q.models.len(), p.models.len());
        for (a, b) in p.models.iter().zip(&q.models) {
            assert_eq!(a.supports.len(), b.supports.len());
            assert_eq!(a.mesh.triangles.len(), b.mesh.triangles.len());
        }
    }
}

fn template() -> serde_json::Value {
    let setting =
        |v: serde_json::Value| json!({"type": "float", "currentvalue": v, "defaultvalue": v});
    json!({
        "printerinfo": {"machinetype": {"currentvalue": "ELEGOO Saturn 4 Ultra 16K"}},
        "current_material": 0,
        "material": [{
            "name": "Default",
            "current_slice": 0,
            "slice": [{
                "name": "Profile",
                "print": {
                    "layerheight": setting(json!(0.05)),
                    "normalexposuretime": setting(json!(2.5)),
                    "bottomlayercount": setting(json!(5)),
                    "normallayerliftheight": setting(json!(0.05)),
                    "printwaitmode": {"currentvalue": 1, "showlist": ["Resting time", "Light off delay"], "valuelist": ["0", "1"]},
                    "gcodeonly": setting(json!("keep"))
                },
                "advanced": {
                    "bantialiasing": setting(json!(true)),
                    "antialiaslevel": {"currentvalue": 1, "valuelist": ["2", "4", "8"]},
                    "edgeblurtype": {"currentvalue": 0, "valuelist": ["None", "Gray Scale Level", "Anti-aliasing Level"]},
                    "normallightintensitypwm": setting(json!(255))
                },
                "resin": {"resindensity": setting(json!(1.1))}
            }]
        }]
    })
}

#[test]
fn a_profile_takes_the_settings_as_a_material_of_its_own() {
    let s = ResinSettings {
        layer_height: 0.03,
        exposure: 1.8,
        bottom_layers: 4,
        anti_aliasing: 16,
        resin_density: 1.2,
        ..ResinSettings::default()
    };
    let (out, replaced, notes) = profile::with_settings(&template(), &s, "slicecraft").unwrap();
    assert!(!replaced);
    assert_eq!(out["current_material"], 1);
    let m = &out["material"][1];
    assert_eq!(m["name"], "slicecraft");
    let slice = &m["slice"][0];
    assert_eq!(slice["print"]["layerheight"]["currentvalue"], 0.03);
    assert_eq!(slice["print"]["normalexposuretime"]["currentvalue"], 1.8);
    assert_eq!(slice["print"]["bottomlayercount"]["currentvalue"], 4);
    assert_eq!(slice["print"]["normallayerliftheight"]["currentvalue"], 3.0);
    assert_eq!(slice["print"]["gcodeonly"]["currentvalue"], "keep");
    assert_eq!(
        slice["print"]["layerheight"]["defaultvalue"], 0.05,
        "only the value changes"
    );
    assert_eq!(
        slice["advanced"]["antialiaslevel"]["currentvalue"], 2,
        "8 is the highest offered"
    );
    assert_eq!(slice["advanced"]["edgeblurtype"]["currentvalue"], 2);
    assert_eq!(
        slice["print"]["printwaitmode"]["currentvalue"], 0,
        "rest times are set"
    );
    assert_eq!(slice["resin"]["resindensity"]["currentvalue"], 1.2);
    // The template's own material is left as it was.
    assert_eq!(out["material"][0], template()["material"][0]);
    assert!(
        notes.iter().any(|n| n.contains("anti-aliasing 16")),
        "{notes:?}"
    );
    assert!(
        notes
            .iter()
            .any(|n| n.contains("no ") && n.contains("lightofftime")),
        "{notes:?}"
    );
    // Again on its own output: the material is replaced, not added.
    let (again, replaced, _) = profile::with_settings(&out, &s, "slicecraft").unwrap();
    assert!(replaced);
    assert_eq!(again["material"].as_array().unwrap().len(), 2);
    assert_eq!(again["current_material"], 1);
    // Anti-aliasing off.
    let off = ResinSettings {
        anti_aliasing: 1,
        ..s
    };
    let (out, _, _) = profile::with_settings(&template(), &off, "slicecraft").unwrap();
    assert_eq!(
        out["material"][1]["slice"][0]["advanced"]["bantialiasing"]["currentvalue"],
        false
    );
    assert!(profile::with_settings(&json!({"printerinfo": {}}), &off, "x").is_err());
    // Only light-off delays: that waiting mode.
    let delays = ResinSettings {
        light_off_delay: 2.0,
        bottom_light_off_delay: 2.0,
        wait_before_cure: 0.0,
        bottom_wait_before_cure: 0.0,
        ..ResinSettings::default()
    };
    let (out, _, _) = profile::with_settings(&template(), &delays, "slicecraft").unwrap();
    assert_eq!(
        out["material"][1]["slice"][0]["print"]["printwaitmode"]["currentvalue"],
        1
    );
    // A material with no settings at all is refused.
    let mut empty = template();
    empty["material"][0]["slice"][0] = json!(7);
    let e = profile::with_settings(&empty, &delays, "slicecraft").unwrap_err();
    assert!(e.to_string().contains("no print"), "{e}");
}

#[test]
fn the_installed_profile_is_found_by_machine_name() {
    let dir = std::env::temp_dir().join(format!("slicecraft-chitubox-{}", std::process::id()));
    let vendor = dir.join("Conf").join("MachineConfig").join("ELEGOO");
    std::fs::create_dir_all(&vendor).unwrap();
    std::fs::write(
        vendor.join("a.cfgx"),
        b"{\"printerinfo\": {\"machinetype\": {\"currentvalue\": \"Other\"}}}",
    )
    .unwrap();
    std::fs::write(
        vendor.join("b.cfgx"),
        serde_json::to_vec(&template()).unwrap(),
    )
    .unwrap();
    std::fs::write(vendor.join("c.cfgx"), b"not json").unwrap();
    let found = profile::find(&dir, "elegoo saturn 4 ultra 16k").unwrap();
    assert_eq!(found, vendor.join("b.cfgx"));
    // Two for the machine: the one CHITUBOX lists wins.
    std::fs::write(
        vendor.join("d.cfgx"),
        serde_json::to_vec(&template()).unwrap(),
    )
    .unwrap();
    std::fs::write(
        dir.join("Conf").join("MachineConfig").join("addMachineList.cfgx"),
        "current: 0\nroot:\n  - type: DefaultItem\n    dir: ELEGOO/\n    machine_model: x\n    config_path: d.cfgx\n",
    )
    .unwrap();
    assert_eq!(
        profile::find(&dir, "ELEGOO Saturn 4 Ultra 16K").unwrap(),
        vendor.join("d.cfgx")
    );
    let found = vendor.join("b.cfgx");
    assert!(profile::find(&dir, "Mars 5").is_none());
    let out = dir.join("out").join("p.cfgx");
    let made = profile::make(&found, &ResinSettings::default(), "slicecraft").unwrap();
    assert_eq!(made.report.machine, "ELEGOO Saturn 4 Ultra 16K");
    profile::save(&made, &out).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
    assert_eq!(v["material"][1]["name"], "slicecraft");
    std::fs::remove_dir_all(&dir).unwrap();
}
