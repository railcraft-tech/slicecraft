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
  orca[orca — installed ElegooSlicer/OrcaSlicer: presets, command line]
  cli --> app
  cli --> formats
  cli --> render
  cli --> orca
  orca --> app
  app --> domain
  formats --> app
  formats --> domain
  render --> app
  render --> domain
```

Dependencies point inward. New code goes in the innermost crate that can hold it. Adapters do not depend on each other. Every crate has `forbid(unsafe_code)`.

| Crate | Holds | Must not |
|---|---|---|
| `domain` | `geometry` (Vec3, Bounds, the 3MF row-vector `Transform`), `mesh` (indexed f32 `Mesh`, `MeshBuilder` welding, `MeshStats`/`Topology`), `scene` (`Scene`, `Object`, `Part`, `PartKind`, paint; `Outline`: names, types, transforms, plate bounds, triangle counts, and slots without meshes; `Change`: a plate-space transform for an object or a part), `resize` (`Resize`: factors, a size along an axis, the longest side, a box to fit; `Pivot`; `max_scale`), `view` (`View`: iso and the six axis views with their u/v/w axes; `ViewFrame`: view millimetres to picture pixels), `printer` (`Printer` with its `Source`, `ResinMachine`, `FdmMachine` with `BedArea` keep-outs, `Printer::check`; `Catalog`: the built-in printers then the project's, `find`, `by_machine_name`, `by_slicer`; the built-in printers and the default ids are only in `printer/catalog.rs`: Saturn 4 Ultra 16K, Centauri Carbon 2), `resin` (`Plate`, `ResinSettings`, `PrintPlan`, `SliceIndex`/`Cutter`, `cut_triangles`, `Rasterizer`, `RunSink`, `SliceJob`, `SliceSummary`, `Preview`; `islands`: a layer's regions from its runs and which have nothing under them; `supports`: `SupportSettings` and presets, `support_points`, `ModelIndex` (triangles by XY cell sorted by lowest Z, for clearance, exact vertical blocking, rays, and inside tests), `build_supports`), `fdm` (`Filament`, `Color`, `paint` (`PaintTree`, the `Region` trait, `Brush`, `paint_over`), `region` (`Slab`, `BoxRegion`, `Ellipsoid`, `Capsule`, `Mask2D` polygon or label grid, `Prism`, `DepthMap`, `Visible`, `All`), `surface` (shells, edge neighbours, `fill`, `despeckle`, `spread`, `minima`), `gcode::GcodeSummary`), `units`. `Part.mesh` and `Part.paint` are `Arc`s: a scene copies in time proportional to its parts, and a change replaces them or goes through `Arc::make_mut`. `Object` and `Part` carry `settings`: the slicer's per-object and per-part metadata other than name, slot, type, and matrix. `Object::slot`/`part_slot` resolve slots as the slicers do (a one-part object uses its own slot) | Any I/O |
| `application` | Ports in `ports/` (`MeshFiles`, `ResinFiles`, `SliceReader`, `SliceWriter`, `LayerEncoder`, `PreviewRenderer`, `FdmSlicer`); use cases `mesh` (report with shells and overhangs, `Step` transforms; `scale`: `SizeReport`, `plan_scale` on an `Outline` into `Change`s, `ScaleReport`), `resin` (`slice`, `rewrite`, `pipeline`, `islands` (layers sliced in parallel chunks at a chosen pixel), `supports::add_supports`), `fdm` (`arrange`, `assign`, `part_pictures`, `colored_mesh`, `add_thumbnail`; `paint` the op engine: `OpSpec`, `Layer` (colour, support, seam paint), `PaintReport`, `PaintCache`, `paint_summary`; `part_pictures_as` with `Show` (colours, support or seam paint, overhangs); `spec` object and part specs; `edit` renames, part types, settings, adds, removals; `check` plate warnings and prime tower placement, on an `Outline`; `placements` (arrange from bounds); `settings` project config: per-slot filaments, key settings, diff); `config.rs`: `slicecraft.yaml`, including `printers:` entries merged onto a built-in `base` and checked into `Config.printers` (a `Catalog`) | Depend on an adapter |
| `formats` | `stl`, `threemf` (read with production-extension components: `scan` hands the `<vertices>`/`<triangles>` runs of an inflating entry to parallel workers, quick-xml parses the rest; write `Single` or `Split` with BBS ids and UUIDs, mesh entries formatted (`numbers`), CRC'd and deflated in parallel pieces; `Compression` normal (level 5), fast, stored), `zip_out` (the zip container writer, zip64 when needed, raw entries copied from another zip), `parallel` (ordered, bounded worker pool), `orca` (model_settings, project_settings filament lists, `Metadata/slicecraft.json`; `read_shallow`/`write_reusing`), `outline` (sizes without meshes), `mesh_file` (`MeshFileStore`), `resin` (`ResinFileStore`: GOO v3 read/write, encrypted CTB read/write, plain CTB v2–v5 read; RLE codecs, previews), `bytes` (packed fields, timestamps) | Draw pictures |
| `orca` | `OrcaSlicer`, the `FdmSlicer` port for an installed ElegooSlicer or OrcaSlicer: finds the binary (`SLICECRAFT_SLICER`, `PATH`), its version (`~/.config/<Slicer>/<Slicer>.conf`), and presets (user presets, the user's updated system profiles, then the bundled ones), flattens presets through `inherits`, asks the slicer for a complete project config (`--load-settings`, `--load-filaments`, `--export-3mf` on a small box), and slices headless with a timeout | Read or write 3MF models |
| `render` | `SoftwareRenderer` and `render_items` (each vertex projected once, rows shared between threads, per-triangle colours, hidden triangles, a given or fitted `ViewFrame`), `downscale`, `draw_grid` (labelled millimetre lines), `preview_png`, `read_png`, `LayerPng` (a `RunSink` that streams a layer into a PNG row by row, with crop and step) | Read model files |
| `cli` | The `slicecraft` binary: clap, the command registry, `Outcome` delivery, the MCP server (rmcp, stdio), the Rhai script runtime, bundled skills | Hold domain rules |

## Commands and front ends

One function per command lives in `crates/cli/src/commands/` (`printers`, `mesh`, `resin`, `fdm`, `script`, `skills`). The CLI, MCP, and scripts all call it.

- `commands/mod.rs` holds `tools()`. A `Tool` has a name (the command path joined with `_`), a description, a JSON schema, `read_only`, and `run: fn(&Value, &Files) -> Outcome`. `run` parses the arguments, `cwd` included. The test `every_tool_schema_matches_its_argument_struct` keeps each schema and struct in step and requires a description on every property.
- `commands/files.rs`: `Files` is the only way commands read and write projects and meshes (`project`, `scene`, `guard`, `write`). The CLI and MCP pass `Files::DISK`. A script run passes its `Memory`: a path `mem:NAME` is a project held in memory, written as the command left it (no pictures, XML, or zip) and read back without parsing, within a 2 GiB budget; disk projects read or written in the run are kept too (the last two, keyed by device, inode, length, and mtime). `fdm_save` writes a memory project to a file; `fdm_slice` writes one into its scratch directory for the slicer. A memory name may be its command's input and output: the command works on a copy, and the name takes the result only on success. This is the one exception to "never change the input", which protects files. `Files` also carries an optional progress sink.
- `Tool.returns` says what a script gets: `Data` (a schemars schema), `Text`, `Picture` (an `Artifact`), or `Run`.
- A command returns an `Outcome` (`commands/output.rs`): a `Product` (`Nothing`, `Text`, `Data { value, text }`, `File { artifact, target }`, `Many`), `notes` for stderr, and an exit `code`. `Outcome::report` gives `Data` whose text is a human report and whose value is the JSON scripts get.
- Every write notes `Wrote <path>`, or `Replaced <path>` when a file was there (`output::written`).
- No command writes over a file it reads: `output::refuse_overwrite` (and `Target::guarded` for pictures) compares the output with every input, template, and added file by device and inode and by canonical path, so `..`, symbolic links, and hard links are caught.
- Meshes and projects are written to a temporary file beside the output and renamed into place (`mesh_file::write_package`): a failed write leaves an earlier file as it was.
- `Outcome::deliver(Frontend)` is the only code that writes a product. `Target::Inline` (`output: "inline"`) returns a PNG as an MCP image and prints text artifacts.
- Commands that make large files (`resin slice`, `resin edit`, `mesh transform`, `mesh scale`, `mesh convert`, `fdm project/assign/paint/save`, `fdm thumbnail`) write them themselves, streaming, and return a report with a `Wrote <path>` note. Reports come from the project in memory, not from reading the output back.
- Exit codes: 0 success, 1 failure, 2 usage or setup error.
- Paths are resolved from `cwd`. Over MCP `cwd` is required and absolute; the server never changes its own directory. The CLI takes `--cwd`, defaulting to the current directory.
- `commands/mcp.rs` serves `tools()` with rmcp on stdio, runs each call in `spawn_blocking`, sets `readOnlyHint` from `Tool.read_only`, and sends `INSTRUCTIONS` describing the resin and FDM workflows. A call with a `progressToken` gets progress notifications: `script_run` sends one after each tool call it makes.

## Sizes and scaling

`mesh size` and `mesh scale` work on an `Outline`, never on triangles:

- `Files::outline` gives a memory project's (or the run's cached file's) `Scene::outline`, else `formats::outline::read`: a binary STL's corners measured in parallel chunks without welding; a 3MF read light (`threemf::read_light`: the `Splitter` and workers as usual, but triangles only counted and colour paint codes listed once each, attachments limited to the slicer configs), the vertices of each part measured under its plate transform.
- A scale is a plate-space transform about a pivot (`Pivot::Bottom` for objects and the whole model, `Center` for parts). An object takes it into `Object.transform`, so the slicer shows the scale; a part takes `object · S · object⁻¹`. Meshes and paint never change, and plate bounds after are exactly `S(bounds)`. `plan_scale` also puts an object back on the bed when a part scale moved its bottom, and refuses a whole-model scale with a `Supports` object.
- `Files::for_transforms`/`write_transformed` choose how a transform-only change is written: disk to disk, a binary STL is copied record by record through the transform (`stl::transform_copy`); a project 3MF whose meshes are in `3D/Objects/object_N.model` with the ids `assign_ids` gives (ours, and the slicers') is read without triangles (`orca::read_shallow`) and written with its mesh entries and other files copied compressed (`orca::write_reusing`, `zip_out` raw entries), without plate pictures; anything else, or `mem:`, goes through the `Project`. A shallow project is never cached or written any other way.

## Resin slicing

`application::resin::slice`:

1. The mesh (all solid parts in plate coordinates, centred and dropped unless `keep_position`) must fit the `Plate`.
2. `PrintPlan` lists layer heights (cut at each layer's middle) and exposures (bottom, linear transition, normal).
3. `ResinSettings::for_tilt_vat` forces lift/retract 0.05 and second stages 0 on tilt-vat printers.
4. `pipeline::run` is an ordered, bounded, parallel pipeline on `std::thread::scope`: the producer advances the `Cutter` (triangles sorted by `zmin`, active list pruned by `zmax`) and sends each layer's active triangle indices; `threads` workers run `cut_triangles`, `Rasterizer::fill`, and the format's `LayerEncoder`; the calling thread writes layers in index order. `3 x threads` tickets bound the layers in flight.
5. The writer rewrites its header at `finish` with print time, volume, weight, and cost.

The `Rasterizer` fills oriented edges with the non-zero rule on an active-edge table. Without anti-aliasing a pixel is lit when its centre is inside. With n-level anti-aliasing it scans n sub-rows and computes exact horizontal coverage from span endpoints, emitting grey only at edges. Runs go straight into the encoder; no layer bitmap exists anywhere.

`application::resin::rewrite` runs through the same pipeline: the producer reads each layer's plain codec bytes (`SliceReader::read_layer`: decrypted and un-XORed), workers decode them (`ResinFiles::decode`) into the target format's encoder with changed settings, and the calling thread writes in order.

Readers check every size and offset they read against the file's length before allocating, so a damaged file is an error, never an abort of the MCP server. A worker that panics reaches the writer as an error.

## Resin supports

`application::resin::supports::add_supports` puts a model on supports in its scene: printed objects move up so their bottom is `lift` above a `pad_thickness` pad; support points come from `surface::minima` (everything lifted starts in mid-air, the bottom included), from `islands` sliced from the plate (each followed up the layers until it joins held material; those with at least `min_island` mm³ hanging on them give their points, projected up onto the surface), from the caller, and from `support_points` (overhang outlines, then downward faces flatter than `overhang_angle` at `spacing` and steeper ones up to 75 degrees sparser, lowest first; never over solid). `build_supports` makes the tree with `ModelIndex` for clearance: a head per point (directions within 45 degrees of straight down, nearest the normal first, then shorter, then thinner; a point in a narrow gap over the model gets a short column with tips at both ends), then from the highest node down, a join where downward cones meet (shortest legs first), else a trunk straight down, a detour aside of at most 15 mm, a step down to just above what blocks the way, a stand on the model below, or, last, a way that touches the model. Branches thicken with joins and length. Pieces of a branch are kept until it reaches something, so a branch with nowhere to go leaves nothing behind. The pad is the convex hull of the feet, grown and chamfered. Every piece is a closed mesh; pieces overlap, and the rasteriser fills their union. Model and supports are then sliced for islands (diagonal neighbours hold); islands with at least `min_island` get points and the tree is built again while that places more heads, twice at most. The supports are an object named `Supports` marked `slicecraft_supports`; the next run takes it out before centring, so the model stays put. `resin_slice supports` runs it before slicing.

## Slice files

`formats::resin::ResinFileStore` implements `ResinFiles`:

- GOO v3: big-endian 195 477-byte header with raw RGB565 previews (290², 116²), then per layer a 70-byte definition, the `0x55`…checksum image, and `0D 0A`; an 11-byte footer. The header is written twice: placeholders at `begin`, totals at `finish`.
- Encrypted CTB (written, version 5): 48-byte header, 288-byte settings AES-256-CBC encrypted, RGB15-RLE previews (400x300, 200x125), machine name, disclaimer, resin parameters, layer pointer table, 88-byte layer definitions, layer images (7-bit RLE XORed with the layer keystream), trailer, encrypted SHA-256 signature. Pointers, header, and settings are written at `finish`.
- Plain CTB v2–v5: read only.
- Readers parse headers and layer tables; `decode_layer` reads one layer and decodes it into a `RunSink`, splitting runs at row ends.

## FDM projects

`formats::orca` reads and writes OrcaSlicer/BambuStudio/ElegooSlicer project 3MFs:

- `threemf::write(Layout::Split)`: one `3D/Objects/object_N.model` per object, components with `p:path`, BBS ids (an object's parts, then the object) and UUIDs.
- `Application` is the installed slicer's own identity (`ElegooSlicer-1.5.3.5`), or `ElegooSlicer-1.0.0.0` without one: the slicers refuse a project that claims a newer version than theirs. A carried `OrcaSlicer` version tag is dropped for the same reason.
- Every 3MF read goes through `orca::read` (`mesh_file::read_package` calls it), so part types are known everywhere: `mesh info`, `resin slice`, and STL export take solid parts only, and `mesh transform` reads and writes a 3MF as a project.
- Per-triangle support, seam, and fuzzy-skin painting and `face_property` are carried as they are (`Part.other_paint`); an item's `printable="0"` is kept (`Object.unprintable`); plate 1's metadata is kept (`Project.plate_settings`), and further plates are a warning.
- `Metadata/model_settings.config`: object and part names, `extruder` (filament slot), part `subtype` and `matrix`, every other object and part metadata entry (`Object.settings`, `Part.settings`), one plate, assemble items. Child elements slicecraft does not model (text and SVG emboss data) are reported as warnings.
- `Metadata/project_settings.config` comes from, in order: a template, the one input project that has settings, or the installed slicer's stock presets for a nozzle and process (the slicer makes the config itself). `application::fdm::settings::set_filaments` then puts the filaments on: slot i keeps slot i's preset and per-filament values unless a preset is named. Without settings, `Metadata/slicecraft.json` records the filament slots.
- Before writing, `check::fit_prime_tower` moves the prime tower onto free bed when its estimated footprint (calibrated on ElegooSlicer 1.5) would leave the bed or meet an object: the headless slicer refuses such a plate.
- Files made from old geometry (plate G-code, slice info, plate JSON and pictures) are dropped on every write; new plate pictures are rendered with filament colours.
- Paint is the slicer's `paint_color` tree code (`domain::fdm::paint`), split in the code, never in the mesh. `application::fdm::paint::paint` runs a list of ops over a scene: per solid part, plate vertices, a grid of triangles, normals, neighbours, and shells are worked out once (and kept in a `PaintCache` that a script run owns, keyed by the shared mesh), paint is one compact state per triangle decoded only where touched, and each op runs over the triangles its region's box reaches, in parallel. `paint_over` composes a stroke with the paint already there, following its splits, so regions that meet leave no seam; a slicer's one- or two-sided split is left alone where a region crosses it (`kept`). View selections use `Prism` (a `Mask2D` in the view plane) and `Visible` (a `DepthMap` of every solid part seen from that view).
- Pictures (plate pictures, `mesh_render`, thumbnails) come from `part_pictures`: the slot covering most of each triangle, with split paint drawn as its own triangles. Plate pictures are one 512 px render, averaged down to 128 px.
- `fdm project` builds objects from specs: a plain 3MF keeps its objects as they are, and `NAME=PART + PART` makes one object whose parts keep their plate positions. Arranging moves whole objects.
- `fdm edit add` maps added files through `edit::source_frame` (the first printed part's matrix after undoing its `source_offset_*`), or through the inverse object transform with `frame: plate`. Per-object and per-part `set` refuses printer and filament keys (`edit::refuse_plate_key`, from the installed slicer's presets, else a fixed list).
- `fdm slice` refuses a plate `check::blocking` finds unprintable (off the bed, too tall, nothing printed) before running the slicer, naming the objects.
- A missing preset is reported with the closest names for the printer (`fdm::closest`, edit distance), not every vendor's list.
- Every FDM report lists key settings, objects with parts, slots, types, and overrides, and `check::warnings` (off the bed, in the purge area or tower, floating, overlapping, nothing printed, slots without filament).
- `fdm slice` runs the installed slicer on the project in a scratch directory, adds the thumbnail, and reads the G-code into `GcodeSummary`: the footer, and filament extruded in `;TYPE:Support…` sections per tool.
- FDM supports are the slicer's: `fdm settings` sets `enable_support`, `support_type`, the angle, and support and interface filaments; `fdm paint` paints `paint_supports` and `paint_seam` through the same op engine as colours.

## Scripts

`crates/cli/src/script/` is the third front end, as in pcbcraft:

- `api.rs` holds the allowlist `EXPOSED` with a page in `docs/user-guide/scripting-api/` for each entry, embedded with `include_str!`. `Registrar` refuses names not on the list. Tests check every entry, member, and tool is documented and linked.
- `engine.rs` builds a fresh `Engine::new_raw()` per run with the listed packages, limits, a deadline, and `eval` disabled. Imports stay inside the script's directory.
- `tools.rs` registers one function per registry tool except `script_run`; calls default `format` to `json`, refuse `cwd`, and throw a `ToolError` map on failure.
- `convert.rs` is the only conversion between Rust and Rhai values. `values.rs` (`Artifact`) and `helpers.rs` (`cwd`, `emit`, file functions confined to the working directory, symbolic links included: `Session::path` checks the canonical path) are Rhai plugin modules; their `///` comments become Rhai metadata. They reach the run's `Session` through the engine's default tag. `Registrar::module` checks every function in a plugin module against the allowlist.
- `reference.rs` builds `script_reference`: functions, parameters, return types, and doc comments from `Engine::gen_fn_metadata_to_json` on a real run's engine; tool functions from the registry (argument schema, and `Tool.returns`, a `schemars` schema of the Rust type the command serialises); data types from the shared `SchemaGenerator`'s definitions, with struct and field `///` comments as descriptions. It renders Markdown or returns the same as JSON, for everything or one entry with the data types it refers to.
- A run happens on its own thread with a 256 MiB stack and may make 512 MiB of files and output. It returns `Product::Many`; emitted PNGs become MCP images.
- The run's `Session` owns the `Memory` that tool calls get through `Files` (`mem:` projects, the disk cache, the paint cache); `mem_list` and `mem_drop` are its helpers. At the end, the notes name memory projects changed since their last `fdm_save`.

## Skills and docs

`dist/.skills/` is embedded by `crates/cli/build.rs`; `slicecraft skills install` writes it to `.claude/skills`. `docs/` is the user guide; `docs/MCP.md` lists the tools.

## Tests

`make test` runs `cargo test --workspace --lib --bins`: geometry and mesh topology, rasteriser pixel counts and anti-aliasing, the pipeline's ordering and errors, both slice formats round-tripping through the ports, AES and XOR, GOO and CTB RLE, previews, 3MF in both layouts, Orca projects with filaments and stale-file removal, parallel 3MF writing and reading with tiny chunks and zip64, number formatting, paint codes against the slicer's table, stroke composition, regions, depth maps, shells, fills, despeckle and spreading, arrange and the paint op engine, memory projects in scripts, G-code thumbnails, the tool schemas, and the script runtime.
