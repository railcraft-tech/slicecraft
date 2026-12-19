# slicecraft.yaml

An optional file in the working directory. Every key is optional; unknown keys are refused.

```yaml
resin:
  printer: saturn4-ultra-16k   # resin_slice default
  format: goo                  # goo or ctb
  settings:                    # over the printer's defaults; --set wins
    exposure: 2.4
    bottom_layers: 6
    wait_before_cure: 1.5
fdm:
  printer: centauri-carbon-2
  filaments:
    - { slot: 1, material: PLA, color: "#FFFFFF" }
    - { slot: 2, material: PLA, color: black }
    - { slot: 3, material: PETG, color: "#E02020", preset: "Elegoo PETG @ECC2" }
scripts:
  batch:
    file: scripts/batch.rhai
    description: Slice every model in models/
```
