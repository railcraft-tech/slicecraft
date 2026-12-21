# Resin printing

## Slice

```text
slicecraft resin slice model.stl
```

writes `model.goo` for the Elegoo Saturn 4 Ultra 16K. The model is centred on the plate (X = Y = 0 is the LCD centre) and dropped to Z = 0; `--keep-position` keeps its coordinates. All solid parts of a 3MF are sliced together. `--supports medium` (or light, heavy) adds supports first, as `resin supports` does.

- CHITUBOX's `.ctb` is not supported: its current files are encrypted with CHITUBOX's key, which slicecraft does not carry. To print from CHITUBOX, write a project with `resin project` (below) and slice it there.
- `--set key=value` changes a setting; `slicecraft resin settings` lists them with units.
- `--threads N` limits the workers; the default is every core.

The report gives layers, height, an estimated print time, resin volume, weight, and cost, and warns about empty layers (a model floating above the plate or with gaps).

The Saturn 4 Ultra 16K has a tilt vat: lift and retract are written as 0.05 and the second stage as 0 in every file, as its firmware expects. Timing comes from `wait_before_cure`, `wait_after_cure`, and `wait_after_lift`. Its LCD has 14 x 19 µm pixels, so a round part is an ellipse in layer pictures.

## Size and scale

```text
slicecraft mesh size model.stl
slicecraft mesh scale model.stl -o model-120.stl --height 120
slicecraft mesh scale model.stl -o model-big.stl --fit bed
```

`mesh size` gives width, depth, and height in mm, and says whether the model fits the printer (the resin printer from `slicecraft.yaml`, or `--printer`) and the largest uniform scale that does. It reads only the vertices, so a 240 MB STL takes a fraction of a second.

`mesh scale` takes one size: `--scale 1.5` (or `150%`), `--width`, `--depth`, `--height`, `--longest` in mm, or `--fit X,Y,Z` / `--fit bed`. Proportions are kept; only `--scale 1,1,2` changes them. The model stays where it was, standing on the same spot. A binary STL is written record by record without building the mesh.

A model that already has supports from `resin supports` is not scaled as a whole: tips, branches, and the pad would scale too. Scale the model (`--target` its objects), then run `resin supports` again. A slice file (`.goo`) cannot be scaled: scale the model and slice it again.

## Supports

```text
slicecraft resin islands model.stl                  # what starts in mid-air, layer by layer
slicecraft resin supports model.stl -o held.3mf --preset medium
slicecraft mesh render held.3mf --view front -o held.png
slicecraft resin supports model.stl -o held.3mf --set tip_diameter=0.35 --point 12,4,18.5 --remove 0,0,30,3
slicecraft resin slice held.3mf -o model.goo
```

`resin supports` centres the model, lifts it `lift` mm (5) above a pad, and holds it on a tree:

1. Support points: every local minimum (a vertex or flat patch with nothing lower around it), every island slicing finds that has at least `--min-island` mm³ (0.03) hanging on it (what grows from it until it joins held material; a long island gets a point every 5 mm), points along the outlines of overhanging regions, and points every `spacing` mm over downward faces flatter than `overhang_angle` from horizontal, sparser (up to 3 times) on steeper faces up to 75 degrees. A point with solid under it (a dimple in a top face, a shell inside another) is left out. `--point X,Y,Z` adds one; `--remove X,Y,Z,R` keeps automatic points off a face; both are in the input file's coordinates.
2. A head at each point: a cone from a `tip_diameter` contact, reaching `penetration` into the model, `tip_length` long, along the surface normal at most 45 degrees from straight down; where it does not fit, other directions in that cone, a shorter head, then a thinner one; in a narrow gap over the model, a short column with a tip at each end. A point where nothing fits is dropped and listed.
3. The tree, from the highest node down: a branch joins another where their downward cones (`branch_angle` from vertical) meet, shortest legs first, no leg longer than `merge_distance`, if neither path comes within `clearance` of the model; branches thicken as they join and as they get longer, up to `max_diameter`. A branch with nothing to join goes straight down to the pad, steps aside (at most a 15 mm lean), goes down to just above what is in its way and tries again, or stands on the model below with a tip (a branch carrying more than 10 heads looks further aside first). The report lists where branches stand on the model.
4. A chamfered pad under every trunk (`pad_thickness` 0: trunks stand on the plate).

Then model and supports are sliced together for islands; islands that count get points and the tree is built again, while that places more heads (twice at most). The report gives points by kind, trunks, joins, detours, branches standing on the model, support volume, and islands left (0 is the goal, with their positions when not).

Presets: `light` (0.3 mm tips, 2.6 mm apart), `medium` (0.4 mm, 2 mm), `heavy` (0.55 mm, 1.5 mm). `--set` changes any value; the output keeps the model and the supports (an object marked as supports) apart, and running `resin supports` on it again replaces them, the model staying where it was. `lift` must leave room for a head and a foot under the model; settings that make no sense (a tip thicker than its branch, NaN) are refused.

## Cavities

```text
slicecraft mesh info model.stl --cavities
```

slices each object (0.05 mm pixels and layers; `--cavity-resolution` changes both) and lists its cavities: empty space the model closes in on every side. Resin poured in while printing stays trapped there, and CHITUBOX warns about it ("closed cavity", with a button to dig a hole). Each cavity has its volume, centre, box, and size. Specks under 0.01 mm³ (`--min-cavity`) are only counted: they are the rounding of tight creases and print solid. A side of one or two pixels or layers is a crack rather than a hollow.

`resin project` runs the same check on every model with its supports, as it prints, reports it per model, and warns about models that have a cavity (`--no-cavity-check` skips it). Whether to drill a drain hole, fill the hollow, or leave it is decided per print.

## Open it in CHITUBOX

```text
slicecraft resin supports model.stl -o model-supported.3mf
slicecraft resin project model-supported.3mf -o model.chitubox
slicecraft resin project model.stl --supports medium --set exposure=2.5
```

writes `model.chitubox`, a CHITUBOX project, and `model.cfgx`, a CHITUBOX profile. Open the project in CHITUBOX (File > Open) and print or slice it there:

- Every object with printed parts is a model, where it is on the plate (the whole plate centred unless `--keep-position`).
- Supports slicecraft made (`resin supports`, or `--supports` here) are CHITUBOX supports, not a mesh: each tip, pillar, joint ball, and base is one, and the pad is the model's raft, so CHITUBOX shows and edits them as its own. Each tree of supports belongs to the model its tips hold, so it moves with it; a pad shared by several models goes to the one with the most supports.
- Supports from an STL (which welds touching pieces together) or made elsewhere come through as they are, as one support each.

A CHITUBOX project holds no print settings: CHITUBOX keeps them in its profile for the printer. So the settings go into `model.cfgx`, a copy of the installed CHITUBOX profile for the printer (found in `~/.local/share/chitubox2_0`, or `$SLICECRAFT_CHITUBOX_CONFIG`) with the settings slicecraft slices with (the printer's, `slicecraft.yaml`'s, then `--set`) in a material named `slicecraft`. Import it once with Settings > Import Profile and pick the material `slicecraft`; import it again after changing settings. slicecraft never changes CHITUBOX's own files. Without CHITUBOX installed, give a profile exported from CHITUBOX with `--profile-template`; `--profile none` writes none. Settings CHITUBOX cannot take as they are (anti-aliasing 16 where it offers 2, 4, and 8) are noted in the report.

The report lists every model with its position, size, and supports by kind, and warns about models in mid-air without supports and about a print that does not fit the plate.

## Look at a slice file

```text
slicecraft resin info model.goo
slicecraft resin info model.goo --layers --format json
slicecraft resin layer model.goo 120 -o layer-120.png
slicecraft resin layer model.goo -1 -o top.png --crop auto --step 2
slicecraft resin preview model.goo -o preview.png
```

These read GOO v3 from any slicer. A full 16K layer PNG is 15120 x 6230; `--crop auto` keeps the lit area and `--step N` keeps every N-th pixel.

## Change a slice file

```text
slicecraft resin edit model.goo -o model-2.5s.goo --set exposure=2.5
```

Each layer is decoded and encoded again. Exposures are recomputed from the settings unless `--keep-layer-exposure`. The layer height cannot change.

## Settings

| Key | Unit | |
|---|---|---|
| `layer_height` | mm | |
| `bottom_layers`, `transition_layers` | layers | the transition steps exposure linearly from bottom to normal |
| `exposure`, `bottom_exposure` | s | |
| `wait_before_cure`, `wait_after_cure`, `wait_after_lift` (and `bottom_…`) | s | rests |
| `light_off_delay`, `bottom_light_off_delay` | s | older firmware; zeroed when waits are set |
| `lift_height`, `lift_speed`, `lift_height2`, `lift_speed2`, `retract_speed`, `retract_height2`, `retract_speed2` (and `bottom_…`) | mm, mm/min | ignored on tilt vats |
| `light_pwm`, `bottom_light_pwm` | 0–255 | |
| `anti_aliasing` | 1, 2, 4, 8, 16 | grey levels on edge pixels |
| `resin_price_per_litre`, `resin_density` | | for the cost and weight estimate |
