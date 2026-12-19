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

1. `fdm_project` — `input: ["body.stl@1", "eyes.stl@2"]`, `filament: ["PLA:#FFFFFF", "PLA:#000000"]`. Objects are arranged on the 256 mm bed away from the purge area and the prime tower. With `template` (a project saved from ElegooSlicer for the CC2) the print and filament settings are copied; without it, open the file in the slicer with the CC2 and 4 filaments chosen.
2. `fdm_info` — check slots and objects.
3. `fdm_assign` — `assign: ["0=2", "Body/Logo=3"]`.
4. `fdm_paint` — colour bands: `z: "10-12", slot: 3, subdivide: 0.5`; tops: `facing: "up"`.
5. Slice in ElegooSlicer; slot N prints as tool T(N-1), and the printer maps tools to CANVAS trays when the print starts.
6. G-code sliced headless has no thumbnail: `fdm_thumbnail` adds the 144 x 144 PNG the printer shows.

## Scripts

`script_run` with `code` runs Rhai where every tool is a function: `resin_slice(#{ input: "a.stl" })`. Use it to batch work in one call. Before writing a script, call `script_reference` (with `object` for one tool or type) for exact function signatures, argument types, and the fields of every result; `script_api` has the guide pages.
