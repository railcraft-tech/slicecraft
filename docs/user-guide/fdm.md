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
3. Else, with ElegooSlicer or OrcaSlicer installed: the stock presets for `--nozzle` (0.2, 0.4, 0.6, 0.8; default 0.4) and `--process` (default: the nozzle's Standard). slicecraft flattens the presets and has the slicer itself make the project settings, so every derived setting is right. The bed plate is `fdm.bed_type` in `slicecraft.yaml`, else the printer preset's default.
4. Else no settings: open the file with the printer and filaments chosen in the slicer.

`--filament MATERIAL:COLOR[:PRESET]` per slot, in order. With a template, slot i keeps the template's slot i preset and settings; only the colour and material change unless a preset is named. A material that does not match the slot's preset is a warning. With stock presets, a slot without a preset gets `Elegoo <MATERIAL> @ECC2`.

The prime tower is moved onto free bed when, where the settings put it, its estimated footprint would leave the bed or meet an object (the slicer's GUI does this itself; its command line refuses the plate instead).

### Warnings

Every report lists what to look at before slicing: objects off the bed or in the purge area or tower, floating objects (an inlay that should be a part), objects overlapping on the bed, objects with no printed part, and slots without a filament.

### What the slicer's window trusts

The window of ElegooSlicer and OrcaSlicer does not simply take a project's values. A project names its presets and lists the settings it changed (`different_settings_to_system`); a setting that differs but is not listed is replaced by the preset's value when the project is opened, without a message. slicecraft keeps the list: every write compares the project with the presets of the installed slicer and lists what differs, and reports print it as `changed from the presets`.

`fdm info` and `fdm slice` warn when a project differs in settings it does not list, as projects made by slicecraft before this did. Two ways to repair one:

- `fdm save old.3mf -o new.3mf` (any write does it) keeps the values and lists them.
- `fdm settings old.3mf -o new.3mf --nozzle 0.4 --keep wall_loops spiral_mode` goes back to the stock presets and carries over the settings you name. Prefer this one for projects made before slicecraft took a preset's parents from its own maker: they hold values from other makers' presets (accelerations, line widths, printer limits), which `fdm info` now shows as changes.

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

- `fdm info` shows the key settings (nozzle, layer height, walls, infill, supports, prime tower, ironing, bed), every object and part with its slot, type, and overrides, painted triangles, every setting that differs from the presets, and warnings. `--diff` lists the settings that differ from another project.
- `fdm settings` keeps objects, parts, slots, types, paint, and overrides, and replaces or changes the settings. Stock presets replace every setting; `--keep enable_support support_type` carries chosen ones over. Filament presets that came inside the project but are not installed in the slicer fall back to the stock preset for their material, with a warning. Purge volumes follow the filament colours, as the slicer computes them, unless the project had its own between unchanged colours.
- `--set spiral_mode=1` is all a vase needs: the slicer itself then takes one wall, no infill, and no top layers. Turn supports and the prime tower off when the project has them on.
- `fdm edit` targets are `OBJECT` or `OBJECT/PART` by index or name. Renames apply first; other targets may use old or new names. Removals apply last.
- `--add OBJECT+=FILE` takes the file in the frame of the object's own source file, so an inlay exported with the body lands in place wherever the object was arranged; `--frame plate` takes plate coordinates instead. Part groups in `fdm project` do the same in one call.
- `--set` per object or part takes process settings only; printer and filament settings (nozzle, temperatures, filament keys) are refused there and belong in `fdm settings --set`.
- Painting uses the slicers' own colour-painting code; triangles crossing a region's edge are split in the paint code down to `--subdivide` mm, never in the mesh, also over earlier paint, so two regions that meet leave no seam.
- `mesh render` draws a project in its filament colours, split paint included.

## Size and scale

```text
slicecraft mesh size enclosure.3mf
slicecraft mesh scale enclosure.3mf -o big.3mf --target Lid --height 25
slicecraft mesh scale enclosure.3mf -o half.3mf --scale 50% --arrange
slicecraft mesh scale enclosure.3mf -o logo.3mf --target "Lid/1" --scale 120%
```

- `mesh size` lists the plate's size, each object's size and the scale its transform holds (what the slicer shows as Scale), and each part's size and type. It reads only vertices.
- `mesh scale` scales through transforms: objects through their placement, which the slicer shows as their scale, parts through their own matrix. Meshes and paint stay as they are. An object keeps its footprint's middle and stays on the bed; a part grows about its centre (`--pivot bottom` or `center` changes that), and an object that stood on the bed is put back on it.
- Without `--target` the whole plate scales as one group, and objects move apart or together with it; `--arrange` arranges them afterwards. With several targets each is scaled alone; `--together` scales them as a group.
- The report lists each target's size before and after, the plate warnings, and a prime tower that had to move.
- A project whose meshes are in one object file each, numbered as slicecraft and the slicers usually save them, is written without reading its triangles: the meshes are copied as they are, so scaling a 46 MB figure takes about half a second. Plate pictures are then left out until the slicer saves the project. Other files (a CAD 3MF with every mesh in one model, instanced objects) are read and written in full.

## Paint a figure

`fdm paint` takes a list of ops (`--op JSON`, repeated; `ops` over MCP), applied in order, later over earlier, in one read and one write. Each paint op has `slot` (0 erases) and a selection; everything given must hold:

| Selection | Paints |
|---|---|
| `z: [FROM, TO]`, `box: [X0,Y0,Z0,X1,Y1,Z1]`, `facing` | Bands, boxes, tops |
| `sphere: [X,Y,Z,R]`, `ellipsoid: [X,Y,Z,RX,RY,RZ]`, `cylinder: [X0,Y0,Z0,X1,Y1,Z1,R]` | Eyes, buttons, straps, sleeves |
| `view` + `polygon: [[u,v], ...]` | A shape drawn in the front, back, left, right, top, or bottom view (front: u = X, v = Z), on what that view sees (`depth: visible`, the default), or through (`depth: through`), or in `depth_range` |
| `view` + `image` + `palette` + `frame` | A label picture over a `mesh render` frame: each palette colour paints its slot |
| `shell: N`, `shell_at: [X,Y,Z]` | One separate piece (`mesh info` lists the shells) |
| `fill: {seed: [X,Y,Z], max_angle, seed_angle}` | A bucket fill over the surface, stopped by creases, by bending away from the seed, and by other slots |
| `only: [S]`, `except: [S]` | Over these slots only, or never over them; alone, `{"slot": 4, "only": [3]}` recolours |

Other ops: `{"despeckle": 2}` gives islands under 2 mm² the slot around them; `{"slot": 3, "grow": 0.4}` and `{"slot": 3, "shrink": 0.4}` move a slot's border over the surface.

```text
slicecraft mesh render fig.3mf --view front --size 1024 --grid 10 -o front.png
# frame: front view, 1024x1024 px, 0.1664 mm/px, origin [39.773, 160.227]; ...
slicecraft fdm paint fig.3mf -o painted.3mf \
  --op '{"slot": 4, "view": "front", "polygon": [[122,128],[150,118],[162,95],[140,78],[118,115]]}' \
  --op '{"slot": 2, "view": "front", "frame": {"origin": [39.773, 160.227], "mm_per_px": 0.1664}, "polygon": [[150,840],[360,840],[360,940],[150,940]]}' \
  --op '{"slot": 3, "fill": {"seed": [125, 125, 11]}}' \
  --op '{"despeckle": 2}'
```

- `mesh render` prints the frame of every picture; `--origin U,V --mm-per-px S` fixes it, so pictures of the same view line up and polygons or label pictures in pixels map to millimetres. `--grid 10` draws labelled millimetre lines to read coordinates off the picture; `--paint JSON` shows ops as if applied, without writing.
- From one view, `depth: visible` paints faces turned towards it (`max_angle`, 89 degrees by default). Four views with `max_angle` about 50 cover a figure all round, each face from the view it faces.
- `fdm info` of a painted project lists the surface per slot and specks under 1 mm², which cost filament changes.

## Supports

The slicer generates FDM supports; slicecraft decides where:

```text
slicecraft mesh info fig.3mf                       # overhangs: area and points that start in mid-air
slicecraft mesh render fig.3mf --view bottom --show overhangs -o o.png
slicecraft fdm settings fig.3mf -o s.3mf --supports tree --support-angle 30 --interface-slot 2
slicecraft fdm paint s.3mf -o s2.3mf --op '{"supports": "block", "box": [60,80,0,90,120,40]}'
slicecraft fdm slice s2.3mf -o fig.gcode           # reports grams of supports, metres per slot
```

- `--supports` is `off`, `normal`, `tree` (under every overhang), or `normal-manual`, `tree-manual` (only where enforced). One object alone: `fdm edit --set "Fig:enable_support=1"`.
- `--support-angle` (support_threshold_angle), `--support-on-plate-only`, `--support-slot` and `--interface-slot` (the slot of the layers touching the model).
- `fdm paint` ops with `supports: enforce | block | none` paint the slicer's support brush with any selection (`seam` likewise paints the seam). `mesh render --show supports` draws it, enforced green and blocked red.
- `fdm info` warns about objects with overhangs while supports are off, and counts support and seam paint.

In a script, keep the project in memory between calls (`output: "mem:fig"`) and write it once with `fdm_save`: see the scripting guide's [memory page](scripting-api/memory.md).

Export one part, a support blocker for example, with `slicecraft mesh convert project.3mf -o blocker.stl --part 1/2` (`--frame object` for its source file's coordinates). An STL holds printed parts only: with none, `mesh convert` refuses instead of writing an empty file; `--parts all` includes modifiers and blockers.

Every write renders new plate pictures in slot colours, drops G-code made from the old geometry, and notes `Replaced <path>` when the output existed.

## Slice

```text
slicecraft fdm slice enclosure.3mf -o enclosure.gcode
```

Checks the plate first: an object off the bed, or nothing printed, is refused with the objects named, before the slicer runs. Then it runs the installed slicer headless (`SLICECRAFT_SLICER` names the binary if it is not `elegoo-slicer` or `orca-slicer` on `PATH`), adds the thumbnail the printer shows (144 x 144 on the Centauri Carbon 2; a printer from `slicecraft.yaml` names its own), and reports print time, layers, filament per slot in grams and metres, filament changes, and the slicer's warnings (floating regions, for example). A refused plate gives the slicer's reason.

It slices the project's own values. The slicer's window gives the same print only when the project lists its changes (see [above](#what-the-slicers-window-trusts)); a warning says when it does not.

## Look at a layer

```text
slicecraft fdm layer enclosure.gcode 0                       # the first layer
slicecraft fdm layer enclosure.gcode -1 --show kinds         # the last, coloured by walls, infill, supports
slicecraft fdm layer enclosure.gcode --z 12.4 --show pieces  # the one printed at 12.4 mm
slicecraft fdm layer enclosure.gcode 5 --origin 115,130 --mm-per-px 0.02 --grid 2
```

Writes a picture from above, `enclosure-layer-0.png` unless `-o` names it, with every line as wide as it is printed. It is framed on the print; `--origin` (the top-left corner, plate mm) and `--mm-per-px` look closer or elsewhere, for example at the prime tower.

The report lists the lines by kind and slot (length, width, grams; what a filament change purges is in no line, so the layers add up to less than the slicer's total), the moves without filament, and the separate pieces the print is in at that height. Lines belong to one piece when their widths meet. Supports, skirt, brim, and prime tower are not counted and do not join pieces. Several pieces are normal for several objects or for legs and arms; a piece that rests on nothing in the layer below, nor on a support under it, is printed in the air, and gets a warning (`--show pieces` draws it red). The layer after it rests on it and gets none, so look for such places with `fdm islands`.

It reads G-code from ElegooSlicer, OrcaSlicer, BambuStudio, and PrusaSlicer. The file is read from its start for every layer, about a second for 100 MB; to check them all, use `fdm islands`.

## Find what is printed in the air

```text
slicecraft fdm islands enclosure.gcode
```

Checks every layer in one reading (about two seconds for 100 MB) for islands: pieces that rest on nothing in the layer below, nor on a support. The report lists islands by descending hanging volume, with each island's layer and position. One with 1 mm³ or more is worth a look, and a support (`fdm paint` with `supports: enforce`) or a changed model. Less is a crumb or a hair, of which a detailed figure can have hundreds.

Use `--limit N` to shorten the list or `--limit 0` for totals only. Text lists up to 12 islands and JSON lists up to 100. Totals cover the whole print, including the number of layers split into pieces and the number with travel moves. A vase should be one piece everywhere, with travels only in its bottom layers and the last one.

## Thumbnails for G-code sliced elsewhere

```text
slicecraft fdm thumbnail plate_1.gcode --model enclosure.3mf
```

This edits the G-code file it is given.

## Which tray prints which slot

The CANVAS tray for each tool is chosen when the print starts (the printer's screen, or the start request), not stored in the file.
