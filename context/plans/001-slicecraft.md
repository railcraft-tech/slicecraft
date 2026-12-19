# slicecraft

One Rust program, `slicecraft`, that prepares 3D prints for people and AI agents. It has three front ends over one command registry, as in pcbcraft: a CLI, an MCP server on stdio (`slicecraft mcp`), and Rhai scripts (`slicecraft script run`, MCP `script_run`). The first printers are the Elegoo Saturn 4 Ultra 16K (resin) and the Elegoo Centauri Carbon 2 with the four-slot CANVAS unit (FDM, multi-colour).

Every user-facing string is English. `make` builds the workspace, `make test` runs the unit tests, `make release` builds the optimised binary.

## Goals

- Slice a mesh for a resin printer natively, in Rust, fast and with little memory: a 16K layer is 94 megapixels, and a print has thousands of them. Memory stays at a few encoded layers per worker whatever the print size.
- Read, inspect, edit, and convert resin slice files: Elegoo GOO v3 and Chitubox CTB (encrypted CTB written; plain CTB v2–v5 and encrypted CTB read).
- Build and edit multi-filament project 3MFs that OrcaSlicer, BambuStudio, and ElegooSlicer open with objects, parts, and painted triangles already on their filament slots.
- Give agents pictures: model renders, layer images, and previews come back over MCP as images.
- Never change an input file. Every write goes to a new path the caller names (the one exception, `fdm thumbnail`, edits the G-code it is given).

## Non-goals (for now)

- FDM toolpath generation. ElegooSlicer/OrcaSlicer slice; slicecraft prepares their input and post-processes their output.
- Resin supports, hollowing, and drain holes. Plan 006.
- A GUI.

## Layers

```mermaid
flowchart TD
  cli[cli — composition root: clap, MCP, scripts, command registry]
  app[application — use cases, ports, slicecraft.yaml]
  domain[domain — geometry, meshes, printers, resin slicing, paint codes]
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

Dependencies point inward. Adapters do not depend on each other. Every crate has `forbid(unsafe_code)`.

- `domain` holds nouns and pure algorithms: `geometry` (points, bounds, the 3MF affine `Transform`), `mesh` (indexed `f32` meshes, welding, topology stats), `scene` (objects, parts, filament slots, paint), `printer` (the catalog), `resin` (plate, settings, layer plan, the cutter and the scanline rasteriser, `RunSink`), `fdm` (filaments, colours, the paint-tree codec), `units`. No filesystem, process, network, or clock.
- `application` holds use cases and ports. Ports: `MeshFiles`, `ResinFiles` (`SliceReader`, `SliceWriter`, `LayerEncoder`), `PreviewRenderer`. Use cases: `mesh` (report, transform steps), `resin` (slice, rewrite, the ordered parallel pipeline), `fdm` (arrange, assign, paint, coloured plate mesh, G-code thumbnail). `config.rs` parses `slicecraft.yaml`.
- `formats` implements the file ports: STL, 3MF (core and production extension), the Orca/Bambu project layer, GOO, CTB. Codecs stream: STL and 3MF are read straight into indexed meshes, slice files are written layer by layer.
- `render` implements `PreviewRenderer` with a z-buffered flat-shaded software renderer, and writes PNGs, including full-resolution layers row by row.
- `cli` parses flags and MCP arguments, wires adapters into use cases, and delivers results. One function per command serves the CLI, MCP, and scripts.

## Decisions

| Question | Decision | Why |
|---|---|---|
| Name | `slicecraft`, crates `slicecraft-*`, config `slicecraft.yaml`, cache `.slicecraft/` | Same family as pcbcraft; the repository is `slicer-mcp`. |
| Mesh precision | `f32` vertices, `u32` indices | What STL and 3MF store. 10 M triangles fit in about 240 MB. |
| Layer representation | Runs of equal pixels per row, through `RunSink` | A 16K bitmap is 94 MB; its runs are kilobytes. Encoders, PNG writers, and statistics all consume runs. |
| Fill rule | Non-zero winding from oriented cut edges | No loop chaining; overlapping shells union correctly; holes come from the opposite winding. Robust to meshes that are not perfectly closed. |
| Parallelism | A producer advances the Z sweep; workers cut, rasterise, and encode; the caller writes in order. A ticket channel bounds layers in flight. | The sweep is the only sequential step and is cheap. Ordered output keeps writers streaming. No rayon needed. |
| Resin formats | GOO v3 first for the 16K, encrypted CTB second | GOO v3 is documented and unencrypted, and the 16K lists it. The 16K reads CTB only from Chitubox 1.9.6+, which writes the encrypted container. |
| FDM | Prepare 3MF projects and post-process G-code; slice with ElegooSlicer/OrcaSlicer | Their slicing is years of work; the 3MF project is their input language. |
| 3MF writer | Production-extension split layout with BBS ids and UUIDs, `Application = OrcaSlicer-…` | That is what makes the three slicers load `model_settings.config` (filaments per object and part). |
| Project settings | Copied from a slicer-saved template project, filament lists resized; none without a template | A partial `project_settings.config` would overwrite the user's presets with defaults. |
| Paint | Write the slicer's paint trees, splitting edge triangles in the code, not the mesh | Splitting the mesh makes T-junctions; the slicer's own encoding splits virtually. |
| Large outputs | Written by the command straight to disk; the result is a report | Slice files are hundreds of MB; they never pass through memory or MCP. |

## Front ends

As in pcbcraft (`ARCHITECTURE.md` there):

- `crates/cli/src/commands/mod.rs` holds `tools()`. A `Tool` has the MCP name (command path joined by `_`), description, JSON schema, `read_only`, and `run`. The test `every_tool_schema_matches_its_argument_struct` keeps schemas and argument structs in step.
- A command returns an `Outcome` (`Product` + notes + exit code). `Outcome::deliver(Frontend)` is the only code that writes a product. `output: "inline"` returns a PNG as an MCP image.
- Every MCP call carries an absolute `cwd`. Relative paths and `slicecraft.yaml` are resolved from it.
- MCP tools carry `readOnlyHint`. The server sends instructions describing the resin and FDM workflows.

## Phases

| Phase | Plan | Status |
|---|---|---|
| 1. Workspace, domain, registry, CLI, MCP | this plan | done 2026-12-19 |
| 2. Resin slicing and slice files for the Saturn 4 Ultra 16K | 002 | done 2026-12-19; hardware check pending |
| 3. Multi-colour projects for the Centauri Carbon 2 | 003 | 3MF, assign, paint, thumbnail done 2026-12-19; headless slicing pending |
| 4. Scripts | 004 | done 2026-12-19 |
| 5. Printer link: upload and start prints | 005 | planned |
| 6. Resin model preparation: islands, supports, hollowing | 006 | planned |

## Status

Implemented on 2026-12-19, with unit tests in every crate. Not yet checked on the printers themselves: a `.goo` and an encrypted `.ctb` made by slicecraft must be printed on a Saturn 4 Ultra 16K, and a project 3MF opened in ElegooSlicer 1.5 with the CC2 selected. Plan 002 and 003 list what to check.
