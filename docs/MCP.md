# MCP

`slicecraft mcp` serves every command as an MCP tool on standard input and output. Every tool requires `cwd`, an absolute working directory; relative paths and `slicecraft.yaml` are resolved from it. Read-only tools carry `readOnlyHint`. Pictures come back as image content when `output` is `inline`.

```json
{ "mcpServers": { "slicecraft": { "command": "/path/to/slicecraft", "args": ["mcp"] } } }
```

| Tool | Reads only | Does |
|---|---|---|
| `printers_list` | yes | Printers: resin LCD and formats, FDM volume and slots |
| `printers_show` | yes | One printer, including slicer preset names and the tilt vat |
| `mesh_info` | yes | Size, bounds, volume, area, closed-mesh check per object |
| `mesh_transform` | no | `step`: `scale=2`, `rotate=0,0,90`, `translate=…`, `mirror=x`, `center`, `drop`, into a new file |
| `mesh_convert` | no | STL ↔ 3MF; `part` exports one object or part (any type) in `plate` or `object` frame; `parts: all` includes modifiers and blockers |
| `mesh_render` | no (writes the PNG unless `output` is `inline`) | Shaded PNG in slot colours (`view` iso, top, bottom, front, back, left, right; `size`); the notes print the frame (mm per pixel, corner), `origin` and `mm_per_px` fix it; `grid` labelled mm lines; `paint` previews `fdm_paint` ops |
| `resin_slice` | no | STL/3MF → `.goo` / `.ctb`; `set: ["exposure=2.5"]`, `printer`, `keep_position`, `threads` |
| `resin_info` | yes | Slice file header, settings, time, resin; `layers` for the per-layer table |
| `resin_layer` | no (writes the PNG unless `output` is `inline`) | One layer as PNG; negative `index` from the top; `crop` auto/full/box; `step` |
| `resin_preview` | no (writes the PNG unless `output` is `inline`) | The stored preview |
| `resin_edit` | no | New settings or the other format, layer by layer |
| `resin_settings` | yes | Setting keys, values, and units |
| `fdm_project` | no | Project 3MF: `FILE[@SLOT][:TYPE]` objects, `NAME=PART + PART` multi-part objects, `objects` structured, `filament` slots (`MATERIAL:COLOR[:PRESET]`), `template` or stock `nozzle`/`process`, arranged; warnings |
| `fdm_settings` | no | Other settings on a project, objects kept: `template`, `nozzle`, `process`, `filament`, `set`, `keep` |
| `fdm_info` | yes | Key settings, slots, objects, parts with types and overrides, paint, warnings; `diff` against another project |
| `fdm_edit` | no | `rename`, `type`, `set` per object or part (process settings only), `add` parts from files in the object's source `frame` (or `plate`), `remove` |
| `fdm_assign` | no | `OBJECT=SLOT`, `OBJECT/PART=SLOT` |
| `fdm_paint` | no | `ops` in order, one read and one write: `z`, `box`, `sphere`, `ellipsoid`, `cylinder`, `view` with `polygon` (mm or pixels of a `frame`) or a label `image` with `palette`, painting what the view sees (`depth`, `depth_range`, `max_angle`); `shell`, `shell_at`, `fill`; `only`, `except`, slot 0 erases; `despeckle`, `grow`, `shrink`. Report: per op and surface per slot |
| `fdm_save` | no | Write a project to a file: in scripts a memory project `mem:NAME`; `compression` normal, fast, stored |
| `fdm_slice` | no | Slice with the installed ElegooSlicer/OrcaSlicer: G-code with thumbnail, time, filament per slot, slicer warnings |
| `fdm_thumbnail` | no | 144 x 144 PNG block into G-code (edits that file) |
| `script_run` | no | Rhai with every other tool as a function |
| `script_list` | yes | Scripts named in `slicecraft.yaml` |
| `script_api` | yes | The scripting guide pages |
| `script_reference` | yes | Everything a script can use, generated from the code: signatures, argument and field types, doc comments; `object` for one entry, `builtins` for Rhai's library |
| `skills_install` | no | Agent skills into `.claude/skills` |
