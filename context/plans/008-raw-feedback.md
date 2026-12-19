# slicecraft: capability test, round 2

Date: 2026-12-19. Written by the agent that uses slicecraft over MCP, for the agent who develops it.
Follows `/tmp/slicecraft-feedback.md` (round 1). The new tools tested here are `fdm_edit`,
`fdm_settings`, and `fdm_slice`.

## Result

**Round 1 needed a manual zip edit. This round the whole job ran in slicecraft, with no manual
file editing**, from STL files to a sliced G-code. It also runs as a single `script_run`.

Final project: `/tmp/longfred-v1a-test-2.3mf` (G-code `/tmp/longfred-v1a-test-2.gcode`).
All test files are in `/tmp/slicecraft-test-2/` (`t1`…`t12`, `s-*` from the script run).

Task (same as round 1): an Elegoo Centauri Carbon 2 with a 0.4 nozzle and 4 PLA colours. The
lid is one object with 3 inlay parts on slots 2/3/4. The bottom is one object with a white logo
part and a `support_blocker`. Settings come from the user's template `LongFred_Spod_PLA.3mf`.

Slice result: 5 h 48 min 46 s, 148 layers, 78.03 g (67.87 / 6.97 / 1.91 / 1.28 g), 23 filament
changes, no slicer warnings. The same object built from the slicer-saved reference 3MF
(`t1`) gives 5 h 50 min / 78.10 g, so the rebuilt project matches it.

## Status of the round 1 findings

| # | Round 1 finding | Now | Evidence |
|---|---|---|---|
| 1 | No multi-part objects | **Fixed** via `fdm_edit add OBJECT+=FILE@SLOT[:TYPE]` | `t6-*`, `t7` |
| 2 | 3MF input loses names, slots, subtypes (blocker printed) | **Fixed** | `t1`: names, slots, `support_blocker` all kept |
| 3 | No way to re-apply settings | **Fixed**: `fdm_settings` | `t9` |
| 4 | `filament` + `template` put the slot-1 preset on all slots | **Fixed**: per-slot presets kept, and a material mismatch is warned about | `t8` (PETG on a PLA preset → clear warning) |
| 5 | No nozzle selection | **Fixed**: `fdm_settings nozzle=0.2` → stock CC2 0.2 printer and process | `t9` |
| 6 | `fdm_info` does not show settings | **Fixed**: key settings plus per-object and per-part overrides | all outputs |
| 7 | No geometry warnings | **Fixed**: off bed, below bed, overlap, slot > filament count, object with no printed part | `t3`, `t4`, `t5` |
| 8 | No arranging of co-registered groups | **Fixed** by #1: parts move with their object | `t7` |
| 9 | Render ignores slots | **Fixed**: rendered in slot colours, blocker hidden | top render of `t7` |
| 10 | No part-level editing | **Fixed**: rename, type, remove, per-object and per-part `set` | `t5`, `t10` |
| 11 | Silent overwrite / no slicing | **Fixed**: "Replaced …" message; `fdm_slice` with time, grams per slot, changes, thumbnail | `t10`, `t7.gcode` |

Also good:
- The prime tower is moved automatically when it would leave the bed or hit an object, with a
  clear warning.
- Removals refer to the original indices (`remove: ["0", "1/0", "1/1"]` did the right thing
  even though object 0 is gone).
- A per-object `ironing_type=top` on the lid really reached the slicer: +11.5 min of print time
  (`t10-per-object.gcode`). Note: `t10-per-object.3mf` was later replaced on purpose by the
  overwrite test (`fdm_assign` from `t7`), so it no longer has the overrides. `t11-bad-keys.3mf`
  shows that overrides are stored.
- An unknown process name returns an error instead of guessing.

## New findings, most important first

### A. `fdm_edit add` uses plate coordinates, not the object's source frame (important)

Workflow: `fdm_project [Pokrywa.stl, Spod.stl] arrange=true` → objects moved to the bed
centre. Then `fdm_edit add "Pokrywa+=Pokrywa_wklad_bialy.stl@2"`. The inlay is placed at its
raw STL coordinates (around 0,0), not where the lid's mesh came from. Result (`t3-parts.3mf`):

```
[0] Pokrywa LongFred: 273.0 x 141.0 x 13.5 mm at X -70.0 Y -15.5   <- lid + inlays spread apart
warning: [0] Pokrywa LongFred spans X -70.0..203.0 ...: off the 256x256 mm bed
```

The warning caught it, but the obvious workflow ("make the project, then add the inlays") gives
a broken result. Co-registered meshes almost always share the frame of the *source file*, not
of the plate.

Workaround used: build each group with `arrange=false` (objects off the bed at 0,0, with a
warning), add the parts, then merge the groups with `fdm_project … arrange=true`.

**Suggestion:** by default, apply the object's current transform to added parts ("same frame
as the object's source mesh"). Keep plate coordinates as an option, for example
`OBJECT+=FILE@SLOT:TYPE@plate` or `frame: "object" | "plate"`. At least document it in the tool
description; "at their own coordinates" reads as "the same frame as the object".

Better still: let `fdm_project` take groups directly, for example
`input: ["Pokrywa.stl@1 + Pokrywa_wklad_bialy.stl@2 + …"]`. Then the four-step workaround
becomes one call.

### B. `mesh_convert` writes an empty STL when the only part is a modifier or blocker, with no error

`t5-blocker-only.3mf` (one object, one `support_blocker` part, 1000 triangles) →
`mesh_convert` → `t5-blocker-plate.stl`: **84 bytes, 0 triangles**, reported as success. The
report even shows `[0] Spod LongFred: 1 part(s), 1000 triangles`.

Use case: getting the blocker mesh out of a slicer project to reuse it. Workaround:
`fdm_edit type 0/0=normal` first, then convert.

**Suggestion:** either export non-printing parts (maybe with an `include: all|printed` option),
or fail with a clear message ("nothing to write: the only part is a support_blocker"). Writing
an empty file and reporting success should not happen.

### C. No direct way to export one part as a mesh

Related to B. Extracting the blocker took 3 calls (`fdm_edit remove` everything else →
`fdm_edit type =normal` → `mesh_transform` with a hand-computed translation back to the source
frame). **Suggestion:** `fdm_edit extract: ["1/2=blokada.stl"]`, or `mesh_convert part=1/2`,
writing either in plate coordinates or in the object's source frame.

### D. `fdm_edit set` does not reject printer- or filament-level keys per object

`set: ["Spod LongFred:nozzle_diameter=0.6"]` was accepted silently and shows in `fdm_info` as
an object override. A per-object nozzle diameter makes no sense, and the slicer will either
ignore it or behave oddly. A typo (`ironing_typo`) only got a warning, which is fine.

**Suggestion:** keep a list of the keys the slicer allows per object and per part (the print
config keys OrcaSlicer shows on the object settings list) and refuse the others with a message.
Keep the warning for unknown keys.

### E. Error for an unknown process preset lists every printer's presets (~10 KB)

`fdm_settings nozzle=0.4 process="0.12mm Fine @Elegoo CC2 0.4 nozle"` → an error listing
several hundred presets for Snapmaker, Creality, Artillery, Anycubic, …, truncated in the MCP
response. The correct suggestion is in the list, but hard to find.

**Suggestion:** filter by the project's printer (CC2, the given nozzle), and put the closest
match first ("did you mean `0.12mm Fine @Elegoo CC2 0.4 nozzle`?"). Ten or so entries are enough.

### F. Tools do not create the output's folder

In `script_run`: `fdm_project(#{ output: "s/lid.3mf" … })` →
`cannot write /tmp/slicecraft-test-2/s/lid.3mf: No such file or directory`. `write_text` in the
same script does create folders. **Suggestion:** create the parent folder for every tool
`output` (inside cwd), as `write_text` does.

### G. `fdm_slice` does not check the project before running the slicer

Slicing `t3-parts.3mf` (off the bed, already warned by `fdm_edit`) failed with the slicer's
raw message:

```
the slicer failed (exit 206): One of the plate is empty or has no object fully inside it.
```

**Suggestion:** run the same geometry checks as `fdm_info`/`fdm_edit` before slicing and fail
with them ("[0] Pokrywa LongFred spans X -70..203: off the bed"). The slicer's message does
not name the object.

### H. Small things

- **Lost part warnings in scripts?** In the `script_run` log, the earlier steps print only
  their info lines ("Wrote …", "added …"). The "off the bed" warnings that the same calls give
  over MCP did not show up in the log. They may be in the returned maps; I did not check. If
  they are not, they should go to the log as well.
- **First part's name:** a part made from an STL by `fdm_project` is named without the
  extension (`Pokrywa`), while parts added by `fdm_edit add` keep it (`Pokrywa_wklad_bialy.stl`).
  Pick one convention.
- **Bounds of an object with no printed part:** printed as
  `0.0 x 0.0 x 0.0 mm at X inf Y inf Z inf`. Print the blocker's own bounds, or `—`.
- **Zip entry dates:** the 3MFs are written with zip entry dates of `1980-01-01`. This is
  harmless, but `ModificationDate` and the entry dates could carry the real time.
- **Preset source in the `fdm_slice` result:** reporting the folders presets come from
  (`~/.config/ElegooSlicer/user/default`, …) is useful; keep it.
- **Stock presets replace everything:** `fdm_settings nozzle=0.2` with no template goes back to
  stock presets for everything (supports off, `normal(auto)`, `Elegoo PLA @ECC2` instead of the
  user's Matte presets). That is correct, but a `keep: ["enable_support", "support_type", …]`
  option, or a hint to pass `template` + `set`, would help with "same job, different nozzle".

## Suggested regression tests (from this session)

1. `fdm_project` with a slicer 3MF that has a `support_blocker` part → the subtype, names, and slots survive (#2).
2. `fdm_project arrange=true` then `fdm_edit add` with a co-registered STL → the part lands inside the object (A).
3. `mesh_convert` of an object with only a blocker → an error or a non-empty STL (B).
4. `fdm_edit set OBJ:nozzle_diameter=…` → refused (D).
5. `fdm_settings process=<typo>` → a short list filtered to the printer (E).
6. A tool `output` in a missing subfolder → the folder is created (F).
7. `fdm_slice` on an off-bed project → the error names the object (G).
