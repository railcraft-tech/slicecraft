# Capability test, round 2: changes

The second field report (`008-raw-feedback.md`) ran the whole enclosure job in slicecraft, with no hand editing, and left eight findings. This plan answers each one. The acceptance test stays the same: every FDM project must slice in the installed ElegooSlicer.

| # | Finding | Change |
|---|---|---|
| A | `fdm_edit add` puts parts at plate coordinates, so an inlay added after arranging lands at the STL's own origin, away from its object | Added parts take the object's frame by default: the file's coordinates are the object's source coordinates, so an inlay from the same CAD export lands in place. `frame: "plate"` keeps plate coordinates. The tool description and the docs say so, and point at part groups in `fdm_project` for the one-call way |
| B | `mesh_convert` of an object with only a blocker writes an empty STL and reports success | Writing an STL with no printed part is an error naming the parts it has; `parts: "all"` writes every part, modifiers and blockers included |
| C | No way to export one part | `mesh_convert` takes `part: "OBJECT/PART"` (or `OBJECT`), any part type, in plate or object coordinates (`frame`) |
| D | `fdm_edit set` accepts printer and filament keys per object | Keys the slicer keeps per printer or per filament are refused per object and per part. With a slicer installed they are the keys of its printer and filament presets that are not process keys; without one, a fixed list. Unknown keys stay a warning |
| E | An unknown process lists every printer's presets | Only presets for the printer and nozzle, closest first, at most ten, with "did you mean" |
| F | Tools do not create the output's folder | Every writer creates the output's parent folder |
| G | `fdm_slice` passes an off-bed plate to the slicer, which fails without naming the object | `fdm_slice` runs the plate checks first and refuses a plate with an object off the bed or nothing printed, naming the objects |
| H1 | Warnings from tools do not reach a script's log | A tool's `warnings` are noted in the run's log, as its notes are |
| H2 | Part names: `fdm_project` drops the extension, `fdm_edit add` keeps it | Parts are named after their file, extension included, as the slicer names them; objects after the file without it |
| H3 | An object with no printed part prints `inf` bounds | Its bounds are those of all its parts |
| H4 | Zip entries dated 1980 | Entries carry the time of writing; `ModificationDate` (and `CreationDate` when missing) is set |
| H5 | Stock presets replace every setting | `fdm_settings keep: [...]` carries named settings from the project's old settings onto the new ones |

## Regression tests

The seven tests the report suggests become unit tests where the logic lives: part survival through a project (formats), adding parts in the object frame (application), the empty-STL refusal (cli), refused per-object keys (application), process suggestions (application), output folders (formats), and blocking plate checks (application).

## Status

Implemented 2026-12-19. Verified with the reporting agent's files and the installed ElegooSlicer 1.5.3.5:

| Run | Result |
|---|---|
| `fdm_project` of the lid and the bottom, arranged, then `fdm_edit add` of all four inlays | Every inlay inside its object, no warnings; slices to 5 h 49 min, 148 layers, as the slicer-saved reference (5 h 50 min) |
| `mesh_convert` of a blocker-only project to STL | Refused, naming the blocker; nothing written |
| `mesh_convert --part 1/2` (the blocker) | 1000 triangles, in plate or source coordinates |
| `fdm_edit set Spod:nozzle_diameter=0.6` | Refused as a printer setting |
| `fdm_settings process=<typo>` | "Did you mean '0.12mm Fine @Elegoo CC2 0.4 nozzle'?" and CC2 0.4 presets only |
| A script `fdm_project` into `s/deep/lid.3mf` | The folders are made |
| `fdm_slice` of an off-bed project | Refused before the slicer runs: "[0] Pokrywa spans X -75.0..75.0 ...: off the bed" |
| `fdm_settings nozzle=0.2 keep=[supports]` | Supports kept; the project's user filament presets, not installed in the slicer, fall back to stock with a warning; slices |

One more gap found while verifying: switching a project to stock presets failed when its filament presets were user presets carried inside the project. They now fall back to the stock preset for their material; a preset the caller names explicitly must exist, with "did you mean" when it does not.
