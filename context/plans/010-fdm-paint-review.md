# fdm_paint review: speed, correctness, and painting modes for agents

A field report from an agent painting a figure for a four-slot FDM print:

> One `fdm_paint` on a 4.7-million-triangle model takes about 24 s. With 92 boxes that is about 37 min, and the silence limit is 30 min.

This review measures where the time goes, lists what to change in the code, and looks at painting from the agent's side: what would let an agent paint a figure in a few calls instead of a hundred.

## The case

`3d-models/fdm/figurka`: a sculpted figure (boy hugging a dog, on a base), 142 x 107 x 150 mm, one object, 4 767 498 triangles, 2 383 571 vertices, 19 shells. The model XML (`3D/Objects/object_1.model`) is 385 MB uncompressed, 44 MB in the 3MF. Slots: white, black, brown, red. The reference is a colour photo (`src/picture.png`); the model has no colours or texture.

The agent's `work/paint.rhai` shows how it worked:

- It rendered the front view (`r_front.png`, 2250 px), worked out shapes in it (hair, ears, shirt, shoes), and turned each shape into a stack of **1.5 mm-wide boxes**: one box per column of the shape, each with that column's Z range, all through a Y depth range (`104..150`) that stands in for "the front of the model". 92 boxes for hair, ears, shirt, collar, trousers and shoes: in effect a hand-rasterised polygon.
- Each box is a separate `fdm_paint` call that reads and writes the whole 3MF, ping-ponging between `_pa.3mf` and `_pb.3mf`.
- The ops run in `from..to` ranges because one `script_run` stops after 300 s (`script::DEFAULT_TIMEOUT`), which fits about ten boxes.
- The script assumes "later ops override earlier ones". At box edges they do not (see Correctness).

So the time goes on I/O repeated 92 times, and most of the 92 calls exist only because the tool cannot take a 2D shape seen from one side. In a script, those intermediate files are not needed at all: projects can stay in memory between calls and be written once (S6).

## Measurements

Release build, 8 cores, `fdm paint _pb.3mf --slot 2 --box 108,150,20,131,183,47` on the painted project (358 775 painted triangles). The timing calls were added for the measurement only and then removed.

| Stage | Time | Where |
|---|---|---|
| Read: inflate + XML parse | 6.65 s | `threemf::read::parse_model_xml` (inflate about 1.3 s, parse about 5.3 s) |
| Paint, one box | 0.62 s | `application::fdm::paint` |
| Prime tower check, config | 0.06 s | `fit_tower` |
| `colored_mesh` (copies every mesh) | 0.26 s | `application::fdm::colored_mesh` |
| Plate picture 512 px | 0.83 s | `render::shade::render` |
| Plate picture 128 px | 0.75 s | same: the cost is per triangle, not per pixel |
| `Package` clone | 0.10 s | `orca::write` |
| Model XML formatting | 2.2 s | `threemf::write::write_mesh_object` |
| Deflate, level 6, miniz_oxide | 17.7 s | `zip` → `flate2` rust backend |
| **Total** | **29.6 s** | |

**Deflate takes 60% of the call, reading 22%, the paint itself 2%.**

Deflate backends and levels for the whole mesh entry (formatting + compression; size of the whole 3MF):

| Backend, level | Mesh entry | 3MF size |
|---|---|---|
| miniz_oxide 6 (today) | 19.9 s | 44.1 MB |
| miniz_oxide 3 | 9.1 s | 48.8 MB |
| miniz_oxide 1 | 3.9 s | 66.8 MB |
| zlib-rs 6 | 10.3 s | 46.2 MB |
| zlib-rs 3 | 5.2 s | 49.5 MB |
| zlib-rs 1 | 3.1 s | 81.0 MB |
| stored | 2.2 s | 388 MB |

For comparison, `gzip -6` (C zlib) on the same XML takes 12.0 s and `gzip -1` takes 3.0 s. Single-threaded deflate at level 6 cannot get much below 10 s; parallel compression is the real fix.

Other commands have the same costs: `fdm_info` and `mesh_info` take about 7 s (the read). `fdm_project`, `fdm_settings` and `fdm_edit` read their own output back for the report (`fdm.rs:1083`, `:1164`, `:1345`), which adds another 7 s.

## Correctness

### C1. Split edge triangles are skipped by later ops (confirmed)

`paint()` paints a triangle that crosses the region edge only when its existing paint is one leaf. A triangle already split by an earlier op is "kept": left as it was. Two boxes that touch, on a 40 x 30 x 20 cuboid:

```
box A: 2 triangle(s) painted whole, 8 split at the edge
box B: 2 triangle(s) painted whole, 0 split at the edge, 8 with older split paint left alone
```

Box B's half of those 8 triangles stays unpainted. On the figure the triangles are about 0.2 mm, so every boundary between the agent's 1.5 mm columns, and every place where a later colour overlaps an earlier one, leaves a thin seam of old colour. On a coarse mesh the holes are large. The "later ops override" order the agent relied on does not hold on edges.

Fix: compose trees. `paint_triangle` takes the existing tree. Where it is `Split4`, it recurses into the children with the same midpoint geometry, which `walk` already uses. Where it is a leaf, that leaf's state is `outside`, as now. Slicer-written `Other` splits (1 or 2 sides) get a `state_at(point)` lookup, and the new tree is subdivided down to `max_edge` wherever either the old tree or the new region is partial. That loses nothing above `max_edge`. `kept` then goes away.

### C2. Smaller issues

- An op that matches nothing fails the whole call (`bail!("nothing matched")`). In a batch it should be a per-op warning.
- Slot 0 is refused, so there is no way to erase paint.
- `colored_mesh` colours a split triangle by the first non-zero state in tree order, not the state that covers most of it, so `mesh_render` can misrepresent thin painted regions.
- The report counts triangles. The agent cannot tell 1 mm² from 10 cm²; area per slot would help.
- `paint()` decodes the existing tree of every painted triangle the facing test lets through, before checking whether the region touches it (`fdm/mod.rs:334`). That is 360 k decodes, each allocating, for triangles the op then skips.

## Speed: what to change

Ordered by gain on the reported case. Estimates for the figure on 8 cores are marked "est."

### S1. Batch ops in one call (P0)

`fdm_paint` takes `ops: [{slot, box | z | facing | …}, …]`, applied in order, later over earlier. That means one read, one paint pass and one write. The single-op form stays as shorthand for a one-element list. Scripts get the same argument.

Under the current code alone, 92 boxes go from about 45 min to about 30 s + 92 x 0.6 s ≈ 85 s. With S2–S5, about 6 s (est.).

The paint pass has to cope with many ops: transform each part's vertices to plate coordinates once (2.4 M points, not 14.3 M corners per op), compute triangle bounds once, and cull each op against them with an AABB test. Per op that costs tens of milliseconds over 4.7 M triangles. A triangle hit by several ops goes through them in order through the composed trees from C1. Painted output is merged as a sorted list (triangles are visited in index order) instead of a `BTreeMap` rebuilt per op.

### S2. Parallel deflate on zlib-rs (P0)

- Switch `flate2` to the `zlib-rs` backend (`flate2 = { features = ["zlib-rs"] }` in `formats`; feature unification moves `zip` onto it). That alone halves level 6 (19.9 → 10.3 s) and leaves the format and size as they are.
- Compress the mesh entry in parallel, as pigz does: format the XML in chunks of about 4 MB of triangles on worker threads, raw-deflate each chunk with a sync flush (the last one with finish), and concatenate them in order. A CRC32 per chunk is joined with `crc32fast::Hasher::combine`. Chunks in flight are bounded (`3 x threads`, as in `resin::pipeline`), so memory stays flat.
- `zip` 2.6 cannot take compressed bytes from outside, only copy them from another archive (`raw_copy_file`). The mesh entry therefore needs a small zip writer of our own in `formats` (local header with data descriptor, central directory, zip64 when the entry passes 4 GiB, which at about 80 bytes per triangle is roughly 50 M triangles). Or the whole package can be written by it, since all the other entries are small.
- Expected: about 10.3 / 8 + 2.2 / 8 ≈ 1.5 s (est.) for the mesh entry at level 6 size. Formatting can also drop from 2.2 s by writing integers and floats with `itoa`/`ryu`-style writers into a byte buffer instead of `write!`.

### S3. Faster read (P1)

- `xml::attr` scans the attribute list from the start for every name: 3 scans per vertex, and 5 scans plus a full loop per triangle (`v1`, `v2`, `v3`, `paint_color`, `mmu_segmentation`, the other-paint loop). One pass per element that fills all fields roughly halves parse time.
- Better: a fast path for `<vertex …/>` and `<triangle …/>` lines (byte scanning, fast float parsing), with quick_xml for everything else. Parse in parallel: the inflater on one thread cuts the stream at line boundaries into chunks, workers parse them into per-chunk vectors, and the vectors are appended in order. zlib-rs also inflates faster than miniz.
- Expected: 6.65 s → about 1.5 s (est.). This speeds up every tool that opens a project: `fdm_info`, `mesh_info`, `mesh_render`, `resin_slice` from 3MF.
- `read::collect` copies every mesh (`mesh.clone()`) even when the object is used once. Moving it out when the reference count is 1 saves a copy of 85 MB.

### S4. Plate pictures (P1)

- Render once at 512 px and downscale to 128 px with a box filter: −0.75 s, and the small picture is antialiased.
- Project each vertex once, not each triangle corner (6x fewer projections).
- Render straight from the parts with their transforms instead of building `colored_mesh` (−0.26 s, −85 MB).
- Split triangles over threads with a z-buffer per thread, then merge (512² is small).
- Expected: 1.85 s → about 0.3 s (est.).

### S5. Smaller ones (P2)

- `orca::write` clones the whole `Package` (0.1 s, 85 MB) to swap a few attachments; a write with overrides avoids the copy.
- `fdm_project`, `fdm_settings`, `fdm_edit` read their output back to build the report. Build the report from the in-memory project (it matches what was written, as `fdm_paint` already assumes): −7 s each on this model.
- Unchanged attachments do not need recompressing.

### S6. Scripts keep projects in memory and write once (P0)

In a script, the files between tool calls are only intermediate results. `_pa.3mf` and `_pb.3mf` exist so the next call can read them back. Each such file costs the whole serialisation path: plate pictures (1.85 s), XML (2.2 s), deflate (17.7 s), then for the next call inflate and parse (6.65 s). That is 28.4 of the 29.6 s, and none of it is needed until something leaves the process. The in-memory `Project` (the `Scene` with `f32` meshes, paint codes, attachments) is already what every tool works on. A script can pass that object from tool to tool, and serialise it once, when it goes to disk.

#### Memory names

A path beginning `mem:` names a project held in the run's `Session`, not a file:

```rhai
fdm_paint(#{input: "work/p0.3mf", output: "mem:fig", slot: 3, box: "…"});  // reads the disk once
for op in ops {
    fdm_paint(#{input: "mem:fig", output: "mem:fig", slot: op[0], box: op[1]});
}
emit(mesh_render(#{input: "mem:fig", view: "front", output: "inline"}));   // check, no file
fdm_save(#{input: "mem:fig", output: "work/painted.3mf"});                 // the only write
```

- Tools that read a project or a mesh (`fdm_info`, `fdm_assign`, `fdm_paint`, `fdm_edit`, `fdm_settings`, `fdm_project` inputs, `mesh_info`, `mesh_render`, `mesh_transform`, `mesh_convert`) accept a `mem:` input. Tools that write one accept a `mem:` output. A memory write stores the `Project` as the command left it, after the prime tower check. It renders no pictures and makes no XML and no zip.
- **`fdm_save`** (new tool; in scripts it is the only way a memory project reaches disk) writes a project: plate pictures, `Application` version, model settings and the zip, exactly what `write_project` does today. It also takes a disk path as input, which makes it a plain copy with the current writer.
- `fdm_slice` with a `mem:` input writes the project into its scratch directory itself. Since only the slicer reads that file, it uses stored or level 1 entries and no pictures (about 2–3 s instead of 22 s today).
- Projects stay out of Rhai values. A script holds only the name, a string. `convert.rs` and the tool functions do not change, and every tool works on memory without a second API. A `Project` handle type with methods (`p.paint(…)`) would duplicate each command's arguments as a Rhai API, against "one function per command".
- A memory name used as both input and output edits in place: the command takes the project out of the store and puts it back, with no copy. "A command never changes its input file" exists to protect the user's files. A memory name is not a file, and in-place editing saves the `_pa`/`_pb` alternation and a copy of 85 MB per call. That is a deliberate exception to the rule, and `refuse_overwrite` must say so. When input and output are different names, the project is cloned (about 0.1 s for the figure: a `memcpy` of the meshes and paint codes).
- Disk reads within a run are cached too, keyed by canonical path, size, mtime and inode, so reading the same input twice does not parse it twice.

#### Where it goes

Today `Tool.run` is `fn(&Value) -> Outcome`, and commands call `orca::read`, `mesh_file::read_package` and `write_project` with paths. The store needs a way into those calls:

- `run` becomes `fn(&Value, &Files) -> Outcome`. `Files` (in `cli/commands`) is the only gateway for reading and writing projects and meshes: `read_project`, `read_package`, `write_project`, `refuse_overwrite`. The CLI and MCP pass `Files::disk()`, on which `mem:` is an error ("memory projects exist only inside script_run"). A script passes `Files::memory(&session.store)`.
- A thread-local store set by the script runtime would need fewer signature changes, but it is implicit. An explicit parameter is easier to test and to reason about.
- The store and its accounting live in `script::Session`. The format adapters do not change.

#### Limits and failure

- Memory projects count against a budget of their own, about 1–2 GiB, measured as mesh and paint bytes. The figure is about 100 MB. Over the budget, a write fails with the names held and their sizes. `mem_drop(name)` frees one, and writing over a name frees the old one.
- When the run ends, unsaved memory projects are gone. The run's notes list every `mem:` name that was written after its last `fdm_save`, so an agent sees work it forgot to save. A timeout or a script error loses unsaved work, so long scripts should save at milestones. The skill says so.
- `fdm_slice`, `fdm_save` and the external slicer are the only places a memory project turns into a file. Nothing else needs a file on disk.

#### Across MCP calls (later, optional)

The same `mem:` names could live in the MCP server across calls, so an agent working without a script would get the same speed. This needs an eviction policy (count and byte limits, the oldest dropped with a warning in the next call), and the work is lost if the server restarts. Only worth it after S6 in scripts has proved itself. With batching (S1), the call itself is already short.

#### Gain

The reported case as one script, 92 `fdm_paint` calls on `mem:fig`:

| | Read | 92 ops | Write | Total |
|---|---|---|---|---|
| Today | 92 x 6.65 s | 92 x 0.7 s | 92 x 22.2 s | about 45 min |
| S6 alone, today's paint loop | 6.65 s | 92 x (0.62 + 0.06) s ≈ 63 s | 22.2 s | about 1.5 min, one `script_run` under 300 s |
| S6 with S1 paint loop, S2–S4 | about 1.5 s | 92 x about 0.03 s ≈ 3 s | about 2 s | about 7 s |

S6 alone is the largest single gain and changes no format code. It also turns M4 into a fast check-and-correct loop in scripts: paint to `mem:`, render inline, adjust, and repeat at the cost of the paint.

S1 is still needed: one MCP call does not pass through a script, the batch paint loop shares work between ops, and C1 must be fixed for the order of ops to hold whichever way they arrive.

### S7. Long calls and the silence limit

The agent's limit is on silence, not on total time. Two things help independently of speed:

- MCP progress notifications (`notifications/progress` when the request carries a `progressToken`) from long tools and from `script_run`, for example after each tool call a script makes and per op in a batch. Whether a progress notification resets a client's idle watchdog depends on the client; it is worth doing anyway, but it does not replace speed.
- The 300 s script limit: `script_run` already takes `timeout`. The tool description and the skill should say so, because the agent worked around it with `from..to` ranges instead.

### Expected result

| | Today | After S1–S4 (est.) | S6 in a script (est.) |
|---|---|---|---|
| One `fdm_paint` on the figure | 29.6 s | about 3.5 s | about 0.7 s now, about 0.05 s with the S1 paint loop (memory to memory) |
| 92 boxes | about 45 min, 10 script runs | about 6 s, one call | about 1.5 min now, about 7 s later, one script with one write |
| `fdm_info` / `mesh_info` | 7 s | about 1.5 s | read from memory: milliseconds |
| Paint, look, correct | 30 s write + 7 s render read | about 5 s | the cost of the paint and the render |

## Painting modes: what an agent needs

The agent sees pictures. It renders the model, recognises hair, shirt and shoes in the picture, and has to turn that into regions in plate millimetres. Today the only regions are axis-aligned boxes, Z bands and the up/down/side split, so anything curved becomes a stack of boxes, and "the front of the model" becomes a guessed Y range. These modes are listed by how much agent work they remove, highest first.

### M1. A shape drawn in a view, painted on what that view sees

```json
{"slot": 4, "view": "front", "polygon": [[92,118],[118,146],[150,131],[160,97],[135,96]],
 "depth": "visible"}
```

- `view`: `front`, `back`, `left`, `right`, `top`, `bottom` (later `iso` and arbitrary directions). `polygon` is in the view plane in plate mm (front: X, Z), or in pixels of a `mesh_render` picture with the same `frame` (M3).
- `depth`: `visible` paints only surfaces the view sees: a depth map rendered once per view at about 0.1 mm, and a (sub)triangle counts as visible when its centre is within tolerance of the depth there. `through` paints every depth. `[from, to]` paints a mm range along the view axis.
- Optional `max_angle`: the angle between the triangle normal and the view direction at which painting stops, so grazing walls are not painted from the front.

The 92 boxes become about eight polygons, one per shape, with no seams between columns and no back faces painted by mistake. This is the mode the agent was building by hand.

### M2. Paint from a label image

```json
{"view": "front", "image": "labels-front.png", "frame": {…},
 "palette": {"#C8102E": 4, "#7B4A2A": 3, "#1A1A1A": 2}, "depth": "visible"}
```

A PNG in the frame of a `mesh_render` picture, in which each listed colour is a slot and every other colour is left alone. An agent can make one in a short Python/PIL script: polygons it reads off the render, or a quantised, aligned photo. Four views (front, back, left, right) paint a whole figure in one call. When several views see a triangle, the view that faces it most squarely (largest normal·view) wins.

This is the largest lever for figures: the agent's work becomes drawing four pictures. It needs a PNG decoder (`png` is already a dependency of `render`) and a port to read the image.

### M3. `mesh_render` that agents can measure on

- The report returns the picture's `frame`: view, size in pixels, mm per pixel, the plate coordinate of pixel (0, 0), and the axes. The agent's `gen.py` worked this out by hand.
- `frame` or `bounds` as input, so renders and paints from the same view share one scale.
- `grid: 10`: a mm grid with labelled lines over the picture, so coordinates can be read off it by eye.
- `highlight`: draw the region of a proposed op (box, polygon, shell) over the render without painting. That lets the agent check a region before spending a write on it.

### M4. Dry run with a picture

`fdm_paint` with `output: "inline"` (or `preview: ["front", "back"]`) applies the ops in memory and returns renders and per-op counts, writing no 3MF. With S3 that is a 2–3 s iteration loop for getting a shape right; today every attempt costs a write and then a separate `mesh_render`, which reads the project again.

### M5. Shells

The figure has 19 shells. Models made in sculpting tools often keep eyes, buttons and hair as separate shells.

- `mesh_info` lists shells: index, triangle count, bounds, centre and area, not just the count.
- `fdm_paint` selects `shell: 7` or `shell_at: [x, y, z]` (the shell nearest the point).

### M6. Bucket fill

`{"slot": 2, "fill": {"seed": [120, 104, 30], "max_angle": 25}}`: from the triangle nearest the seed, spread over neighbours while the dihedral angle stays under `max_angle`, stopping at paint of another slot (`stop_at_paint`) and inside an optional region. This is the slicers' "smart fill". It suits shoe soles, the base's rim, and areas bounded by creases. It needs edge adjacency (a hash of edges, about 1 s for 4.7 M triangles, built once per call).

### M7. Simple solids

`sphere: [x, y, z, r]`, `ellipsoid`, `cylinder: [x0, y0, z0, x1, y1, z1, r]` (a capsule along a segment). Eyes, noses, buttons, straps. All are convex, so `Selection::classify` keeps its rule that every corner inside means the whole triangle is inside.

### M8. Masks, recolouring, erasing

- `only: [3]` / `except: [1]`: paint only over (or never over) existing slots. "Black only where it is now brown" and "do not touch the face" become one op.
- `replace: "3=4"`: recolour a slot everywhere or inside a region.
- `slot: 0`: erase.

### M9. Cleanup

- `despeckle: 2`: islands of paint under 2 mm² take the surrounding slot. Projected and filled regions leave specks in crevices, and every speck is a filament change on its layers.
- `grow: 0.3` / `shrink: 0.3`: move region borders over the surface, to close gaps or keep a colour off an edge.

### M10. Reports for deciding the next step

Per op: triangles hit, painted area in mm², and warnings for ops that hit nothing. Per slot: total area. With painting, `fdm_info` warns about speckle (many small islands), since it drives purge and print time.

### M11. Lighter meshes (consider)

4.7 M triangles are about 0.19 mm per edge, below what a 0.4 mm nozzle at 0.2 mm layers shows. `mesh_transform simplify=1500000` (quadric decimation, keeping shell borders and sharp creases) before painting would make every step 3x faster, slicing included. It costs some surface detail, so it should be the user's choice, not a default.

## Where the code goes

- `domain::fdm::paint`: tree composition (`paint_triangle` with the existing tree, `state_at`), the region primitives (`Region`: z band, box, sphere, cylinder, view prism with polygon), the depth map for `visible` (pure geometry, no I/O), shells and edge adjacency for fill, despeckle and grow on the surface.
- `application::fdm`: `paint(scene, ops)` with batching and per-op reports, multi-view resolution for label images, and the preview.
- `formats`: zlib-rs, parallel mesh entry writing with our own zip writer, and the fast parser.
- `render`: one-pass plate pictures, `frame` out and in, grid and highlight overlays.
- `cli`: `Files` (the gateway for project and mesh reads and writes, disk or memory) passed to `Tool.run`; the `mem:` store and its budget in `script::Session`; the `fdm_save` and `mem_drop` tools (allowlist, a page in `scripting-api/`, a row in `tools.md`); `ARCHITECTURE.md` gets the `Files` rule and the in-place exception for memory names; the `ops` array in `PaintArgs` and its schema, PNG reading for label images, progress notifications, and docs: the skill gets a figure-painting recipe (render front with frame → polygons or label image → batch paint `visible` → check from four views → despeckle).

## Order of work

1. **C1** (composed trees) and **S6** (`mem:` projects in scripts, `fdm_save`). The reported case runs as one script in about 1.5 min with no seams, and paint-look-correct loops cost only the paint. No format code changes.
2. **S1** (batch, and the paint loop with shared vertices and AABB culling). Speeds up both direct MCP calls and S6.
3. **S2** (zlib-rs, parallel deflate) and **S3** (read). Every call on a large model drops from about 30 s to a few seconds, and so does the one `fdm_save`.
4. **M3** (render frame and grid), **M1** (view polygons, `visible`), **M4** (dry run). The agent stops rasterising shapes into boxes.
5. **M2** (label images), **M5** (shells), **M8** (masks), **M9** (despeckle).
6. **S4**, **S5**, **S7**, `mem:` across MCP calls, **M6**, **M7**, **M10**, **M11**, as they become useful.

## Status

Implemented 2026-12-19, all six steps of the order of work except the two optional items below. `make test` and `cargo clippy --workspace --all-targets` are clean.

Measured on the figure (4 767 498 triangles), release build, 8 threads. The machine was also running the user's ElegooSlicer, so the times vary by up to 2x between runs; the lower ones are below.

| | Before | After |
|---|---|---|
| One `fdm_paint` box, file to file | 29.6 s | 3.5 s |
| `fdm_info` | 6.7 s | 2.1 s (with the paint summary) |
| Read (`threemf::read`) | 6.65 s | about 1.1 s |
| Package write (`write_package`) | about 19.9 s | 1.6–1.9 s |
| The agent's 92 boxes as 92 calls on `mem:fig`, then `fdm_save` | about 45 min (10 script runs) | 36 s (one run) |
| The 92 boxes as one `fdm_paint` with 92 `ops`, then `fdm_save` | — | 4.1 s |

Both 92-box runs give the same surface per slot. ElegooSlicer 1.5.3.5 slices projects from the new writer, including the full figure and a project sliced straight from memory (`fdm_slice` of `mem:p`).

What was built, by item:

- **C1**: `paint_over` composes strokes with existing `Split4` paint; two touching boxes leave no seam (tests in domain and application). One- and two-sided slicer splits crossed by a region are still left alone, and the report counts them as `kept`.
- **C2**: an op that changes nothing is a warning (a call that changes nothing at all is still an error); slot 0 erases; pictures use the dominant slot, and split paint is drawn as its own triangles; reports give mm² per op and per slot; existing paint is decoded only where an op touches it.
- **S1**: `ops` in `fdm_paint` (`--op JSON` on the CLI). The engine shares plate vertices, a triangle grid, normals, neighbours, and shells per part, keeps paint as one compact state per triangle, culls by region box, and runs in parallel.
- **S2, S3**: done in `formats` (zlib-rs, own zip writer with parallel deflate and zip64, parallel reading of vertex and triangle runs, exact number formatting). `Compression::Normal` is deflate level 5: the same size as level 6 (11.52 % vs 11.51 % of the XML) in 60 % of the time.
- **S4**: one 512 px render averaged down to 128 px; vertices projected once; rows rendered in parallel; no `colored_mesh` copy.
- **S5**: `orca::write`'s package copy is cheap now that meshes and paint are `Arc`s; `fdm_project`, `fdm_settings`, `fdm_edit`, `mesh_transform`, and `mesh_convert` report from memory instead of reading the output back.
- **S6**: `Files` and `mem:` names as designed, with `fdm_save`, `mem_list`, `mem_drop`, the in-place exception, a 2 GiB budget, a two-file disk cache, unsaved-project warnings, and `fdm_slice` from memory. Repeated calls on a memory project also keep the paint engine's per-mesh data in the run's `PaintCache`.
- **S7**: MCP progress notifications when a call carries a `progressToken`. `script_run` sends one after each tool call. The skill and docs point at `timeout`.
- **M1**: `view` + `polygon`, `depth` visible or through, `depth_range`, `max_angle`.
- **M2**: `view` + `image` + `palette` + `frame`, with `tolerance`. Where several views see a face, the op order decides; `max_angle` about 50 with four side views gives each face to the view it faces. This replaces the automatic "most square view wins" rule in the plan.
- **M3**: `mesh_render` prints its frame, takes `origin` and `mm_per_px`, draws a labelled `grid`, and takes the new back, left, and bottom views.
- **M4**: `mesh_render` `paint` previews ops without writing. In scripts, painting to `mem:` and rendering it inline is the same loop.
- **M5**: `mesh_info` lists shells with bounds; `shell`, `shell_at`.
- **M6**: `fill` with `max_angle` (between neighbours) and `seed_angle` (from the seed, default 75°). Without the seed limit, a fill on the finely meshed figure crept over the whole model at 20°.
- **M7**: `sphere`, `ellipsoid`, `cylinder` (a capsule).
- **M8**: `only`, `except`, slot 0. A separate `replace` was not added: `{"slot": 4, "only": [3]}` does it.
- **M9**: `despeckle`, `grow`, `shrink`, at triangle level.
- **M10**: per-op and per-slot areas in `fdm_paint`. `fdm_info` lists the surface per slot and specks under 1 mm². The speck count moved from the paint report to `fdm_info` because it costs about 2 s on the figure per call.

Not done:

- `mem:` names across MCP calls (optional in the plan): scripts and `ops` cover the need.
- **M11** mesh simplification: a separate feature (quadric decimation) that changes geometry, so it stays the user's call.
