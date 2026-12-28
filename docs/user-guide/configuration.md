# slicecraft.yaml

The project file: an optional file in the working directory (the `cwd` every MCP tool takes). Every key is optional; unknown keys are refused. A broken file fails every command that reads it (anything that picks a printer, resin settings, filaments, or a named script) with the key that is wrong, for example ``slicecraft.yaml printers.my-saturn: unknown field `tilt_secs` ``.

```yaml
printers:                      # your own printers; see below
  my-saturn:
    base: saturn4-ultra-16k
    tilt_seconds: 4.2
resin:
  printer: saturn4-ultra-16k   # resin_slice default
  format: goo                  # goo, the only format
  settings:                    # over the printer's defaults; --set wins
    exposure: 2.4
    bottom_layers: 6
    wait_before_cure: 1.5
fdm:
  printer: centauri-carbon-2
  bed_type: Textured PEI Plate # the plate new projects use; else the printer preset's default
  filaments:                   # slots 1, 2, 3, ... each once, in any order
    - { slot: 1, material: PLA, color: "#FFFFFF" }
    - { slot: 2, material: PLA, color: black }
    - { slot: 3, material: PETG, color: "#E02020", preset: "Elegoo PETG @ECC2" }
scripts:
  batch:
    file: scripts/batch.rhai
    description: Slice every model in models/
library:                       # online model libraries; see library.md
  output: models               # library_fetch puts models under models/<provider>-<id>
  cache_hours: 24              # how long library_files answers from cached replies
```

## printers

Printers defined here work wherever a printer id does: `resin.printer`, `fdm.printer`, and the `printer` argument of `resin_slice`, `resin_settings`, `fdm_project`, `mesh_size`, and `mesh_scale`. `printers_list` lists them with `source: project`. The key is the printer's id: lowercase letters, digits, and `-`, not a built-in id, and not repeated. Printers are listed in the file's order, after the built-in ones. Sizes are checked when the file is read: volumes and plates 1 to 2000 mm, pixels 0.001 to 1 mm, nozzles 0.05 to 5 mm and each listed once, keep-outs on the bed.

The fields are those `printers_show --format json` prints, written flat: `type` and the machine fields sit next to `vendor` and `model`.

### Starting from a built-in printer

`base` names a built-in printer. The entry starts from it and changes only what it gives: maps (`plate`) merge key by key, lists (`nozzles`, `formats`, `thumbnails`, `keepouts`) are replaced whole.

```yaml
printers:
  my-saturn:
    base: saturn4-ultra-16k
    model: Saturn 4 Ultra 16K (our unit)
    tilt_seconds: 4.2
    settings: { exposure: 2.6 }
  cc2-single:
    base: centauri-carbon-2
    model: Centauri Carbon 2 (no CANVAS)
    filament_slots: 1
```

`type` may be left out; when given it must be the base's.

### A resin printer

```yaml
printers:
  mars5-ultra:
    type: resin
    vendor: Elegoo
    model: Mars 5 Ultra
    plate: { width_px: 9024, height_px: 5120, pixel_mm: [0.018, 0.018], height_mm: 165 }
    machine_name: ELEGOO Mars 5 Ultra
    formats: [goo]
    mirrored: true
    tilt_vat: true
    tilt_seconds: 3
    settings: { exposure: 2.2, bottom_layers: 5 }
```

| Field | Meaning |
|---|---|
| `plate` | LCD pixels along X (the long side) and Y (at most 65535 for `.goo`), pixel pitch in mm along X and Y, build height in mm. `mirror_x`/`mirror_y` mirror the image while rasterising; printers that only flag a mirrored LCD in the file leave them out |
| `machine_name` | Written into the file; some firmware checks it, and `.goo` holds at most 31 bytes. `resin_edit` finds the printer by it: `resin.printer` (else the default) when it matches, else the first project printer listed with that name, else a built-in one |
| `formats` | `goo` (CHITUBOX `.ctb` is not supported) |
| `mirrored` | The LCD shows the image mirrored; the file carries a flag |
| `tilt_vat` | The vat tilts to peel: every lift and retract is set to 0.05 and second stages to 0, after `settings`. A `base` with a tilt vat and `tilt_vat: false` starts from the standard lifting motion instead |
| `tilt_seconds` | One tilt peel cycle, for print time estimates |
| `settings` | Over the base's settings (or the standard resin defaults), with the names, units, and limits `resin_settings` lists. `resin.settings` and `set` still apply on top |

### An FDM printer

```yaml
printers:
  my-printer:
    type: fdm
    vendor: Generic
    model: 220 mm bed
    volume: [220, 220, 250]
    nozzle_diameter: 0.4
    nozzles:
      - { diameter: 0.4, printer_preset: "My Printer 0.4 nozzle", process_preset: "0.20mm Standard @My Printer" }
    filament_slots: 1
    slicer_model: My Printer
    slicer_filament: Generic PLA @My Printer
    thumbnails: [[144, 144]]
    keepouts: [{ name: the purge area, area: [210, 0, 220, 20] }]
```

| Field | Meaning |
|---|---|
| `volume` | Bed X, Y and build height, mm |
| `nozzle_diameter` | The default nozzle; it must be one of `nozzles` |
| `nozzles` | Each nozzle with the slicer's printer and process preset for it. `fdm_project nozzle` picks one; a new project starts from the `nozzle_diameter` nozzle's presets (`printers_show` lists them as `slicer_printer` and `slicer_process`, which the file does not set) |
| `filament_slots` | Slots of the multi-material unit, 1 to 16; 1 without one |
| `slicer_model` | The slicer's `printer_model`. FDM commands on an existing project use the printer it was made for: `fdm.printer` (else the default) when its `slicer_model` or a nozzle preset matches the project, else the first project printer listed that matches, else a built-in one, else `fdm.printer` |
| `slicer_filament` | The filament preset each slot starts from. A slot with no preset gets `<first word of slicer_filament> <material> @<suffix>` (`Generic PETG @My Printer`), else any filament preset with that suffix and material |
| `thumbnails` | Square PNG sizes, 16 to 512 px, in the G-code header; the first is drawn by `fdm_slice` and `fdm_thumbnail` |
| `keepouts` | Bed areas `[x0, y0, x1, y1]` in mm nothing may cover; `fdm_project` arranges around them and warns about objects on them. Optional |

The presets must exist in the installed ElegooSlicer or OrcaSlicer (user presets included); they are checked when `fdm_project` uses them, not when the file is read.

## library

Where `library_fetch` puts downloads, and how long provider replies are cached ([library.md](library.md)).

- `output`: the directory downloads go under, inside the project (no absolute path, no `..`); each model gets `<provider>-<id>` in it. Defaults to `models`.
- `cache_hours`: how long `library_files` answers from a cached reply, 0 to 8760. Defaults to 24; 0 turns the cache off.

Credentials, provider addresses (a PrintStash server's `url`), and the secrets file's path are not set here: a project file from someone else could otherwise send your tokens to its own server. They are in the environment or your secrets file (`SLICECRAFT_SECRETS`, an absolute path, else `~/.slicecraft/secrets.json`).
