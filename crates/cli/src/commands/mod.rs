//! One function per CLI command. The MCP server and scripts call the same
//! functions through [`tools`].

use std::path::{Path, PathBuf};

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use self::output::Outcome;

pub mod args;
pub mod fdm;
pub mod mcp;
pub mod mesh;
pub mod output;
pub mod printers;
pub mod resin;
pub mod script;
pub mod skills;

pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
    /// Reads nothing outside its arguments and writes no file.
    pub read_only: bool,
    /// What a script gets back, and what `format: json` prints.
    pub returns: Returns,
    /// Parses the arguments, `cwd` included, and runs the command. Nothing is delivered yet.
    pub run: fn(&Value) -> Outcome,
    #[cfg(test)]
    fields: fn() -> &'static [&'static str],
    #[cfg(test)]
    parses: fn(&Value) -> Result<(), String>,
}

/// What a tool gives a script.
#[derive(Clone, Copy)]
pub enum Returns {
    /// Data: a map or an array. The schema comes from the Rust type the
    /// command serialises, with its `///` field comments as descriptions.
    Data(fn(&mut SchemaGenerator) -> Schema),
    /// A text report.
    Text,
    /// An `Artifact` holding a PNG.
    Picture,
    /// What the script emits.
    Run,
}

impl Returns {
    /// The Rhai type name of the result.
    pub fn rhai_type(self, generator: &mut SchemaGenerator) -> String {
        match self {
            Self::Data(schema) => {
                let s = schema(generator);
                if s.get("type").and_then(Value::as_str) == Some("array") {
                    "Array".into()
                } else {
                    "Map".into()
                }
            }
            Self::Text => "String".into(),
            Self::Picture => "Artifact".into(),
            Self::Run => "Dynamic".into(),
        }
    }
}

fn data<T: JsonSchema>(generator: &mut SchemaGenerator) -> Schema {
    generator.subschema_for::<T>()
}

/// Builds a [`Tool`] whose arguments deserialize into the type named in `run`.
macro_rules! tool {
    (
        name: $name:literal,
        description: $description:expr,
        read_only: $read_only:expr,
        returns: $returns:expr,
        input_schema: $schema:expr,
        run: |$cwd:ident, $args:ident: $ty:ty| $body:expr $(,)?
    ) => {
        Tool {
            name: $name,
            description: $description,
            read_only: $read_only,
            returns: $returns,
            input_schema: $schema,
            run: |value| invoke(value, |$cwd: &Path, $args: $ty| $body),
            #[cfg(test)]
            fields: tests::field_names::<$ty>,
            #[cfg(test)]
            parses: |value| {
                serde_json::from_value::<$ty>(value.clone())
                    .map(drop)
                    .map_err(|err| err.to_string())
            },
        }
    };
}

pub fn tools() -> &'static [Tool] {
    use std::sync::OnceLock;
    static TOOLS: OnceLock<Vec<Tool>> = OnceLock::new();
    TOOLS.get_or_init(registry).as_slice()
}

fn format_property() -> Value {
    json!({"type": "string", "enum": ["human", "json"], "description": "human prints a report, json the same data. Defaults to human; scripts get json."})
}

fn set_property() -> Value {
    json!({"type": "array", "items": {"type": "string"}, "description": "Setting changes as key=value, for example [\"exposure=2.5\", \"bottom_layers=6\"]. resin_settings lists the keys."})
}

fn image_output(default: &str) -> Value {
    json!({"type": "string", "description": format!("PNG path relative to cwd, or inline to get the picture in the response. Defaults to {default}.")})
}

fn registry() -> Vec<Tool> {
    vec![
        tool! {
            name: "printers_list",
            description: "List the printers slicecraft knows: resin (LCD size, file formats) and FDM (build volume, filament slots).",
            read_only: true,
            returns: Returns::Data(data::<Vec<slicecraft_domain::printer::Printer>>),
            input_schema: schema(json!({"format": format_property()}), &[]),
            run: |cwd, args: printers::ListArgs| printers::list(cwd, &args),
        },
        tool! {
            name: "printers_show",
            description: "Show one printer: LCD resolution and pixel pitch, file formats, machine name, tilt vat, or FDM volume, filament slots and slicer preset names.",
            read_only: true,
            returns: Returns::Data(data::<slicecraft_domain::printer::Printer>),
            input_schema: schema(
                json!({
                    "id": {"type": "string", "description": "Printer id, for example saturn4-ultra-16k or centauri-carbon-2."},
                    "format": format_property()
                }),
                &["id"],
            ),
            run: |cwd, args: printers::ShowArgs| printers::show(cwd, &args),
        },
        tool! {
            name: "mesh_info",
            description: "Size, bounds, volume, area, triangle count, and whether an STL or 3MF is closed (open, non-manifold, flipped edges, shells), per object.",
            read_only: true,
            returns: Returns::Data(data::<slicecraft_application::mesh::SceneReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "An STL or 3MF file, relative to cwd."},
                    "format": format_property()
                }),
                &["input"],
            ),
            run: |cwd, args: mesh::InfoArgs| mesh::info(cwd, &args),
        },
        tool! {
            name: "mesh_transform",
            description: "Scale, rotate, mirror, move, centre, or drop an STL or 3MF onto the bed, in the order given, and write a new file. 3MF keeps objects, parts, and slicer metadata.",
            read_only: false,
            returns: Returns::Data(data::<slicecraft_application::mesh::SceneReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "An STL or 3MF file."},
                    "output": {"type": "string", "description": "New .stl or .3mf file. Must differ from input."},
                    "step": {"type": "array", "items": {"type": "string"}, "description": "Steps in order: scale=2, scale=1,1,2, scale=50%, rotate=0,0,90 (degrees about X, Y, Z), translate=10,0,0 (mm), mirror=x, center, center=X,Y, drop."}
                }),
                &["input", "output"],
            ),
            run: |cwd, args: mesh::TransformArgs| mesh::transform(cwd, &args),
        },
        tool! {
            name: "mesh_convert",
            description: "Convert between STL and 3MF. STL merges every object; 3MF keeps them apart.",
            read_only: false,
            returns: Returns::Data(data::<slicecraft_application::mesh::SceneReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "An STL or 3MF file."},
                    "output": {"type": "string", "description": "New .stl or .3mf file."}
                }),
                &["input", "output"],
            ),
            run: |cwd, args: mesh::ConvertArgs| mesh::convert(cwd, &args),
        },
        tool! {
            name: "mesh_render",
            description: "A shaded picture of an STL or 3MF from iso, top, front, or right. With output inline the PNG comes back in the response.",
            read_only: true,
            returns: Returns::Picture,
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "An STL or 3MF file."},
                    "output": image_output("<name>-<view>.png"),
                    "view": {"type": "string", "enum": ["iso", "top", "front", "right"], "description": "Defaults to iso."},
                    "size": {"type": "integer", "description": "Square side in pixels, 16 to 4096. Defaults to 512."}
                }),
                &["input"],
            ),
            run: |cwd, args: mesh::RenderArgs| mesh::render(cwd, &args),
        },
        tool! {
            name: "resin_slice",
            description: "Slice an STL or 3MF for a resin printer into .goo or .ctb (encrypted CTB, as Chitubox 1.9.6+ writes). The model is centred on the plate and dropped to Z = 0 unless keep_position. Anti-aliased, multi-threaded, streamed layer by layer. Does not add supports.",
            read_only: false,
            returns: Returns::Data(data::<resin::SliceReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "An STL or 3MF file."},
                    "output": {"type": "string", "description": "The .goo or .ctb file. Defaults to the input name with the format's extension."},
                    "printer": {"type": "string", "description": "Printer id. Defaults to resin.printer in slicecraft.yaml, then saturn4-ultra-16k."},
                    "file_format": {"type": "string", "enum": ["goo", "ctb"], "description": "Defaults to the output extension, then the printer's first format (goo for the Saturn 4 Ultra 16K)."},
                    "set": set_property(),
                    "keep_position": {"type": "boolean", "description": "Keep the model's coordinates: plate centre is X = Y = 0."},
                    "threads": {"type": "integer", "description": "Worker threads. Defaults to every core."},
                    "format": format_property()
                }),
                &["input"],
            ),
            run: |cwd, args: resin::SliceArgs| resin::slice(cwd, &args),
        },
        tool! {
            name: "resin_info",
            description: "Read a .goo or .ctb file: printer, resolution, layer count, exposure, waits, lift, anti-aliasing, print time, and resin volume. layers adds a per-layer table.",
            read_only: true,
            returns: Returns::Data(data::<resin::InfoReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .goo or .ctb file."},
                    "layers": {"type": "boolean", "description": "Also list every layer's z, exposure, and encoded size."},
                    "format": format_property()
                }),
                &["input"],
            ),
            run: |cwd, args: resin::InfoArgs| resin::info(cwd, &args),
        },
        tool! {
            name: "resin_layer",
            description: "One layer of a .goo or .ctb as a greyscale PNG. Inline output crops to the lit area and shrinks to 2048 px unless crop and step say otherwise.",
            read_only: true,
            returns: Returns::Picture,
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .goo or .ctb file."},
                    "index": {"type": "integer", "description": "Layer from 0; negative counts from the top, -1 is the last."},
                    "output": image_output("<name>-layer-<index>.png"),
                    "step": {"type": "integer", "description": "Keep every n-th pixel."},
                    "crop": {"type": "string", "description": "auto, full, or X0,Y0,X1,Y1 in pixels."}
                }),
                &["input", "index"],
            ),
            run: |cwd, args: resin::LayerArgs| resin::layer(cwd, &args),
        },
        tool! {
            name: "resin_preview",
            description: "The preview picture stored in a .goo or .ctb file, as PNG.",
            read_only: true,
            returns: Returns::Picture,
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .goo or .ctb file."},
                    "output": image_output("<name>-preview.png"),
                    "which": {"type": "string", "enum": ["large", "small"], "description": "Defaults to large."}
                }),
                &["input"],
            ),
            run: |cwd, args: resin::PreviewArgs| resin::preview(cwd, &args),
        },
        tool! {
            name: "resin_edit",
            description: "Write a copy of a .goo or .ctb with changed settings (exposure, waits, bottom layers, PWM, ...) or in the other format. Layers are re-encoded one at a time; layer_height cannot change.",
            read_only: false,
            returns: Returns::Data(data::<slicecraft_domain::resin::SliceSummary>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .goo or .ctb file."},
                    "output": {"type": "string", "description": "The new file; its extension picks the format."},
                    "file_format": {"type": "string", "enum": ["goo", "ctb"]},
                    "set": set_property(),
                    "keep_layer_exposure": {"type": "boolean", "description": "Keep per-layer exposures from the file."},
                    "format": format_property()
                }),
                &["input", "output"],
            ),
            run: |cwd, args: resin::EditArgs| resin::edit(cwd, &args),
        },
        tool! {
            name: "resin_settings",
            description: "The resin settings a slice starts from (printer defaults, then slicecraft.yaml), with units. These keys are what set takes.",
            read_only: true,
            returns: Returns::Data(data::<slicecraft_domain::resin::ResinSettings>),
            input_schema: schema(
                json!({
                    "printer": {"type": "string", "description": "Printer id."},
                    "format": format_property()
                }),
                &[],
            ),
            run: |cwd, args: resin::SettingsArgs| resin::settings_list(cwd, &args),
        },
        tool! {
            name: "fdm_project",
            description: "Build an OrcaSlicer/ElegooSlicer project 3MF for a multi-filament FDM printer (Centauri Carbon 2 with CANVAS, 4 slots): objects from STL/3MF files, each on a filament slot, arranged on the plate. Opens in the slicer with the per-object filaments set.",
            read_only: false,
            returns: Returns::Data(data::<fdm::ProjectReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "array", "items": {"type": "string"}, "description": "STL or 3MF files. Append @N to put a file on filament slot N, for example [\"body.stl@1\", \"logo.stl@3\"]."},
                    "output": {"type": "string", "description": "The project .3mf."},
                    "printer": {"type": "string", "description": "Printer id. Defaults to fdm.printer in slicecraft.yaml, then centauri-carbon-2."},
                    "filament": {"type": "array", "items": {"type": "string"}, "description": "Slots as MATERIAL:COLOR, for example [\"PLA:#FFFFFF\", \"PLA:black\"]. Defaults to fdm.filaments in slicecraft.yaml."},
                    "template": {"type": "string", "description": "A project 3MF saved by the slicer for this printer; its print, printer, and filament settings are copied."},
                    "arrange": {"type": "boolean", "description": "Arrange the objects in a grid on the bed. Defaults to true; false keeps their positions."},
                    "spacing": {"type": "number", "description": "Gap between arranged objects, mm. Defaults to 5."},
                    "format": format_property()
                }),
                &["input", "output"],
            ),
            run: |cwd, args: fdm::ProjectArgs| fdm::project(cwd, &args),
        },
        tool! {
            name: "fdm_info",
            description: "Read a project 3MF: printer, filament slots and colours, objects and parts with their filament, painted triangles, and plates.",
            read_only: true,
            returns: Returns::Data(data::<fdm::ProjectReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .3mf project."},
                    "format": format_property()
                }),
                &["input"],
            ),
            run: |cwd, args: fdm::InfoArgs| fdm::info(cwd, &args),
        },
        tool! {
            name: "fdm_assign",
            description: "Put objects or parts of a project 3MF on filament slots, and write a new file. Painted triangles keep their paint.",
            read_only: false,
            returns: Returns::Text,
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .3mf project."},
                    "output": {"type": "string", "description": "The new .3mf."},
                    "assign": {"type": "array", "items": {"type": "string"}, "description": "OBJECT=SLOT or OBJECT/PART=SLOT, by index from fdm_info or by name, for example [\"0=2\", \"Body/Logo=3\"]."}
                }),
                &["input", "output", "assign"],
            ),
            run: |cwd, args: fdm::AssignArgs| fdm::assign(cwd, &args),
        },
        tool! {
            name: "fdm_paint",
            description: "Paint triangles of a project 3MF with a filament slot by height band or box, as the slicer's colour painting does, and write a new file. Use it for colour bands, a coloured top, or a region.",
            read_only: false,
            returns: Returns::Data(data::<slicecraft_application::fdm::PaintReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .3mf project."},
                    "output": {"type": "string", "description": "The new .3mf."},
                    "object": {"type": "string", "description": "Object index or name. Defaults to every object."},
                    "slot": {"type": "integer", "description": "Filament slot, 1-based."},
                    "z": {"type": "string", "description": "Height band FROM-TO in plate millimetres, for example 10-12. A triangle is painted when its centre is inside."},
                    "box": {"type": "string", "description": "X0,Y0,Z0,X1,Y1,Z1 in plate millimetres."},
                    "facing": {"type": "string", "enum": ["up", "down", "side", "any"], "description": "Only triangles facing this way. Defaults to any."},
                    "subdivide": {"type": "number", "description": "Split triangles longer than this many mm first, so the paint follows the band edge. Defaults to no split."}
                }),
                &["input", "output", "slot"],
            ),
            run: |cwd, args: fdm::PaintArgs| fdm::paint(cwd, &args),
        },
        tool! {
            name: "fdm_thumbnail",
            description: "Add a 144 x 144 PNG thumbnail block to a G-code file, as the Centauri Carbon screen shows it, rendered from a model or project. Slicers run headless leave it out.",
            read_only: false,
            returns: Returns::Text,
            input_schema: schema(
                json!({
                    "gcode": {"type": "string", "description": "The .gcode file to change in place."},
                    "model": {"type": "string", "description": "STL or 3MF to render."},
                    "size": {"type": "integer", "description": "Square side in pixels. Defaults to 144."}
                }),
                &["gcode", "model"],
            ),
            run: |cwd, args: fdm::ThumbnailArgs| fdm::thumbnail(cwd, &args),
        },
        tool! {
            name: "script_run",
            description: "Run a Rhai script in cwd. Every other tool is a function in it with the same arguments as a map, without cwd. Give code, file, or name. script_api documents what a script can use.",
            read_only: false,
            returns: Returns::Run,
            input_schema: schema(
                json!({
                    "code": {"type": "string", "description": "Script source."},
                    "file": {"type": "string", "description": "A .rhai file relative to cwd."},
                    "name": {"type": "string", "description": "A script named under scripts in slicecraft.yaml."},
                    "args": {"type": "object", "additionalProperties": true, "description": "Values the script reads as ARGS."},
                    "timeout": {"type": "integer", "description": "Seconds before the run stops. Defaults to 300."},
                    "output_dir": {"type": "string", "description": "Also write emitted files here, relative to cwd."}
                }),
                &[],
            ),
            run: |cwd, args: script::RunArgs| script::run(cwd, &args, output::Frontend::Mcp),
        },
        tool! {
            name: "script_list",
            description: "List the scripts named in slicecraft.yaml.",
            read_only: true,
            returns: Returns::Data(data::<Vec<script::ScriptEntry>>),
            input_schema: schema(json!({"format": format_property()}), &[]),
            run: |cwd, args: script::ListArgs| script::list(cwd, &args),
        },
        tool! {
            name: "script_api",
            description: "Document what a script can use. Without object: the index. With object: one entry's page, or one tool's arguments.",
            read_only: true,
            returns: Returns::Text,
            input_schema: schema(
                json!({"object": {"type": "string", "description": "An entry from the index, or a tool name."}}),
                &[],
            ),
            run: |cwd, args: script::ApiArgs| script::api(cwd, &args),
        },
        tool! {
            name: "script_reference",
            description: "The full reference of what a script can use, generated from the code: every tool function with its arguments (type, required, description) and the data it returns, every helper function with parameter names, types and return type, every type with its methods and properties, the data structures results are made of (fields, types, descriptions), constants, and error maps. Give object for one entry; builtins adds Rhai's own library functions.",
            read_only: true,
            returns: Returns::Data(data::<crate::script::reference::Reference>),
            input_schema: schema(
                json!({
                    "object": {"type": "string", "description": "One tool, function, type, data structure, or allowlist entry, for example resin_slice, read_text, Artifact, SliceSummary, ARGS. Omit it for everything."},
                    "builtins": {"type": "boolean", "description": "Also list Rhai's built-in functions (strings, arrays, maps, maths) with their docs. Long."},
                    "format": format_property()
                }),
                &[],
            ),
            run: |cwd, args: script::ReferenceArgs| script::reference(cwd, &args),
        },
        tool! {
            name: "skills_install",
            description: "Write the bundled agent skills into .claude/skills under cwd.",
            read_only: false,
            returns: Returns::Text,
            input_schema: schema(
                json!({"directory": {"type": "string", "description": "Target directory. Defaults to .claude/skills."}}),
                &[],
            ),
            run: |cwd, args: skills::InstallArgs| skills::install(cwd, &args),
        },
    ]
}

/// `slicecraft.yaml` in `cwd`, or the defaults when there is none.
pub fn load_config(cwd: &Path) -> anyhow::Result<slicecraft_application::config::Config> {
    use anyhow::Context;
    let path = cwd.join("slicecraft.yaml");
    if !path.is_file() {
        return Ok(Default::default());
    }
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("cannot read {}", path.display()))?;
    slicecraft_application::config::parse_config(&text).map_err(anyhow::Error::msg)
}

fn invoke<T, F>(value: &Value, run: F) -> Outcome
where
    T: DeserializeOwned,
    F: FnOnce(&Path, T) -> Outcome,
{
    let (cwd, rest) = match split_cwd(value) {
        Ok(pair) => pair,
        Err(output) => return output,
    };
    match serde_json::from_value(rest) {
        Ok(args) => run(&cwd, args),
        Err(err) => Outcome::error(2, format!("{err}\n")),
    }
}

fn split_cwd(value: &Value) -> Result<(PathBuf, Value), Outcome> {
    let Some(object) = value.as_object() else {
        return Err(Outcome::error(2, "arguments must be an object\n"));
    };
    let Some(cwd) = object.get("cwd").and_then(Value::as_str) else {
        return Err(Outcome::error(
            2,
            "cwd is required: an absolute directory\n",
        ));
    };
    let path = PathBuf::from(cwd);
    if !path.is_absolute() {
        return Err(Outcome::error(2, "cwd must be an absolute path\n"));
    }
    if !path.is_dir() {
        return Err(Outcome::error(
            2,
            format!("cwd is not a directory: {}\n", path.display()),
        ));
    }
    let mut rest = object.clone();
    rest.remove("cwd");
    Ok((path, Value::Object(rest)))
}

fn schema(mut properties: Value, extra_required: &[&str]) -> Value {
    properties.as_object_mut().expect("schema").insert(
        "cwd".into(),
        json!({"type": "string", "description": "Absolute working directory. Relative paths and slicecraft.yaml are resolved from here."}),
    );
    let mut required = vec!["cwd".to_string()];
    required.extend(extra_required.iter().copied().map(str::to_string));
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

#[cfg(test)]
mod tests {
    use super::tools;
    use serde::de::{DeserializeOwned, Error as _, Visitor};
    use serde_json::{json, Map, Value};
    use std::collections::BTreeSet;

    /// Field names serde derived for `T`, read from its `deserialize_struct` call.
    pub(super) fn field_names<T: DeserializeOwned>() -> &'static [&'static str] {
        struct Probe<'a>(&'a mut &'static [&'static str]);

        impl<'de> serde::Deserializer<'de> for Probe<'_> {
            type Error = serde::de::value::Error;

            fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
                Err(Self::Error::custom("arguments must be a struct"))
            }

            fn deserialize_struct<V: Visitor<'de>>(
                self,
                _: &'static str,
                fields: &'static [&'static str],
                _: V,
            ) -> Result<V::Value, Self::Error> {
                *self.0 = fields;
                Err(Self::Error::custom("probe only"))
            }

            serde::forward_to_deserialize_any! {
                bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
                bytes byte_buf option unit unit_struct newtype_struct seq tuple
                tuple_struct map enum identifier ignored_any
            }
        }

        let mut fields: &'static [&'static str] = &[];
        let _ = T::deserialize(Probe(&mut fields));
        fields
    }

    fn sample(property: &Value) -> Value {
        if let Some(first) = property["enum"].as_array().and_then(|v| v.first()) {
            return first.clone();
        }
        match property["type"].as_str() {
            Some("string") => json!("x"),
            Some("boolean") => json!(true),
            Some("integer") => json!(1),
            Some("number") => json!(1.5),
            Some("array") => json!([sample(&property["items"])]),
            Some("object") => json!({}),
            other => panic!("no sample for type {other:?}"),
        }
    }

    #[test]
    fn every_tool_schema_matches_its_argument_struct() {
        let mut names = BTreeSet::new();
        for tool in tools() {
            let name = tool.name;
            assert!(names.insert(name), "{name} is registered twice");
            let schema = &tool.input_schema;
            assert_eq!(schema["additionalProperties"], false, "{name}");
            let mut properties = schema["properties"].as_object().unwrap().clone();
            assert!(properties.remove("cwd").is_some(), "{name} has no cwd");
            let in_schema = properties
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>();
            let in_struct = (tool.fields)().iter().copied().collect::<BTreeSet<_>>();
            assert_eq!(
                in_schema, in_struct,
                "{name}: schema properties vs struct fields"
            );
            for (key, property) in &properties {
                assert!(
                    property["description"].is_string() || property["enum"].is_array(),
                    "{name}.{key} is undocumented"
                );
            }
            let required = schema["required"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item.as_str().unwrap())
                .filter(|item| *item != "cwd")
                .collect::<Vec<_>>();
            let full = properties
                .iter()
                .map(|(key, property)| (key.clone(), sample(property)))
                .collect::<Map<_, _>>();
            let parsed = (tool.parses)(&Value::Object(full.clone()));
            assert!(parsed.is_ok(), "{name}: every property set: {parsed:?}");
            let minimal = full
                .iter()
                .filter(|(key, _)| required.contains(&key.as_str()))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect::<Map<_, _>>();
            let parsed = (tool.parses)(&Value::Object(minimal));
            assert!(
                parsed.is_ok(),
                "{name}: only the required properties: {parsed:?}"
            );
            for (key, property) in &properties {
                for value in property["enum"].as_array().into_iter().flatten() {
                    let mut one = full.clone();
                    one.insert(key.clone(), value.clone());
                    assert!(
                        (tool.parses)(&Value::Object(one)).is_ok(),
                        "{name}: {key} = {value}"
                    );
                }
            }
        }
    }

    #[test]
    fn cwd_must_be_absolute() {
        let tool = tools().iter().find(|t| t.name == "printers_list").unwrap();
        assert_eq!((tool.run)(&json!({"cwd": "relative"})).code, 2);
        assert_eq!((tool.run)(&json!({})).code, 2);
        let ok = (tool.run)(&json!({"cwd": std::env::temp_dir()}));
        assert_eq!(ok.code, 0);
    }
}
