# slicecraft

`ARCHITECTURE.md` describes the crates, front ends, data flow, and memory rules as they are now. Update it in the same change as any architectural change: a new crate, module, port, front end, or result type, or a new rule about where code goes. Plans for intended work live in `context/plans/`, numbered in order. Format references compiled from other projects live in `context/knowledge-sources/` (not committed).

## Architecture / layering

Dependencies point inward: `cli` → adapters → `application` → `domain`. Put new code in the innermost crate that can hold it.

- `crates/domain` is the pure model and the algorithms: geometry, meshes, scenes, the printer catalog, resin settings and the slicer (cutter, rasteriser), paint codes. No I/O: no filesystem, process, network, or clock.
- `crates/application` holds the use cases and the ports (traits in `ports/`) they call. It depends only on `domain` and takes adapters as `&dyn Trait`. `slicecraft.yaml` parsing is `application/src/config.rs`.
- `crates/formats`, `crates/render`, `crates/orca`, and `crates/library` are adapters: file formats (STL, 3MF, Orca projects, GOO, CHITUBOX projects), pictures (software renderer, PNG), the installed slicer, and online model libraries (HTTP).
- `crates/cli` is the composition root. It parses flags and MCP arguments, wires adapters into use cases, and delivers the result. One function per command serves the CLI, MCP, and scripts.

## Memory and speed

- Never hold a whole resin layer as a bitmap. Layers move as runs through `domain::resin::RunSink`.
- Large outputs (slice files, meshes, projects) are streamed by the command straight to disk; the command returns a report. Only small files (PNG, JSON) travel as `Artifact`s.
- Meshes are `f32` vertices and `u32` indices. Do not widen them to `f64` storage. Only data derived from a mesh for one run (the paint cache) may be `f64`.
- New per-layer work goes inside the pipeline workers (`application::resin::pipeline`), not on the producer or writer thread.

## CLI and MCP arguments

Each command's argument struct in `crates/cli/src/commands/` derives both clap `Args` and serde `Deserialize` with `deny_unknown_fields`. Its MCP schema is in `commands/mod.rs`; `every_tool_schema_matches_its_argument_struct` fails when a field and a schema property disagree, and every property needs a description. `format` options use `args::OutputFormat` (`human` or `json`). A command never changes its input file; it writes to a new `output`, and calls `output::refuse_overwrite` (or `Target::guarded`) with every file it reads.

## Scripts

A new script name goes on the allowlist in `crates/cli/src/script/api.rs` and gets a page (or a section) in `docs/user-guide/scripting-api/`. A new MCP tool needs a row in `docs/user-guide/scripting-api/tools.md` and a `returns` in the registry; a test checks both.

Script functions and types are Rhai plugin modules (`#[export_module]`) and their `///` comments are the documentation `script_reference` serves; parameters must be named and typed. Types tools return derive `schemars::JsonSchema`, and every struct and field needs a `///` comment. `the_reference_documents_everything_from_the_code` fails on a missing one.

## Checks

`make test` and `cargo clippy --workspace --all-targets` must be clean; `cargo fmt --all` before committing.
