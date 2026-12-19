---
name: slicecraft
description: Prepare 3D prints with the slicecraft MCP tools. Use when the user wants to slice a model for a resin printer (Elegoo Saturn 4 Ultra 16K, .goo or .ctb), inspect or change a resin slice file, check or transform an STL/3MF, or build a multi-colour project for the Elegoo Centauri Carbon 2 with CANVAS (OrcaSlicer/ElegooSlicer 3MF, filament slots, colour painting).
---

# slicecraft

Every tool takes `cwd`, an absolute directory; other paths are relative to it. Tools never change their input: give a new `output` (except `fdm_thumbnail`, which edits the G-code it is given).

## Resin (Saturn 4 Ultra 16K)

1. `mesh_info` — check the model is closed and fits 211.68 x 118.37 x 220 mm. Fix scale with `mesh_transform` (`step: ["scale=..."]`).
2. `mesh_render` with `output: "inline"` — look at it. Orient with `rotate=X,Y,Z` steps.
3. `resin_slice` — `.goo` by default; `file_format: "ctb"` writes encrypted CTB. Change exposure with `set: ["exposure=2.5", "bottom_exposure=30"]`; `resin_settings` lists the keys.
4. Read the report: empty layers mean the model floats or has gaps. slicecraft does not add supports; for parts that need them, slice a model that already has supports.
5. `resin_layer` with `output: "inline"` and `index` (negative counts from the top) to look at layers.
6. `resin_edit` to change exposure or waits without slicing again, or to convert `.goo` and `.ctb`.

The 16K has a tilt vat: lift and retract are fixed at 0.05 and the second stage at 0. Use the wait times for timing.

## Multi-colour FDM (Centauri Carbon 2, 4 CANVAS slots)

1. `fdm_project`. One object per printed piece: `input: ["Lid=lid.stl@1 + inlay_white.stl@2 + inlay_red.stl@4", "Bottom=bottom.stl@1 + blocker.stl:support_blocker"]`. Meshes that share a frame (inlays, modifiers, blockers) must be parts of one object, never separate objects. A slicer-saved 3MF as input keeps its objects, parts, slots, and types.
   - Settings: `template` (a project the user saved from the slicer, with their presets), or stock presets with `nozzle` (0.2/0.4/0.6/0.8) and `process`. With a template, `filament` only changes colours unless a preset is named (`PLA:#FFFFFF:Elegoo PLA Matte @ECC2`).
   - Read the warnings: floating or overlapping objects mean parts were meant.
2. `fdm_info` to check key settings, parts, and slots; `mesh_render` with `output: "inline"` shows the slot colours.
3. `fdm_edit add` puts a file's meshes into an object in that object's source frame (inlays exported with the body land in place even after arranging). `fdm_edit` for per-object settings (`set: ["Lid:ironing_type=top"]`), part types, renames, adding or removing parts; `fdm_assign` for slots; `fdm_paint` for colour bands (`z: "10-12", subdivide: 0.5`) or tops (`facing: "up"`).
4. `fdm_settings` to put other settings on a finished project (another template, another nozzle, `set: ["enable_support=1"]`).
5. `fdm_slice` slices with the installed ElegooSlicer/OrcaSlicer and reports time, grams per slot, and the slicer's warnings. Fix what it reports before the user prints.
6. Slot N prints as tool T(N-1); the printer maps tools to CANVAS trays when the print starts.

## Scripts

`script_run` with `code` runs Rhai where every tool is a function: `resin_slice(#{ input: "a.stl" })`. Use it to batch work in one call. Before writing a script, call `script_reference` (with `object` for one tool or type) for exact function signatures, argument types, and the fields of every result; `script_api` has the guide pages.
