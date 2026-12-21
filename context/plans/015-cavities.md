# Cavities

CHITUBOX warned "closed cavity" on a project of ten H0 figures. Every model was one closed shell with the volume of its source, and a voxel check found no hollow, only specks in tight creases. Agents need that answer from slicecraft before a print, and decide per print what to do about a real cavity.

| # | Change (done) |
|---|---|
| V1 | `application::resin::cavities`: dark gaps of each layer (`islands::gaps`) as regions, joined across layers like islands; spaces not reaching the frame's edge, first, or last layer are cavities. Volume, centre, box, size; under `min_volume` (0.01 mm³) only counted. `layers::Frame` slices in parallel batches for both islands and cavities |
| V2 | `mesh_info cavities` (per object; `cavity_resolution`, `min_cavity`), `resin_project` per model with its supports by default (`no_cavity_check`, `min_cavity`), with a warning per model that has one |
| V3 | Found on the way: two triangles cutting their shared edge from opposite ends gave points differing in the last bit; a row through the joint was then missed or hit twice and filled inside out (a 10 mm box with a hollow sliced with one wall row dark). Cuts now interpolate from the edge's lower end |

Checks: a hollow box (64 mm³ at 0.1 mm), a cup either way up (none), a small hollow (only counted); the ten figures: no cavity, specks up to 0.012 mm³, about a second each, as the voxel check found; a 20 mm cube with 2 mm walls: 4096 mm³, 16 x 16 x 16 mm.
