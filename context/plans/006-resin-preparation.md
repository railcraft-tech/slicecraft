# Resin model preparation

Planned. What a resin slicer does before slicing, so an agent can take a bare model to a printable file.

## Analysis (first)

- `resin islands FILE`: per layer, connected lit regions with no lit pixels under them in the previous layer (an island starts in mid-air). Runs make this cheap: label runs per row with union-find, then test overlap with the previous layer's runs. Report layer, centre, area; `resin layer --mark islands` draws them.
- `mesh overhangs`: triangles facing down beyond an angle, grouped into regions, with lowest points (local minima) that need a support.
- `mesh orient`: score candidate orientations by projected area, overhang area, height, and suction cups (closed cavities open to the plate), and suggest the best.

## Supports (done in 011)

- Tree supports from the local minima and overhang regions: tips on the model, branches merging downward at a set angle, trunks to a raft. Output as extra mesh parts, so `resin slice` and `mesh render` see them.
- Raft and anti-aliasing of the first layers.

## Hollowing and drain holes

- Offset the surface inward by a wall thickness on a voxel grid (signed distance), mesh the inner surface with flipped winding, and add drain holes as negative cylinders.
- The rasteriser already unions shells and honours holes by winding, so a hollow model is a second, inward-facing shell.

## Order

Islands first (needs no geometry kernel), then overhangs and orientation, then supports, then hollowing.
