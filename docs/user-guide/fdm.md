# Multi-colour FDM

The Elegoo Centauri Carbon 2 prints up to four filaments from the CANVAS unit. ElegooSlicer or OrcaSlicer slice; slicecraft builds and edits their project files, and, when one of them is installed, gets presets from it and slices with it.

## Build a project

```text
slicecraft fdm project \
  "Lid=lid.stl@1 + label_white.stl@2 + label_yellow.stl@3 + label_red.stl@4" \
  "Bottom=bottom.stl@1 + logo.stl@2 + screws.stl:support_blocker" \
  --nozzle 0.4 --filament PLA:#1A1A1A PLA:white PLA:#F2C200 PLA:#D02020 \
  -o enclosure.3mf
```

- Each argument is an object. `FILE[@SLOT][:TYPE]` alone is one object per object in the file. `NAME=PART + PART ...` is one object made of parts: meshes in one coordinate frame (a body and its inlays, a modifier, a support blocker) keep their positions relative to each other. `TYPE` is `normal`, `modifier`, `support_blocker`, `support_enforcer`, or `negative`.
- Over MCP, `objects` takes the same as structured data: `[{"name": "Lid", "parts": [{"file": "lid.stl", "slot": 1}, ...]}]`.
- A 3MF saved by a slicer keeps everything about its objects: names, parts, slots, part types, and per-object and per-part settings. What cannot be kept (layer ranges, cut data, per-layer G-code, text emboss data) is listed as a warning.
- Objects are arranged on the 256 x 256 bed as whole objects, centred, clear of the purge area; `--arrange false` keeps coordinates (the bed runs 0..256, not centred on 0).
- Slot N prints as tool `T(N-1)`.

### Where the settings come from

1. `--template saved.3mf`: the print, printer, and filament settings of a project saved from the slicer, custom presets included.
2. Else, the one input 3MF that has settings keeps them.
3. Else, with ElegooSlicer or OrcaSlicer installed: the stock presets for `--nozzle` (0.2, 0.4, 0.6, 0.8; default 0.4) and `--process` (default: the nozzle's Standard). slicecraft flattens the presets and has the slicer itself make the project settings, so every derived setting is right.
4. Else no settings: open the file with the printer and filaments chosen in the slicer.

`--filament MATERIAL:COLOR[:PRESET]` per slot, in order. With a template, slot i keeps the template's slot i preset and settings; only the colour and material change unless a preset is named. A material that does not match the slot's preset is a warning. With stock presets, a slot without a preset gets `Elegoo <MATERIAL> @ECC2`.

The prime tower is moved onto free bed when, where the settings put it, its estimated footprint would leave the bed or meet an object (the slicer's GUI does this itself; its command line refuses the plate instead).

### Warnings

Every report lists what to look at before slicing: objects off the bed or in the purge area or tower, floating objects (an inlay that should be a part), objects overlapping on the bed, objects with no printed part, and slots without a filament.

## Change a project

```text
slicecraft fdm info enclosure.3mf
slicecraft fdm info enclosure.3mf --diff saved.3mf
slicecraft fdm settings enclosure.3mf -o fine.3mf --nozzle 0.2
slicecraft fdm settings enclosure.3mf -o mine.3mf --template saved.3mf
slicecraft fdm settings enclosure.3mf -o t.3mf --set wipe_tower_y=150 --set enable_support=1
slicecraft fdm assign enclosure.3mf -o p2.3mf 0=2 "Lid/1=4"
slicecraft fdm edit enclosure.3mf -o p3.3mf --rename "0=Lid" --set "Lid:ironing_type=top" \
  --set "Bottom:enable_support=1" --type "Bottom/2=support_blocker" \
  --add "Lid+=screw_caps.stl@2" --remove "Bottom/3"
slicecraft fdm paint p3.3mf -o p4.3mf --object Lid --slot 3 --z 10-12 --subdivide 0.5
```

- `fdm info` shows the key settings (nozzle, layer height, walls, infill, supports, prime tower, ironing, bed), every object and part with its slot, type, and overrides, painted triangles, and warnings. `--diff` lists the settings that differ from another project.
- `fdm settings` keeps objects, parts, slots, types, paint, and overrides, and replaces or changes the settings. Stock presets replace every setting; `--keep enable_support support_type` carries chosen ones over. Filament presets that came inside the project but are not installed in the slicer fall back to the stock preset for their material, with a warning.
- `fdm edit` targets are `OBJECT` or `OBJECT/PART` by index or name. Renames apply first; other targets may use old or new names. Removals apply last.
- `--add OBJECT+=FILE` takes the file in the frame of the object's own source file, so an inlay exported with the body lands in place wherever the object was arranged; `--frame plate` takes plate coordinates instead. Part groups in `fdm project` do the same in one call.
- `--set` per object or part takes process settings only; printer and filament settings (nozzle, temperatures, filament keys) are refused there and belong in `fdm settings --set`.
- Painting uses the slicers' own colour-painting code; triangles crossing a band edge are split in the paint code down to `--subdivide` mm, never in the mesh.
- `mesh render` draws a project in its filament colours.

Export one part, a support blocker for example, with `slicecraft mesh convert project.3mf -o blocker.stl --part 1/2` (`--frame object` for its source file's coordinates). An STL holds printed parts only: with none, `mesh convert` refuses instead of writing an empty file; `--parts all` includes modifiers and blockers.

Every write renders new plate pictures in slot colours, drops G-code made from the old geometry, and notes `Replaced <path>` when the output existed.

## Slice

```text
slicecraft fdm slice enclosure.3mf -o enclosure.gcode
```

Checks the plate first: an object off the bed, or nothing printed, is refused with the objects named, before the slicer runs. Then it runs the installed slicer headless (`SLICECRAFT_SLICER` names the binary if it is not `elegoo-slicer` or `orca-slicer` on `PATH`), adds the 144 x 144 thumbnail the printer shows, and reports print time, layers, filament per slot in grams and metres, filament changes, and the slicer's warnings (floating regions, for example). A refused plate gives the slicer's reason.

## Thumbnails for G-code sliced elsewhere

```text
slicecraft fdm thumbnail plate_1.gcode --model enclosure.3mf
```

This edits the G-code file it is given.

## Which tray prints which slot

The CANVAS tray for each tool is chosen when the print starts (the printer's screen, or the start request), not stored in the file.
