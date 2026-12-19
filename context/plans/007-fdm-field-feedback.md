# FDM field feedback (2026-12-19)

An agent built a real four-colour enclosure for the Centauri Carbon 2 with slicecraft over MCP and could not finish with slicecraft alone. The full report is summarised here; each item has the change that answers it. The job: a lid and a bottom, each one object made of co-registered parts (a body plus flush inlays on other slots, and a support blocker), with the settings of a user-tuned slicer project.

The acceptance test for this plan is the real slicer: ElegooSlicer 2.4.2 is installed at `/opt/elegoo-slicer`, and its command line slices a project in seconds. Every project the FDM tools write must load and slice there.

## Items

| # | Report | Change |
|---|---|---|
| 1 | `fdm_project` makes one object per file; inlays need one object with several parts | Part groups: `"Lid=Pokrywa.stl@1 + Pokrywa_wklad_bialy.stl@2 + blocker.stl:support_blocker"`, and a structured `objects` argument. Parts keep their relative positions; arrange and drop move the whole object |
| 2 | A 3MF input loses object and part names, slots, and subtypes; a support blocker becomes a printed solid | 3MF inputs are read as projects (`orca::read`): names, slots, subtypes, and every other object and part metadata entry (per-object and per-part setting overrides, `source_*`) survive. Input files that cannot be carried over (layer ranges, cut data, per-layer G-code) are reported as warnings |
| 3 | No way to put another project's settings on an existing project | `fdm_settings`: objects, parts, and paint unchanged; settings from a template or from stock presets |
| 4 | `filament` with `template` puts the slot-1 preset on every slot | Slot i keeps template slot i's preset and per-filament values; `filament` changes only colour and material. A material that differs from the template slot's type is a warning. Slots beyond the template copy slot 1, with a warning |
| 5 | No nozzle choice | `nozzle` (0.2, 0.4, 0.6, 0.8) and `process` on `fdm_project` and `fdm_settings`. Without a template the settings are built from the slicer's stock presets (below). `printers_show` lists the nozzles and their presets |
| 6 | `fdm_info` shows preset names only | `fdm_info` reports key settings (nozzle, layer height, walls, infill, supports, prime tower, ironing, bed type), per-object and per-part overrides, and with `diff` the settings that differ from another project |
| 7 | No geometry warnings | `warnings` in every FDM report: objects off the bed or in the purge area, floating objects, objects overlapping in XY, objects with no printed part, slots without a filament |
| 8 | Co-registered files cannot be arranged together | Answered by part groups (#1) |
| 9 | `mesh_render` of a project ignores slots | A 3MF is read as a project and drawn in its filament colours (parts, objects, paint) |
| 10 | No part-level editing | `fdm_edit`: rename objects and parts, change a part's type, remove a part, add a part from a file, set per-object and per-part settings |
| 11a | An existing output is overwritten silently | Every command that writes a file notes `Replaced <path>` when it existed |
| 11b | No slicing or estimate | `fdm_slice`: runs ElegooSlicer or OrcaSlicer headless on a project, adds the 144 x 144 thumbnail, and reports time, filament per slot, filament changes, and the slicer's warnings |
| 11c | Thumbnails | New plate pictures are rendered in slot colours (already so); kept as is |

## Stock presets

A new adapter crate, `crates/orca`, knows an installed ElegooSlicer or OrcaSlicer:

- Location: `SLICECRAFT_SLICER` (the binary), else `elegoo-slicer`, `orca-slicer` on `PATH`; resources from `SLICECRAFT_SLICER_RESOURCES`, else next to the binary (`/opt/elegoo-slicer/resources`), with the user's updated system profiles (`~/.config/ElegooSlicer/system`) and user presets (`~/.config/ElegooSlicer/user/default`) searched first.
- `Profiles`: presets by name from `<Vendor>.json` indexes and the user directories, flattened through `inherits` (child keys win).
- `application::fdm::settings::project_config` builds `project_settings.config` from a machine, a process, and one filament preset per slot: printer and process keys as they are, filament keys as one entry per slot, `filament_colour`, `filament_ids`, `inherits_group`, `different_settings_to_system`, `flush_volumes_*`, and the `*_settings_id` names. Keys the presets do not set are left out, so the slicer fills its code defaults exactly as when it loads the same system preset.
- A filament spec is `MATERIAL:COLOR[:PRESET]`; without a preset, `Elegoo <MATERIAL> @ECC2` for the CC2, else the machine's default filament.
- Without a template and without an installed slicer, the project has no settings (as before), and a warning says so.

The printer catalog gains the CC2's nozzles with their stock printer and default process presets.

## Headless slicing

`fdm_slice` runs `<slicer> --slice 0 --outputdir DIR PROJECT` with a timeout, reads `result.json`, moves `plate_N.gcode` to the requested output, adds the thumbnail, and parses the G-code footer (`estimated printing time`, `filament used [g]/[mm]`, `total filament change`, `total layers count`) into a report. A failed slice reports the slicer's error and exit code. The `orca` crate implements an `FdmSlicer` port.

## Ports and layers

- `application::ports::FdmSlicer`: `profiles` (find and flatten presets), `slice` (run headless).
- `domain::fdm::gcode`: footer parsing (pure).
- `domain::scene`: `Object.settings` and `Part.settings`, the metadata entries the slicer keeps per object and part.
- `application::fdm`: part-group specs, edits, warnings, settings normalisation, project config from presets.

## Status

Implemented 2026-12-19. Where the implementation differs from the text above, the implementation wins, for these reasons found by slicing with the real ElegooSlicer 1.5.3.5 command line:

- **`Application`.** Projects written by slicecraft said `OrcaSlicer-2.2.0`. ElegooSlicer reads that as a newer version than its own (1.5) and refuses the file ("Unsupported 3MF version"). Every project `fdm_project` wrote before this plan was unreadable by ElegooSlicer's command line. Projects now say what the installed slicer's own projects say (`ElegooSlicer-1.5.3.5`, from `~/.config/ElegooSlicer/ElegooSlicer.conf`), or `ElegooSlicer-1.0.0.0` without one. A carried `OrcaSlicer` version tag is dropped: it overrides the check.
- **Stock settings.** Assembling `project_settings.config` from flattened presets (the first design) produced a file the slicer loaded but would not slice: it derives keys the presets do not hold (`filament_map`, extruder variant and id lists, per-extruder lists). The slicer now makes the config itself: slicecraft writes the flattened presets and a small box, runs `--load-settings`, `--load-filaments`, and `--export-3mf`, and takes the config from the result (about 2 s). ElegooSlicer 1.5 refuses to load a plain 10 mm cube STL for this; a 20 x 15 x 10 mm box works.
- **Prime tower.** With stock presets the tower stands at Y 220. At 0.10 mm layers and four slots it is about 65 mm deep, so it leaves the bed, and the command line refuses the plate ("G-code in unprintable area of multi-extruder printers"); the GUI moves it by itself. `check::fit_prime_tower` estimates the footprint (the volume formula times 1.55, measured at 0.10 and 0.12 mm layers) and moves the tower to free bed, with a warning. `fdm_settings` gained `set` (project settings by key) to place it by hand, and `fdm_slice` explains this refusal.
- **Edit targets.** Renames apply first; later targets may use the old or the new names.
- **Diff.** Keys set in only one project are counted, not listed, in the human report: a stock config leaves several hundred keys to the slicer's defaults.

### Acceptance runs

All with the reporting agent's files in `~/Pobrane/longfred-obudowa-pla`, each sliced by `fdm_slice`:

| Run | Result |
|---|---|
| Lid and bottom as part groups from the STLs, user template, four colours | One object per piece with its inlays; slot i keeps preset i (czarny, bialy, zolty, czerwony); 148 layers, 78 g over four slots, thumbnail after the header |
| The slicer-saved 3MF as input, `arrange: false` | Names, per-part slots, and the support blocker kept; settings kept from the input; slices |
| `fdm_settings` with stock 0.2 mm presets and four filaments | Tower moved to Y 185; 178 layers at 0.10 mm, 63 g; the slicer's "floating regions" warning reported (the stock process has supports off) |
| `fdm_edit`: renames, per-object supports and ironing, a per-part wall count, an added modifier, a part made negative, a part removed | Slices; time and filament changes move as expected |
| Separate inlay STLs as objects with `arrange: false` | Warnings: off the bed, overlapping, floating 12.6 mm |
| `mesh_render` of the project | Labels in their slot colours |

## Review (2026-12-19)

Fable 5.2 reviewed the whole project after this plan: 21 findings, 2 high. It confirmed the GOO and encrypted CTB layouts against the format references, the rasteriser against brute-force coverage (1200 random cases, no mismatch), and the longfred round trip. All findings were fixed the same day:

| # | Finding | Fix |
|---|---|---|
| 1 | `mesh_transform`/`mesh_convert` on a slicer project renumbered objects but kept the old `model_settings.config`: names, slots lost, a support blocker printed | Every 3MF read goes through `orca::read`; `mesh_transform` writes a 3MF as a project |
| 2 | An input could be overwritten through `..`, a symlink, the template, or a missing check | `refuse_overwrite` by device/inode and canonical path, for every file a command reads, pictures included |
| 3 | Paint sampled corners and centre: a band narrower than the triangles painted nothing, or half the walls | Coverage from the triangle's extent; partly covered triangles are always split (default edge: a quarter of the band) |
| 4 | `assign`/`paint` did not refit the prime tower; paint did not count as slot use | Both refit; `slots_used` includes paint |
| 5 | A model ending in the lower half of its last layer got an empty top layer and a false warning | Layers exist where their cut is inside the model; cuts are clamped below the top |
| 6 | The CTB readers dropped bottom waits; `resin_edit` reset them | Read from layer 0's definition (encrypted, and plain v4+); GOO `DelayMode` counts bottom waits |
| 7 | `mesh_info`, `resin_slice`, and STL export counted blockers and modifiers | Solid parts only, through #1 |
| 8 | A damaged header could allocate gigabytes and abort the MCP server; a bad AES offset panicked | Sizes and offsets bounded by the file length; checked AES region |
| 9 | Support, seam, fuzzy-skin painting dropped | Carried as they are |
| 10 | Slots beyond the project's filaments accepted; paint not checked | Slots bounded by the filament count; warnings include paint |
| 11 | A named preset left `filament_type` as the spec's material | The preset's type, with a warning on mismatch |
| 12 | An unsupported output extension truncated an existing file | Format resolved first; write to a temporary file and rename |
| 13 | Script file functions followed symlinks out of the directory | Canonical check; docs say tool arguments are paths as on the CLI |
| 14 | A panicking worker hung the slice | `catch_unwind`, reported as an error |
| 15 | Per-filament keys missed by the static list | Also the slicer's filament preset keys and lists of the old slot count; `filament_self_index` and `filament_multi_colour` rebuilt |
| 16 | Plate metadata and `printable="0"` lost | Kept; extra plates are a warning |
| 17 | `readOnlyHint` on tools that write a PNG | Not read-only |
| 18 | Script timeout and budget do not cover tool calls | Documented |
| 19 | Tool changes counted twice (`M6211` and `T`) | `M6211` when present, else `T` |
| 20 | `-o inline` ignored `--cwd`; `-o x.goo --file-format ctb`; skills note; empty and NaN meshes; empty parts | Fixed each |
| 21 | CTB over 4 GiB; GOO `DelayMode`; `resin_edit` on one thread | Refused; fixed; `resin_edit` runs through the pipeline (1600 layers 1.14 s → 0.24 s) |

Not checked by the review, and still open: files on a real printer, plain CTB from Chitubox, files over 4 GiB, the ElegooSlicer GUI, and OrcaSlicer itself.
