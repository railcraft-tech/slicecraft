# Architecture

This file describes how slicecraft is built today. Update it in the same change as any architectural change. Plans in `context/plans/` describe intended work. This file describes what exists.

## Crates

```mermaid
flowchart TD
  cli[cli — composition root: clap, MCP, scripts, command registry]
  app[application — use cases, ports, slicecraft.yaml]
  domain[domain — geometry, meshes, printers, resin slicer, paint codes]
  formats[formats — STL, 3MF, Orca projects, GOO, CTB]
  render[render — software renderer, PNG]
  cli --> app
  cli --> formats
  cli --> render
  app --> domain
  formats --> app
  formats --> domain
  render --> app
  render --> domain
```

Dependencies point inward. New code goes in the innermost crate that can hold it. Adapters do not depend on each other. Every crate has `forbid(unsafe_code)`.

| Crate | Holds | Must not |
|---|---|---|
| `domain` | `geometry` (Vec3, Bounds, the 3MF row-vector `Transform`), `mesh` (indexed f32 `Mesh`, `MeshBuilder` welding, `MeshStats`/`Topology`), `scene` (`Scene`, `Object`, `Part`, `PartKind`, paint), `printer` (catalog: Saturn 4 Ultra 16K, Centauri Carbon 2), `resin` (`Plate`, `ResinSettings`, `PrintPlan`, `SliceIndex`/`Cutter`, `cut_triangles`, `Rasterizer`, `RunSink`, `SliceJob`, `SliceSummary`, `Preview`), `fdm` (`Filament`, `Color`, `paint::PaintTree`), `units` | Any I/O |
| `application` | Ports in `ports/` (`MeshFiles`, `ResinFiles`, `SliceReader`, `SliceWriter`, `LayerEncoder`, `PreviewRenderer`); use cases `mesh` (report, `Step` transforms), `resin` (`slice`, `rewrite`, `pipeline`), `fdm` (`arrange`, `assign`, `paint`, `colored_mesh`, `add_thumbnail`); `config.rs` | Depend on an adapter |
| `formats` | `stl`, `threemf` (read with production-extension components, write `Single` or `Split` with BBS ids and UUIDs), `orca` (model_settings, project_settings filament lists, `Metadata/slicecraft.json`), `mesh_file` (`MeshFileStore`), `resin` (`ResinFileStore`: GOO v3 read/write, encrypted CTB read/write, plain CTB v2–v5 read; RLE codecs, previews), `bytes` (packed fields, timestamps) | Draw pictures |
| `render` | `SoftwareRenderer` (z-buffer, flat shading, iso/top/front/right, per-triangle colours), `preview_png`, `LayerPng` (a `RunSink` that streams a layer into a PNG row by row, with crop and step) | Read model files |
| `cli` | The `slicecraft` binary: clap, the command registry, `Outcome` delivery, the MCP server (rmcp, stdio), the Rhai script runtime, bundled skills | Hold domain rules |

## Commands and front ends

One function per command lives in `crates/cli/src/commands/` (`printers`, `mesh`, `resin`, `fdm`, `script`, `skills`). The CLI, MCP, and scripts all call it.

- `commands/mod.rs` holds `tools()`. A `Tool` has a name (the command path joined with `_`), a description, a JSON schema, `read_only`, and `run: fn(&Value) -> Outcome`. `run` parses the arguments, `cwd` included. The test `every_tool_schema_matches_its_argument_struct` keeps each schema and struct in step and requires a description on every property.
- `Tool.returns` says what a script gets: `Data` (a schemars schema), `Text`, `Picture` (an `Artifact`), or `Run`.
- A command returns an `Outcome` (`commands/output.rs`): a `Product` (`Nothing`, `Text`, `Data { value, text }`, `File { artifact, target }`, `Many`), `notes` for stderr, and an exit `code`. `Outcome::report` gives `Data` whose text is a human report and whose value is the JSON scripts get.
- `Outcome::deliver(Frontend)` is the only code that writes a product. `Target::Inline` (`output: "inline"`) returns a PNG as an MCP image and prints text artifacts.
- Commands that make large files (`resin slice`, `resin edit`, `mesh transform`, `mesh convert`, `fdm project/assign/paint`, `fdm thumbnail`) write them themselves, streaming, and return a report with a `Wrote <path>` note.
- Exit codes: 0 success, 1 failure, 2 usage or setup error.
- Paths are resolved from `cwd`. Over MCP `cwd` is required and absolute; the server never changes its own directory. The CLI takes `--cwd`, defaulting to the current directory.
- `commands/mcp.rs` serves `tools()` with rmcp on stdio, runs each call in `spawn_blocking`, sets `readOnlyHint` from `Tool.read_only`, and sends `INSTRUCTIONS` describing the resin and FDM workflows.

## Resin slicing

`application::resin::slice`:

1. The mesh (all solid parts in plate coordinates, centred and dropped unless `keep_position`) must fit the `Plate`.
2. `PrintPlan` lists layer heights (cut at each layer's middle) and exposures (bottom, linear transition, normal).
3. `ResinSettings::for_tilt_vat` forces lift/retract 0.05 and second stages 0 on tilt-vat printers.
4. `pipeline::run` is an ordered, bounded, parallel pipeline on `std::thread::scope`: the producer advances the `Cutter` (triangles sorted by `zmin`, active list pruned by `zmax`) and sends each layer's active triangle indices; `threads` workers run `cut_triangles`, `Rasterizer::fill`, and the format's `LayerEncoder`; the calling thread writes layers in index order. `3 x threads` tickets bound the layers in flight.
5. The writer rewrites its header at `finish` with print time, volume, weight, and cost.

The `Rasterizer` fills oriented edges with the non-zero rule on an active-edge table. Without anti-aliasing a pixel is lit when its centre is inside. With n-level anti-aliasing it scans n sub-rows and computes exact horizontal coverage from span endpoints, emitting grey only at edges. Runs go straight into the encoder; no layer bitmap exists anywhere.

`application::resin::rewrite` decodes each layer of an existing file into the target format's encoder, with changed settings.

## Slice files

`formats::resin::ResinFileStore` implements `ResinFiles`:

- GOO v3: big-endian 195 477-byte header with raw RGB565 previews (290², 116²), then per layer a 70-byte definition, the `0x55`…checksum image, and `0D 0A`; an 11-byte footer. The header is written twice: placeholders at `begin`, totals at `finish`.
- Encrypted CTB (written, version 5): 48-byte header, 288-byte settings AES-256-CBC encrypted, RGB15-RLE previews (400x300, 200x125), machine name, disclaimer, resin parameters, layer pointer table, 88-byte layer definitions, layer images (7-bit RLE XORed with the layer keystream), trailer, encrypted SHA-256 signature. Pointers, header, and settings are written at `finish`.
- Plain CTB v2–v5: read only.
- Readers parse headers and layer tables; `decode_layer` reads one layer and decodes it into a `RunSink`, splitting runs at row ends.

## FDM projects

`formats::orca` reads and writes OrcaSlicer/BambuStudio/ElegooSlicer project 3MFs:

- `threemf::write(Layout::Split)`: one `3D/Objects/object_N.model` per object, components with `p:path`, BBS ids (an object's parts, then the object) and UUIDs, `Application = OrcaSlicer-2.2.0`.
- `Metadata/model_settings.config`: object and part names, `extruder` (filament slot), part `subtype` and `matrix`, one plate, assemble items. Read back into `Object.filament`, `Part.filament`, `Part.kind`.
- `Metadata/project_settings.config` is kept from the input or copied from a `--template`; `set_filaments` resizes its per-filament lists. Without one, `Metadata/slicecraft.json` records the filament slots.
- Files made from old geometry (plate G-code, slice info, plate JSON and pictures) are dropped on every write; new plate pictures are rendered with filament colours.
- Paint is the slicer's `paint_color` tree code (`domain::fdm::paint`); `application::fdm::paint` splits edge triangles in the code, never in the mesh.

## Scripts

`crates/cli/src/script/` is the third front end, as in pcbcraft:

- `api.rs` holds the allowlist `EXPOSED` with a page in `docs/user-guide/scripting-api/` for each entry, embedded with `include_str!`. `Registrar` refuses names not on the list. Tests check every entry, member, and tool is documented and linked.
- `engine.rs` builds a fresh `Engine::new_raw()` per run with the listed packages, limits, a deadline, and `eval` disabled. Imports stay inside the script's directory.
- `tools.rs` registers one function per registry tool except `script_run`; calls default `format` to `json`, refuse `cwd`, and throw a `ToolError` map on failure.
- `convert.rs` is the only conversion between Rust and Rhai values. `values.rs` (`Artifact`) and `helpers.rs` (`cwd`, `emit`, file functions confined to the working directory) are Rhai plugin modules; their `///` comments become Rhai metadata. They reach the run's `Session` through the engine's default tag. `Registrar::module` checks every function in a plugin module against the allowlist.
- `reference.rs` builds `script_reference`: functions, parameters, return types, and doc comments from `Engine::gen_fn_metadata_to_json` on a real run's engine; tool functions from the registry (argument schema, and `Tool.returns`, a `schemars` schema of the Rust type the command serialises); data types from the shared `SchemaGenerator`'s definitions, with struct and field `///` comments as descriptions. It renders Markdown or returns the same as JSON, for everything or one entry with the data types it refers to.
- A run happens on its own thread with a 256 MiB stack and may make 512 MiB of files and output. It returns `Product::Many`; emitted PNGs become MCP images.

## Skills and docs

`dist/.skills/` is embedded by `crates/cli/build.rs`; `slicecraft skills install` writes it to `.claude/skills`. `docs/` is the user guide; `docs/MCP.md` lists the tools.

## Tests

`make test` runs `cargo test --workspace --lib --bins`: geometry and mesh topology, rasteriser pixel counts and anti-aliasing, the pipeline's ordering and errors, both slice formats round-tripping through the ports, AES and XOR, GOO and CTB RLE, previews, 3MF in both layouts, Orca projects with filaments and stale-file removal, paint codes against the slicer's table, arrange and paint use cases, G-code thumbnails, the tool schemas, and the script runtime.
