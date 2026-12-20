# slicecraft.yaml as the project file, starting with your own printers (steps 1–7 done)

`slicecraft.yaml` in the working directory (the `cwd` every MCP tool takes) is the project file. It is optional: without it every command uses the built-in defaults. This is the same model as `pcbcraft.yaml` in pcbcraft: one optional YAML file next to the work, parsed in `application/src/config.rs`, read by the CLI only through `commands::load_config`, every key optional, unknown keys refused.

## Today

The file already exists and holds:

- `resin`: the default printer id, file format, and setting overrides;
- `fdm`: the default printer id and the filaments in the slots;
- `scripts`: named scripts for `script_run`.

Printers can only be chosen from the built-in catalog (`domain::printer::catalog`, two printers). The catalog is reached through free functions (`printer::find`, `printer::catalog`) from ten places in the CLI, and several FDM paths assume the Centauri Carbon 2 whatever printer is chosen:

- the purge and wiper keep-out area `[246, 0, 256, 20]` (`check::cc2_keepouts`);
- the 144 x 144 G-code thumbnail (`fdm_slice`, `fdm_thumbnail`);
- the stock filament preset name `Elegoo {material} @…` (`stock_filament`).

## Goal of this step

A project can define its own resin and FDM printers under `printers:` and use them everywhere a printer id is accepted: `resin.printer`, `fdm.printer`, `printer` arguments of `resin_slice`, `resin_settings`, `fdm_project`, `mesh_size`, `mesh_scale`, and `printers_list` / `printers_show`.

```yaml
printers:
  mars5-ultra:                  # the id; lowercase letters, digits, '-'
    type: resin
    vendor: Elegoo
    model: Mars 5 Ultra
    plate: { width_px: 9024, height_px: 5120, pixel_mm: [0.018, 0.018], height_mm: 165 }
    machine_name: ELEGOO Mars 5 Ultra
    formats: [goo]
    mirrored: true
    tilt_vat: true
    tilt_seconds: 3
    settings: { exposure: 2.2, bottom_layers: 5 }   # over ResinSettings defaults, as resin_settings names them

  my-saturn:                    # a built-in printer with a few changes
    base: saturn4-ultra-16k
    model: Saturn 4 Ultra 16K (our unit)
    tilt_seconds: 4.2
    settings: { exposure: 2.6 }

  cc2-single:
    base: centauri-carbon-2
    model: Centauri Carbon 2 (no CANVAS)
    filament_slots: 1
```

A full FDM printer names its slicer presets and bed:

```yaml
  generic-fdm:
    type: fdm
    vendor: Generic
    model: 220 mm bed
    volume: [220, 220, 250]
    nozzle_diameter: 0.4
    nozzles:
      - { diameter: 0.4, printer_preset: "My Printer 0.4 nozzle", process_preset: "0.20mm Standard @My Printer" }
    filament_slots: 1
    slicer_model: My Printer
    slicer_printer: My Printer 0.4 nozzle
    slicer_process: 0.20mm Standard @My Printer
    slicer_filament: Generic PLA @My Printer
    thumbnails: [[144, 144]]
    keepouts: []                # bed areas nothing may cover: { name, area: [x0, y0, x1, y1] }
```

## Decisions

| Question | Decision |
|---|---|
| Shape in YAML | A map keyed by id, kept in file order; a repeated id is refused. Fields are the `printers_show` JSON fields, flat: `type` and the machine fields sit next to `vendor` and `model` (no `kind:` level) |
| FDM starting presets | `slicer_printer` and `slicer_process` are always the `nozzle_diameter` nozzle's presets; the file does not set them |
| Thumbnails | Square, 16 to 512 px, as the renderer draws them; the first is used |
| `base` | Optional; a built-in id only. The entry starts from that printer and changes only the keys it gives; nested maps (`plate`) merge key by key, lists replace. `type` may be left out and must not differ from the base's |
| Without `base` | `type`, `vendor`, `model`, and every machine field are required. Resin `settings` start from `ResinSettings::default()` |
| Resin settings | `settings:` (not `defaults:`) and the same names, units, and checks as `resin.settings` and `resin_settings`. A tilt-vat printer gets `for_tilt_vat` after them, as the built-in one does |
| Id clash | A project printer may not reuse a built-in id: the error says to give it another id and `base:` the built-in one |
| Validation | When the file is parsed, so a broken printer fails every command that reads the file with `slicecraft.yaml printers.<id>: …`, as a typo in the file does today. Sizes no printer has are refused (volumes and plates 1–2000 mm, pixels 0.001–1 mm). Resin: at least one format, each once, within its limits (`.goo`: 65535 px a side, a 31-byte machine name), a machine name, `tilt_seconds` 0–600, `settings` within `resin_settings` limits. FDM: at least one nozzle, each diameter once, `nozzle_diameter` among them, slots 1 to `paint::MAX_STATE`, at least one square thumbnail of 16–512 px, keep-outs with x0 < x1 and y0 < y1 on the bed |
| Slicer presets of an FDM printer | Not checked at parse time (the slicer may not be installed); `fdm_project` reports a missing preset as it does today |
| Catalog | `domain::printer::Catalog`: the built-in printers followed by the project's, each with its `source` (`built_in` or `project`). `Config::default()` holds the built-in catalog. Every command goes through `config.printers` instead of the free functions |
| Finding a printer by the machine name in a file (`resin_edit`), or an FDM project's printer by its slicer model or preset (every FDM command, `mesh_size`, `mesh_scale`) | The printer chosen in the file (`resin.printer` / `fdm.printer`, else the default) when it matches, else the first project printer listed, else a built-in one. A copy of a built-in printer only wins when chosen |
| Default printers | Unchanged: `resin.printer` / `fdm.printer`, else `DEFAULT_RESIN` / `DEFAULT_FDM` |

## Steps

1. **Domain types own their data.** `Printer`, `ResinMachine`, `FdmMachine`, `Nozzle` use `String` and `Vec` instead of `&'static`, and derive `Deserialize` with `deny_unknown_fields`. `Printer` gets `source: Source` (`#[serde(skip_deserializing)]`, default `built_in`). `FdmMachine` gets `keepouts: Vec<BedArea>` (`name`, `area`); the CC2's purge and wiper area moves into its catalog entry.
2. **`Catalog`** in `domain::printer`: `built_in()`, `with_project(Vec<Printer>) -> Result`, `find(id)`, `iter()`, `by_machine_name(name)`; `Printer::check()` for the validation rules. The free `find` and `catalog` functions go away.
3. **Config.** `Config.printers: Catalog`, built in `parse_config` from the raw `printers:` map: merge onto the base (serde_json values), lift the flat machine keys under `kind`, deserialize, apply `settings`, check, add to the catalog.
4. **Commands.** `resin_printer`, `fdm_printer`, `fit_printer`, `printers list/show`, `resin_edit`'s machine lookup, and `slots_of` take the config's catalog. `printers_list`/`printers_show` say where each printer comes from.
5. **FDM printer data instead of CC2 constants.** `check::keepouts(machine, config, slots)` replaces `cc2_keepouts`; `fdm_slice` and `fdm_thumbnail` default to the printer's first thumbnail size; `stock_filament` takes the vendor word from the printer's `slicer_filament` (`Generic PLA @X` → `Generic`) instead of `Elegoo`.
6. **Documents.** `docs/user-guide/configuration.md` (`printers:` with both examples and the rules), tool descriptions of `printers_list` / `printers_show` and the `printer` arguments, `ARCHITECTURE.md`, the bundled skill.
7. **Tests.** Parsing a resin and an FDM printer, with and without `base`; refused: unknown key, built-in id, type change, missing field without base, bad plate, nozzle not in the list; a project printer used by `resin_slice` (plate size in the file header) and by `mesh_size`'s fit; `printers_list` lists it with `source: project`.

## Later (not in this step)

- Named resin profiles (`resins:` with exposure sets per resin), chosen per slice.
- Named filament sets for `fdm.filaments`.
- `base:` on another project printer.
- Looking up an FDM printer's preset names in the installed slicer when listing it.
- Recording the printer id in the project (`Metadata/slicecraft.json`), so a project made for a copy of a built-in printer is recognised without `fdm.printer`.
