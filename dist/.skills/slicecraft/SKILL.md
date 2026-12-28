---
name: slicecraft
description: Prepare 3D prints with the slicecraft MCP tools. Use when the user wants to download a model from Printables, MakerWorld, Thingiverse, Cults3D, Meshy, or PrintStash, slice a model for a resin printer (Elegoo Saturn 4 Ultra 16K, .goo, or a CHITUBOX project), inspect or change a resin slice file, check or transform an STL/3MF, or build a multi-colour project for the Elegoo Centauri Carbon 2 with CANVAS (OrcaSlicer/ElegooSlicer 3MF, filament slots, colour painting).
---

# slicecraft

Every tool takes `cwd`, an absolute directory; other paths are relative to it. Tools never change their input: give a new `output` (except `fdm_thumbnail`, which edits the G-code it is given).

Other printers: `printers_list` shows what the project knows. A printer is added under `printers:` in `slicecraft.yaml` in `cwd`, often as `base: saturn4-ultra-16k` or `base: centauri-carbon-2` with the fields that differ, and chosen with `resin.printer` / `fdm.printer` there or the `printer` argument (docs/user-guide/configuration.md).

## Models from online libraries

1. `library_search` with `query` finds models on Printables, MakerWorld, Thingiverse, Cults3D, a PrintStash server, and the user's Meshy tasks at once; each hit has `PROVIDER:ID`. Read `skipped` (missing credentials) and `errors`.
2. `library_files` with a hit's `PROVIDER:ID` or a page URL shows the model: licence, price, description, tags, print details (layer height, nozzle, infill, supports, time, filament, printer; per MakerWorld profile per file), and its files. Mind the licence, whether it allows changed versions (`remixes`), and the price.
3. `library_fetch` downloads every model file into `models/<provider>-<id>`; the report lists each `path` and whether slicecraft reads it (`readable`: STL, 3MF). `file: ["*.stl"]` picks some. Then `mesh_size` and `mesh_info` on what came, as usual.

When a download is refused for credentials, `library_providers` shows which are set: tell the user to set `SLICECRAFT_<PROVIDER>_<FIELD>` or add it to `~/.slicecraft/secrets.json` (docs/user-guide/library.md says where each token comes from); never ask them to paste a token into the chat. Without a Printables token only older uploads download (unofficially, from the file's direct address); for others give the user the files page the error names, or ask them to set the token. Cults3D's API gives only the user's own designs' files.

## Resin (Saturn 4 Ultra 16K)

1. `mesh_size` — its size, whether it fits 211.68 x 118.37 x 220 mm, and the largest scale that does. Change the size with `mesh_scale` (`height: 120`, `longest: 80`, `scale: "150%"`, or `fit: "bed"`; proportions are kept). `mesh_info` checks the model is closed; `cavities: true` also finds empty space the model closes in (trapped resin, which CHITUBOX warns about).
2. `mesh_render` with `output: "inline"` — look at it. Orient it with `mesh_transform` (`step: ["rotate=0,90,0", "drop"]`).
3. Supports: `resin_islands` lists what starts in mid-air. `resin_supports` (`preset` light, medium, heavy; `set` for tip_diameter, spacing, lift, ...) writes the model lifted on a tree of supports; check `islands_after` is 0 and look at it with `mesh_render` (front and iso). Add points where something is missed (`points: ["X,Y,Z"]`) or keep tips off a face (`remove: ["X,Y,Z,R"]`). `resin_slice supports: "medium"` does both in one call.
4. `resin_slice` — writes `.goo` (`.ctb` is not supported; for CHITUBOX use `resin_project`, step 8). Change exposure with `set: ["exposure=2.5", "bottom_exposure=30"]`; `resin_settings` lists the keys.
5. Read the report: empty layers mean the model floats or has gaps.
6. `resin_layer` with `output: "inline"` and `index` (negative counts from the top) to look at layers.
7. `resin_edit` to change exposure or waits of a `.goo` without slicing again.
8. To print from CHITUBOX instead (or to edit supports there): `resin_project` on the `resin_supports` output (or with `supports: "medium"`) writes a `.chitubox` project with the models placed and the supports as CHITUBOX supports, and a `.cfgx` profile with the settings (`set` as in `resin_slice`). Tell the user to open the project and import the profile once (Settings > Import Profile, material `slicecraft`): projects hold no settings.
   `resin_project` checks every model with its supports for cavities. When a model has one, decide for that print: a hollow (a big volume, every side several mm) needs a drain hole or filling, or the user's say; a thin crack (a side of one or two pixels) is the model's own crease and prints solid. Specks under `min_cavity` are only counted.

The 16K has a tilt vat: lift and retract are fixed at 0.05 and the second stage at 0. Use the wait times for timing.

## Multi-colour FDM (Centauri Carbon 2, 4 CANVAS slots)

1. `fdm_project`. One object per printed piece: `input: ["Lid=lid.stl@1 + inlay_white.stl@2 + inlay_red.stl@4", "Bottom=bottom.stl@1 + blocker.stl:support_blocker"]`. Meshes that share a frame (inlays, modifiers, blockers) must be parts of one object, never separate objects. A slicer-saved 3MF as input keeps its objects, parts, slots, and types.
   - Settings: `template` (a project the user saved from the slicer, with their presets), or stock presets with `nozzle` (0.2/0.4/0.6/0.8) and `process`. With a template, `filament` only changes colours unless a preset is named (`PLA:#FFFFFF:Elegoo PLA Matte @ECC2`).
   - Read the warnings: floating or overlapping objects mean parts were meant.
2. `fdm_info` to check key settings, parts, and slots; `mesh_render` with `output: "inline"` shows the slot colours. `mesh_size` lists each object's and part's size and the scale the slicer shows; `mesh_scale` with `target: ["Lid"]` (or `"Lid/1"` for a part) resizes one object in place, on the bed, without touching paint.
3. `fdm_edit add` puts a file's meshes into an object in that object's source frame (inlays exported with the body land in place even after arranging). `fdm_edit` for per-object settings (`set: ["Lid:ironing_type=top"]`), part types, renames, adding or removing parts; `fdm_assign` for slots; `fdm_paint` for colour bands (`z: "10-12", subdivide: 0.5`), tops (`facing: "up"`), or a figure (below).
4. `fdm_settings` to put other settings on a finished project (another template, another nozzle, `set: ["enable_support=1"]`; `set: ["spiral_mode=1"]` for a vase). Check `changes` in the report: it lists every setting that differs from the presets, so what you set must be there.
5. Supports: `mesh_info` lists overhangs (area, points in mid-air) and `mesh_render show: "overhangs"` (view bottom) shows them. `fdm_settings supports: "tree"` (or normal, off, tree-manual, normal-manual), `support_angle`, `support_on_plate_only`, `support_slot`, `interface_slot`. Fine control: `fdm_paint` ops with `supports: "enforce" | "block" | "none"` and any selection; check with `mesh_render show: "supports"`. `fdm_info` warns about overhangs with supports off.
6. `fdm_slice` slices with the installed ElegooSlicer/OrcaSlicer and reports time, grams per slot, and the slicer's warnings. Fix what it reports before the user prints. A warning about settings the project does not list as changed means the slicer's window would print something else: repair the project with `fdm_save`, or with `fdm_settings nozzle` and `keep` when the listed values are not wanted.
7. `fdm_islands` checks every layer of the G-code for pieces printed in the air. Those with 1 mm³ or more hanging on them need a support (`fdm_paint` with `supports: "enforce"` there) or a changed model; tell the user where they are. Smaller ones are crumbs. For a vase expect `split_layers` 0 and few `layers_with_travels`.
8. `fdm_layer` with `output: "inline"` shows one layer of the G-code (`index` from 0 or from the top, or height `z`), every line as wide as it is printed. Look at the first layer, and at layers with thin details, inlays, or bridges. `pieces` with one entry means the layer holds together; an entry with `held: false` is printed in the air. Only the first layer of an island says so, because the next one touches it: use `fdm_islands` to find them. `show: "kinds"` colours walls, infill, and supports; `show: "pieces"` finds the loose ones.
9. Slot N prints as tool T(N-1); the printer maps tools to CANVAS trays when the print starts.

## Painting a figure

Paint with few calls, each carrying many ops: `fdm_paint` applies `ops` in order (later over earlier) with one file read and one write. Never send one call per small box.

1. `mesh_info` lists the shells: separate pieces (eyes, buttons) paint whole with `shell: N`.
2. `mesh_render` with `view` front (then back, left, right), `size` 1024, `grid` 10, `output: "inline"`. Read the frame line in the notes; pass the same `origin` and `mm_per_px` to every later render of that view so pixels line up.
3. Draw each colour region as a `polygon` in that view (plate mm read off the grid: front u = X, v = Z), or in pixels with `frame` set to the render's frame. The default `depth: visible` paints only what the view sees. With four views, set `max_angle` about 50 so each face is painted from the view it faces.
4. For many regions, draw a label PNG over the render (one flat colour per slot, no antialiasing) and paint it with one op: `{view, image, frame, palette: {"#c8102e": 4, ...}}`.
5. Small round parts: `sphere`, `ellipsoid`, `cylinder` (a capsule along a segment). Flat areas bounded by creases: `fill` with a `seed` point. Recolour: `{slot: 4, only: [3]}`. Erase: slot 0.
6. Check before writing: `mesh_render` with `paint: [ops]` previews them. After painting, `{despeckle: 2}` removes specks; `fdm_info` lists the surface per slot and remaining specks.
7. In `script_run`, keep the project in memory: the first call reads the file with `output: "mem:fig"`, later calls use `input: "mem:fig", output: "mem:fig"`, `mesh_render` reads `mem:fig` too, and `fdm_save` writes the file once (`fdm_slice` slices `mem:fig` directly). Unsaved memory projects are lost when the run ends; save at milestones. `timeout` (seconds) raises the 300 s limit of a long run.

## Scripts

`script_run` with `code` runs Rhai where every tool is a function: `resin_slice(#{ input: "a.stl" })`. Use it to batch work in one call. Before writing a script, call `script_reference` for the index, then with `object` for each tool or type you will use: exact signatures, argument types, and the fields of the result; `script_api` has the guide pages.
