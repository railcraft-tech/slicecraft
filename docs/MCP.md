# MCP

`slicecraft mcp` serves tools on standard input and output. Every tool requires an absolute working directory in `cwd`. Relative paths and [project configuration](user-guide/configuration.md) are resolved from there.

With `format: "json"`, reports use compact JSON in a text block. Any notes appear in a separate text block. Use `output: "inline"` for image content. If the total PNG size exceeds 8 MiB, the response reports an error and omits the images.

Long-running commands check for cancellation during work. For calls with a `progressToken`, the server keeps the latest progress message and sends updates at most once per second during work. A final pending update is sent before the result. Tool annotations mark read-only tools and tools that contact external services.

```json
{ "mcpServers": { "slicecraft": { "command": "/path/to/slicecraft", "args": ["mcp"] } } }
```

| Tool | Reads only | Does |
|---|---|---|
| `printers_list` | yes | Printers, built in and from `printers:` in `slicecraft.yaml` (`source`): resin LCD and formats, FDM volume and slots |
| `printers_show` | yes | One printer, including slicer preset names, thumbnails, keep-out areas, and the tilt vat |
| `library_providers` | yes | Online model libraries (printables, makerworld, thingiverse, cults3d, meshy, printstash): API address, what the credentials open, which are set (never their values) |
| `library_search` | yes | Models matching `query` across providers at once (`provider`, `limit` per provider): `PROVIDER:ID`, title, author, page, thumbnail, licence, size, likes, downloads, price; `skipped` providers lacking a credential, `errors` per provider |
| `library_files` | yes | A model (`model`: page URL or `PROVIDER:ID`): title, author, licence and, where the provider says, whether it allows changed versions (`remixes`), page, thumbnail, counts, price, description, tags, print details (layer height, nozzle, infill, supports, parts, time, filament, materials, printer), files with sizes and per-profile print details; cached replies up to `library.cache_hours`, `refresh` asks again |
| `library_fetch` | no | Download a model's files into `output` (default `<library.output>/<provider>-<id>`): every model file (STL, 3MF, OBJ, STEP, GLB, ...) unless `file` patterns pick others; each with `readable` (STL, 3MF) |
| `mesh_info` | yes | Size, bounds, volume, area, closed-mesh check per object; shells with bounds; overhangs (`overhang_angle`): area and points that start in mid-air; `cavities: true` slices each object for cavities (empty space closed in on every side, which traps resin): volume, centre, box, size (`cavity_resolution`, `min_cavity`) |
| `mesh_size` | yes | Width, depth, height of the model, each object (and the scale the slicer shows), each part; whether it fits a printer (`printer`) and the largest uniform scale that does. Reads vertices only |
| `mesh_transform` | no | `step`: `scale=2`, `rotate=0,0,90`, `translate=…`, `mirror=x`, `center`, `drop`, into a new file; the report is the size before and after placing (`mesh_info` checks the mesh) |
| `mesh_scale` | no | One size: `scale` (1.5, `150%`, `1,1,2`), `width`, `depth`, `height`, `longest` (mm), or `fit` (`X,Y,Z` or `bed`); `target` objects or parts (each alone, or `together`), `pivot` (`bottom`, `center`), `arrange`; proportions kept, into a new file |
| `mesh_convert` | no | STL ↔ 3MF; `part` exports one object or part (any type) in `plate` or `object` frame; `parts: all` includes modifiers and blockers; reports the size |
| `mesh_render` | no (writes the PNG unless `output` is `inline`) | Shaded PNG in slot colours (`view` iso, top, bottom, front, back, left, right; `size`); the notes print the frame (mm per pixel, corner), `origin` and `mm_per_px` fix it; `grid` labelled mm lines; `paint` previews `fdm_paint` ops; `show` supports, seam, or overhangs |
| `resin_slice` | no | STL/3MF → `.goo`; `set: ["exposure=2.5"]`, `printer`, `keep_position`, `threads`; `supports` light/medium/heavy with `support_set` adds supports first |
| `resin_info` | yes | Slice file header, settings, time, resin; `layers` for the per-layer table |
| `resin_layer` | no (writes the PNG unless `output` is `inline`) | One layer as PNG; negative `index` from the top; `crop` auto/full/box; `step` |
| `resin_preview` | no (writes the PNG unless `output` is `inline`) | The stored preview |
| `resin_edit` | no | New settings, without slicing again |
| `resin_settings` | yes | Setting keys, values, and units |
| `resin_islands` | yes | Regions that start in mid-air per layer: layer, height, centre, area (`layer_height`, `pixel`) |
| `resin_supports` | no | The model centred, lifted above a pad, and held by a tree of supports (`preset` light/medium/heavy, `set`, extra `points`, `remove`); checked for islands; 3MF, STL, or `mem:` |
| `resin_project` | no | CHITUBOX project `.chitubox`: one model per object where it is (centred unless `keep_position`), slicecraft's supports as CHITUBOX supports per model (tips, pillars, joints, bases, pad as raft), `supports` to add them first; and a CHITUBOX profile `.cfgx` (`profile`, `profile_template`) with the print settings (`set`) as material `slicecraft`; every model with its supports checked for cavities (each model's `cavities`, and a warning naming models that have any; `no_cavity_check`, `min_cavity`) |
| `fdm_project` | no | Project 3MF: `FILE[@SLOT][:TYPE]` objects, `NAME=PART + PART` multi-part objects, `objects` structured, `filament` slots (`MATERIAL:COLOR[:PRESET]`), `template` or stock `nozzle`/`process`, arranged; warnings |
| `fdm_settings` | no | Other settings on a project, objects kept: `template`, `nozzle`, `process`, `filament`, `set`, `keep`; supports: `supports` (off, normal, tree, normal-manual, tree-manual), `support_angle`, `support_on_plate_only`, `support_slot`, `interface_slot`; the report's `changes` lists every setting that differs from the presets |
| `fdm_info` | yes | Key settings, what differs from the presets (`changes`), slots, objects, parts with types and overrides, paint, warnings; `diff` against another project |
| `fdm_edit` | no | `rename`, `type`, `set` per object or part (process settings only), `add` parts from files in the object's source `frame` (or `plate`), `remove` |
| `fdm_assign` | no | `OBJECT=SLOT`, `OBJECT/PART=SLOT` |
| `fdm_paint` | no | `ops` in order, one read and one write: `z`, `box`, `sphere`, `ellipsoid`, `cylinder`, `view` with `polygon` (mm or pixels of a `frame`) or a label `image` with `palette`, painting what the view sees (`depth`, `depth_range`, `max_angle`); `shell`, `shell_at`, `fill`; `only`, `except`, slot 0 erases; `supports` or `seam` (enforce, block, none) instead of a slot paints the slicer's support or seam brush; `despeckle`, `grow`, `shrink`. Report: per op and surface per slot |
| `fdm_save` | no | Write a project to a file: in scripts a memory project `mem:NAME`; `compression` normal, fast, stored |
| `fdm_slice` | no | Slice with the installed ElegooSlicer/OrcaSlicer: G-code with thumbnail, time, filament per slot, grams of supports and metres per slot, slicer warnings, and a warning when the slicer's window would open the project with other settings |
| `fdm_layer` | no (writes the PNG unless `output` is `inline`) | One layer of G-code, by `index` (negative from the top) or height `z`: a picture with lines as wide as printed, in slot colours, line kinds, or separate pieces (`show`); length, width, and grams per kind and slot; the pieces the print is in and which rest on nothing; travels and retractions |
| `fdm_islands` | yes | Check G-code for unsupported pieces ranked by hanging volume. `limit` caps the number of details, with `0` for totals only. The totals cover every layer. |
| `fdm_thumbnail` | no | 144 x 144 PNG block into G-code (edits that file) |
| `script_run` | no | Rhai with every other tool as a function |
| `script_list` | yes | Scripts named in `slicecraft.yaml` |
| `script_api` | yes | The scripting guide pages |
| `script_reference` | yes | Everything a script can use, generated from the code: signatures, argument and field types, doc comments. Alone, an index with a line per entry; `object` for one entry in full, `all` for every one, `builtins` for Rhai's library |
| `skills_install` | no | Agent skills into `.claude/skills` |
