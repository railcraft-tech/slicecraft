# Resin printing

## Slice

```text
slicecraft resin slice model.stl
```

writes `model.goo` for the Elegoo Saturn 4 Ultra 16K. The model is centred on the plate (X = Y = 0 is the LCD centre) and dropped to Z = 0; `--keep-position` keeps its coordinates. All solid parts of a 3MF are sliced together. slicecraft does not add supports: slice a model that already has them.

- `-o model.ctb` or `--file-format ctb` writes encrypted CTB, as Chitubox 1.9.6+ does.
- `--set key=value` changes a setting; `slicecraft resin settings` lists them with units.
- `--threads N` limits the workers; the default is every core.

The report gives layers, height, an estimated print time, resin volume, weight, and cost, and warns about empty layers (a model floating above the plate or with gaps).

The Saturn 4 Ultra 16K has a tilt vat: lift and retract are written as 0.05 and the second stage as 0 in every file, as its firmware expects. Timing comes from `wait_before_cure`, `wait_after_cure`, and `wait_after_lift`. Its LCD has 14 x 19 µm pixels, so a round part is an ellipse in layer pictures.

## Look at a slice file

```text
slicecraft resin info model.goo
slicecraft resin info model.ctb --layers --format json
slicecraft resin layer model.goo 120 -o layer-120.png
slicecraft resin layer model.goo -1 -o top.png --crop auto --step 2
slicecraft resin preview model.goo -o preview.png
```

These read GOO v3 and CTB from any slicer (plain v2–v5 and encrypted). A full 16K layer PNG is 15120 x 6230; `--crop auto` keeps the lit area and `--step N` keeps every N-th pixel.

## Change a slice file

```text
slicecraft resin edit model.goo -o model-2.5s.goo --set exposure=2.5
slicecraft resin edit model.ctb -o model.goo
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
