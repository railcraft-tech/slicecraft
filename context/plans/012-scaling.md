# Scaling and sizes: STL files and objects in slicer projects (done: steps 1–5 and 7; 6 not needed)

Two tools:

- `mesh_size` reports the current dimensions of a model, its objects, and their parts. It can also say whether the model fits a printer and the largest uniform scale that does.
- `mesh_scale` makes a model, an object, or a part larger or smaller. By default it keeps proportions. The size can be given as a factor, a target dimension in mm, the longest side, or a box (or the printer's bed) to fit into.

Both must feel instant on the models we actually print. The reference is the figure in `3d-models`: 4 767 498 triangles, a 238 MB binary STL (`resin/figurka-dawidek/dawidek-saturn4-150mm.stl`) and a 46 MB project 3MF (`fdm/figurka-dawidek/dawidek-4color.3mf`, 385 MB of model XML).

## Today

`mesh_transform` already scales (`step: ["scale=2"]`, `scale=50%`, `scale=1,1,2`), but:

- it takes a factor only, so the agent has to work out `150 / 142.437` itself;
- it scales the whole build as one group, never one object or part of a project;
- it reads the whole mesh (welding the STL), writes the whole file, and builds the full `mesh_info` report (topology, shells, overhangs) for its answer.

Measured with the release build, 8 cores, files in the page cache:

| Command on the figure | STL | 3MF |
|---|---|---|
| `mesh info` (the only way to get dimensions) | 7.6 s | 6.9 s |
| `mesh transform --step scale=50%` | 4.1 s | 4.8 s |

Most of that time goes on work that sizes do not need. Bounds need only the vertices. Scaling a project object needs only its transform: Orca, BambuStudio, and ElegooSlicer store an object's scale in its build item transform, and that is also how they show "Scale 150%".

## Decisions

| Question | Decision |
|---|---|
| Where the scale goes | Into transforms, never into vertices. An object scales through `Object.transform` (the build item), so the slicer shows its scale. A part scales through `Part.transform` (the component and the `matrix` in `model_settings.config`). Meshes and paint stay the same `Arc`s, paint stays aligned, and `PaintCache` stays valid because it is keyed by mesh and transform. STL output bakes the scale in, as it does today through `world_mesh` |
| Frame | Every scale is a plate-space transform `S` about a plate-space pivot. Object: `transform' = transform · S`. Part: `part' = part · object · S · object⁻¹`. The new plate bounds are then exactly `S(old bounds)`, even when an object is rotated, so nothing has to be measured again |
| Proportions | One factor on all three axes. Only `scale: "X,Y,Z"` scales the axes differently. Every other way of giving the size computes one factor |
| Pivot | `bottom` (default for whole models and objects): the XY centre of the bounds at the lowest Z. A model or object on the bed stays on the bed, where it was. `center` (default for parts): the centre of the bounds, so a logo on a base grows evenly around itself |
| What counts for the size | Printed parts, as `ObjectInfo` measures them; every part when none is printed. Modifiers, blockers, and negative parts scale with their object |
| Part scaling and the bed | When an object was on the bed (lowest Z within 0.01 mm of 0) and scaling one of its parts moves its lowest point, the object is dropped back onto the bed, with a note |
| Several targets | Each target is scaled alone, about its own pivot. `together: true` scales the listed targets as one group. No target means the whole model as one group, as `mesh_transform` does |
| Supports from `resin_supports` | Scaling a model that has a `Supports` object as a whole is refused: tips, branches, and the pad would scale too. The error says to scale the model's objects (`target`) and then run `resin_supports` again. Scaling only the model's objects is allowed, with a warning that the supports no longer fit |
| Slice files (`.goo`, `.ctb`) | Not scaled: they are pictures of layers. Scale the mesh or project, then slice again. `mesh_scale` refuses them with that sentence |

## Tools

### `mesh_size` (read-only)

```
slicecraft mesh size MODEL [--printer ID] [--format json]
```

| Argument | Meaning |
|---|---|
| `input` | STL or 3MF; in scripts also `mem:NAME` |
| `printer` | Check the fit against this printer (`printers_list`). Default: a project with slicer settings is checked against `fdm.printer` from `slicecraft.yaml` (Centauri Carbon 2), anything else against `resin.printer` (Saturn 4 Ultra 16K). The report names the printer it used |
| `format` | `human` or `json` |

Human output:

```
dawidek-saturn4-150mm.stl: 142.44 x 107.29 x 150.00 mm (W x D x H)
  X -71.22..71.22  Y -53.64..53.64  Z 0.00..150.00
  Saturn 4 Ultra 16K (211.68 x 118.37 x 220.00 mm): fits; at most 110 % (Y is the limit)
```

For a project, each object is listed with its index, name, size, bounds, and the scale its transform holds ("scale 150 %" when it is not 100 %). An object with more than one part, or with parts that are not printed, also gets one line per part: index, name, type, size.

Result type `SizeReport` in `application::mesh`, with `schemars::JsonSchema` and `///` on every field. It holds the whole model (`size`, `bounds`), `objects` (`ObjectSize`: index, name, size, bounds, `scale` per axis, `parts` with index, name, kind, size, bounds, triangles), and `fit` (printer id and name, volume, `fits`, `max_scale`, the limiting axis).

### `mesh_scale`

```
slicecraft mesh scale MODEL -o OUT (--scale F | --width MM | --depth MM | --height MM | --longest MM | --fit X,Y,Z|bed)
    [--target OBJECT[/PART]]... [--together] [--pivot bottom|center] [--arrange] [--printer ID] [--format json]
```

| Argument | Meaning |
|---|---|
| `input`, `output` | As every writing command: the output must differ from every input (`Files::guard`). `.stl` or `.3mf` |
| `scale` | `1.5`, `150%`, or `1,1,2` (the only way to change proportions) |
| `width` / `depth` / `height` | Target size along X / Y / Z in mm. The other axes follow |
| `longest` | The longest side becomes this many mm |
| `fit` | `X,Y,Z` in mm, or `bed` (the printer's volume). The largest uniform scale that fits, up or down |
| `target` | `OBJECT` or `OBJECT/PART`, by index or name as `fdm_info` and `mesh_size` list them (`application::fdm::edit::target`). Repeatable |
| `together` | Scale the targets as one group |
| `pivot` | `bottom` or `center`, overriding the defaults above |
| `arrange` | Projects: arrange the objects on the bed afterwards (`application::fdm::arrange`) |
| `printer` | For `fit: bed` and the fit check, as in `mesh_size` |

Exactly one of `scale`, `width`, `depth`, `height`, `longest`, `fit` must be given, or the command refuses and names the six.

Refused with a clear message: a factor that is not above 0, a target size along an axis where the target is flat (the message names the axis and its size), an unknown target (the error lists the objects or parts, as `edit::target` does), a whole-model scale with resin supports, and slice files.

Result type `ScaleReport`: per target, a label, the factors, and the bounds before and after; then a `SizeReport` of the result and `warnings`. For projects the warnings come from `check::warnings` (off the bed, too tall, overlapping, floating, in the purge area or tower), after `check::fit_prime_tower`. For any file they include the printer fit. Human output:

```
Dawidek: 142.44 x 107.29 x 150.00 -> 94.96 x 71.53 x 100.00 mm (66.67 %)
Wrote dawidek-100mm.3mf
```

`mesh_transform` stays as it is: steps in order, for rotation, mirroring, and moving. Its description points to `mesh_scale` for sizes in mm and for single objects.

## Layering

| Crate | What goes there |
|---|---|
| `domain::geometry` | `Transform::axis_scales()` (the length of each row of the linear part: the scale a slicer shows), `Transform::scale_about(point, factors)`, `Transform::is_axis_aligned()` (each row has one non-zero entry), `Bounds::transformed(&Transform)` (the box of the eight corners: exact when the transform is axis-aligned) |
| `domain::resize` (new) | `Resize` (`Factors([f64; 3])`, `Axis { axis, mm }`, `Longest(mm)`, `Fit([f64; 3])`) with `factors(size) -> Result<Vec3, String>`. `Pivot` (`Bottom`, `Center`) with `point(&Bounds)`. Pure arithmetic and its errors |
| `domain::scene` | `Outline`: objects (name, transform) with parts (name, kind, transform, plate bounds, triangle count) and nothing else. `Scene::outline()` builds one from meshes in memory, with parts measured in parallel. `Outline::apply(&Change)` updates transforms and bounds, using `S(old bounds)` from the Frame decision |
| `application::mesh` | `size(&Outline, Option<&Printer>) -> SizeReport`. `plan_scale(&Outline, &ScaleRequest) -> Result<ScalePlan>`, where the plan is a list of `Change { target, s: Transform }` plus the before and after bounds and the bed drops for part scales. `ScalePlan::apply(&mut Scene)`. Both work on `Outline`, so the slow and fast paths below share one implementation of targets, pivots, factors, drops, and messages |
| `application::fdm::check` | `warnings`, `blocking`, and `fit_prime_tower` take each object's bounds and slots (`&[Placed]`) instead of walking meshes. `Scene` callers build that list with `Object::bounds`, as they do now. `fdm::arrange` returns per-object moves computed from bounds in the same way, so it can run on an `Outline` |
| `formats::outline` (new) | Bounds without building meshes: STL (binary and ASCII) and 3MF (see Speed) |
| `formats::stl` | `transform_copy`: binary STL to binary STL through `S`, streamed |
| `formats::orca` | `retransform`: a project 3MF written again with new transforms, copying every mesh entry compressed as it is |
| `formats::zip_out` | Raw entries: compressed bytes, CRC, sizes, and method taken from another zip |
| `cli::commands::mesh` | `size` and `scale`, their argument structs (clap `Args` and serde `Deserialize`, `deny_unknown_fields`), and their schemas in `commands/mod.rs` |
| `cli::commands::files` | `Files::outline(cwd, path)`: from a memory project or a cached disk project when the run holds one, otherwise from `formats::outline`. `Files::rescale(...)` chooses how to write (below). Commands still read and write only through `Files` |

## Speed

### Sizes without meshes (`formats::outline`)

- **Binary STL.** Read in 4 MB chunks of whole 50-byte records. Workers from `formats::parallel` take the min and max of the corners. No welding, no `Mesh`, no per-vertex `f64` storage. Memory is a few chunks. Expected: about 0.15 s for the 238 MB figure in the page cache, against 7.6 s today. `forbid(unsafe_code)` rules out `mmap`, and plain reads are fast enough.
- **ASCII STL.** One streaming pass over `vertex` lines, no welding. ASCII files are small in practice.
- **3MF.** The skeleton is parsed as `threemf::read` parses it (root model, components, build, `model_settings.config` for names and part types). Mesh entries go through the `Splitter` as today, but only `<vertices>` runs go to the workers (`parse_chunk` already makes `[f32; 3]` vertices). `<triangles>` runs are skipped with `memmem`, and their `<triangle` tags are counted for the report. Paint is never decoded. Bounds are then taken in parallel under each transform that uses the mesh, so they are exact for rotated objects too. The vertices of one entry are dropped once its bounds are known. Inflating is the floor (zlib-rs, one thread per entry, entries in parallel). Expected: under 1 s for the figure's 385 MB of XML, against 6.9 s today, and tens of milliseconds for ordinary models.
- **Memory projects** (`mem:` and the run's disk cache): `Scene::outline()`, a few milliseconds.

### Writing the scale

`Files::rescale` takes the first of these that applies:

| Input → output | Path | What it does | Expected on the figure |
|---|---|---|---|
| Either is `mem:`, or the run holds the input | Scene | Apply the plan to the `Scene`. Memory to memory costs nothing; a file is written by the usual writer | ms, or a normal write |
| `.stl` → `.stl` | `stl::transform_copy` | Bounds pass (above), then a second streamed pass: an ordered parallel pool turns record chunks through `S` (corners in `f64`, back to `f32`; the normal recomputed from the corners; corners 2 and 3 swapped when `S` mirrors). Written to a temporary file beside the output and renamed. Every triangle is kept as the file has it (no welding, so no degenerate triangle is dropped) | about 0.5 s (4.1 s today) |
| Project `.3mf` with meshes in `3D/Objects/*.model` (Orca's layout and ours) → `.3mf` | `orca::retransform` | Below | about 0.2 s, or under 1 s plus the bounds scan without the cache (4.8 s today) |
| Anything else (a single-file 3MF from CAD, STL ↔ 3MF) | Scene | Read, apply, write as today, but with the cheap `ScaleReport` instead of the full mesh report | a normal read and write |

`orca::retransform`:

1. Read the zip directory, the root model, `model_settings.config`, `project_settings.config`, and `Metadata/slicecraft.json`. These are small in the split layout. Get the outline (from the geometry cache below, or by scanning).
2. The use case plans the change on the `Outline`. `fit_prime_tower` and `check::warnings` run on the new bounds. `arrange` moves objects by their bounds.
3. Write the output: every mesh entry copied compressed, as it is (`zip_out` raw entry). Rewrite the root model: events copied with quick-xml, and only the `transform` of changed `<item>` and `<component>` elements replaced. Rewrite `model_settings.config`: the `matrix` of changed parts and the `transform` of `assemble_item` replaced, everything else kept byte for byte. Write `project_settings.config` again when the prime tower moved. Drop the files made from old geometry, as `orca::write` does (plate G-code, slice info, plate JSON, plate pictures). Plate pictures are not drawn again on this path because no mesh is in memory; the note says so, and the slicer draws them when it saves. Temporary file, then rename.

The output must read back as the Scene path's output does: same transforms within 1e-9, same meshes, paint, settings, and slots. A test checks that on every fixture project.

### Geometry cache (after measuring the rest)

When slicecraft writes a 3MF, it already formats every vertex and computes every entry's CRC. It can record in `Metadata/slicecraft.json`, for each mesh entry, its CRC-32, its uncompressed size, and each mesh object's local bounds and triangle count. Reading that costs nothing on the writer's side.

`formats::outline` trusts a record only when the entry's CRC and size in the zip directory match, so a file the slicer saved again, or any other change, falls back to scanning that entry. Local bounds give exact plate bounds when the composed transform is axis-aligned (`Transform::is_axis_aligned`). For a rotated object, that one entry is scanned. With the cache, `mesh_size` and `mesh_scale` on a project slicecraft wrote never inflate a mesh: tens of milliseconds for the figure.

Build this only if the scan, measured after the steps above, is what stands between a project scale and "instant". The 3MF scan is expected to be about 0.7 s on the figure.

## Steps

| # | Change | Checks |
|---|---|---|
| 1 | `domain`: geometry helpers, `domain::resize`, `Outline` with `Scene::outline` and `Outline::apply` | Factor per kind: height, longest, fit (the smallest of the per-axis ratios), percent. A `bottom` pivot keeps the lowest Z and the XY centre. A part scaled on a rotated object has plate bounds equal to `S(old)`. Mirroring keeps triangles facing outward through `Mesh::transform` |
| 2 | `application::mesh::{size, plan_scale, ScalePlan::apply}`; `check` and `arrange` on bounds | Targets by index and name, `together`, refusals (two sizes, flat axis, unknown target, resin supports), bed drop after a part scale, project warnings after scaling past the bed |
| 3 | `formats::outline` for STL and 3MF; `Files::outline`; the `mesh_size` tool, CLI, and script function | Outline bounds equal `Scene::bounds`/`Object::bounds` for binary and ASCII STL, single and split 3MF, components, an instanced mesh, a rotated item, and a project with modifiers. Timing on the figure, written down here |
| 4 | The `mesh_scale` tool on the Scene path, for every input and output, `mem:` included | `every_tool_schema_matches_its_argument_struct`; script run with `mem:` in and out; refuse overwrite; a scaled project sliced with the installed ElegooSlicer (`fdm_slice`): the G-code height of the figure at `height: 100` is 100 mm, and the slicer shows the object at the expected scale |
| 5 | `stl::transform_copy` and `orca::retransform` with `zip_out` raw entries; `Files::rescale` | Fast and Scene paths give the same scene, read back, for every fixture. Mesh entries are byte-identical to the input's. Mirroring flips winding in STL. A failed write leaves no file. Timings on the figure, written down here |
| 6 | Geometry cache in `slicecraft.json`, if step 5's numbers call for it | A record is ignored when its entry's CRC or size changed, or when the transform is rotated (that entry is scanned). Bounds from the cache equal scanned bounds |
| 7 | Review: once steps 1–6 are done, a subagent on Fable 5.2 (`model: fable`) reviews the whole change. Fix every finding that holds up | `make test` and `cargo clippy --workspace --all-targets` clean after the fixes |

## Results

Release build, 8 cores, files in the page cache, on the figure:

| Command | Before | Now | After the review fixes (two runs) |
|---|---|---|---|
| Size of the 238 MB STL (`mesh info` before, `mesh size` now) | 7.6 s | 0.24 s | — |
| Size of the 46 MB project 3MF | 6.9 s | 0.70 s | 0.73–0.74 s |
| Scale the STL to 100 mm tall, STL to STL | 4.1 s | 0.42 s (record by record) | 0.46–0.55 s |
| Scale the project to 100 mm tall | 4.8 s | 0.64 s (meshes copied compressed) | 0.78–0.83 s |
| Scale a BambuStudio-saved project (380 MB of model XML) by 50 % | — | 1.7 s (meshes copied too) |
| The same through the `Project` (STL to 3MF, `mem:`, single-file 3MF) | — | 2.2–2.7 s |

The installed ElegooSlicer 1.5.3.5 slices the figure scaled to 60 mm by the copying path: `max_z_height: 60.00`, 300 layers, paint on all four slots.

Step 6 (the geometry record in `slicecraft.json`) is not built: without it a project scale of the largest model we print is 0.6 s and ordinary models take tens of milliseconds, so the record would save little and add a cache to keep right.

What differs from the plan:

- `check::warnings`, `blocking`, and `fit_prime_tower` take an `Outline` (which carries names, bounds, slots, and `unprintable`), not a list of placed boxes.
- The 3MF path does not patch XML. `orca::read_shallow` decides whether the input's meshes are where and as `threemf::write` would put them (`3D/Objects/object_N.model`, ids as `assign_ids` numbers them); then `orca::write_reusing` writes everything as usual except that those mesh entries and the files not held in memory are copied compressed. BambuStudio-saved projects qualify too.
- Plate pictures are left out on the copying path (stale plate files are dropped as on every write), with a note.
- `Files::rescale` became `Files::for_transforms` (read) and `Files::write_transformed` (write), around a `Transforming` that holds the outline and either the project or the STL to copy.

## Review (step 7)

A subagent on Fable 5.2 reviewed the change. What it found, all checked and fixed:

| Finding | Fix |
|---|---|
| `scene::paint_slots` removed duplicate paint codes with `Vec::contains`: quadratic. A 300 000-triangle model with a different code on each triangle (what brush painting gives) took 4 min 40 s in `mesh size` and `mesh scale`, and `fdm info` did not finish in 5 min, because `check::object_slots` goes through it too | A `HashSet`: 0.36 s, 0.42 s, and 0.82 s on that file |
| `arrange` placed from 0, 0, but a resin plate's centre is 0, 0: a model on the Saturn left the plate | `ScalePlan::arrange` takes the bed's corner: 0, 0 for FDM, minus half the plate for resin |
| A whole-model group measured an object with only a modifier by that modifier, so `height` missed what prints | Groups are measured by their printed parts, and by everything only when nothing in them prints |
| A 3MF with its meshes in the root model was read light, found not copyable, then read again in full | `orca::may_reuse` decides from the zip directory first: object files under `3D/Objects/`, every entry stored or deflated |
| An entry compressed some other way failed the copy instead of taking the full path | The same check |
| A copied `Metadata/thumbnail.png` got no thumbnail relationship | `root_rels` looks at the copied entries too |
| `fdm.md` promised copied meshes for every slicer-saved project | It says which projects qualify |

Things the review checked and found right: the transform math (`part · O · S · O⁻¹`, the bed drop after it), target grouping, the copying path against a script's `mem:` then `fdm_save` (identical models and settings apart from plate pictures), the STL copy (normals, winding, header), the copy condition (instanced objects, a mesh used twice, single-file 3MFs, parts in other files all take the full path), the raw zip copy, and that a project read without triangles is never cached or written any other way.

`make test` and `cargo clippy --workspace --all-targets` are clean after the fixes.

## Docs and registry

- `commands/mod.rs`: both tools, with descriptions on every property. `returns`: `Data(SizeReport)` and `Data(ScaleReport)`. `mesh_size` is `read_only`.
- `docs/MCP.md` and `docs/user-guide/scripting-api/tools.md`: a row each (a test checks the second). `scripting-api/memory.md`: both tools take `mem:`.
- `docs/user-guide/fdm.md` and `resin.md`: a short "Size and scale" section with examples, the pivot rule, and the supports rule.
- `dist/.skills/slicecraft/SKILL.md`: check the size with `mesh_size` (it says whether the model fits and up to what scale), and change it with `mesh_scale` (`height: 120`, `fit: "bed"`), instead of `mesh_transform` steps.
- `commands/mcp.rs` `INSTRUCTIONS`: one sentence on `mesh_size` and `mesh_scale`.
- `ARCHITECTURE.md`, in the same changes: `domain::resize`, `Outline`, `formats::outline`, `stl::transform_copy`, `orca::read_shallow`/`write_reusing`, raw zip entries, `Files::outline`/`for_transforms`/`write_transformed`, and the plate-space scale rule.

## Not in this plan

- Fast paths for `mesh_transform`. Rotation makes bounds after the step inexact without the vertices, so a later `drop` or `center` would need them. Its full report (topology, shells, overhangs: over 3 s on the figure) could become the size report, but that changes what the tool returns.
- Scaling at `fdm_project` time (`a.stl@1` with a scale). `mesh_scale` on the project afterwards is instant.
- Fitting by rotating the model (lying it diagonally on the bed).
- Resetting an object to 100 % of its source. `mesh_size` shows the scale, and `scale: 1/current` undoes it.
