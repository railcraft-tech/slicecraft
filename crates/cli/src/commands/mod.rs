//! One function per CLI command. The MCP server and scripts call the same
//! functions through [`tools`].

use std::path::{Path, PathBuf};

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use self::files::Files;
use self::output::Outcome;

pub mod args;
pub mod fdm;
pub mod files;
pub mod gcode;
pub mod library;
pub mod mcp;
pub mod mesh;
pub mod output;
pub mod printers;
pub mod progress;
pub mod resin;
pub mod script;
pub mod skills;

pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
    /// Reads nothing outside its arguments and writes no file.
    pub read_only: bool,
    /// Talks to services on the internet.
    pub open_world: bool,
    /// What a script gets back, and what `format: json` prints.
    pub returns: Returns,
    /// Parses the arguments, `cwd` included, and runs the command with the
    /// files it may use (in a script run, memory projects too). Nothing is
    /// delivered yet.
    pub run: fn(&Value, &Files) -> Outcome,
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
    /// The same, a map with one more field: `picture`, an `Artifact` holding
    /// a PNG.
    Pictured(fn(&mut SchemaGenerator) -> Schema),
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
            Self::Pictured(_) => "Map".into(),
            Self::Text => "String".into(),
            Self::Picture => "Artifact".into(),
            Self::Run => "Dynamic".into(),
        }
    }
}

/// Schemas of what tools return: fields as serde writes them, so a field
/// only output has (`Printer::source`) is there too.
pub fn results_schema() -> SchemaGenerator {
    schemars::generate::SchemaSettings::default()
        .for_serialize()
        .into_generator()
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
        $(open_world: $open_world:expr,)?
        returns: $returns:expr,
        input_schema: $schema:expr,
        run: |$cwd:ident, $files:pat, $args:ident: $ty:ty| $body:expr $(,)?
    ) => {
        Tool {
            name: $name,
            description: $description,
            read_only: $read_only,
            open_world: [$($open_world,)? false][0],
            returns: $returns,
            input_schema: $schema,
            run: |value, files| {
                invoke(value, |$cwd: &Path, $args: $ty| {
                    let $files: &Files = files;
                    $body
                })
            },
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

/// One `fdm_paint` op. `mesh_render` `paint` takes the same, and refers to it.
fn paint_op_schema() -> Value {
    let numbers = |d: &str| json!({"type": "array", "items": {"type": "number"}, "description": d});
    json!({
        "type": "object",
        "description": "One op. A paint op has slot (or supports, or seam) and a selection (everything given must hold); or despeckle; or grow or shrink with slot; or image with palette.",
        "properties": {
            "slot": {"type": "integer", "description": "Filament slot to paint, 1-based; 0 erases paint (back to the part's slot)."},
            "supports": {"type": "string", "enum": ["enforce", "block", "none"], "description": "Instead of slot: support painting, as the slicer's support brush. enforce asks for supports there (with support_type normal(manual) or tree(manual) only there), block forbids them, none clears; none alone clears all support paint."},
            "seam": {"type": "string", "enum": ["enforce", "block", "none"], "description": "Instead of slot: seam painting. enforce puts the seam there, block keeps it away, none clears."},
            "object": {"type": "string", "description": "Object index or name. Defaults to the call's object, else every object."},
            "z": numbers("[FROM, TO]: a height band in plate mm."),
            "box": numbers("[X0, Y0, Z0, X1, Y1, Z1] in plate mm."),
            "facing": {"type": "string", "enum": args::FACINGS, "description": "Only triangles facing this way."},
            "sphere": numbers("[X, Y, Z, R]: inside a sphere, plate mm."),
            "ellipsoid": numbers("[X, Y, Z, RX, RY, RZ]: inside an axis-aligned ellipsoid."),
            "cylinder": numbers("[X0, Y0, Z0, X1, Y1, Z1, R]: within R of the segment (a capsule): straps, limbs, sleeves."),
            "view": {"type": "string", "enum": ["front", "back", "left", "right", "top", "bottom"], "description": "Select in a view: with polygon or image the shape drawn in it, alone everything the view sees. Front: u = X, v = Z; back: u = -X; left: u = -Y; right: u = Y; top: u = X, v = Y; bottom: u = -X, v = Y."},
            "polygon": {"type": "array", "items": {"type": "array", "items": {"type": "number"}}, "description": "[[u, v], ...] in the view: plate mm (front: X and Z), or pixels of a mesh_render picture when frame is given. Even-odd fill; split triangles follow the outline."},
            "frame": {
                "type": "object",
                "description": "The mesh_render picture polygon pixels or image refer to: the frame line its notes print. Pixel (0, 0) is the top-left corner.",
                "properties": {
                    "origin": {"type": "array", "items": {"type": "number"}, "description": "[U, V]: view mm of the picture's top-left corner."},
                    "mm_per_px": {"type": "number", "description": "Millimetres per pixel."}
                },
                "required": ["origin", "mm_per_px"]
            },
            "image": {"type": "string", "description": "A PNG label picture in frame's pixels (draw it over a mesh_render picture of the same view, size, and frame). Pixels in a palette colour paint that slot; other pixels are left alone."},
            "palette": {"type": "object", "additionalProperties": {"type": "integer"}, "description": "For image: colour to slot, for example {\"#c8102e\": 4, \"#1a1a1a\": 2}. Slot 0 erases."},
            "tolerance": {"type": "integer", "description": "For image: how far (0-255 per channel) a pixel may be from a palette colour. Defaults to 24."},
            "depth": {"type": "string", "enum": ["visible", "through"], "description": "With view: visible (default) paints only surfaces the view sees, facing it; through paints every depth."},
            "depth_range": numbers("[FROM, TO] along the view's plate axis (front, back: Y; left, right: X; top, bottom: Z)."),
            "max_angle": {"type": "number", "description": "With view: the largest angle between a triangle's normal and the direction to the viewer, degrees. Defaults to 89 with depth visible. Use about 50 with four side views so each face is painted from the view it faces."},
            "shell": {"type": "integer", "description": "One shell of the object (mesh_info lists them with bounds): separate pieces such as eyes or buttons."},
            "shell_at": numbers("[X, Y, Z]: the shell nearest this point."),
            "fill": {
                "type": "object",
                "description": "Bucket fill from the triangle nearest seed, across edges where the surface bends less than max_angle.",
                "properties": {
                    "seed": {"type": "array", "items": {"type": "number"}, "description": "[X, Y, Z] on or near the surface, plate mm."},
                    "max_angle": {"type": "number", "description": "Degrees between neighbouring triangles' normals. Defaults to 30."},
                    "seed_angle": {"type": "number", "description": "Degrees between a triangle's normal and the seed triangle's. Defaults to 75, so a fill does not creep round a gently curved, finely meshed surface; 180 turns it off."},
                    "stop_at_paint": {"type": "boolean", "description": "Stop at triangles of another slot than the seed's. Defaults to true."}
                },
                "required": ["seed"]
            },
            "only": {"type": "array", "items": {"type": "integer"}, "description": "Paint only over these slots (unpainted surface counts as its part's slot). With no other selection, recolours: {\"slot\": 4, \"only\": [3]}."},
            "except": {"type": "array", "items": {"type": "integer"}, "description": "Never paint over these slots."},
            "subdivide": {"type": "number", "description": "Split triangles crossing the region's edge down to this many mm. Defaults to a quarter of the region (0.2 to 2 mm)."},
            "despeckle": {"type": "number", "description": "Islands of one slot smaller than this many mm² take the slot around them. Takes only object."},
            "grow": {"type": "number", "description": "With slot: spread that slot over the surface by this many mm (only and except limit what it covers)."},
            "shrink": {"type": "number", "description": "With slot: pull that slot back by this many mm; the slots around it take its place."}
        }
    })
}

fn registry() -> Vec<Tool> {
    vec![
        tool! {
            name: "printers_list",
            description: "List the printers slicecraft knows: the built-in ones and those under printers in slicecraft.yaml (source: project). Resin: LCD size, file formats; FDM: build volume, filament slots.",
            read_only: true,
            returns: Returns::Data(data::<Vec<slicecraft_domain::printer::Printer>>),
            input_schema: schema(json!({"format": format_property()}), &[]),
            run: |cwd, _, args: printers::ListArgs| printers::list(cwd, &args),
        },
        tool! {
            name: "printers_show",
            description: "Show one printer, built in or from slicecraft.yaml: LCD resolution and pixel pitch, file formats, machine name, tilt vat, or FDM volume, nozzles, filament slots, slicer preset names, thumbnails, and keep-out areas.",
            read_only: true,
            returns: Returns::Data(data::<slicecraft_domain::printer::Printer>),
            input_schema: schema(
                json!({
                    "id": {"type": "string", "description": "Printer id, for example saturn4-ultra-16k, centauri-carbon-2, or one defined under printers in slicecraft.yaml."},
                    "format": format_property()
                }),
                &["id"],
            ),
            run: |cwd, _, args: printers::ShowArgs| printers::show(cwd, &args),
        },
        tool! {
            name: "library_providers",
            description: "The online model libraries slicecraft downloads from (printables, makerworld, thingiverse, cults3d, meshy, printstash): each one's API address, what its credentials open, and which are set (environment SLICECRAFT_<PROVIDER>_<FIELD> or the secrets file), never their values.",
            read_only: true,
            returns: Returns::Data(data::<Vec<slicecraft_application::library::ProviderReport>>),
            input_schema: schema(json!({"format": format_property()}), &[]),
            run: |cwd, _, args: library::ProvidersArgs| library::providers(cwd, &args),
        },
        tool! {
            name: "library_search",
            description: "Search online model libraries for models matching words, all providers at once: Printables, MakerWorld, Thingiverse, Cults3D, a PrintStash server, and the user's own Meshy tasks. Each hit has PROVIDER:ID for library_files and library_fetch, title, author, page, thumbnail, and what the provider tells in a search (licence, size in mm, likes, downloads, price). Providers lacking a credential are skipped and say which; one failing provider is listed in errors, not fatal.",
            read_only: true,
            open_world: true,
            returns: Returns::Data(data::<slicecraft_application::library::SearchReport>),
            input_schema: schema(
                json!({
                    "query": {"type": "string", "description": "Words to look for, for example \"cable clip\"."},
                    "provider": {"type": "array", "items": {"type": "string"}, "description": "Providers to ask, for example [\"printables\", \"makerworld\"]. Defaults to every provider whose search has the credentials it needs."},
                    "limit": {"type": "integer", "description": "Hits per provider, 1 to 50. Defaults to 10."},
                    "format": format_property()
                }),
                &["query"],
            ),
            run: |cwd, _, args: library::SearchArgs| library::search(cwd, &args),
        },
        tool! {
            name: "library_files",
            description: "A model in an online library with its attributes and files: title, author, licence, page, thumbnail, size in mm, likes, downloads, price, description, tags, and print details where the provider gives them (layer height, nozzle, infill, supports, parts, print time, filament grams, materials, printer; per MakerWorld print profile too); each file's name and size. Takes a page URL (printables.com/model/..., makerworld.com/.../models/..., thingiverse.com/thing:..., cults3d.com/.../3d-model/..., a PrintStash /models/N) or PROVIDER:ID (meshy:TASK_ID). Printables and MakerWorld list without credentials.",
            read_only: true,
            open_world: true,
            returns: Returns::Data(data::<slicecraft_application::ports::RemoteModel>),
            input_schema: schema(
                json!({
                    "model": {"type": "string", "description": "A model page URL, or PROVIDER:ID such as printables:123456, makerworld:40146, thingiverse:763622, cults3d:SLUG, meshy:TASK_ID, printstash:42."},
                    "refresh": {"type": "boolean", "description": "Ask the provider again instead of answering from a reply cached in the last library.cache_hours (24 by default)."},
                    "format": format_property()
                }),
                &["model"],
            ),
            run: |cwd, _, args: library::FilesArgs| library::files(cwd, &args),
        },
        tool! {
            name: "library_fetch",
            description: "Download a model's files from an online library into a directory: by default every model file, mesh or CAD (STL, 3MF, OBJ with MTL, AMF, PLY, GLB, glTF, FBX, STEP, IGES, ...); file patterns pick others (zip, G-code). Reports each file's path and whether slicecraft's tools read it (STL, 3MF), for mesh_info, resin_slice, or fdm_project next. Downloads need the provider's credentials (library_providers).",
            read_only: false,
            open_world: true,
            returns: Returns::Data(data::<slicecraft_application::library::FetchReport>),
            input_schema: schema(
                json!({
                    "model": {"type": "string", "description": "A model page URL, or PROVIDER:ID as library_files takes it."},
                    "output": {"type": "string", "description": "Directory for the files, relative to cwd. Defaults to <library.output in slicecraft.yaml, else models>/<provider>-<id>."},
                    "file": {"type": "array", "items": {"type": "string"}, "description": "File name patterns (* and ?, any case), for example [\"*.stl\"] or [\"*\"] for every file. Defaults to every model file."},
                    "format": format_property()
                }),
                &["model"],
            ),
            run: |cwd, files, args: library::FetchArgs| library::fetch(cwd, files.task(), &args),
        },
        tool! {
            name: "mesh_info",
            description: "Size, bounds, volume, area, triangle count, and whether an STL or 3MF is closed (open, non-manifold, flipped edges, shells), per object; its shells with bounds; its overhangs: faces that need supports and points that start in mid-air; and with cavities, empty space closed in on every side that traps resin.",
            read_only: true,
            returns: Returns::Data(data::<slicecraft_application::mesh::SceneReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "An STL or 3MF file, relative to cwd; in scripts also mem:NAME."},
                    "overhang_angle": {"type": "number", "description": "Overhangs are downward faces flatter than this many degrees from horizontal. Defaults to 30, OrcaSlicer's support_threshold_angle."},
                    "cavities": {"type": "boolean", "description": "Also slice each object for cavities: empty space it closes in on every side, where resin is trapped while printing (CHITUBOX warns of it). Reports per object how many, their volume, centre, box, and size, and counts specks under min_cavity apart. About a second for a million-triangle figure."},
                    "cavity_resolution": {"type": "number", "description": "Layer height and pixel of the cavity check, mm. Defaults to 0.05; smaller finds thinner cracks, slower."},
                    "min_cavity": {"type": "number", "description": "Cavities smaller than this many mm³ are only counted, as specks in tight creases that print solid. Defaults to 0.01."},
                    "format": format_property()
                }),
                &["input"],
            ),
            run: |cwd, files, args: mesh::InfoArgs| mesh::info(cwd, files, &args),
        },
        tool! {
            name: "mesh_size",
            description: "Width, depth, and height of an STL or 3MF in mm: the whole model, each object (with the scale the slicer shows for it), and each part. Says whether it fits a printer and the largest uniform scale that does. Fast: reads vertices only, without checking the mesh.",
            read_only: true,
            returns: Returns::Data(data::<slicecraft_application::mesh::SizeReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "An STL or 3MF file, relative to cwd; in scripts also mem:NAME."},
                    "printer": {"type": "string", "description": "Check the fit against this printer id (printers_list). Defaults to slicecraft.yaml's FDM printer for a project with slicer settings, its resin printer otherwise; the report names the printer."},
                    "format": format_property()
                }),
                &["input"],
            ),
            run: |cwd, files, args: mesh::SizeArgs| mesh::size(cwd, files, &args),
        },
        tool! {
            name: "mesh_scale",
            description: "Make a model, or objects or parts of a project, larger or smaller, keeping proportions, and write a new file. Give exactly one size: scale (1.5, 150%, or X,Y,Z factors), width, depth, height, longest (mm), or fit (a box X,Y,Z in mm, or bed). Objects scale through their transform, so the slicer shows the scale, paint stays in place, and what stood on the bed stays on the bed. target picks objects or parts, each scaled alone (together: as a group); none scales the whole model. Refuses a model with resin supports as a whole and slice files.",
            read_only: false,
            returns: Returns::Data(data::<slicecraft_application::mesh::ScaleReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "An STL or 3MF file; in scripts also mem:NAME."},
                    "output": {"type": "string", "description": "New .stl or .3mf file (in scripts also mem:NAME). Must differ from input."},
                    "scale": {"type": "string", "description": "A factor: 1.5 or 150% (a number works too); X,Y,Z factors such as 1,1,2 change proportions."},
                    "width": {"type": "number", "description": "Width along X, mm; depth and height follow."},
                    "depth": {"type": "number", "description": "Depth along Y, mm; width and height follow."},
                    "height": {"type": "number", "description": "Height along Z, mm; width and depth follow."},
                    "longest": {"type": "number", "description": "The longest side, mm."},
                    "fit": {"type": "string", "description": "The largest uniform size that fits a box X,Y,Z in mm, or bed: the printer's build volume. Scales up or down."},
                    "target": {"type": "array", "items": {"type": "string"}, "description": "OBJECT or OBJECT/PART, by index or name as mesh_size and fdm_info list them; each is scaled alone. None: the whole model as one group."},
                    "together": {"type": "boolean", "description": "Scale the targets as one group, with one factor and one pivot."},
                    "pivot": {"type": "string", "enum": args::PIVOTS, "description": "The point that stays: bottom (the default for objects and the whole model: the middle of the footprint at the lowest point) or center (the default for parts)."},
                    "arrange": {"type": "boolean", "description": "Arrange the objects on the bed afterwards, for a plate of several objects: from the front-left on an FDM bed, around the centre on a resin plate."},
                    "printer": {"type": "string", "description": "Printer id for fit bed and the fit check; defaults as in mesh_size."},
                    "format": format_property()
                }),
                &["input", "output"],
            ),
            run: |cwd, files, args: mesh::ScaleArgs| mesh::scale(cwd, files, &args),
        },
        tool! {
            name: "mesh_transform",
            description: "Scale, rotate, mirror, move, centre, or drop an STL or 3MF onto the bed, in the order given, and write a new file; reports its size (mesh_info checks whether it is closed). 3MF keeps objects, parts, and slicer metadata. For sizes in mm, one object or part, or fitting a printer, use mesh_scale.",
            read_only: false,
            returns: Returns::Data(data::<slicecraft_application::mesh::SizeReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "An STL or 3MF file."},
                    "output": {"type": "string", "description": "New .stl or .3mf file. Must differ from input."},
                    "step": {"type": "array", "items": {"type": "string"}, "description": "Steps in order: scale=2, scale=1,1,2, scale=50%, rotate=0,0,90 (degrees about X, Y, Z), translate=10,0,0 (mm), mirror=x, center, center=X,Y, drop."},
                    "format": format_property()
                }),
                &["input", "output"],
            ),
            run: |cwd, files, args: mesh::TransformArgs| mesh::transform(cwd, files, &args),
        },
        tool! {
            name: "mesh_convert",
            description: "Convert between STL and 3MF, or export one part. STL merges the printed parts of every object (an error when there are none); 3MF keeps objects, parts, and slicer metadata. part writes one object or part alone, any type, in plate or source coordinates. Reports the size.",
            read_only: false,
            returns: Returns::Data(data::<slicecraft_application::mesh::SizeReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "An STL or 3MF file."},
                    "output": {"type": "string", "description": "New .stl or .3mf file."},
                    "part": {"type": "string", "description": "Write only this object or part, OBJECT or OBJECT/PART by index or name as fdm_info lists them, whatever its type (a support blocker, for example)."},
                    "frame": {"type": "string", "enum": args::FRAMES, "description": "Coordinates of a part written alone: plate (default), or object, the frame of its object's source file."},
                    "parts": {"type": "string", "enum": ["printed", "all"], "description": "printed (default): an STL gets printed parts only, and having none is an error. all: modifiers, blockers, and enforcers too."},
                    "format": format_property()
                }),
                &["input", "output"],
            ),
            run: |cwd, files, args: mesh::ConvertArgs| mesh::convert(cwd, files, &args),
        },
        tool! {
            name: "mesh_render",
            description: "A shaded picture of an STL or 3MF from iso, top, bottom, front, back, left, or right. A project 3MF is drawn in its filament colours (objects, parts, and paint by slot), so slot assignments can be checked; modifiers and blockers are not drawn. The notes print the frame (mm per pixel and the corner's coordinates), which origin and mm_per_px can fix, and which fdm_paint frame takes for polygons and label pictures in pixels. grid draws labelled millimetre lines; paint previews fdm_paint ops. With output inline the PNG comes back in the response.",
            read_only: false,
            returns: Returns::Picture,
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "An STL or 3MF file; in scripts also a memory project mem:NAME."},
                    "output": image_output("<name>-<view>.png"),
                    "view": {"type": "string", "enum": args::VIEWS, "description": "Defaults to iso. The six axis views are the ones fdm_paint view takes."},
                    "size": {"type": "integer", "description": "Square side in pixels, 16 to 4096. Defaults to 512."},
                    "origin": {"type": "array", "items": {"type": "number"}, "description": "[U, V]: view mm of the picture's top-left corner. With mm_per_px it fixes the frame, so pictures and fdm_paint pixels agree. The notes print the frame used."},
                    "mm_per_px": {"type": "number", "description": "Millimetres per pixel, with origin."},
                    "grid": {"type": "number", "description": "Draw lines every this many mm with labels in plate millimetres (axis views), to read coordinates off the picture."},
                    "show": {"type": "string", "enum": ["colors", "supports", "seam", "overhangs"], "description": "colors (default): slot colours. supports or seam: that paint, enforced green and blocked red. overhangs: downward faces that need supports in orange."},
                    "overhang_angle": {"type": "number", "description": "With show overhangs: faces flatter than this many degrees from horizontal. Defaults to 30, OrcaSlicer's support_threshold_angle."},
                    "paint": {"type": "array", "items": {"type": "object"}, "description": "fdm_paint ops to show as if applied, without writing anything: check a region before painting it. Each is one item of fdm_paint ops, with the same fields."}
                }),
                &["input"],
            ),
            run: |cwd, files, args: mesh::RenderArgs| mesh::render(cwd, files, &args),
        },
        tool! {
            name: "resin_slice",
            description: "Slice an STL or 3MF for a resin printer into .goo (CHITUBOX .ctb is not supported: use resin_project to print from CHITUBOX). The model is centred on the plate and dropped to Z = 0 unless keep_position. Anti-aliased, multi-threaded, streamed layer by layer. Does not add supports.",
            read_only: false,
            returns: Returns::Data(data::<resin::SliceReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "An STL or 3MF file."},
                    "output": {"type": "string", "description": "The .goo file. Defaults to the input name with .goo."},
                    "printer": {"type": "string", "description": "Printer id. Defaults to resin.printer in slicecraft.yaml, then saturn4-ultra-16k."},
                    "file_format": {"type": "string", "description": "goo, the only format slicecraft writes."},
                    "set": set_property(),
                    "keep_position": {"type": "boolean", "description": "Keep the model's coordinates: plate centre is X = Y = 0."},
                    "threads": {"type": "integer", "description": "Worker threads. Defaults to every core."},
                    "supports": {"type": "string", "enum": args::RESIN_SUPPORTS, "description": "Add supports before slicing, as resin_supports does: the model lifted above a pad on a tree of supports. Defaults to none. To check or edit supports first, use resin_supports and slice its output."},
                    "support_set": {"type": "array", "items": {"type": "string"}, "description": "Support settings as KEY=VALUE over the preset, for example [\"tip_diameter=0.35\", \"lift=3\"]. resin_supports lists the keys."},
                    "format": format_property()
                }),
                &["input"],
            ),
            run: |cwd, files, args: resin::SliceArgs| resin::slice(cwd, files, &args),
        },
        tool! {
            name: "resin_islands",
            description: "Slice a model and list the islands: regions of a layer with nothing under them in the layer below, which start in mid-air and need a support. Run it on a model to see what needs holding, or on a model with supports (resin_supports output) to check nothing was missed.",
            read_only: true,
            returns: Returns::Data(data::<slicecraft_application::resin::islands::IslandReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "An STL or 3MF file; in scripts also mem:NAME."},
                    "layer_height": {"type": "number", "description": "Layer height, mm. Defaults to the printer's."},
                    "pixel": {"type": "number", "description": "Pixel size, mm. Defaults to 0.05."},
                    "format": format_property()
                }),
                &["input"],
            ),
            run: |cwd, files, args: resin::IslandsArgs| resin::islands(cwd, files, &args),
        },
        tool! {
            name: "resin_supports",
            description: "Add resin supports and write the supported model (3MF, STL, or in scripts mem:NAME): the model is centred and lifted above a pad, support points go where it starts in mid-air (local minima, and islands found by slicing) and over its overhangs, each gets a head whose thin tip touches the model, and a tree of branches joins them down to the pad, stepping around the model or standing on it where nothing else reaches. Slicing the result checks that no island is left. Look at it with mesh_render, then resin_slice it.",
            read_only: false,
            returns: Returns::Data(data::<slicecraft_application::resin::supports::SupportReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "An STL or 3MF file; in scripts also mem:NAME. Supports it already has (an object named Supports) are replaced."},
                    "output": {"type": "string", "description": "The supported model: .3mf, .stl, or in scripts mem:NAME."},
                    "preset": {"type": "string", "enum": args::RESIN_PRESETS, "description": "light: thin tips (0.3 mm) far apart, for small detailed models; medium (default): 0.4 mm tips; heavy: 0.55 mm tips close together, for big heavy parts."},
                    "set": {"type": "array", "items": {"type": "string"}, "description": "Settings over the preset as KEY=VALUE, in order: tip_diameter, tip_length, penetration, pillar_diameter (scales max_diameter and base_diameter too), max_diameter, base_diameter, spacing (between points on the flattest overhangs; steeper faces up to 75 degrees get them up to 3 times further apart), overhang_angle (faces flatter than this from horizontal get points at spacing), branch_angle (from vertical), merge_distance (longest leg of a join), clearance, lift (model above the pad; at least what a head, a foot, and a branch need), pad_thickness (0: no pad), pad_margin, sides."},
                    "points": {"type": "array", "items": {"type": "string"}, "description": "Extra support points as \"X,Y,Z\" in the input file's coordinates (as mesh_info, mesh_render frames, and resin_islands of the input give them), on or near the surface. Run again on an earlier output, that output's coordinates are the input's."},
                    "remove": {"type": "array", "items": {"type": "string"}, "description": "\"X,Y,Z,R\" in the input file's coordinates: no automatic support point within R mm of X,Y,Z (to keep tips off a face that must stay clean)."},
                    "keep_position": {"type": "boolean", "description": "Keep the model's XY instead of centring it on the plate."},
                    "layer_height": {"type": "number", "description": "Layer height of the island check, mm. Defaults to the printer's."},
                    "pixel": {"type": "number", "description": "Pixel size of the island check, mm. Defaults to 0.05."},
                    "min_island": {"type": "number", "description": "Islands with less than this many mm³ hanging on them (what grows from them until it joins held material) get no support of their own: hair tips, fine edges. Defaults to 0.03."},
                    "format": format_property()
                }),
                &["input", "output"],
            ),
            run: |cwd, files, args: resin::SupportsArgs| resin::supports(cwd, files, &args),
        },
        tool! {
            name: "resin_project",
            description: "Write a CHITUBOX project (.chitubox) to open in CHITUBOX and print: every printed object a model where it is on the plate (centred unless keep_position), and slicecraft's supports (resin_supports output, or supports here) as CHITUBOX supports, each model with its own: tips, pillars, joints, bases, and the pad as a raft. CHITUBOX projects hold no print settings, so beside it goes a CHITUBOX profile (.cfgx) made from the installed CHITUBOX's profile for the printer with slicecraft's settings as material 'slicecraft', to import once with Settings > Import Profile. Never changes CHITUBOX's own files.",
            read_only: false,
            returns: Returns::Data(data::<resin::ProjectReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "An STL or 3MF file; in scripts also mem:NAME. Supports slicecraft added (the object resin_supports marks as its supports) become CHITUBOX supports; every other object with printed parts is a model."},
                    "output": {"type": "string", "description": "The project, ending in .chitubox. Defaults to the input name with .chitubox."},
                    "printer": {"type": "string", "description": "Printer id. Defaults to resin.printer in slicecraft.yaml, then saturn4-ultra-16k."},
                    "set": set_property(),
                    "keep_position": {"type": "boolean", "description": "Keep the models' coordinates (plate centre is X = Y = 0) instead of centring them on the plate."},
                    "supports": {"type": "string", "enum": args::RESIN_SUPPORTS, "description": "Add supports first, as resin_supports does (replacing supports the input has). Defaults to none: the input's supports, if any, as they are."},
                    "support_set": {"type": "array", "items": {"type": "string"}, "description": "Support settings as KEY=VALUE over the preset, for example [\"tip_diameter=0.35\", \"lift=3\"]. resin_supports lists the keys."},
                    "profile": {"type": "string", "description": "The CHITUBOX profile with the print settings, ending in .cfgx. Defaults to the output name with .cfgx; none writes no profile."},
                    "profile_template": {"type": "string", "description": "A CHITUBOX profile (.cfgx, from CHITUBOX's Settings > Export single profile) to make the profile from. Defaults to the installed CHITUBOX's profile for the printer (in ~/.local/share/chitubox2_0, or $SLICECRAFT_CHITUBOX_CONFIG)."},
                    "threads": {"type": "integer", "description": "Worker threads for supports and the cavity check. Defaults to every core."},
                    "no_cavity_check": {"type": "boolean", "description": "Skip the cavity check. By default every model with its supports is sliced (0.05 mm pixels, the print's layer height) for cavities: empty space closed in on every side, which traps resin and which CHITUBOX warns about. Each model reports its cavities (volume, centre, box, size) and a warning names models that have any; decide per print whether to drill a drain hole, fill it, or leave it."},
                    "min_cavity": {"type": "number", "description": "Cavities smaller than this many mm³ are only counted, as specks in tight creases that print solid. Defaults to 0.01."},
                    "format": format_property()
                }),
                &["input"],
            ),
            run: |cwd, files, args: resin::ProjectArgs| resin::project(cwd, files, &args),
        },
        tool! {
            name: "resin_info",
            description: "Read a .goo file: printer, resolution, layer count, exposure, waits, lift, anti-aliasing, print time, and resin volume. layers adds a per-layer table.",
            read_only: true,
            returns: Returns::Data(data::<resin::InfoReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .goo file."},
                    "layers": {"type": "boolean", "description": "Also list every layer's z, exposure, and encoded size."},
                    "format": format_property()
                }),
                &["input"],
            ),
            run: |cwd, _, args: resin::InfoArgs| resin::info(cwd, &args),
        },
        tool! {
            name: "resin_layer",
            description: "One layer of a .goo as a greyscale PNG. Inline output crops to the lit area and shrinks to 2048 px unless crop and step say otherwise.",
            read_only: false,
            returns: Returns::Picture,
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .goo file."},
                    "index": {"type": "integer", "description": "Layer from 0; negative counts from the top, -1 is the last."},
                    "output": image_output("<name>-layer-<index>.png"),
                    "step": {"type": "integer", "description": "Keep every n-th pixel."},
                    "crop": {"type": "string", "description": "auto, full, or X0,Y0,X1,Y1 in pixels."}
                }),
                &["input", "index"],
            ),
            run: |cwd, _, args: resin::LayerArgs| resin::layer(cwd, &args),
        },
        tool! {
            name: "resin_preview",
            description: "The preview picture stored in a .goo file, as PNG.",
            read_only: false,
            returns: Returns::Picture,
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .goo file."},
                    "output": image_output("<name>-preview.png"),
                    "which": {"type": "string", "enum": ["large", "small"], "description": "Defaults to large."}
                }),
                &["input"],
            ),
            run: |cwd, _, args: resin::PreviewArgs| resin::preview(cwd, &args),
        },
        tool! {
            name: "resin_edit",
            description: "Write a copy of a .goo with changed settings (exposure, waits, bottom layers, PWM, ...). Layers are re-encoded one at a time; layer_height cannot change.",
            read_only: false,
            returns: Returns::Data(data::<slicecraft_domain::resin::SliceSummary>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .goo file."},
                    "output": {"type": "string", "description": "The new file; its extension picks the format."},
                    "file_format": {"type": "string", "description": "goo, the only format."},
                    "set": set_property(),
                    "keep_layer_exposure": {"type": "boolean", "description": "Keep per-layer exposures from the file."},
                    "format": format_property()
                }),
                &["input", "output"],
            ),
            run: |cwd, files, args: resin::EditArgs| resin::edit(cwd, files, &args),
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
            run: |cwd, _, args: resin::SettingsArgs| resin::settings_list(cwd, &args),
        },
        tool! {
            name: "fdm_project",
            description: "Build an OrcaSlicer/ElegooSlicer project 3MF for a multi-filament FDM printer (Centauri Carbon 2 with CANVAS, 4 slots). Each input is an object; NAME=PART + PART makes one object of co-registered parts (inlays, modifiers, support blockers), each on its own slot. A slicer-saved 3MF keeps its objects, parts, slots, part types, and per-object settings. Settings come from template, else from the input project, else from the installed slicer's stock presets for nozzle and process. Objects are arranged on the bed as whole objects. The report lists key settings and warnings (floating, off the bed, overlapping, slots without filament).",
            read_only: false,
            returns: Returns::Data(data::<fdm::ProjectReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "array", "items": {"type": "string"}, "description": "Objects. FILE[@SLOT][:TYPE] is one object per object in the file; NAME=PART + PART ... is one object of parts, each PART being FILE[@SLOT][:TYPE] with TYPE normal, modifier, support_blocker, support_enforcer, or negative. Parts keep their coordinates relative to each other. Example: [\"Lid=lid.stl@1 + inlay_white.stl@2 + inlay_red.stl@4\", \"Bottom=bottom.stl@1 + logo.stl@2 + screws.stl:support_blocker\"]."},
                    "objects": {
                        "type": "array",
                        "description": "The same as input, structured. Each object has parts, each with file and optional slot, type, and name.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": {"type": "string", "description": "Object name."},
                                "parts": {"type": "array", "description": "Parts.", "items": {
                                    "type": "object",
                                    "properties": {
                                        "file": {"type": "string", "description": "STL or 3MF."},
                                        "slot": {"type": "integer", "description": "Filament slot, 1-based."},
                                        "type": {"type": "string", "enum": ["normal", "modifier", "support_blocker", "support_enforcer", "negative"], "description": "What the part is for."},
                                        "name": {"type": "string", "description": "Part name."}
                                    },
                                    "required": ["file"]
                                }}
                            },
                            "required": ["parts"]
                        }
                    },
                    "output": {"type": "string", "description": "The project .3mf. An existing file is replaced, and the report says so."},
                    "printer": {"type": "string", "description": "Printer id. Defaults to fdm.printer in slicecraft.yaml, then centauri-carbon-2."},
                    "nozzle": {"type": "number", "description": "Nozzle diameter, mm: 0.2, 0.4, 0.6, or 0.8. Picks the slicer's stock printer and process presets. Defaults to 0.4."},
                    "process": {"type": "string", "description": "A process preset name instead of the nozzle's default, for example \"0.12mm Fine @Elegoo CC2 0.4 nozzle\"."},
                    "filament": {"type": "array", "items": {"type": "string"}, "description": "Slots in order as MATERIAL:COLOR[:PRESET], for example [\"PLA:#1A1A1A\", \"PLA:white:Elegoo PLA Matte @ECC2\"]. With a template, slot i keeps the template's slot i preset and only colour and material change unless a preset is given. Defaults to fdm.filaments in slicecraft.yaml."},
                    "template": {"type": "string", "description": "A project 3MF saved by the slicer; its printer, process, and filament settings (custom presets included) are copied."},
                    "arrange": {"type": "boolean", "description": "Arrange objects on the bed. Defaults to true; false keeps their coordinates (the bed is 0..256 mm, not centred)."},
                    "spacing": {"type": "number", "description": "Gap between arranged objects, mm. Defaults to 5."},
                    "format": format_property()
                }),
                &["output"],
            ),
            run: |cwd, files, args: fdm::ProjectArgs| fdm::project(cwd, files, &args),
        },
        tool! {
            name: "fdm_settings",
            description: "Give an existing project 3MF other slicer settings, keeping its objects, parts, slots, part types, paint, and per-object settings: from a template project, from the installed slicer's stock presets (nozzle, process), new filaments, single settings with set, or supports (type, angle, from the bed only, support and interface slots). The report's changes lists every setting that now differs from the presets. set spiral_mode=1 is enough for vase mode. The prime tower is moved onto free bed when it would leave it.",
            read_only: false,
            returns: Returns::Data(data::<fdm::ProjectReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .3mf project; in scripts also mem:NAME."},
                    "output": {"type": "string", "description": "The new .3mf; in scripts also mem:NAME, which may be the input."},
                    "template": {"type": "string", "description": "A project 3MF saved by the slicer whose settings to use."},
                    "nozzle": {"type": "number", "description": "Nozzle diameter, mm, for stock presets."},
                    "process": {"type": "string", "description": "A process preset name for stock presets."},
                    "filament": {"type": "array", "items": {"type": "string"}, "description": "Slots in order as MATERIAL:COLOR[:PRESET]. Alone, it changes only the filaments."},
                    "set": {"type": "array", "items": {"type": "string"}, "description": "Project settings as KEY=VALUE, applied last, for example [\"wipe_tower_y=150\", \"enable_support=1\", \"layer_height=0.16\"]. A list setting takes comma-separated values or one value for all."},
                    "keep": {"type": "array", "items": {"type": "string"}, "description": "Settings to carry over from the project's current settings onto the new ones, for example [\"enable_support\", \"support_type\", \"support_on_build_plate_only\"] when switching to another nozzle's stock presets."},
                    "supports": {"type": "string", "enum": args::SUPPORT_KINDS, "description": "Supports for the whole plate: off, normal or tree (generated under every overhang), or normal-manual or tree-manual (only where fdm_paint supports enforce, or support_enforcer parts, ask). Per object: fdm_edit set OBJECT:enable_support=1."},
                    "support_angle": {"type": "number", "description": "Supports under overhangs flatter than this many degrees from horizontal (support_threshold_angle, 30 in the stock presets)."},
                    "support_on_plate_only": {"type": "boolean", "description": "Supports only from the bed, never standing on the model (support_on_build_plate_only)."},
                    "support_slot": {"type": "integer", "description": "The filament slot supports print with (support_filament); 0 is each object's own."},
                    "interface_slot": {"type": "integer", "description": "The slot of the support layers touching the model (support_interface_filament); 0 is each object's own. A different colour shows where supports touch; another material breaks away more cleanly, but ElegooSlicer refuses materials whose nozzle temperatures do not overlap (PLA with PETG) unless the user allows mixed temperatures in its preferences."},
                    "format": format_property()
                }),
                &["input", "output"],
            ),
            run: |cwd, files, args: fdm::SettingsArgs| fdm::settings_cmd(cwd, files, &args),
        },
        tool! {
            name: "fdm_info",
            description: "Read a project 3MF: key slicer settings (nozzle, layer height, walls, infill, supports, prime tower, ironing, bed), every setting that differs from the presets (changes), filament slots, objects and parts with their slots, types, and per-object settings, painted triangles, and warnings. diff lists the settings that differ from another project.",
            read_only: true,
            returns: Returns::Data(data::<fdm::ProjectReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .3mf project; in scripts also mem:NAME."},
                    "diff": {"type": "string", "description": "Another .3mf project to compare settings with."},
                    "format": format_property()
                }),
                &["input"],
            ),
            run: |cwd, files, args: fdm::InfoArgs| fdm::info(cwd, files, &args),
        },
        tool! {
            name: "fdm_edit",
            description: "Edit a project 3MF's objects and parts and write a new file: rename, change a part's type (modifier, support blocker, ...), set per-object or per-part settings (supports or ironing on one object), add parts from files where they are, remove parts or objects. Targets are OBJECT or OBJECT/PART by index or name, as fdm_info lists them. Renames apply first, and other targets may use the old or the new names; removals apply last.",
            read_only: false,
            returns: Returns::Data(data::<fdm::ProjectReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .3mf project; in scripts also mem:NAME."},
                    "output": {"type": "string", "description": "The new .3mf; in scripts also mem:NAME, which may be the input."},
                    "rename": {"type": "array", "items": {"type": "string"}, "description": "TARGET=NAME, for example [\"0=Lid\", \"Lid/1=White labels\"]."},
                    "type": {"type": "array", "items": {"type": "string"}, "description": "OBJECT/PART=TYPE with TYPE normal, modifier, support_blocker, support_enforcer, or negative."},
                    "set": {"type": "array", "items": {"type": "string"}, "description": "TARGET:KEY=VALUE with a slicer setting key, for example [\"Lid:ironing_type=top\", \"Bottom:enable_support=1\"]. An empty value removes the override."},
                    "add": {"type": "array", "items": {"type": "string"}, "description": "OBJECT+=FILE[@SLOT][:TYPE]: the file's meshes become parts of the object. Their coordinates are taken in the object's own source file (frame object), so an inlay exported with the body lands in place wherever the object was arranged. To build such objects in one call, use part groups in fdm_project."},
                    "frame": {"type": "string", "enum": args::FRAMES, "description": "Coordinates of added files: object (default), the frame of the object's own source file; plate, the plate coordinates fdm_info shows."},
                    "remove": {"type": "array", "items": {"type": "string"}, "description": "TARGET: an object, or OBJECT/PART."},
                    "format": format_property()
                }),
                &["input", "output"],
            ),
            run: |cwd, files, args: fdm::EditArgs| fdm::edit(cwd, files, &args),
        },
        tool! {
            name: "fdm_assign",
            description: "Put objects or parts of a project 3MF on filament slots, and write a new file. Painted triangles keep their paint.",
            read_only: false,
            returns: Returns::Text,
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .3mf project; in scripts also mem:NAME."},
                    "output": {"type": "string", "description": "The new .3mf; in scripts also mem:NAME, which may be the input."},
                    "assign": {"type": "array", "items": {"type": "string"}, "description": "OBJECT=SLOT or OBJECT/PART=SLOT, by index from fdm_info or by name, for example [\"0=2\", \"Body/Logo=3\"]."}
                }),
                &["input", "output", "assign"],
            ),
            run: |cwd, files, args: fdm::AssignArgs| fdm::assign(cwd, files, &args),
        },
        tool! {
            name: "fdm_paint",
            description: "Paint a project 3MF's triangles with filament slots, as the slicer's colour painting does, and write a new file. ops is a list applied in order (later over earlier) in one read and one write: height bands, boxes, spheres, capsules, polygons drawn in a front/back/left/right/top/bottom view painting only what that view sees, label pictures (a PNG over a mesh_render frame, colour to slot), shells, bucket fills, recolouring (only, except), erasing (slot 0), and clean-up (despeckle, grow, shrink). Triangles crossing a region's edge are split in the paint code along it, also over earlier paint. slot with z, box, or facing is one op without ops. In scripts input and output may be a memory project mem:NAME, and the same one.",
            read_only: false,
            returns: Returns::Data(data::<slicecraft_application::fdm::PaintReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .3mf project; in scripts also a memory project mem:NAME."},
                    "output": {"type": "string", "description": "The new .3mf; in scripts also mem:NAME, which may be the input."},
                    "object": {"type": "string", "description": "Object index or name for ops that do not name one. Defaults to every object."},
                    "slot": {"type": "integer", "description": "Filament slot, 1-based, for the one op z, box, and facing describe."},
                    "z": {"type": "string", "description": "Height band FROM-TO in plate millimetres, for example 10-12. Triangles inside are painted whole; triangles crossing it are split along it."},
                    "box": {"type": "string", "description": "X0,Y0,Z0,X1,Y1,Z1 in plate millimetres."},
                    "facing": {"type": "string", "enum": args::FACINGS, "description": "Only triangles facing this way. Defaults to any."},
                    "subdivide": {"type": "number", "description": "How finely triangles crossing the region edge are split in the paint code, mm. Defaults to a quarter of the band or box (0.2 to 2 mm)."},
                    "ops": {"type": "array", "items": paint_op_schema(), "description": "Ops in order, later over earlier, for example [{\"slot\": 4, \"view\": \"front\", \"polygon\": [[92,118],[118,146],[150,131]]}, {\"slot\": 2, \"shell\": 3}, {\"despeckle\": 2}]."},
                    "format": format_property()
                }),
                &["input", "output"],
            ),
            run: |cwd, files, args: fdm::PaintArgs| fdm::paint(cwd, files, &args),
        },
        tool! {
            name: "fdm_save",
            description: "Write a project to a file: in scripts a memory project mem:NAME (plate pictures, slicer metadata, compression), or copy any project 3MF. compression fast writes several times faster and about twice as big.",
            read_only: false,
            returns: Returns::Text,
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A project: in scripts mem:NAME, or a .3mf file."},
                    "output": {"type": "string", "description": "The .3mf (or .stl) file to write."},
                    "compression": {"type": "string", "enum": args::COMPRESSIONS, "description": "normal (default): the size slicers write; fast: about twice the size, several times quicker; stored: none."}
                }),
                &["input", "output"],
            ),
            run: |cwd, files, args: fdm::SaveArgs| fdm::save(cwd, files, &args),
        },
        tool! {
            name: "fdm_slice",
            description: "Slice a project 3MF with the installed ElegooSlicer or OrcaSlicer, headless, into G-code with the printer's thumbnail (144 x 144 on the Centauri Carbon 2). Reports print time, layers, filament per slot in grams and metres, filament changes, and the slicer's warnings. It slices the project's own values; the slicer's window takes a value only when the project lists it as changed, which every slicecraft write does, and a warning names settings the project does not list. Use it to check a project before printing.",
            read_only: false,
            returns: Returns::Data(data::<fdm::SliceReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .3mf project with slicer settings; in scripts also mem:NAME (then output is required)."},
                    "output": {"type": "string", "description": "The G-code file. Defaults to the project's name with .gcode."},
                    "timeout": {"type": "integer", "description": "Seconds before the slicer is stopped. Defaults to 600."},
                    "thumbnail": {"type": "boolean", "description": "Add the thumbnail the printer shows. Defaults to true."},
                    "format": format_property()
                }),
                &["input"],
            ),
            run: |cwd, files, args: fdm::SliceArgs| fdm::slice(cwd, files, &args),
        },
        tool! {
            name: "fdm_layer",
            description: "One layer of sliced G-code: a picture from above with every line as wide as it is printed, and the facts: lines by kind (Outer wall, Sparse infill, Support, ...) and slot with length, width, and grams, the separate pieces the print is in at that height, which of them rest on nothing in the layer below, travels, and retractions. Lines touch when their widths meet, so pieces with one entry means the layer holds together. Use it after fdm_slice to check thin or painted details, bridges, and first layers. The picture is framed on the print; origin and mm_per_px look closer or elsewhere.",
            read_only: false,
            returns: Returns::Pictured(data::<slicecraft_application::fdm::layer::LayerReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .gcode file from ElegooSlicer, OrcaSlicer, BambuStudio, or PrusaSlicer, for example what fdm_slice wrote."},
                    "index": {"type": "integer", "description": "Layer from 0; negative counts from the top, -1 is the last. Give index or z."},
                    "z": {"type": "number", "description": "Instead of index: the layer printed at this height, mm."},
                    "output": image_output("<name>-layer-<index>.png"),
                    "show": {"type": "string", "enum": ["slots", "kinds", "pieces"], "description": "slots (default): filament colours. kinds: walls, infill, supports, ... in the slicer preview's colours. pieces: a colour per separate piece, red for one that rests on nothing, grey for supports, skirt, brim, and prime tower."},
                    "size": {"type": "integer", "description": "The picture's longer side in pixels, 16 to 4096. Defaults to 1024. With origin the picture is square."},
                    "origin": {"type": "array", "items": {"type": "number"}, "description": "[X, Y]: plate mm of the picture's top-left corner (Y grows upwards). With mm_per_px it fixes the frame; the report gives the frame used."},
                    "mm_per_px": {"type": "number", "description": "Millimetres per pixel, with origin. Below 0.1 every line shows by itself."},
                    "grid": {"type": "number", "description": "Draw lines every this many mm with labels in plate millimetres."},
                    "format": format_property()
                }),
                &["input"],
            ),
            run: |cwd, files, args: gcode::LayerArgs| gcode::layer(cwd, files, &args),
        },
        tool! {
            name: "fdm_islands",
            description: "Check every layer of sliced G-code for islands: pieces that rest on nothing in the layer below, nor on a support, so that they are printed in the air. Each has its layer, place, and the volume that hangs on it before it joins the rest of the print, the most first: 1 mm³ or more needs a support or a changed model, less is a crumb or a hair. Also tells in how many layers the print is more than one piece, and in how many the nozzle travels without filament (in vase mode only the bottom layers and the last). Reads the file once, about two seconds for 100 MB. Look at a layer it names with fdm_layer show pieces.",
            read_only: true,
            returns: Returns::Data(data::<slicecraft_application::fdm::islands::FdmIslandReport>),
            input_schema: schema(
                json!({
                    "input": {"type": "string", "description": "A .gcode file from ElegooSlicer, OrcaSlicer, BambuStudio, or PrusaSlicer, for example what fdm_slice wrote."},
                    "format": format_property()
                }),
                &["input"],
            ),
            run: |cwd, files, args: gcode::IslandsArgs| gcode::islands(cwd, files, &args),
        },
        tool! {
            name: "fdm_thumbnail",
            description: "Add a square PNG thumbnail block to a G-code file, as the printer's screen shows it (144 x 144 on the Centauri Carbon 2), rendered from a model or project. Slicers run headless leave it out.",
            read_only: false,
            returns: Returns::Text,
            input_schema: schema(
                json!({
                    "gcode": {"type": "string", "description": "The .gcode file to change in place."},
                    "model": {"type": "string", "description": "STL or 3MF to render."},
                    "size": {"type": "integer", "description": "Square side in pixels. Defaults to the FDM printer's thumbnail (slicecraft.yaml's fdm.printer), 144 on the Centauri Carbon 2."}
                }),
                &["gcode", "model"],
            ),
            run: |cwd, files, args: fdm::ThumbnailArgs| fdm::thumbnail(cwd, files, &args),
        },
        tool! {
            name: "script_run",
            description: "Run a Rhai script in cwd. Every other tool is a function in it with the same arguments as a map, without cwd. Give code, file, or name. script_reference documents what a script can use.",
            read_only: false,
            open_world: true,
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
            run: |cwd, files, args: script::RunArgs| {
                script::run(cwd, &args, output::Frontend::Mcp, files.task())
            },
        },
        tool! {
            name: "script_list",
            description: "List the scripts named in slicecraft.yaml.",
            read_only: true,
            returns: Returns::Data(data::<Vec<script::ScriptEntry>>),
            input_schema: schema(json!({"format": format_property()}), &[]),
            run: |cwd, _, args: script::ListArgs| script::list(cwd, &args),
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
            run: |cwd, _, args: script::ApiArgs| script::api(cwd, &args),
        },
        tool! {
            name: "script_reference",
            description: "What a script can use, generated from the code. Without object: the index, one line per tool function, helper, type, and data structure. With object: that entry in full, with a tool's arguments (type, required, description), the data it returns, and the fields of every structure inside it. all prints every entry in full (long); builtins adds Rhai's own library functions.",
            read_only: true,
            returns: Returns::Data(data::<crate::script::reference::Reference>),
            input_schema: schema(
                json!({
                    "object": {"type": "string", "description": "One tool, function, type, data structure, or allowlist entry, for example resin_slice, read_text, Artifact, SliceSummary, ARGS. Omit it for the index."},
                    "all": {"type": "boolean", "description": "Every entry in full: about 90 000 characters."},
                    "builtins": {"type": "boolean", "description": "Also list Rhai's built-in functions (strings, arrays, maps, maths) with their docs. Long."},
                    "format": format_property()
                }),
                &[],
            ),
            run: |cwd, _, args: script::ReferenceArgs| script::reference(cwd, &args),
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
            run: |cwd, _, args: skills::InstallArgs| skills::install(cwd, &args),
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
pub(crate) mod tests {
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

    /// The words `T` reads, from the error for one it does not.
    fn expected_words(error: &str) -> BTreeSet<String> {
        let list = error.split("expected").nth(1).unwrap_or_default();
        list.split('`')
            .skip(1)
            .step_by(2)
            .map(str::to_string)
            .collect()
    }

    /// A schema's nested objects have the fields of the structs behind them.
    #[test]
    fn the_paint_op_schema_matches_the_op() {
        use slicecraft_application::fdm::ops::{FillArgs, FrameArgs, PaintOp};
        let op = super::paint_op_schema();
        let check = |schema: &Value, fields: &[&str]| {
            let named: BTreeSet<&str> = schema["properties"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            assert_eq!(named, fields.iter().copied().collect());
        };
        check(&op, field_names::<PaintOp>());
        check(&op["properties"]["frame"], field_names::<FrameArgs>());
        check(&op["properties"]["fill"], field_names::<FillArgs>());
        for key in ["frame", "fill"] {
            let part = &op["properties"][key];
            for name in part["required"].as_array().unwrap() {
                let mut one = sample(part);
                one.as_object_mut().unwrap().remove(name.as_str().unwrap());
                let without = serde_json::from_value::<PaintOp>(json!({ key: one }));
                assert!(without.is_err(), "{key} without {name}");
            }
        }
        for (key, property) in op["properties"].as_object().unwrap() {
            let Some(words) = property["enum"].as_array() else {
                continue;
            };
            let e = serde_json::from_value::<PaintOp>(json!({ key: "?" })).unwrap_err();
            let mut read = expected_words(&e.to_string());
            // Painting takes the views a polygon can be drawn in; iso is
            // for pictures.
            if key == "view" {
                read.remove("iso");
            }
            let named = words.iter().map(|w| w.as_str().unwrap().to_string());
            assert_eq!(named.collect::<BTreeSet<_>>(), read, "{key}");
        }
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
            Some("object") => match property["properties"].as_object() {
                Some(props) => {
                    Value::Object(props.iter().map(|(k, p)| (k.clone(), sample(p))).collect())
                }
                None => json!({}),
            },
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
            // An argument with fixed words takes exactly the ones it names.
            for (key, property) in &properties {
                let Some(words) = property["enum"].as_array() else {
                    continue;
                };
                let mut one = full.clone();
                one.insert(key.clone(), json!("?"));
                let read = match (tool.parses)(&Value::Object(one)) {
                    Err(e) => expected_words(&e),
                    Ok(()) => panic!("{name}: {key} takes any text"),
                };
                let named = words.iter().map(|w| w.as_str().unwrap().to_string());
                assert_eq!(named.collect::<BTreeSet<_>>(), read, "{name}: {key}");
            }
        }
    }

    /// `value` has what `schema` requires and nothing it does not name.
    fn conforms(value: &Value, schema: &Value, defs: &Value, at: &str) {
        if let Some(name) = schema["$ref"].as_str() {
            let name = name.rsplit('/').next().unwrap();
            return conforms(value, &defs[name], defs, at);
        }
        if let Some(any) = schema["anyOf"].as_array() {
            // `Option<T>`: null, or the one type it holds.
            if let (Some(some), false) = (any.iter().find(|s| s["type"] != "null"), value.is_null())
            {
                conforms(value, some, defs, at);
            }
            return;
        }
        if let (Value::Array(items), Some(_)) = (value, schema["items"].as_object()) {
            for (i, item) in items.iter().enumerate() {
                conforms(item, &schema["items"], defs, &format!("{at}[{i}]"));
            }
        }
        let (Some(object), Some(properties)) =
            (value.as_object(), schema["properties"].as_object())
        else {
            return;
        };
        for name in schema["required"].as_array().into_iter().flatten() {
            let name = name.as_str().unwrap();
            assert!(object.contains_key(name), "{at} has no {name}");
        }
        for (name, inner) in object {
            let known = properties.get(name);
            assert!(known.is_some(), "{at}.{name} is not in the schema");
            conforms(inner, known.unwrap(), defs, &format!("{at}.{name}"));
        }
    }

    /// `settings.3mf` in `dir`: a project with settings, which commands can
    /// use as a template without an installed slicer.
    fn settings_project(dir: &std::path::Path, cube: slicecraft_domain::mesh::Mesh) {
        let mut template = slicecraft_formats::orca::Project::default();
        template.package.scene.objects =
            vec![slicecraft_domain::scene::Object::from_mesh("Cube", cube)];
        let settings = json!({
            "printer_model": "Elegoo Centauri Carbon 2",
            "printer_settings_id": "Elegoo Centauri Carbon 2 0.4 nozzle",
            "print_settings_id": "0.20mm Standard @Elegoo CC2 0.4 nozzle",
            "filament_settings_id": ["Elegoo PLA @ECC2", "Elegoo PLA @ECC2"],
            "filament_colour": ["#FFFFFF", "#D02020"],
            "filament_type": ["PLA", "PLA"],
            "nozzle_diameter": ["0.4"], "wall_loops": "2", "layer_height": "0.2",
            "enable_support": "0", "support_type": "normal(auto)"
        });
        slicecraft_formats::orca::set_config(&mut template, settings.as_object().unwrap()).unwrap();
        super::Files::DISK
            .write(
                dir,
                template,
                std::path::Path::new("settings.3mf"),
                Default::default(),
            )
            .unwrap();
    }

    /// The slicer's window opens a project with the presets' values for every
    /// setting it does not list as changed, whatever value it holds.
    #[test]
    fn a_setting_that_is_set_is_listed_as_changed() {
        let dir = super::output::ScratchDir::new("listed-settings");
        let cube = slicecraft_domain::mesh::Mesh::cuboid([0.0; 3], [10.0, 10.0, 4.0]);
        settings_project(&dir, cube);
        let tool = tools().iter().find(|t| t.name == "fdm_settings").unwrap();
        let out = (tool.run)(
            &json!({"cwd": &*dir, "input": "settings.3mf", "output": "vase.3mf",
                "set": ["spiral_mode=1", "nozzle_temperature=215"], "supports": "off"}),
            &super::Files::DISK,
        )
        .deliver(super::output::Frontend::Mcp);
        assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
        let project = super::Files::DISK
            .project(&dir, std::path::Path::new("vase.3mf"))
            .unwrap();
        let config = slicecraft_formats::orca::config(&project).unwrap().unwrap();
        let listed: Vec<Vec<&str>> = config["different_settings_to_system"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().split(';').collect())
            .collect();
        // The process, two filaments, and the printer.
        assert_eq!(listed.len(), 4);
        assert!(listed[0].contains(&"spiral_mode"), "{listed:?}");
        assert!(listed[1].contains(&"nozzle_temperature"), "{listed:?}");
        assert!(listed[2].contains(&"nozzle_temperature"), "{listed:?}");
        assert_eq!(listed[3], [""], "{listed:?}");
    }

    /// A layer of two dashes that do not touch, as ElegooSlicer writes it.
    pub(crate) const ONE_LAYER: &str = "M83\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\n;TYPE:Outer wall\n;WIDTH:0.4\nG1 X10 Y10\nG1 X20 Y10 E.4\nG1 X10 Y15\nG1 X20 Y15 E.4\n";

    /// Each tool once, in an order where later calls read what earlier ones
    /// wrote. A new tool goes here, or on `ELSEWHERE` with its reason.
    #[test]
    fn every_tool_runs_and_returns_what_it_declares() {
        /// Tools a test cannot run by itself: the network, and the installed
        /// slicer. `library_fetch` and `fdm_slice` have their own tests.
        const ELSEWHERE: &[&str] = &[
            "library_search",
            "library_files",
            "library_fetch",
            "fdm_slice",
        ];
        let calls: &[(&str, Value)] = &[
            ("printers_list", json!({})),
            ("printers_show", json!({"id": "saturn4-ultra-16k"})),
            (
                "mesh_info",
                json!({"input": "cube.stl", "cavities": true, "cavity_resolution": 0.5}),
            ),
            ("mesh_size", json!({"input": "cube.stl"})),
            (
                "mesh_transform",
                json!({"input": "cube.stl", "output": "turned.stl", "step": ["rotate=0,0,90", "drop"]}),
            ),
            (
                "mesh_scale",
                json!({"input": "cube.stl", "output": "small.stl", "scale": "50%"}),
            ),
            (
                "mesh_convert",
                json!({"input": "cube.stl", "output": "cube.3mf"}),
            ),
            (
                "mesh_render",
                json!({"input": "cube.stl", "output": "cube.png", "view": "front", "size": 64}),
            ),
            ("resin_settings", json!({})),
            (
                "resin_islands",
                json!({"input": "cube.stl", "layer_height": 0.5, "pixel": 0.5}),
            ),
            (
                "resin_supports",
                json!({"input": "cube.stl", "output": "held.stl", "layer_height": 0.5, "pixel": 0.5}),
            ),
            (
                "resin_project",
                json!({"input": "cube.stl", "output": "cube.chitubox", "profile": "none", "no_cavity_check": true}),
            ),
            (
                "resin_slice",
                json!({"input": "small.stl", "output": "cube.goo", "set": ["layer_height=0.1"]}),
            ),
            ("resin_info", json!({"input": "cube.goo", "layers": true})),
            (
                "resin_layer",
                json!({"input": "cube.goo", "index": 0, "output": "layer.png", "crop": "auto"}),
            ),
            (
                "resin_preview",
                json!({"input": "cube.goo", "output": "preview.png", "which": "small"}),
            ),
            (
                "resin_edit",
                json!({"input": "cube.goo", "output": "longer.goo", "set": ["exposure=3"]}),
            ),
            (
                "fdm_project",
                json!({"input": ["cube.stl@1"], "output": "made.3mf", "template": "settings.3mf"}),
            ),
            (
                "fdm_settings",
                json!({"input": "made.3mf", "output": "set.3mf", "set": ["wall_loops=4"], "supports": "tree"}),
            ),
            ("fdm_info", json!({"input": "set.3mf", "diff": "made.3mf"})),
            (
                "fdm_assign",
                json!({"input": "set.3mf", "output": "assigned.3mf", "assign": ["0=2"]}),
            ),
            (
                "fdm_edit",
                json!({"input": "set.3mf", "output": "edited.3mf", "rename": ["0=Block"]}),
            ),
            (
                "fdm_paint",
                json!({"input": "set.3mf", "output": "painted.3mf", "slot": 2, "facing": "up"}),
            ),
            (
                "fdm_save",
                json!({"input": "painted.3mf", "output": "saved.3mf"}),
            ),
            (
                "fdm_layer",
                json!({"input": "layer.gcode", "index": -1, "show": "pieces", "size": 64}),
            ),
            ("fdm_islands", json!({"input": "layer.gcode"})),
            (
                "fdm_thumbnail",
                json!({"gcode": "plate.gcode", "model": "cube.stl"}),
            ),
            ("library_providers", json!({})),
            (
                "script_run",
                json!({"code": "emit(mesh_size(#{input: \"cube.stl\"}).size[0]);"}),
            ),
            ("script_api", json!({})),
            ("script_reference", json!({"object": "mesh_size"})),
            ("script_reference", json!({})),
            ("script_list", json!({})),
            ("skills_install", json!({"directory": "skills"})),
        ];
        let dir = super::output::ScratchDir::new("every-tool");
        let mut stl = Vec::new();
        let cube = slicecraft_domain::mesh::Mesh::cuboid([0.0; 3], [10.0, 10.0, 4.0]);
        slicecraft_formats::stl::write(&cube, &mut stl).unwrap();
        std::fs::write(dir.join("cube.stl"), stl).unwrap();
        std::fs::write(
            dir.join("plate.gcode"),
            "; HEADER_BLOCK_START\n; HEADER_BLOCK_END\nG28\n",
        )
        .unwrap();
        std::fs::write(dir.join("layer.gcode"), ONE_LAYER).unwrap();
        settings_project(&dir, cube);

        let mut ran = BTreeSet::new();
        for (name, args) in calls {
            let tool = tools().iter().find(|t| t.name == *name).unwrap();
            ran.insert(*name);
            let mut args = args.as_object().unwrap().clone();
            args.insert("cwd".into(), json!(&*dir));
            if (tool.fields)().contains(&"format") {
                args.insert("format".into(), json!("json"));
            }
            let out = (tool.run)(&Value::Object(args), &super::Files::DISK)
                .deliver(super::output::Frontend::Mcp);
            assert_eq!(out.code, 0, "{name}: {}{}", out.stdout, out.stderr);
            if let super::Returns::Data(schema) | super::Returns::Pictured(schema) = tool.returns {
                let value: Value = serde_json::from_str(&out.stdout)
                    .unwrap_or_else(|e| panic!("{name}: {e}\n{}", out.stdout));
                let mut generator = super::results_schema();
                let schema = schema(&mut generator).to_value();
                let defs = Value::Object(generator.take_definitions(true));
                conforms(&value, &schema, &defs, name);
            }
        }
        let all: BTreeSet<&str> = tools().iter().map(|t| t.name).collect();
        let covered: BTreeSet<&str> = ran.into_iter().chain(ELSEWHERE.iter().copied()).collect();
        assert_eq!(covered, all, "tools with no call here");
    }

    #[test]
    fn project_printers_reach_the_commands() {
        let dir = super::output::ScratchDir::new("project-printers");
        std::fs::write(
            dir.join("slicecraft.yaml"),
            r#"
printers:
  tiny-resin:
    type: resin
    vendor: Test
    model: Tiny
    plate: { width_px: 1000, height_px: 500, pixel_mm: [0.05, 0.05], height_mm: 40 }
    machine_name: Test Tiny
    formats: [goo]
    mirrored: false
    tilt_vat: false
    tilt_seconds: 0
    settings: { layer_height: 0.1, exposure: 3 }
resin:
  printer: tiny-resin
"#,
        )
        .unwrap();
        let mut stl = Vec::new();
        slicecraft_formats::stl::write(
            &slicecraft_domain::mesh::Mesh::cuboid([0.0; 3], [10.0, 10.0, 2.0]),
            &mut stl,
        )
        .unwrap();
        std::fs::write(dir.join("cube.stl"), stl).unwrap();
        let run = |name: &str, args: Value| {
            let tool = tools().iter().find(|t| t.name == name).unwrap();
            let mut args = args.as_object().unwrap().clone();
            args.insert("cwd".into(), json!(&*dir));
            args.insert("format".into(), json!("json"));
            let out = (tool.run)(&Value::Object(args), &super::Files::DISK)
                .deliver(super::output::Frontend::Mcp);
            assert_eq!(out.code, 0, "{name}: {}", out.stderr);
            serde_json::from_str::<Value>(&out.stdout).unwrap()
        };

        let list = run("printers_list", json!({}));
        let mine = list
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == "tiny-resin")
            .unwrap();
        assert_eq!(mine["source"], "project");
        assert_eq!(
            run("printers_show", json!({"id": "tiny-resin"}))["model"],
            "Tiny"
        );

        let size = run("mesh_size", json!({"input": "cube.stl"}));
        assert_eq!(size["fit"]["printer"], "tiny-resin");
        assert_eq!(size["fit"]["volume"], json!([50.0, 25.0, 40.0]));

        run(
            "resin_slice",
            json!({"input": "cube.stl", "output": "cube.goo"}),
        );
        let info = run("resin_info", json!({"input": "cube.goo"}));
        assert_eq!(info["machine_name"], "Test Tiny");
        assert_eq!(info["plate"]["width_px"], 1000);
        assert_eq!(info["settings"]["layer_height"], 0.1);
        assert_eq!(info["settings"]["exposure"], 3.0);
    }

    #[test]
    fn a_project_fdm_printer_sets_the_bed_and_the_thumbnail() {
        let dir = super::output::ScratchDir::new("project-fdm-printer");
        std::fs::write(
            dir.join("slicecraft.yaml"),
            r#"
printers:
  small-cc2:
    base: centauri-carbon-2
    model: Centauri Carbon 2 (small bed)
    volume: [80, 80, 80]
    thumbnails: [[64, 64]]
    keepouts: [{ name: the clips, area: [0, 0, 80, 30] }]
fdm:
  printer: small-cc2
"#,
        )
        .unwrap();
        let mut stl = Vec::new();
        slicecraft_formats::stl::write(
            &slicecraft_domain::mesh::Mesh::cuboid([0.0; 3], [20.0, 20.0, 5.0]),
            &mut stl,
        )
        .unwrap();
        std::fs::write(dir.join("cube.stl"), stl).unwrap();
        let run = |name: &str, args: Value| {
            let tool = tools().iter().find(|t| t.name == name).unwrap();
            let mut args = args.as_object().unwrap().clone();
            args.insert("cwd".into(), json!(&*dir));
            let out = (tool.run)(&Value::Object(args), &super::Files::DISK)
                .deliver(super::output::Frontend::Mcp);
            assert_eq!(out.code, 0, "{name}: {}", out.stderr);
            out.stdout
        };

        run(
            "fdm_project",
            json!({"input": ["cube.stl@1"], "output": "p.3mf", "filament": ["PLA:white"]}),
        );
        let size: Value = serde_json::from_str(&run(
            "mesh_size",
            json!({"input": "p.3mf", "format": "json"}),
        ))
        .unwrap();
        // Arranged off the clips, on the 80 mm bed of the chosen printer.
        let b = &size["bounds"];
        assert!(b["min"][1].as_f64().unwrap() >= 30.0, "{size}");
        assert!(b["max"][0].as_f64().unwrap() <= 80.0, "{size}");
        assert_eq!(size["fit"]["printer"], "small-cc2", "{size}");

        std::fs::write(
            dir.join("p.gcode"),
            "; HEADER_BLOCK_START\n; HEADER_BLOCK_END\nG28\n",
        )
        .unwrap();
        run(
            "fdm_thumbnail",
            json!({"gcode": "p.gcode", "model": "cube.stl"}),
        );
        let gcode = std::fs::read_to_string(dir.join("p.gcode")).unwrap();
        assert!(gcode.contains("; thumbnail begin 64x64 "), "{gcode}");
    }

    #[test]
    fn library_fetch_downloads_model_files_with_the_secrets_file() {
        use slicecraft_library::test_server::Server;
        let server = Server::start();
        server.get(
            "/api/v1/models/42",
            json!({"id": 42, "name": "Bracket", "files": [
                {"id": 1, "original_filename": "bracket.stl", "size_bytes": 5},
                {"id": 2, "original_filename": "../bracket.obj", "size_bytes": 3},
                {"id": 3, "original_filename": "notes.pdf", "size_bytes": 3}]}),
        );
        server.file("/api/v1/files/1/download", b"solid");
        server.file("/api/v1/files/2/download", b"v 0");
        let dir = super::output::ScratchDir::new("library-fetch");
        std::fs::write(dir.join("slicecraft.yaml"), "library: { output: dl }\n").unwrap();
        let keys = json!({"printstash": {"api_key": "psm_k", "url": server.url("")}}).to_string();
        std::fs::write(dir.join("keys.json"), &keys).unwrap();
        // Only this test reads these variables: the secrets file, and the
        // cache kept out of the user's.
        std::env::set_var(
            slicecraft_application::library::SECRETS_ENV,
            dir.join("keys.json"),
        );
        std::env::set_var("XDG_CACHE_HOME", dir.join("cache"));
        let run = |name: &str, args: Value| {
            let tool = tools().iter().find(|t| t.name == name).unwrap();
            let mut args = args.as_object().unwrap().clone();
            args.insert("cwd".into(), json!(&*dir));
            args.insert("format".into(), json!("json"));
            (tool.run)(&Value::Object(args), &super::Files::DISK)
                .deliver(super::output::Frontend::Mcp)
        };

        let out = run("library_providers", json!({}));
        let providers: Value = serde_json::from_str(&out.stdout).unwrap();
        let stash = providers
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "printstash")
            .unwrap();
        assert_eq!(
            stash["credentials"][0],
            json!({"field": "api_key", "env": "SLICECRAFT_PRINTSTASH_API_KEY", "set": true})
        );
        assert!(!out.stdout.contains("psm_k"));

        let model = format!("{}/models/42", server.url(""));
        let out = run("library_files", json!({"model": model}));
        assert_eq!(out.code, 0, "{}", out.stderr);
        let listed: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(listed["files"].as_array().unwrap().len(), 3);
        assert_eq!(listed["title"], "Bracket");
        // The reply is kept, owner-only, in the cache.
        let kept = dir.join("cache/slicecraft/library/printstash");
        assert_eq!(std::fs::read_dir(&kept).unwrap().count(), 1);

        server.get(
            "/api/v1/models/page?q=bracket&sort=relevance&limit=10",
            json!({"items": [{"id": 42, "name": "Bracket"}]}),
        );
        let out = run(
            "library_search",
            json!({"query": "bracket", "provider": ["printstash"]}),
        );
        assert_eq!(out.code, 0, "{}", out.stderr);
        let found: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(found["hits"][0]["id"], "42");

        let out = run("library_fetch", json!({"model": "printstash:42"}));
        assert_eq!(out.code, 0, "{}", out.stderr);
        let report: Value = serde_json::from_str(&out.stdout).unwrap();
        let target = dir.join("dl/printstash-42");
        assert_eq!(report["directory"], json!(target.display().to_string()));
        let files = report["files"].as_array().unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(
            (files[0]["readable"].clone(), files[1]["readable"].clone()),
            (json!(true), json!(false))
        );
        assert_eq!(std::fs::read(target.join("bracket.stl")).unwrap(), b"solid");
        assert_eq!(std::fs::read(target.join("bracket.obj")).unwrap(), b"v 0");
        assert!(out.stderr.contains("Wrote"), "{}", out.stderr);

        let out = run(
            "library_fetch",
            json!({"model": "printstash:42", "file": ["*.zip"]}),
        );
        assert!(
            out.code != 0 && out.stderr.contains("notes.pdf"),
            "{}",
            out.stderr
        );
        // Never over the secrets file it reads.
        server.get(
            "/api/v1/models/43",
            json!({"id": 43, "name": "Keys", "files": [{"id": 1, "original_filename": "keys.json"}]}),
        );
        let out = run(
            "library_fetch",
            json!({"model": "printstash:43", "output": ".", "file": ["*"]}),
        );
        assert!(
            out.stderr.contains("which this command reads"),
            "{}",
            out.stderr
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("keys.json")).unwrap(),
            keys
        );
        // Nor over the project file.
        server.get(
            "/api/v1/models/44",
            json!({"id": 44, "name": "Y", "files": [{"id": 1, "original_filename": "slicecraft.yaml"}]}),
        );
        let out = run(
            "library_fetch",
            json!({"model": "printstash:44", "output": ".", "file": ["*"]}),
        );
        assert!(
            out.stderr.contains("which this command reads"),
            "{}",
            out.stderr
        );

        // A failure part way keeps what was written and says so; a first
        // failure leaves no empty directory.
        server.get(
            "/api/v1/models/45",
            json!({"id": 45, "name": "Half", "files": [
                {"id": 1, "original_filename": "a.stl"},
                {"id": 9, "original_filename": "b.stl"}]}),
        );
        let out = run("library_fetch", json!({"model": "printstash:45"}));
        let half = dir.join("dl/printstash-45");
        assert_eq!(out.code, 1);
        assert!(
            out.stderr.contains("Wrote") && out.stderr.contains("HTTP 404"),
            "{}",
            out.stderr
        );
        let names: Vec<_> = std::fs::read_dir(&half)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, ["a.stl"]);
        server.get(
            "/api/v1/models/46",
            json!({"id": 46, "name": "None", "files": [{"id": 9, "original_filename": "c.stl"}]}),
        );
        assert_eq!(
            run("library_fetch", json!({"model": "printstash:46"})).code,
            1
        );
        assert!(!dir.join("dl/printstash-46").exists());
        let out = run("library_fetch", json!({"model": "nowhere:1"}));
        assert!(
            out.stderr.contains("Providers: printables"),
            "{}",
            out.stderr
        );
    }

    #[test]
    fn cwd_must_be_absolute() {
        let tool = tools().iter().find(|t| t.name == "printers_list").unwrap();
        assert_eq!(
            (tool.run)(&json!({"cwd": "relative"}), &super::Files::DISK).code,
            2
        );
        assert_eq!((tool.run)(&json!({}), &super::Files::DISK).code, 2);
        let ok = (tool.run)(&json!({"cwd": std::env::temp_dir()}), &super::Files::DISK);
        assert_eq!(ok.code, 0);
    }
}
