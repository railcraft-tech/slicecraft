# Scripting

`slicecraft script run` and the MCP tool `script_run` run a Rhai script in a working directory. Every other tool is a function in it under its MCP name, taking the same arguments as a map without `cwd`. This is pcbcraft's plan 006 applied to slicecraft; the code in `crates/cli/src/script/` follows the same shape.

## Decisions

| Question | Decision |
|---|---|
| Function names | Flat MCP tool names: `resin_slice(#{ input: "a.stl" })` |
| Results | Tools with a `format` return data (`json`) to scripts by default; pictures return an `Artifact` |
| Allowlist | `script/api.rs` `EXPOSED`; `Engine::new_raw()` plus only the listed packages; `Registrar` refuses unlisted names |
| Documentation | One page per entry in `docs/user-guide/scripting-api/`, embedded with `include_str!`; tests check every entry, member, and tool is documented and linked from the index |
| Isolation | One thread per run with a 256 MiB stack, a deadline checked on every operation, 512 MiB of output, file functions and imports confined to the working directory, `eval` off |
| Named scripts | `scripts:` in `slicecraft.yaml`; `script run --name`, `script_list` |

## What a script sees

`tools`, `Artifact` (`name`, `media_type`, `size`, `text`, `bytes`, `save`, `rename`), `artifact()`, `ARGS`, `cwd`, `emit`, `print`, `debug`, `read_text`, `read_blob`, `write_text`, `file_exists`, `list_files`, `ToolError`, and the Rhai packages `CorePackage`, `LogicPackage`, `BasicMathPackage`, `BasicArrayPackage`, `BasicBlobPackage`, `BasicMapPackage`, `MoreStringPackage`.

## Typical scripts

- Batch: slice every STL in a folder with one exposure and report print times.
- Exposure test: `resin_edit` one slice into several files with stepped exposures.
- Check: render a model from four views and emit the pictures in one MCP call.
- FDM: build a project, paint bands every 5 mm in alternating slots, emit the plate picture.

## Reference from the code (2026-12-19)

`script reference` / MCP `script_reference` returns everything a script can use in one response, generated from the code so it cannot drift:

- Helpers and `Artifact` are Rhai plugin modules. Rust's `///` doc comments are compile-time only, but Rhai's `#[export_module]` macro copies them, with parameter names and types, into the engine's metadata (`metadata` feature). That is the docblock mechanism.
- Tool functions are registered with doc comments built from the registry (description, argument table) and typed parameters (`args: Map`, return `Map`/`Array`/`String`/`Artifact`).
- What a tool returns is the JSON schema (`schemars`) of the Rust type it serialises; struct and field `///` comments become descriptions. The same doc comments serve `resin settings`.
- Output: Markdown by default, JSON with `format: json`; `object` narrows to one entry and pulls in the data types it refers to; `builtins` adds Rhai's library (about 800 functions).
- Tests fail on any function, type member, data type, or field without a doc comment.

## Follow-ups

- A `Mesh` type with transforms and boolean-free edits in memory, so scripts can place parts without files in between.
- Image marks on layer pictures (islands, cross-sections) as in pcbcraft's `Image`.
