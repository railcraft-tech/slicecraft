# Multi-colour FDM

The Elegoo Centauri Carbon 2 prints up to four filaments from the CANVAS unit. ElegooSlicer or OrcaSlicer slice; slicecraft builds and edits their project files.

## Build a project

```text
slicecraft fdm project body.stl@1 eyes.stl@2 hat.3mf@3 -o plate.3mf \
  --filament PLA:white PLA:black PLA:red PLA:blue
```

- `file@N` puts every object of a file on slot N. Slots are 1-based; slot N prints as tool `T(N-1)`.
- `--filament MATERIAL:COLOR` per slot, in order (`#RRGGBB` or a name). Without it, `fdm.filaments` from `slicecraft.yaml` is used.
- Objects are arranged on the 256 x 256 bed, centred, clear of the purge area (front right) and the prime tower; `--arrange false` keeps positions.
- `--template saved.3mf` copies the print, printer, and filament settings of a project saved from ElegooSlicer for the CC2, and sets the slot colours in it. Without a template, open the file with the CC2 printer and four filaments selected: the objects are already on their slots.

## Change slots and paint

```text
slicecraft fdm info plate.3mf
slicecraft fdm assign plate.3mf -o p2.3mf 0=2 "body/logo=4"
slicecraft fdm paint p2.3mf -o p3.3mf --object body --slot 3 --z 10-12 --subdivide 0.5
slicecraft fdm paint p3.3mf -o p4.3mf --slot 4 --facing up
```

Painting uses the slicers' own colour-painting code, so the result shows and edits in their paint tool. Triangles crossing a band edge are split in the paint code down to `--subdivide` mm; the mesh itself is not changed. `--box X0,Y0,Z0,X1,Y1,Z1` and `--facing up|down|side` select too.

Every write renders a new plate picture in the filament colours and drops G-code the slicer made from the old geometry.

## Thumbnails for headless slicing

ElegooSlicer and OrcaSlicer leave the thumbnail out of G-code sliced from the command line. The printer shows the last 144 x 144 PNG block after the header:

```text
slicecraft fdm thumbnail plate_1.gcode --model plate.3mf
```

This edits the G-code file it is given.

## Which tray prints which slot

The CANVAS tray for each tool is chosen when the print starts (the printer's screen, or the start request), not stored in the file.
