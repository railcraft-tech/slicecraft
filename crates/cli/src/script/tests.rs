use std::path::Path;

use slicecraft_application::task::Task;

use crate::commands::output::{Frontend, Outcome, Product};

use super::api::{script_tools, EXPOSED, INDEX};
use super::{run, Limits, Request};

fn eval(dir: &Path, source: &str) -> Outcome {
    run(
        dir,
        Request {
            source: source.into(),
            imports: dir.to_path_buf(),
            args: serde_json::Map::new(),
            limits: Limits::default(),
            output_dir: None,
            frontend: Frontend::Mcp,
            task: Task::FREE,
        },
    )
}

fn printed(outcome: &Outcome) -> String {
    match &outcome.product {
        Product::Many(items) => items
            .iter()
            .map(|p| match p {
                Product::Text(t) | Product::Data { text: t, .. } => t.clone(),
                _ => String::new(),
            })
            .collect(),
        _ => String::new(),
    }
}

#[test]
fn tools_are_functions_and_return_data() {
    let dir = std::env::temp_dir();
    let out = eval(
        &dir,
        r#"let p = printers_show(#{ id: "saturn4-ultra-16k" }); print(p.kind.plate.width_px);"#,
    );
    assert_eq!(out.code, 0, "{}", out.notes);
    assert_eq!(printed(&out).trim(), "15120");
    let list = eval(&dir, "printers_list().len()");
    assert_eq!(list.code, 0, "{}", list.notes);
    assert_eq!(printed(&list).trim(), "2");
}

#[test]
fn a_picture_with_data_is_a_field_of_it_and_both_are_emitted() {
    let dir = crate::commands::output::ScratchDir::new("script-pictured");
    let gcode = crate::commands::tests::ONE_LAYER;
    std::fs::write(dir.join("a.gcode"), gcode).unwrap();
    let out = eval(
        &dir,
        r#"let l = fdm_layer(#{ input: "a.gcode", index: 0, size: 32, output: "inline" });
           print(`${l.pieces.len()} ${l.picture.name}`);
           emit([l, #{ done: true }]);"#,
    );
    assert_eq!(out.code, 0, "{}", out.notes);
    let out = out.deliver(Frontend::Mcp);
    assert!(
        out.stdout.starts_with("2 a-layer-0.png\n{\"frame\":"),
        "{}",
        out.stdout
    );
    assert!(!out.stdout.contains("picture"), "{}", out.stdout);
    assert!(
        out.stdout.trim_end().ends_with("{\"done\":true}"),
        "{}",
        out.stdout
    );
    assert_eq!(out.images.len(), 1);
    assert!(!dir.join("a-layer-0.png").exists(), "inline writes nothing");
}

#[test]
fn a_failed_tool_throws_a_catchable_tool_error() {
    let dir = std::env::temp_dir();
    let out = eval(
        &dir,
        r#"try { printers_show(#{ id: "nope" }); } catch (e) { print(e.tool + " " + e.code); }"#,
    );
    assert_eq!(out.code, 0, "{}", out.notes);
    assert_eq!(printed(&out).trim(), "printers_show 1");
    let uncaught = eval(&dir, r#"printers_show(#{ id: "nope" })"#);
    assert_eq!(uncaught.code, 1);
    assert!(
        uncaught.notes.contains("unknown printer"),
        "{}",
        uncaught.notes
    );
}

#[test]
fn scripts_stay_inside_the_directory_and_cannot_eval() {
    let dir = std::env::temp_dir();
    assert_eq!(eval(&dir, r#"read_text("../etc/passwd")"#).code, 1);
    assert_eq!(eval(&dir, r#"read_text("/etc/passwd")"#).code, 1);
    assert_eq!(eval(&dir, r#"eval("1")"#).code, 2);
    assert_eq!(eval(&dir, "script_run()").code, 1);
}

#[cfg(unix)]
#[test]
fn a_link_out_of_the_directory_is_refused() {
    let dir = crate::commands::output::ScratchDir::new("script-link");
    std::os::unix::fs::symlink("/etc", dir.join("lnk")).unwrap();
    let out = eval(&dir, r#"read_text("lnk/hostname")"#);
    assert_eq!(out.code, 1);
    assert!(out.notes.contains("through a link"), "{}", out.notes);
    let w = eval(&dir, r#"write_text("lnk/x", "no")"#);
    assert_eq!(w.code, 1);
    assert_eq!(eval(&dir, r#"write_text("fine/y.txt", "yes")"#).code, 0);
}

#[test]
fn every_entry_and_tool_is_documented() {
    for entry in EXPOSED {
        assert!(
            !entry.page.text.trim().is_empty(),
            "{} has an empty page",
            entry.page.file
        );
        assert!(
            entry.page.text.contains(entry.name),
            "{} does not mention {}",
            entry.page.file,
            entry.name
        );
        for member in entry.members() {
            if entry.name != "tools" {
                assert!(
                    entry.page.text.contains(member),
                    "{} does not document {member}",
                    entry.page.file
                );
            }
        }
        assert!(
            INDEX.text.contains(entry.page.file),
            "README.md does not link {}",
            entry.page.file
        );
    }
    let tools_page = EXPOSED
        .iter()
        .find(|e| e.name == "tools")
        .unwrap()
        .page
        .text;
    for tool in script_tools() {
        assert!(
            tools_page.contains(tool.name),
            "tools.md does not list {}",
            tool.name
        );
    }
}

#[test]
fn the_reference_documents_everything_from_the_code() {
    use super::api::Kind;
    use super::reference;
    let dir = std::env::temp_dir();
    let r = reference::build(&dir, None, false).unwrap();
    for e in EXPOSED.iter().filter(|e| e.kind == Kind::Function) {
        let found: Vec<_> = r.functions.iter().filter(|f| f.name == e.name).collect();
        assert!(!found.is_empty(), "{} is not in the reference", e.name);
        for f in found {
            assert!(!f.doc.is_empty(), "{} has no doc comment", f.signature);
            assert!(
                f.params.iter().all(|p| p.kind != "?" && p.name != "_"),
                "{} has untyped params",
                f.signature
            );
        }
    }
    for e in EXPOSED.iter().filter(|e| e.kind == Kind::Type) {
        let t = r.types.iter().find(|t| t.name == e.name).expect("type");
        assert!(!t.doc.is_empty(), "{} has no doc comment", t.name);
        for member in e.members() {
            let m = t.members.iter().find(|m| m.name == member);
            let m = m.unwrap_or_else(|| panic!("{}.{member} is not in the reference", t.name));
            assert!(!m.doc.is_empty(), "{} has no doc comment", m.signature);
        }
    }
    assert_eq!(r.tools.len(), script_tools().count());
    for (t, tool) in r.tools.iter().zip(script_tools()) {
        let keys = tool.input_schema["properties"].as_object().unwrap().len() - 1;
        assert_eq!(t.arguments.len(), keys, "{}", t.name);
        assert!(!t.returns.is_empty());
    }
    for d in &r.data_types {
        assert!(!d.doc.is_empty(), "data type {} has no doc comment", d.name);
        for f in &d.fields {
            assert!(
                !f.doc.is_empty(),
                "{}.{} has no doc comment",
                d.name,
                f.name
            );
        }
    }
    assert!(r.builtins.is_empty());

    let one = reference::build(&dir, Some("resin_slice"), false).unwrap();
    assert_eq!(one.tools.len(), 1);
    assert!(one.functions.is_empty());
    for name in ["SliceReport", "ResinFormat"] {
        assert!(
            one.data_types.iter().any(|d| d.name == name),
            "{name} did not come along"
        );
    }
    assert!(reference::build(&dir, Some("nope"), false).is_err());
    for name in ["save", "Artifact.save"] {
        let member = reference::build(&dir, Some(name), false).unwrap();
        assert_eq!(member.types.len(), 1, "{name}");
        assert_eq!(member.types[0].members.len(), 1, "{name}");
    }
    assert!(!reference::build(&dir, Some("trim"), true)
        .unwrap()
        .builtins
        .is_empty());
}

#[test]
fn tool_functions_carry_their_docs_in_the_rhai_metadata() {
    let dir = std::env::temp_dir();
    let session = std::rc::Rc::new(super::Session::new(&dir, Frontend::Mcp, None, Task::FREE));
    let engine = super::engine::build(&session, &Limits::default(), &dir);
    let meta: serde_json::Value =
        serde_json::from_str(&engine.gen_fn_metadata_to_json(false).unwrap()).unwrap();
    let slice = meta["functions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "resin_slice" && f["numParams"] == 1)
        .expect("resin_slice(args)");
    assert_eq!(slice["params"][0]["name"], "args");
    assert_eq!(slice["returnType"], "Map");
    let doc = slice["docComments"].to_string();
    assert!(doc.contains("`input` (string, required)"), "{doc}");
    assert!(doc.contains("Returns: SliceReport"), "{doc}");
}

#[test]
fn tool_warnings_reach_the_log() {
    let dir = crate::commands::output::ScratchDir::new("script-warnings");
    // An inlay alone floats: fdm_project warns, and the script's log says so.
    let mut stl = Vec::new();
    slicecraft_formats::stl::write(
        &slicecraft_domain::mesh::Mesh::cuboid([0.0, 0.0, 5.0], [10.0, 10.0, 6.0]),
        &mut stl,
    )
    .unwrap();
    std::fs::write(dir.join("inlay.stl"), stl).unwrap();
    let out = eval(
        &dir,
        r#"fdm_project(#{ input: ["inlay.stl@1"], output: "p.3mf", arrange: false })"#,
    );
    assert_eq!(out.code, 0, "{}", out.notes);
    assert!(
        out.notes.contains("[fdm_project] warning:"),
        "{}",
        out.notes
    );
}

#[test]
fn memory_projects_are_painted_in_place_and_saved_once() {
    let dir = crate::commands::output::ScratchDir::new("script-memory");
    let mut stl = Vec::new();
    slicecraft_formats::stl::write(
        &slicecraft_domain::mesh::Mesh::cuboid([0.0; 3], [20.0, 20.0, 20.0]),
        &mut stl,
    )
    .unwrap();
    std::fs::write(dir.join("cube.stl"), stl).unwrap();
    let out = eval(
        &dir,
        r#"
        fdm_project(#{ input: ["cube.stl"], output: "mem:p", filament: ["PLA:#ffffff", "PLA:#ff0000"] });
        fdm_paint(#{ input: "mem:p", output: "mem:p", ops: [
            #{ slot: 2, view: "front", polygon: [[-100.0, -100.0], [400.0, -100.0], [400.0, 400.0], [-100.0, 400.0]] },
            #{ slot: 2, facing: "up" }
        ] });
        // A failed call in place leaves the project as it was.
        try { fdm_paint(#{ input: "mem:p", output: "mem:p", ops: [#{ slot: 9, facing: "up" }] }); } catch {}
        let info = fdm_info(#{ input: "mem:p" });
        print(info.painted);
        let picture = mesh_render(#{ input: "mem:p", view: "front", size: 64, output: "inline" });
        print(mem_list()[0].saved);
        fdm_save(#{ input: "mem:p", output: "out/p.3mf", compression: "fast" });
        print(mem_list()[0].saved);
        fdm_paint(#{ input: "mem:p", output: "mem:q", ops: [#{ slot: 2, facing: "down" }] });
        print(mem_drop("mem:p"));
        "#,
    );
    assert_eq!(out.code, 0, "{}", out.notes);
    let text = printed(&out);
    assert!(text.contains("[[2, 4]]"), "{text}");
    assert!(text.contains("false\ntrue\ntrue"), "{text}");
    assert!(dir.join("out/p.3mf").is_file());
    assert!(!dir.join("mem:p").exists());
    // mem:q was never saved: the log says so.
    assert!(
        out.notes.contains("not saved, now gone: mem:q"),
        "{}",
        out.notes
    );
    let back = slicecraft_formats::orca::read(&dir.join("out/p.3mf")).unwrap();
    assert_eq!(back.package.scene.objects[0].parts[0].paint.len(), 4);
}
