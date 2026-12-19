# Resin slicing for the Saturn 4 Ultra 16K

`slicecraft resin slice model.stl` writes `model.goo` for the Elegoo Saturn 4 Ultra 16K. `--file-format ctb` (or `-o model.ctb`) writes encrypted CTB. `resin info`, `resin layer`, `resin preview`, and `resin edit` read and rewrite GOO and CTB files from any slicer. The byte-level reference is `context/knowledge-sources/resin-formats.md` (compiled from UVtools, sl1toctb, and Elegoo's documentation; not committed).

## The printer

| Fact | Value |
|---|---|
| LCD | 15120 x 6230 px, 14 x 19 µm pixels (not square), 211.68 x 118.37 mm |
| Build height | 220 mm |
| Files | `.goo` (Elegoo SatelLite) and `.ctb` from Chitubox 1.9.6+ (the encrypted container) |
| Machine name | `Elegoo Saturn 4 Ultra 16K`; UVtools switches tilt-vat rules on whenever the name contains `Saturn 4 Ultra` |
| Mirror | The LCD mirrors left to right. Files carry the flag (GOO `MirrorX = 1`, CTB `ProjectorType = 1`); the image is stored as seen from above, not pre-mirrored |
| Tilt vat | Every lift and retract height and speed is 0.05 and every second stage 0, in the header and in every layer. A file without them reportedly does not start. Timing comes from the three wait times |
| Defaults | 0.05 mm layers, 5 bottom layers, 2.3 s exposure, 32 s bottom exposure, 1.2 s wait before cure, anti-aliasing 4 (Chitubox profile values) |

`ResinSettings::for_tilt_vat` applies the tilt-vat rules; `resin slice` and `resin edit` apply it whenever the target printer (or the machine name in the file) has a tilt vat.

## Slicing

1. Read the mesh (`MeshFiles`), merge every solid part into plate coordinates, centre it on X = Y = 0 and drop it to Z = 0 unless `keep_position`.
2. Check it fits the plate and the height. Refuse a model below Z = 0.
3. Plan the layers (`PrintPlan`): layer i covers `(i·h, (i+1)·h]`, is cut at its middle, and has the bottom, transition (linear step), or normal exposure.
4. Render the previews (`PreviewRenderer`), open the writer, write the header with zero totals.
5. Run the pipeline (`application::resin::pipeline`):
   - The producer thread advances `Cutter` (triangles sorted by `zmin`, an active list pruned by `zmax`) and sends each layer's active triangle indices.
   - Workers cut those triangles at the layer's height into oriented edges in pixel space (`cut_triangles`), fill them with the non-zero rule (`Rasterizer`), and feed the runs straight into the format's `LayerEncoder`.
   - The calling thread writes encoded layers in order, sums volume and finds empty layers.
   - `in_flight = 3 x threads` tickets bound the layers that exist at once.
6. Rewrite the header with print time, volume, weight, and cost.

### Rasteriser

- Edges with their winding go into an active-edge table sorted by top Y. Empty rows are skipped.
- `anti_aliasing = 1`: one scanline per row through the pixel centres; a pixel is lit when its centre is inside.
- `anti_aliasing = n > 1`: n sub-scanlines per row. Horizontal coverage is exact: each span adds full-pixel difference events and fractional partial-pixel amounts; one sweep per row turns them into runs of grey. No per-row bitmap is touched outside the covered columns.
- `Emitter` merges touching equal runs, trims rounding overlaps, and counts lit pixels and the bounding box.
- Tests: exact pixel counts for squares and non-square pixels, holes, overlapping shells, half-covered edges at 128, circle area within 0.5 %.

### Encoders

- GOO v3: `0x55`, chunks (0x00 runs, 0xFF runs, grey runs, ±15 diff chunks), one's-complement checksum. Big-endian header of 195 477 bytes with raw RGB565 previews (290² and 116²). Layer definitions are interleaved with images; no table.
- CTB: 7-bit grey runs with 1–4 byte lengths, then the per-layer XOR keystream (seed `0xEFBEADDE`). The encrypted container: 48-byte header, 288-byte settings block AES-256-CBC encrypted with Chitubox's key, RGB15-RLE previews (400x300, 200x125), machine name, disclaimer, resin parameters (v5), a layer pointer table, 88-byte layer definitions, and the encrypted SHA-256 signature. Lift heights in CTB are totals (stage 1 + stage 2).

## Reading and rewriting

`ResinFiles::open` tells GOO (magic at byte 4) from CTB (`0x12FD0107` encrypted, `0x12FD0086`/`0x12FD0106` plain). Readers parse the header and the layer table only; `decode_layer` reads one layer and decodes it into a `RunSink`. `resin layer` streams a full-resolution layer into a PNG row by row, cropping (`auto` = lit area + 40 px) and stepping (`2048 px` over MCP).

`resin edit` decodes each layer and encodes it again, in the same or the other format, with changed settings. `layer_height` cannot change.

## Performance

Measured 2026-12-19 on the release build, 8 cores, a closed 80 mm sphere of 998 000 triangles, Saturn 4 Ultra 16K, anti-aliasing 4:

| Run | Wall | Peak RSS |
|---|---|---|
| `mesh info` (read, weld, topology) | 0.66 s | — |
| `resin slice` → `.goo`, 1600 layers | 1.19 s slicing, 1.64 s total | 61 MiB |
| `resin edit` `.goo` → `.ctb`, 1600 layers | 1.14 s | 12 MiB |

The resin volume reported (268.08 ml) matches the sphere's analytic volume (268.08 cm³).

Print time on a tilt vat is estimated with a fixed peel cycle (`TILT_CYCLE_SECONDS`, 3 s) plus rests and light, because the vestigial 0.05 mm/min lift is not real motion. Calibrate it against the printer's own estimate.

## To check on the printer

1. A `.goo` and an encrypted `.ctb` from `resin slice` start and print on a Saturn 4 Ultra 16K. The preview shows on the screen.
2. The print is not mirrored. If it is, flip the mirror handling (`ResinMachine.mirrored` is a flag only today).
3. `resin info` on files written by Chitubox 2 and SatelLite for the 16K: machine name, lift values, AA level, previews. Fix any field that reads wrong.
4. Anti-aliasing levels the firmware honours.

## Follow-ups

- GOO V5 (partitioned images, VUF codec) when an Elegoo printer needs it.
- Writing plain CTB v4 for older printers.
- `resin layer` overlays: islands in red (plan 006).
- More resin printers in the catalog: Saturn 4 Ultra 12K, Mars 5 Ultra (same tilt vat and formats).
