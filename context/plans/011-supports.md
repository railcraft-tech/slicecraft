# Supports: FDM and resin

Supports for both kinds of printing. FDM supports are made by the slicer (ElegooSlicer/OrcaSlicer); slicecraft decides where they go and reports what they cost. Resin supports are made by slicecraft itself: CHITUBOX Basic and Lychee Slicer, both installed here, have no command line that generates supports (Lychee's batch auto-support sits inside its GUI), so there is nothing to drive. The resin generator follows the published approach of PrusaSlicer's SLA support generator (support points from islands and overhangs, then a branching tree to a pad), written from scratch.

## FDM (done)

| # | Change |
|---|---|
| F1 | `fdm_paint` ops take `supports: enforce \| block \| none` or `seam: enforce \| block \| none` instead of `slot`. Every selection works (bands, boxes, solids, polygons in a view, shells, fills). The paint engine runs one work per painting (`paint::Layer`: colour, supports, seam); support and seam paint go to `Part.other_paint` (`paint_supports`, `paint_seam`) in the slicer's own tree code, 1 enforce, 2 block. `none` alone clears the layer. Despeckle, grow, shrink, only, and except stay colour-only |
| F2 | `fdm_settings` shorthand: `supports` (off, normal, tree, normal-manual, tree-manual → `enable_support`, `support_type`), `support_angle` (`support_threshold_angle`), `support_on_plate_only`, `support_slot` (`support_filament`), `interface_slot` (`support_interface_filament`). Applied before `set`, so `set` still overrides |
| F3 | Overhangs: `mesh_info` reports per object the area of downward faces flatter than `overhang_angle` (default 30°, the stock `support_threshold_angle`), without the object's bottom, and the points that start in mid-air (vertices, or flat patches at one height, with no lower neighbour), the 20 lowest listed. `mesh_render show`: `supports` and `seam` (enforced green, blocked red), `overhangs` (orange). `fdm_info` counts support and seam paint and warns about objects with overhangs while supports are off for them (plate setting, per-object override, enforcer parts, and support paint are all taken into account) |
| F4 | `fdm_slice` reports support filament: `GcodeSummary` sums extrusion in `;TYPE:Support…` sections per tool (relative or absolute E, `G92`), and `finish` turns it into grams from the header's densities and diameters |

Checked with the installed ElegooSlicer 1.5.3.5 on a mushroom (a 30 x 30 mm cap on a pillar):

| Project | Supports in the G-code |
|---|---|
| `supports: tree`, `interface_slot: 3` | 3.88 g; slot 1 1.22 m, slot 3 0.06 m (the interface) |
| `supports: off` | none |
| `supports: normal-manual` and `fdm_paint supports enforce` on the cap's underside | 6.98 g |
| `supports: normal` and `fdm_paint supports block` on every downward face | none |

ElegooSlicer refuses filaments whose nozzle temperatures do not overlap (PLA with a PETG interface) unless mixed temperatures are allowed in its preferences; the `interface_slot` description says so.

On the 4.7-million-triangle figure, `mesh_info` with overhangs takes 2.7 s and finds 4973 mm² of overhangs and 2587 points in mid-air.

## Resin (done)

Supports as extra mesh parts, so `resin_slice` rasterises them with the model (the rasteriser fills the union of overlapping closed meshes, so no boolean operations are needed), `mesh_render` shows them, and they export as 3MF or STL.

| # | Change |
|---|---|
| R1 | `resin_islands`: the model sliced in parallel chunks at `layer_height` and `pixel` (0.05 mm); per layer, regions from runs with union-find (diagonal neighbours join) and the regions with nothing lit under them or beside that in the layer below. Layer, height, centre, a point inside, area. The same check runs after supports are built |
| R2 | `resin_supports` (and `resin_slice supports`). The model is centred and lifted `lift` (5 mm) above a pad. Support points: local minima (vertices or flat patches with nothing lower around them), islands (projected up onto the surface), the caller's `points`, and downward faces flatter than `overhang_angle` sampled lowest first at least `spacing` apart; `remove` keeps automatic points off a face. Heads: a cone from a `tip_diameter` contact, `penetration` into the model, along the normal at most 45 degrees from vertical; where it does not fit, straight down, then shorter; a point in a narrow gap over the model gets a short column with a tip at each end. Presets light, medium, heavy; `set` changes any of 15 values |
| R3 | The tree, from the highest node down: a join with the nearest node within `merge_distance` where their downward cones (`branch_angle`) meet and neither path comes within `clearance` of the model; joined branches thicken up to `max_diameter`; a branch with nothing to join goes straight down, steps aside (up to 8 rings of 12 directions), or stands on the model below. A branch's pieces are kept until it reaches something, so a branch with nowhere to go leaves nothing hanging. A chamfered pad over the hull of the feet. Then model and supports are sliced for islands; those of at least `min_island` (0.02 mm²) get points and the tree is rebuilt, twice at most; the report gives what is left, with positions |
| R4 | Not done: supports for a sliced file without its mesh. Not asked for |

Two things the island check found and that are fixed: a branch's end ring stuck out below the low-polygon ball at a join (balls are now 1.25 times the branch radius), and single-pixel regions held only diagonally counted as islands.

Checks:

| Model | Result |
|---|---|
| A mushroom (30 x 30 mm cap on a 6 x 6 mm post) | medium: 133 points, 22 trunks, 109 joins, no island left; light 82 points, heavy 227 points, no island left. `resin_slice supports: medium` writes a 604-layer encrypted CTB in 0.5 s; layer 500 shows the heads around the post |
| The 4.7-million-triangle figure | 1 min 50 s. 4250 points (1829 minima, 79 islands, 2344 on overhangs), 1727 trunks, 1317 joins, 1206 standing on the model, 349 points with no room for a head; 932 islands on the bare model, 15 of 0.02 mm² or more left (in the dog's fur), each reported with its position |

Not checked: a print. Tip size, density, and how cleanly supports come off need test prints on the Saturn 4 Ultra 16K and tuning of the presets.

## Review (Fable 5.2, high) and what changed

An independent review compared the code with PrusaSlicer 2.8.1 and 2.9.2 (SupportPointGenerator, BranchingTree, SupportTreeUtils, Pad, PrintConfig defaults), looked for bugs with generated test meshes, and profiled the 4.7-million-triangle figure. Fixed:

| Finding | Fix |
|---|---|
| A whole floating part passed the check when its first layer was small (an upside-down pyramid with its tip point removed) | Islands are followed upward until they join held material; `min_island` is the volume hanging on an island (0.03 mm³), as PrusaSlicer follows small parts before ignoring them |
| Island list cut to the 500 lowest, also inside `resin_supports` | All islands are used; only the `resin_islands` report lists 500, biggest first |
| Points with solid under them (dimples in top faces, shells inside shells), also in `mesh_info` | A point is left out when a ray down from just under it is inside the model (winding of the faces crossed) |
| A trunk was blocked by a large sloped triangle far from it at that height | The height range of a triangle over the trunk's disk is exact (corners, edge crossings, and the slope's extremes on the circle) |
| No points on faces steeper than `overhang_angle`; one point per island | Faces up to 75 degrees get points up to 3 times further apart; overhang outlines get points; islands longer than 1.7 mm get a point every 5 mm |
| FDM support grams counted the un-retractions (9.33 g reported, about 3.9 g real; the tables above give the corrected figures) | Extrusion repaying a retraction is not counted; `G92` and `T` lines with comments, and `T1000`, are read right |
| `ModelIndex` tested every triangle in a cell's column | Each cell's triangles sorted by lowest Z with the tallest's height, searched by height window; `blocked` stops at the first hit |
| An empty `Supports` object made an unreadable 3MF | No object when nothing was made |
| Running again on the output moved the model | Old supports come off before centring; they are found by a mark, not by name |
| `points` and `remove` frame unclear | They are in the input file's coordinates |
| Retries rebuilt with points known not to fit | A retry stops when no more heads are placed |
| Standing on the model: searched from below the node, no clearance, no load limit | Searched from the node; landing only when nothing beside the way down is higher than a head above the landing; a heavier branch (more than 10 heads) looks further aside first; a blocked branch goes down to just above the obstacle and tries again; landings are listed; as a last resort a branch touches the model rather than leaving heads hanging (`forced`) |
| Heads tried 4 placements; 8 % dropped on the figure | 26 directions within 45 degrees of straight down, at full and 60 % length, then a thinner head |
| Given points projected onto the triangle's plane | Onto the triangle |
| Settings: NaN, negative diameters, tiny spacing, a lift too low were accepted | All checked; `pillar_diameter` scales `max_diameter` and `base_diameter`; `set` changes nothing when it fails |
| A flat patch's minimum was its mean (in a ring's hole) | The patch's vertex nearest its middle |
| FDM support paint on an object with supports off went unmentioned | `fdm_info` says the slicer ignores it |
| Trunks of one thickness up to 150 mm; detours up to 48 mm long | Branches thicken by 0.02 mm per mm; a detour leans at most 15 mm, as PrusaSlicer's longest bridge |
| Lows: a normal pointing up gave a short head direction; the pad margin was off by the foot radius; a user object named Supports was deleted; inside-out and unwelded meshes; the plate fit; docs | Fixed; `resin_supports` warns when model and supports do not fit the printer |

The figure after the review: 20 s instead of 110 s (each island check about 1.5 s, the tree about 2 s); 4491 points, 1686 trunks, 1151 joins, 1654 branches standing on the model, 373 points with no room for a head, and 1 island left (where no head fits, listed in the report). The reviewer's test meshes (upside-down pyramid, dish, dimple, nested shells, ramp, ring, ridge) all end with no island left and no hanging heads, and running again on an output leaves the model where it was.

Not done from the review: cross-bracing of tall trunks, a pad that follows the trunks' outline instead of their convex hull, and progress notifications during a long `resin_supports` call.
