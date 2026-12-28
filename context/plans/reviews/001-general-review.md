# 001 — General review

Reviewed at commit `7a7a371` (measurements 2026-12-21/22, written up 2026-12-28; the tree was unchanged in between).

Scope: maintainability, best practices, architecture, clean code, performance, and usability for end users and AI agents. Only things worth changing are listed. Things that were looked at and should stay as they are, are at the end.

## Status

Implemented on 2026-12-28, except:

- B5, step 2 (`mesh transform` through the transform-only path): not done. After a rotation the outline's box is not the model's, so `center`, `drop`, and the report need the vertices again. Without the full check a rotation of the test model takes 2.2 s instead of 4.0 s.
- C1: the paint-op rules, stock presets, support choice, warnings, and the tilt-vat rule moved to `application` and `domain` with tests. Part extraction in `mesh convert` and the bed rule in `mesh scale` stay in `cli`.
- D3, the `f64` paint cache: kept; the rule in CLAUDE.md now allows data derived for one run.

Old and new code timed one after another on the same machine: `resin supports` 24.0 s and 1592 MB, now 20.3 s and 1338 MB, the same mesh on every run; `resin islands` 731 MB, now 685 MB; 21 `shell_at` ops 9.7 s, now 5.3 s; `resin slice` unchanged at about 5 s.

## How this was done

- All seven crates were read (about 39.6k lines); test modules of some files were only skimmed.
- `make test`, `cargo clippy --workspace --all-targets`, and `cargo fmt --all -- --check` are clean (229 tests pass, 2 ignored on purpose).
- The release binary was timed on a real model: `dawidek-saturn4-150mm.stl`, 238 MB, 4.77 million triangles, on an 8-core machine.
- The MCP server was driven over stdio (`tools/list`, about 20 `tools/call`s, error cases included).

Each finding says how far it was checked:

- **Reproduced**: seen by running the binary.
- **Read**: confirmed in the code, not run.

The findings that earlier rested on a single read (parts of A6, D3, E2, E13, E14) were checked a second time on 2026-12-28, and run where that was possible.

Effort: **S** up to half a day, **M** one to two days, **L** more.

## Summary

Performance and the layering between crates are in good shape, and the code follows its own rules (no layer bitmaps, streamed outputs, f32 meshes, inward dependencies) almost everywhere. The work worth doing falls into four groups:

1. Six correctness and robustness problems, five of them reproduced (section A).
2. MCP behaviour that costs an agent tokens, failed calls, or a stuck server (section B).
3. Use-case rules that sit in `crates/cli/src/commands/` without tests, and some duplication and dead code (section C).
4. Memory use of the island, cavity, and support checks, and a few small speed-ups (section D).

Section E is a table of small fixes. Section F proposes an order.

Baseline timings, for reference (release build, the 4.77M-triangle model):

| Command | Wall time | Peak memory |
|---|---|---|
| `mesh size` | 0.20 s | 18 MB |
| `mesh scale --height 100` (STL to STL) | 0.37 s | 26 MB |
| `mesh info` | 5.0 s | 322 MB |
| `mesh transform --step rotate=0,0,90` | 4.0 s | 322 MB |
| `mesh convert` to 3MF | 6.7 s | 322 MB |
| `mesh render` (512 px) | 1.8 s | 157 MB |
| `resin slice` (3000 layers at 15120 x 6230) | 4.8 s | 253 MB |
| `resin edit` (183 MB GOO) | 1.0 s | 14 MB |
| `resin islands` | 4.4 s | 766 MB |
| `mesh info --cavities` | 7.5 s | 908 MB |
| `resin supports --preset medium` | 21.1 s | 1563 MB |
| `resin project` (with cavity check) | 5.5 s | 1435 MB |

## A. Correctness and robustness

### A1. A 3MF with a non-finite transform stalls the renderer — Reproduced, S

`transform_attr` (`crates/formats/src/threemf/read.rs:595`) takes whatever `Transform::from_3mf` parses, and `f64` parsing accepts `NaN` and `inf`. Vertices are checked for finiteness before the unit scale, not after, so `3e38` with `unit="meter"` also becomes `inf`.

In `crates/render/src/shade.rs` the band reject (`:165`) and the bounding-box clamps in `fill_triangle` (`:209-228`) are all false or clamped for `NaN`, so every triangle walks its whole band and writes nothing.

Measured: the 4.77M-triangle model as 3MF renders in 0.95 s. The same file with `transform="1 0 0 0 1 0 0 0 1 NaN 0 0"` on its build item was still running after 120 s with 14 min 45 s of CPU time used, and was killed. `mesh info` on such a file prints `bounds X inf..-inf` and `volume NaN`. Plate pictures are rendered on every project write, so `fdm_project` and the other writers are affected too, and over MCP the call cannot be stopped (B1).

Change:

- Reject non-finite values in `transform_attr`.
- Check vertices after the unit scale (`add_run` and the quick-xml vertex path).
- In `fill_triangle`, return unless `area.abs() >= 1e-12` (written so that `NaN` fails it).

### A2. Resin supports differ from run to run on the same input — Reproduced, S

Four runs of `resin supports --preset medium` on the same file gave 4475, 4500, 4479, and 4480 support points, with different trunk, join, and detour counts each time.

`support_points` in `crates/domain/src/resin/supports.rs` keeps the overhanging triangles in a `HashMap<u32, f64>` (`:343`) and the outline edges in a `HashMap<(u32, u32), (u32, u8)>` (`:370`). Both are iterated (`:380`, `:419`) while numbers are drawn from the fixed-seed generator, so the random hasher decides which triangle gets which number, and the stable sort by Z keeps that order for points at one height.

The fixed seed shows the result was meant to repeat. As it is, an agent comparing two settings cannot tell their effect from noise, and the test asserting `islands_after == 0` (`application/src/resin/supports.rs:290`) can fail by chance.

Change: keep `overhang` as a `Vec<(u32, f64)>` in triangle order with a per-triangle lookup, and find boundary edges by sorting an edge vector, as `mesh/stats.rs:66-104` already does. Add a test that two runs give identical meshes.

### A3. `ResinSettings::check` lets through values that give a wrong file — Reproduced, S

`check` (`crates/domain/src/resin/settings.rs:158-203`) covers layer height, the exposures, anti-aliasing, and the lift and first retract speeds. Seen by running `resin slice` on a 20 mm cube:

- `--set transition_layers=4294967295` exits 0 and writes a GOO whose print time is `0h 00m 00s` (`plan.rs:75` computes `transition_layers + 1`, which wraps).
- `--set wait_before_cure=-5` exits 0 and reports 5 minutes where the same print takes 45.
- `--set retract_height2=3 --set retract_speed2=0` is accepted; the lift's second stage is checked for this (`:183`), the retract's is not.

Change: one table in `check()`: every time, height, density, and price finite and at least 0; each stage's speed above 0 when its height is; `bottom_layers` and `transition_layers` capped (1000 is far above any real use).

### A4. `fdm.filaments` slot numbers in `slicecraft.yaml` are required but ignored — Reproduced, S

With this file:

```yaml
fdm:
  filaments:
    - {slot: 3, material: PETG, color: "#FF0000", presset: x}
    - {slot: 1, material: PLA, color: "#00FF00"}
```

`fdm project` reports `slot 1: PETG #FF0000` and `slot 2: PLA #00FF00`: the list position decides (`application/src/fdm/settings.rs:200`), `slot` is not read there, and the misspelt `presset` is dropped without a message. `slot_color` (`application/src/fdm/mod.rs:277`) does use `f.slot`, so pictures and the project can disagree.

Change, in `parse_config` (`application/src/config.rs`):

- Require slots to be unique and 1..n, or sort by slot and refuse gaps. Name the entry in the error (`slicecraft.yaml fdm.filaments[1]: ...`).
- Add `deny_unknown_fields` to `Filament`, as every other config struct has.
- While there, check `resin.printer`, `fdm.printer`, and the `resin.settings` keys against the catalog just built. Today a typo in `resin.printer` shows up later as `unknown printer 'x'` with no hint that it came from the file.

### A5. A failed slice destroys the previous output and leaves a truncated `.goo` — Read, S

`GooWriter::create` (`crates/formats/src/resin/goo.rs:46-53`) opens the final path with `File::create`. `resin::slice` and `rewrite` create the writer before the pipeline runs, and nothing removes the file on error. Meshes, projects, CHITUBOX files, and profiles all go through `temp_beside` and a rename.

A full disk (these files are hundreds of MB), a worker error, or a cancelled call leaves a file with a valid header and zero totals where a good file of that name used to be.

Change: write to `mesh_file::temp_beside(path)`, rename in `finish`, and remove the temporary file in `Drop` when `finish` was not reached.

### A6. A 1 KB 3MF can abort the process — Reproduced, S

Two ways, both in `crates/formats/src/threemf/read.rs`. An allocation failure aborts the process; unlike a panic it is not caught, so over MCP it ends the server.

**Declared sizes.** `read.rs:205` does `Vec::with_capacity(entry.size() as usize)` and then `read_to_end` with no limit. `entry.size()` is the zip's declared uncompressed size. A small file declaring a huge attachment asks for that much memory at once, and a highly compressed entry inflates without bound. Measured: a 1093-byte 3MF whose one attachment declares 1 TiB aborts `mesh info` with `memory allocation of 1099511627776 bytes failed` (exit 134), with no memory limit set. A 600 KB file with an attachment of zeros takes 608 MB. The light read used by `mesh_size` runs the same line for the two config entries. This is the one place where the claim in ARCHITECTURE.md ("readers check every size and offset they read against the file's length before allocating") does not hold, and `library_fetch` brings in exactly such untrusted files.

**Component fan-out.** `collect` (`read.rs:258-315`) caps component depth at 16 but not the number of parts, so nested components multiply. Measured: 5 levels of 10 components (1036 bytes) become 400 000 triangles; 12 levels (1112 bytes, 10^12 parts) used 3.4 GB in 15 s and aborted under a 4 GB limit set for the test.

Change: clamp the capacity hint (for example to 16 MiB), read attachments through `take(LIMIT + 1)` and refuse above the limit (1 GiB per entry is generous), and refuse in `collect` past a part count (100 000). Mesh entries need no cap: their memory is proportional to real triangles.

## B. Usability for AI agents (MCP)

### B1. A long call cannot be cancelled and reports no progress — Read, M

- `call_tool` (`crates/cli/src/commands/mcp.rs:74-125`) never looks at `context.ct`, the token rmcp cancels on `notifications/cancelled`. The `spawn_blocking` closure always runs to the end.
- The progress sink built at `mcp.rs:89-111` has one consumer, `script_run` (`commands/mod.rs:749`). `resin_slice` and `resin_edit` report progress only to a terminal (`resin.rs:27-42`); `fdm_slice` (up to 600 s), `resin_supports`, and `resin_project` report nothing.
- A script's `timeout` is checked between Rhai operations (`script/engine.rs:74-79`), so it does not bound a tool call made from the script.

A client that gives up after its own timeout leaves the server using every core, and an agent that retries starts a second run beside the first. With A1 this is how a server gets stuck until it is killed.

Change:

- Give `Files` a cancel flag (`Arc<AtomicBool>`). In `call_tool`, set it when `context.ct` is cancelled.
- Check it where work already reports progress: the pipeline's writer loop (`application::resin::pipeline`), `layers::Frame` batches, the slicer wait loop (`crates/orca/src/lib.rs:418`), and Rhai's `on_progress`.
- Feed `files.progress()` from the resin progress closure (it already fires every 25 layers), and send a line before and after the slicer run and the support and cavity stages.
- Inside a script, cap a tool's own timeout at the script's remaining time.

### B2. `format: "json"` is indented and has note lines after it — Reproduced, S

`Outcome::report` prints with `serde_json::to_string_pretty` (`commands/output.rs:250`), one array element per line. `mesh_info` on the test model is 9715 characters indented and 4964 compact; `fdm_info` on a one-object project is 2770 and 1777. Over MCP that is paid in tokens on every call.

`tool_text` (`mcp.rs:154-166`) joins the data and the notes into one text block, so every tool that writes a file returns `{...}\nWrote /path/out.goo\n`, which does not parse as JSON.

Change: for `Frontend::Mcp`, print the value compact and return the notes as a second text content block. The CLI keeps the indented form.

A larger step, worth doing only if a client needs it: return `structuredContent` for `Returns::Data` tools. The schemas already exist for scripts, but adding `outputSchema` to every tool would grow `tools/list` well beyond its current 64.6k characters, so `structuredContent` without `outputSchema` is the better trade.

### B3. `script_reference` without `object` returns 88k characters — Reproduced, S

`script reference` prints 87 768 characters (154 358 as JSON); one entry (`fdm_paint`) is about 4.5k. The server instructions tell the agent to call it before writing a script, and the schema says "Omit it for everything". Most of the text repeats argument tables the agent already has from `tools/list`. `script_run`'s description points to `script_api` while the instructions point to `script_reference`.

Change: with no `object`, return an index (tool names with signature and return type, helper signatures, type names) and say how to get one entry; keep the full text behind an explicit `all: true`. Point `INSTRUCTIONS` and `script_run`'s description at the same entry point.

### B4. `mesh_transform`, `mesh_convert`, and `fdm_paint` refuse `format` — Reproduced, S

All three are registered `Returns::Data` and build a JSON value, but their argument structs have no `format` field, and `deny_unknown_fields` turns `format: "json"` into `unknown field 'format'`. Every other data-returning tool takes it.

Change: add `format` to `TransformArgs`, `ConvertArgs`, and `PaintArgs` and their schemas, and return through `Outcome::report`.

### B5. `mesh_transform` and `mesh_convert` compute and print a full `mesh_info` report — Reproduced, S to M

Both call `mesh::report` on the result (`commands/mesh.rs:265`, `:626`): welded world mesh, topology, shells, and overhangs. On the test model a rotation takes 4.0 s, while `mesh scale` on the same file takes 0.37 s because it streams the STL through the transform. The agent also gets the model's 19 shells and its overhang list after every rotation, which it did not ask for.

Change:

1. Return a short report for both commands (objects, size, bounds, triangle count: what `SizeReport` holds) and leave the full check to `mesh_info`. This changes what scripts get from the two tools, so it needs a line in `tools.md`.
2. Optional: route `mesh transform` through `Files::for_transforms`/`write_transformed`, as `mesh scale` does. Every step is an affine transform, and `center` and `drop` only need the outline's bounds. Check first that `stl::transform_copy` keeps winding right under `mirror`.

### B6. Tool annotations are the same for every tool — Read, S

`mcp.rs:62-67` sets `destructive(false)` and `open_world(false)` on all 35 tools. The four `library_*` tools call external services, `fdm_thumbnail` edits the G-code it is given, and every writer replaces an existing `output` (the note says `Replaced <path>`). Clients use these hints to decide what to ask the user about.

Change: add `open_world` to `Tool` (true for the library tools) and set `destructive` to `!tool.read_only`.

### B7. Enum-like arguments are plain strings — Reproduced for the CLI, M

About twenty arguments with a fixed set of values are `Option<String>` parsed by a hand-written `match`: `pivot`, `frame`, `parts`, `view`, `show` in `mesh.rs`; `file_format`, `supports`, `preset` in `resin.rs`; `supports`, `frame`, `facing`, `compression`, and `PaintOp`'s `supports`, `seam`, `facing`, `view`, `depth` in `fdm.rs`. Only `format` is a real enum (`args.rs:7-15`).

Two effects:

- `every_tool_schema_matches_its_argument_struct` checks that each schema `enum` value deserializes, which is always true for a `String`. A value added in the code but not in the schema, or the reverse, passes.
- `fdm paint --help` shows `--facing <FACING>  up, down, side, or any` with no possible values, and clap accepts anything.

Change: small enums deriving `ValueEnum` and `Deserialize`, following `OutputFormat`, or the derive on the domain types that already have a `parse` (`View`, `Pivot`, `Facing`, `Frame`). It removes about fifteen `match` blocks and makes the existing test mean something.

### B8. The installed slicer is looked up once per server lifetime — Read, S

`slicer()` (`commands/fdm.rs:370-376`) caches `OrcaSlicer::find()` in a `OnceLock`, and the preset index is built only in `find()`. A filament preset the user creates in ElegooSlicer while the MCP server runs is "not found" until the server restarts, and a slicer installed later is never seen.

Change: drop the `OnceLock`, or run `find()` again when a preset lookup misses. A scan reads the preset bundle files once; it is cheap next to a slice.

### B9. The paint-op schema is sent twice and is looser than the code — Read, S

`paint_op_schema()` is embedded in both `fdm_paint` and `mesh_render` (about 8 KB each of the 64.6k-character `tools/list`). Its `frame` and `fill` objects declare no `required`, while `FrameArgs.origin`, `FrameArgs.mm_per_px`, and `FillArgs.seed` are mandatory (`fdm.rs:274-287`), and the schema test compares top-level fields only, so a new `PaintOp` field missing from the schema is not caught.

Change: in `mesh_render`, describe `paint` items as "an `fdm_paint` op" without repeating the properties; add the nested `required` lists; extend the test's field comparison to `PaintOp`, `FrameArgs`, and `FillArgs`.

## C. Architecture and maintainability

### C1. Use-case rules live in `crates/cli/src/commands/` and are barely tested — Read, L

`fdm.rs` has 2477 lines and 2 tests; `resin.rs` has 1401 and 1. ARCHITECTURE.md says `cli` must not hold domain rules. These do, and none needs anything `cli` owns:

- `fdm.rs`: `support_warnings` (`:641`, thresholds and `enable_support` parsing), `other_paint_counts` (`:609`), `key_scope` (`:338`), the stock filament helpers (`:1023-1071`), `apply_settings` (`:1085-1260`, preset choice and fallbacks), `support_settings` and `set_setting` (`:1500-1567`), and `op_specs` (`:1818-2131`, about 25 rules on which op fields may combine, with their defaults).
- `resin.rs`: "any Saturn 4 Ultra has a tilt vat" by machine name (`:1309-1317`), `center_scene` (`:504`), the island sort, cut at 500, and the 0.03 threshold (`:691-694`, repeated at `:573` and in `application/src/resin/supports.rs:273`).
- `mesh.rs`: part extraction with transform composition in `convert` (`:568-611`), the bed-origin rule and fit warning in `scale`.

The only `FdmSlicer` implementation in the workspace is `OrcaSlicer`, so `apply_settings` can be tested only with a slicer installed, and is not. A wrong fallback preset or an accepted invalid op combination reaches users unseen.

Change, in order of value (each step is a move plus tests, no behaviour change):

1. Move `PaintOp`, `FrameArgs`, `FillArgs`, and `op_specs` to `application::fdm::paint`, taking a decoded image; `cli` keeps reading the PNG. Test the rule matrix there.
2. Move the stock-preset branch of `apply_settings`, the filament-name helpers, `support_settings`, and `set_setting` to `application::fdm::settings`, taking `&dyn FdmSlicer`. Test with a fake port.
3. Move `support_warnings` and the paint counts beside `check::warnings` and `paint_summary`.
4. Move the tilt-vat name rule into `Catalog::by_machine_name` or `rewrite`.

### C2. No test runs the commands end to end — Read, M

The schema test and the script tests cover argument parsing and a few flows; most commands are never run by a test. One cheap test would cover all three front ends: for each tool in `tools()`, one minimal valid call on a generated cube in a temporary directory, asserting exit code 0 and, for `Returns::Data`, that the JSON has the declared shape. Tools that need the installed slicer or the network are skipped by name. About 100 lines in `commands/mod.rs`, in the style of `project_printers_reach_the_commands`.

### C3. Dead code, a dead dependency, and a dead port — Read, S

- `thiserror` is a dependency of `crates/domain` and no `.rs` file uses it.
- The `MeshFiles` port (`application/src/ports/files.rs`) and its implementation `MeshFileStore` (`formats/src/mesh_file.rs:190-204`) are called nowhere.
- `SupportStats.stranded` and `stranded_at` (`domain/src/resin/supports.rs:300`, `:310`) are never written; `cli` prints them (`resin.rs:654`) and the JSON schema advertises them.
- `resin::Tee` (`domain/src/resin/mod.rs:92`) and `fdm::check::object_slots` (`application/src/fdm/check.rs:55`) are unused; `fdm::part_colors` and `colored_mesh` (`application/src/fdm/mod.rs:437`, `:461`) are used only by one test.

Change: delete them, or mark the test-only ones `#[cfg(test)]`, and update ARCHITECTURE.md, which lists `MeshFiles` and `colored_mesh`.

### C4. Union-find and mesh topology are written several times — Read, M

Eight copies of the same `find`: `domain/src/fdm/surface.rs:17` and `:261`, `mesh/stats.rs:109`, `resin/project.rs:104`, `resin/islands.rs:69`, and in `application` `resin/islands.rs:63`, `resin/cavities.rs:82`, `resin/project.rs:90`. Two identical `overlaps` in `application/src/fdm/mod.rs:131` and `fdm/check.rs:162`. Resin code imports general mesh topology (shells, edge neighbours, minima) from `fdm::surface`.

Change: one small disjoint-set type in `domain`; move `shells`, `edge_neighbours`, `normal`, and `minima` to a `mesh::topology` module and re-export them from `fdm::surface`; one `overlaps`.

### C5. "Waits or light-off delay" is decided in two adapters, and the time estimate disagrees — Read, S

`uses_waits` in `formats/src/resin/goo.rs:28-39` and the `printwaitmode` rule in `formats/src/chitubox/profile.rs:176-193` restate the same rule. `domain/src/resin/plan.rs:101-104` adds waits and light-off delays together. With both set on a printer without a tilt vat, the file tells the printer to ignore the light-off delay while the reported print time includes it.

Change: one `ResinSettings::uses_waits()` in `domain`, used by `duration`, the GOO writer, and the CHITUBOX profile.

### C6. The slicer leaves `00000.log` in the working directory, and two are committed — Reproduced, S

`crates/cli/00000.log` and `crates/orca/00000.log` are tracked and hold ElegooSlicer output. `OrcaSlicer::run` (`crates/orca/src/lib.rs:409-416`) starts the slicer without `.current_dir(dir)`, so the slicer writes its log wherever slicecraft was started: running `fdm project` in an empty directory leaves a `00000.log` there.

Change: delete the two files, add `.current_dir(dir)` (the scratch directory) to the `Command`, and add `*.log` to `.gitignore`.

### C7. `serde_yaml` is deprecated — Read, S

`Cargo.lock` pins `serde_yaml 0.9.34+deprecated`; its author archived it. It has one use, `application/src/config.rs`. Swap it for a maintained fork with the same API (`serde_yaml_ng` or `serde_norway`) when next touching the config code.

## D. Performance

Speed needs no work: see the table at the top. Two things are worth doing, the rest only if they show up in a profile.

### D1. Island, cavity, and support checks hold several copies of the model — Read, peak memory measured, S to M

The test model's mesh is about 86 MB. Peak memory was 766 MB for `resin islands`, 908 MB for the cavity check, and 1563 MB for `resin supports`.

- `Frame::new` (`application/src/resin/layers.rs:45-49`) clones the whole mesh only to shift X and Y by a constant.
- In `add_supports` the pre-lift world mesh stays alive to the end of the function through shadowing (`application/src/resin/supports.rs:120`, `:133`), and `check` clones the model again to append the supports (`:200-204`), up to three times.

Change:

1. Drop the first `model` once it is no longer used (one line).
2. Make `Frame` borrow the mesh and add the constant pixel offset to the cut edges after `cut_triangles`. The same constant is added to identical values, so the bit-identical shared endpoints the cutter guarantees are kept.
3. Optional: let `Frame`/`islands` take a slice of meshes so `check` need not build the combined mesh.

### D2. Opening a GOO reads 64 KiB per layer for a 70-byte record — Read, S

`goo.rs:214` wraps the file in a 64 KiB `BufReader`; the layer-table loop (`:298-318`) reads one definition and seeks to the next, and `BufReader::seek` discards the buffer each time. A 4400-layer file means about 290 MB read on every `resin_info`, `resin_layer`, `resin_preview`, and `resin_edit`. From the page cache it does not show (`resin info` took 0.04 s here); from an SD card or a network share it is most of the file.

Change: scan the table on the raw `File` (or with `read_exact_at`) and wrap it in the `BufReader` afterwards.

### D3. Only when they get in the way — Reproduced for the second, Read for the rest

- The slice worker makes a new edge vector and `Rasterizer` for every layer (`application/src/resin/slice.rs:90`, `:94`), against the note in `raster.rs:34-35`. `pipeline::run` has no per-worker state to hold them; an `init: Fn() -> S` parameter would fix it. Expected gain: a few percent.
- `Work::nearest` in `application/src/fdm/paint.rs:643-655` scans every triangle once per op with a fill seed or shell point, although the part's grid exists (`:307`). Measured on the 4.77M-triangle model: 21 `shell_at` ops take 7.6 s where 21 `shell` ops, which skip the search, take 2.8 s, so about 0.23 s per lookup. A script with a hundred fills on such a figure spends over 20 s there. Fix: visit grid cells in order of their box's distance and stop when it exceeds the best found (about 25 lines).
- The paint cache keeps `f64` copies of vertices and normals (`fdm/paint.rs:381-383`), against the rule in CLAUDE.md. For the 4.77M-triangle model that is about 57 MB of vertices and 114 MB of normals, twice what `f32` needs; at usual FDM sizes it is tens of MB. Either store `[f32; 3]` or word the rule to allow derived, cached data.

## E. Small fixes

| # | What | Where | Checked | Change |
|---|---|---|---|---|
| E1 | Downloads have no size limit and no overall deadline; only connect and per-read timeouts | `library/src/http.rs:27-33`, `:207-210` | Read | Copy through `take(limit + 1)` (relative to the listed file size, or a few GiB) and set a whole-request timeout |
| E2 | Control characters are not dropped from all reply text, though ARCHITECTURE.md says so: `excerpt` of HTTP error bodies, GraphQL error messages, Printables refusal messages, tags of MakerWorld, PrintStash, and Cults3D, Meshy's task type and format names. A server's escape sequences reach the terminal | `library/src/http.rs:198`, `:276-282`, `makerworld.rs:128`, `printstash.rs:137`, `cults3d.rs:157`, `printables.rs:278-282`, `meshy.rs:33`, `:86` | Reproduced for `excerpt` and tags (local server), Read for the rest | One `clean()` in `lib.rs`, used by all of them |
| E3 | A truncated binary STL whose header starts with `solid` is read as ASCII and fails with "stream did not contain valid UTF-8" | `formats/src/stl.rs:24-40` | Read | When the size does not match and the first bytes are not text, say how many triangles the header names and how many bytes the file holds |
| E4 | A slicer timeout reports no log, and one non-UTF-8 byte empties the log | `orca/src/lib.rs:422-429` | Read | Read with `from_utf8_lossy` and append the tail to the timeout error |
| E5 | `mesh_render`'s overwrite guard covers the model, not the label pictures its `paint` ops read | `commands/mesh.rs:741-755` | Read | Add the ops' `image` paths to `inputs` |
| E6 | A panic inside a script run is reported as "the run crashed" without its message | `script/mod.rs:56-58` | Read | Downcast the payload to `&str` or `String` |
| E7 | `threads`, `pixel`, `layer_height`, and `cavity_resolution` have no bounds; `threads: 100000` is accepted and spawns that many workers | `commands/args.rs:54-58`, `resin.rs:561`, `:686`, `mesh.rs:240` | Reproduced for `threads`, Read for the rest | Clamp `threads` to a small multiple of the cores; have `Frame::new` refuse a grid above a cap |
| E8 | `mesh_scale` recognises the supports object by its name, the supports module by the `slicecraft_supports` mark | `application/src/mesh/scale.rs:284` | Read | Carry a `supports` flag on `ObjectOutline`, set from the mark |
| E9 | `--together` and `--arrange` on `mesh scale` and `--support-on-plate-only` on `fdm settings` need a value (`true`/`false`) where other switches are flags | `commands/mesh.rs:107`, `:113`, `fdm.rs:122` | Reproduced | Make the default-false ones plain flags |
| E10 | `mesh info` says "not closed: 0 open, 0 non-manifold, 0 flipped edges, 2 degenerate triangles" for a mesh whose edges are all closed | `application/src/mesh/mod.rs:331-337` | Reproduced | Say "closed, N shell(s); 2 degenerate triangles" |
| E11 | Neither `INSTRUCTIONS` nor `SKILL.md` names `mesh_transform`; the skill says "Orient with `rotate=X,Y,Z` steps" without the tool | `commands/mcp.rs:21-27`, `dist/.skills/slicecraft/SKILL.md` | Read | Name the tool in both |
| E12 | `resin_project` prints each cavity finding twice, once under the model and once as a warning | `commands/resin.rs` | Reproduced | Keep the warning, shorten the model line to a count |
| E13 | `resin edit`'s help says "or in another format"; GOO is the only one. Two docs pages say "the other format" | `cli/src/main.rs:117`, `docs/MCP.md:27`, `docs/user-guide/scripting-api/tools.md:37` | Read | Fix the three lines |
| E14 | The "add supports first" block is copied between `resin::slice` and `resin::project`; the only difference is that `project` also centres a scene without supports. The `1.5 / 150% / X,Y,Z` scale parse appears twice, with different error texts | `resin.rs:425-453` and `:979-1010`; `mesh.rs:189-200` and `:367-378` | Read | One function each |

## F. Suggested order

1. A6 and A1 first: one damaged or hostile 3MF ends the MCP server (A6) or keeps it busy with no way to stop it (A1 with B1). Then A2 to A5; each is small.
2. B2, B4, B6, and C6: an hour or two each, and every agent session benefits.
3. B1 (cancellation and progress), then B3 and B5.
4. C1 step by step, with C2 first so the moves are covered, and B7 and B9 in the same pass since they touch the same structs.
5. D1, then the rest of C and E as the files are touched.

## Looked at and found fine

These were checked and should stay as they are.

- **Hand-written MCP schemas.** Deriving them all with schemars was considered and is not recommended. The CLI help and the MCP description are deliberately different texts for most fields, schemars emits `["string", "null"]` and `$ref`s that some clients handle badly, and the existing test catches field and required-ness drift. B7 and B9 close the gaps that remain.
- **Error types.** `String` in `domain` and `anyhow` above it is consistent, and no caller branches on an internal error message. Typed errors would add code without a user.
- **Own zip writer beside the `zip` crate.** `zip` only reads and `zip_out` only writes; pre-deflated parallel pieces and raw entry copies need the latter. `orca` uses `zip` to read one settings entry from the slicer's own export, which does not break its rule.
- **Byte layouts.** GOO and CHITUBOX writers and readers are two straight field lists covered by round-trip and byte-by-byte tests. A shared table would not pay for itself.
- **Layering.** No adapter depends on another; `domain` has no I/O; `application` reads no files or environment (credentials and config arrive as text and closures).
- **The resin pipeline.** Ordering, bounded tickets, shutdown on error, and worker panics all hold. No layer bitmap exists anywhere.
- **Credentials.** Sent only in `Authorization`, only to the API's origin, dropped on redirects, never written to disk; cache files are owner-only.
- **Readers other than 3MF attachments.** GOO, CHITUBOX, and STL check counts and sizes against the file length before allocating.
- **The script sandbox.** Fresh raw engine, `eval` disabled, imports and file helpers confined with symbolic links checked, allowlist enforced.
- **The overwrite guard.** Catches `..`, symbolic links, and hard links, and is called by every writing command (E5 is the one gap).
- **Error messages.** They usually say what to do next: known printers, known setting keys, the closest preset names, the range a layer index must be in.
- **Docs.** `docs/MCP.md` lists all 35 tools; `tools.md` and the script reference are checked by tests.
- **Dependencies** other than `serde_yaml` and `thiserror`: no upgrade buys anything concrete today.
