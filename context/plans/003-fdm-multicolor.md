# Multi-colour projects for the Centauri Carbon 2

The Elegoo Centauri Carbon 2 is a CoreXY printer (256 mm cube, 0.4 mm hardened nozzle, 350 °C) with the four-slot CANVAS unit. ElegooSlicer (an OrcaSlicer fork) slices for it; OrcaSlicer ships the same profiles. slicecraft prepares the slicer's input — a project 3MF with objects, parts, and painted triangles on filament slots — and post-processes its output. The reference is `context/knowledge-sources/fdm-3mf.md` (not committed).

## How colours reach the printer

1. In the project, slot N is filament N. An object has a default slot (`extruder` in `model_settings.config`), a part can override it, and painted triangles override both.
2. The slicer emits filament N as tool `T(N-1)` and changes filament with `M6211` blocks wrapped in `SET_CONDITION A=WIPE_TOWER`.
3. When the print starts, the start request's `slot_map` tells the printer which CANVAS tray serves each tool. The mapping is not in the 3MF or the G-code. Plan 005 sends it.

## Commands

| Command | Does |
|---|---|
| `fdm project IN... -o out.3mf` | Objects from STL/3MF files (`file.stl@N` puts a file on slot N), filaments from `--filament MATERIAL:COLOR` or `fdm.filaments` in `slicecraft.yaml`, arranged on the bed |
| `fdm info project.3mf` | Printer and process presets, slots, objects and parts with their slots, painted triangles per slot |
| `fdm assign project.3mf -o new.3mf 0=2 Body/Logo=3` | Objects and parts on slots, by index or name |
| `fdm paint project.3mf -o new.3mf --slot 3 --z 10-12 --subdivide 0.5` | Paint by height band, box, and/or facing (up, down, side) |
| `fdm thumbnail plate.gcode --model project.3mf` | Insert the 144 x 144 PNG block the printer shows |

## The project file

Written by `formats::orca::write` with `threemf::write(Layout::Split)`:

- `3D/3dmodel.model` holds one component object per scene object, with `p:path` into `3D/Objects/object_N.model`, BBS ids (an object's parts take ids before the object), and BBS-style UUIDs. `Application` is `OrcaSlicer-2.2.0` and `BambuStudio:3mfVersion` is 1, which makes all three slicers load the project metadata.
- `Metadata/model_settings.config`: per object `name` and `extruder`, per part `name`, `matrix` (4x4 row-major), `source_volume_id`, `extruder` for multi-part objects, `subtype`; one plate with every object instance; `assemble` items.
- `Metadata/plate_1.png` (512²) and `plate_1_small.png` (128²), rendered by slicecraft with each triangle in its filament colour.
- `Metadata/project_settings.config` only when there is one to start from: a `--template` project saved by the slicer for the CC2, or the input project. Its per-filament lists (`filament_*` and the known per-filament keys) are resized to the slot count, `filament_colour`, `filament_type`, and `filament_settings_id` are set, `flush_volumes_matrix` becomes N² (old values kept, 280 elsewhere), and `inherits_group` / `different_settings_to_system` get N filament entries.
- Every file the slicer made from the old geometry is dropped: `plate_N.gcode`, `.md5`, `plate_N.json`, `slice_info.config`, pick/top/no-light pictures, `filament_sequence.json`.
- Everything else in an input project is kept as it was.

Without a template the project has no slicer settings. The report says to open it with the CC2 printer and N filaments selected; objects keep their slots.

## Arrange

Shelf packing from the front-left with 5 mm spacing, biggest depth first, inside a 5 mm margin. Keep-outs: the CC2 purge/wiper area (246–256 x 0–20) and the prime tower (165–205 x 215–256). Objects that do not fit are reported. `--arrange false` keeps positions.

## Painting

`fdm paint` writes the slicer's own paint trees (`domain::fdm::paint`): a triangle wholly in the region becomes a leaf; one crossing the region's edge is split at midpoints in the code (up to 7 levels, down to `subdivide` mm), each leaf painted by its centre. The mesh is never changed, so no T-junctions. Existing whole-triangle paint is kept outside the region; triangles that already have split paint and cross the edge are left alone and counted.

## To check in the slicer

1. ElegooSlicer 1.5 and OrcaSlicer 2.x open a `fdm project` output as a project: objects on their filaments, parts listed, the plate thumbnail.
2. A painted band shows in the colour-painting view and slices into tool changes.
3. With `--template`, the CC2 printer and process are selected and the four filaments have the given colours.
4. A headless-sliced plate with `fdm thumbnail` shows its thumbnail on the CC2 screen.

## Follow-ups

Plan 007 (2026-12-19) did `fdm slice`, flattened stock profiles with nozzle choice, part groups, part editing, and settings re-application; the first two items below are done there.

- `fdm slice`: run ElegooSlicer/OrcaSlicer headless (`--slice 0 --outputdir … --export-3mf`), read `result.json`, add the thumbnail, report time and filament per slot from the G-code footer. Locate the binary from `SLICECRAFT_SLICER`, `PATH`, or the AppImage; run it under `xvfb-run` when there is no display.
- Flattened profiles from the slicer's `resources/profiles/Elegoo` (resolve `inherits`) so a project can carry CC2 settings without a template.
- Paint by image projection (a logo onto a face) and by connected surface (flood fill to a crease angle).
- Instances: read several build items of one object as copies instead of separate objects.
- `gcode info`: layers, tool changes, filament per tool, time.
