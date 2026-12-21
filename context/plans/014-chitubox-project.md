# CHITUBOX projects

A slicecraft user should be able to open one file in CHITUBOX and print: the models where slicecraft put them on the plate, slicecraft's supports as CHITUBOX supports, and the print settings slicecraft used. This plan adds `resin_project`, which writes a `.chitubox` project, and a CHITUBOX profile (`.cfgx`) with the settings beside it.

## What the format holds

Found by reading five projects saved by CHITUBOX Basic 2.0 (`~/3D/Chitubox`) and the serializer in `/opt/CHITUBOX_Basic/lib/libCbdKernel.so.1`. `ProjectSerializer` (format name `chitubox`) writes `.chitubox`; its `versionIwriteRun` and the `VersionI::*::show()` functions, which print every field by name, give the layout. `LittleProjectSerializer` (`ctp`) is a different, internal format. The functions were read with `objdump`.

All numbers are little-endian. Offsets are absolute `u32`, so a project is at most 4 GiB.

| Block | Size | Fields |
|---|---|---|
| `ProjectHead` | 412 | `magicNum` 0xAB231243, model count, `modelHeadOffset`, `thumbnailOffset` (420), `softwareInfoOffset` (412); the rest zero |
| `SoftwareInfo` | 8 | software (`whichSoftware`: 1 Aidite, 2 Heygears, 4 Dental, 8 Basic, 16 Pro, anything else Unknown; Basic 2.0 writes 0), version (`versionConvert("v2.0")` = 0x02000000) |
| Thumbnail head | 32 | width, height, data offset, data size, 16 zero bytes |
| Thumbnail data | | CTB's RGB15 run-length picture (the same codec as CTB previews); CHITUBOX stores a screenshot of its plate, about 1300 x 800 |
| `ModelHead` x count | 680 each | `modelName` (256 bytes, UTF-8, NUL-padded; CHITUBOX puts the source path), `xOffset`, `yOffset`, `zOffset` (f32), `supportGroupHeadOffset` (i32, -1 for none), `dataOffset`, `dataSizeL` (u32), `color` (u32, 0), `dataSizeH` (u32, high half of the size), the rest zero |
| Per model, if supported: `SupportGroupHead` | 416 | `supportNum`, `supportHeadOffset`, `supportDataOffset`, `supportDataSize`; the rest zero |
| `SupportGridInfo` (the raft) | 20 | `xMinRaft`, `xMaxRaft`, `yMinRaft`, `yMaxRaft`, `raftThick` (f32); no raft: min `FLT_MAX`, max `-FLT_MAX` |
| `SupportHead` x `supportNum` | 72 each | `magicNum` 0xEA342389, `supportType`, `pnt0` (top), `pnt1` (bottom), `upRadius`, `downRadius`, `dataOffset` (absolute), `dataSize` (bytes), `touchDepth`, `touchDepth2`, 16 zero bytes |
| Model data | `dataSize` | Triangle soup: 9 f32 per triangle (no normals), outward counter-clockwise |
| Support data | | Each support's own triangle soup, in head order |

Coordinates: the model's mesh is stored centred on its bounding box. The plate centre is X = Y = 0 (as in slicecraft's model space). `xOffset`, `yOffset` place the box centre; `zOffset` is the height of the model's bottom above the plate. A point of the mesh is at `local + (xOffset, yOffset, zOffset + half height)` on the plate. Supports are in the same local frame as their model, so they move with it.

Support types seen (with the radii CHITUBOX gives them):

| Type | What | Seen |
|---|---|---|
| 1 | Head: a cone from the contact (`pnt0`, `upRadius` 0.1–0.3) down to the body; `touchDepth` how far it reaches in | every project |
| 2 | Head standing on the model below: `pnt0` is its contact, below `pnt1`, with the thin `upRadius` | rare |
| 3 | Body: a cylinder; braces between supports may run upward (`pnt0` below `pnt1`) | every project |
| 4 | Bottom cone: body to base | every project |
| 5 | Base: a square block 0.8 mm thick, side `2 x downRadius` (no raft) | without raft |
| 6 | Raft: `pnt0` (0, 0, -1e8), `pnt1` (0, 0, -1e9), radii 1; the mesh is the raft | with raft |
| 7 | Contact ball on the model | medium/heavy |
| 9 | Joint ball between pieces: radius the ball's own, `pnt0`/`pnt1` its top and bottom | every project |
| 12 | Thin cylinder (a brace) | rare |

The reader (`readFileModelData`, `readFileSupportData`) reads each support's mesh from its `dataOffset`; a head whose `magicNum` is wrong is skipped, and one with `dataOffset` 0 has no mesh. So CHITUBOX shows and slices the meshes it is given; the parameters matter when a support is edited.

Print settings are **not** in the project. CHITUBOX keeps them in the machine profile, `~/.local/share/chitubox2_0/Conf/MachineConfig/<vendor>/<uuid>.cfgx` (JSON: `printerinfo`, `material[]` each with `slice[]` holding `print`, `resin`, `advanced`, `gcode`), listed in `addMachineList.cfgx`. Settings → Import Profile reads the same JSON (`MachineItem::exportIn` decodes `PrintMachineInfo` through `printer::JsonConvertor`; `exportOut` writes it).

## Design (done)

| # | Change |
|---|---|
| C1 | `domain::resin::project`: `ResinProject` (models), `ProjectModel` (name, the model's mesh in plate coordinates, its supports), `SupportPiece` (kind, top, bottom, radii, mesh), `PieceKind` (`Tip`, `StandTip`, `Pillar`, `Base`, `Joint`, `Pad`, `Other`). No format in it |
| C2 | `domain::resin::supports::pieces(&Mesh)`: the supports mesh back as pieces. `Builder` never shares vertices between pieces, and 3MF keeps vertex order, so each connected component is one piece: a frustum (two rings and two centres), a ball (6 + 12 vertices), or the pad (two horizontal outlines). Frustums are told apart by their ends: the narrowest radius at the top is a tip, at the bottom a tip standing on the model, widening into the lowest level a base, else a pillar. Anything else (an STL, whose welding joins pieces) is `Other`, kept whole |
| C3 | `application::resin::project::build(scene)`: one `ProjectModel` per printed object (its solid parts), the supports object (marked `slicecraft_supports`) split into pieces and each piece given to the object nearest its top (the pad to the object with most pieces) |
| C4 | Ports `ResinProjects` and `ResinProfiles` in `application::ports`; `formats::chitubox` writes it: offsets computed first, then everything streamed through a `BufWriter` to a temporary file renamed into place, triangles written from the indexed mesh without a soup in memory. Our kinds map to CHITUBOX types: `Tip` 1, `StandTip` 2, `Pillar` 3, `Base` 4, `Pad` 6 (with `SupportGridInfo` from the pad's box and thickness), `Joint` 9, `Other` 3; a head standing on the model is written contact first, as CHITUBOX writes it. A reader (`formats::chitubox::read`) returns the same `ResinProject` in plate coordinates; it is used by tests (not yet by `resin_info` or as a mesh input). It turns every piece top side up, skips heads of deleted models (no mesh, no supports), and refuses meshes that add up to more than the file (heads pointing at the same data) and thumbnails bigger than their data could make |
| C5 | The thumbnail: `PreviewRenderer` draws models and supports, 640 x 480, stored as RGB15 runs |
| C6 | `resin_project` (CLI `resin project`, MCP, scripts): input STL/3MF/`mem:`, output `.chitubox`; `printer`, `set`; `supports` and `support_set` as in `resin_slice` (supports added first); `keep_position`. The scene is centred on the plate as `resin_slice` does, a print off the plate is a warning, and it is reported per model with its support counts by kind. Output and profile are files, never `mem:`, and never in CHITUBOX's own folder |
| C7 | The profile: `formats::chitubox::profile`. A template is the installed CHITUBOX machine profile whose `machinetype` is the printer's machine name (found under `$SLICECRAFT_CHITUBOX_CONFIG`, else `~/.local/share/chitubox2_0/Conf/MachineConfig`), or `profile_template`. Its current material's first slice profile is copied into a material named `slicecraft` (replaced if there) with slicecraft's settings (tilt-vat motion applied), made current, and written to `profile` (default `<output stem>.cfgx`). The profile is made (and its template checked: valid, with settings, for the printer's machine) before the project is written, so a bad template leaves nothing behind. Without a template the report says how to get one; the project is still written. CHITUBOX's own files are never changed |
| C8 | Docs: `docs/user-guide/resin.md`, `docs/MCP.md`, `scripting-api/tools.md`, the MCP instructions, `ARCHITECTURE.md` |

Settings map to the profile as their CHITUBOX labels say:

| slicecraft | CHITUBOX `print` / `advanced` / `resin` |
|---|---|
| `layer_height`, `bottom_layers`, `transition_layers` | `layerheight`, `bottomlayercount`, `transitionlayercount` |
| `exposure`, `bottom_exposure` | `normalexposuretime`, `bottomlayerexposuretime` |
| `light_off_delay`, `bottom_light_off_delay` | `lightofftime`, `bottomlightofftime` |
| `wait_before_cure` (and bottom) | `normalresttimeafterretract` (Rest Time After Retract) |
| `wait_after_cure` (and bottom) | `normalresttimebeforelift` (Rest Time Before Release) |
| `wait_after_lift` (and bottom) | `normalresttimeafterlift` |
| `lift_height`, `lift_speed`, `lift_height2`, `lift_speed2` (and bottom) | `normallayerliftheight`, `normallayerliftspeed`, `normallayerliftheight2`, `normallayerliftspeed2` |
| `retract_speed`, `retract_height2`, `retract_speed2` (and bottom) | `normallayerdropspeed`, `normallayerdropheight2`, `normallayerdropspeed2` |
| `light_pwm`, `bottom_light_pwm` | `normallightintensitypwm`, `bottomlightintensitypwm` |
| `anti_aliasing` | `bantialiasing` (above 1) and `antialiaslevel` (the index of the level in its `valuelist`) |
| `resin_density`, `resin_price_per_litre` | `resindensity`, `resincost` |
| rest times or light-off delays | `printwaitmode`: "Light off delay" when only light-off delays are set, else "Resting time" |

## Checks

Done:

- Unit tests: every builder piece recognised again; a whole support tree taken apart (one tip per point, one base per trunk, one pad, every triangle in one piece); welded input falls back to whole pieces; trees joined at shared ends and given to the model their tips hold; the written layout checked byte by byte (head, software info, thumbnail, model heads, group head, raft info, support heads, soups); written and read back; damaged files refused; the 4 GiB limit; the profile made from a template (values, anti-aliasing levels, material replaced on a second run, template's own material untouched); the installed profile found by machine name.
- The five CHITUBOX projects in `~/3D/Chitubox` (`CHITUBOX_SAMPLES=~/3D/Chitubox`): all read, every supported model's supports reach Z = 0 (which confirms the frame), and each writes and reads back the same.
- `resin project kijek.stl --supports medium` (327k triangles): 0.6 s; read back with the Python scripts used on CHITUBOX's own files, its heads, support types, offsets, sizes, and raft match theirs; the thumbnail decodes. Two objects through `resin supports` to 3MF and then `resin project`: every piece recognised (none `Other`), each model gets its own trees, the shared pad goes to the model with more pieces. From a script with a `mem:` project.

Review (Fable 5.2) found, and fixed: the profile could be written over the installed CHITUBOX profile it was made from (now the template is found first and CHITUBOX's folder is refused); standing tips were written upside down; a failing profile left a project behind; a template for another machine was taken; `printwaitmode` was left alone; a hostile file could make the reader allocate far more than its size; a tip in two models' boxes went to the first, not the smaller; a joint's radius was the branch's, not the ball's; `mem:` outputs were written as files. Left as they are: tips carry `touchDepth` 0 (the penetration is not in the mesh), pillars may taper (CHITUBOX's never do), and the thumbnail copies every mesh once more.

Still to do by hand (needs the GUI):

- In CHITUBOX Basic 2.0: open a written project (models in place, supports shown as supports, raft), slice it, and compare with `resin_slice` of the same scene; import the profile. Open: whether CHITUBOX edits our supports well (it may regenerate a piece from its parameters when one is moved).

Later, if wanted: read `.chitubox` as a mesh input (so `mesh_render`, `resin_slice`, and `resin_islands` take CHITUBOX projects), and draw supports grey in the thumbnail.

CHITUBOX's `.ctb` support (encrypted CTB written, CTB read) was taken out after this: it needed CHITUBOX's AES key in the code. `.goo` stays for slicing; `.chitubox` and the `.cfgx` profile are the way to CHITUBOX, which writes CTB itself.
