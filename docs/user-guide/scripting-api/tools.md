# tools

Each MCP tool is a function of the same name. Call it with a map of its arguments, or with none:

```rhai
let info = mesh_info(#{ input: "part.stl" });
let all = printers_list();
```

- `cwd` is set by the run; a script cannot pass it.
- A tool with a `format` argument returns data (`format: "json"`) unless the call says otherwise, so results are maps and arrays.
- A tool that makes a picture (`mesh_render`, `resin_layer`, `resin_preview`) returns an [Artifact](Artifact.md) when `output` is `inline`; with a path it writes the file and returns the Artifact too. `fdm_layer` returns a map of facts with the Artifact in its `picture`.
- An Artifact passed as an argument becomes the path of a temporary file holding it.
- A failed tool throws a [ToolError](ToolError.md).
- `input` and `output` may name a project held in memory, `mem:NAME`: see [memory.md](memory.md).

The tools:

| Function | Does |
|---|---|
| `printers_list` | The printers slicecraft knows |
| `printers_show` | One printer's LCD, formats, volume, slots |
| `library_providers` | Online model libraries and which credentials are set |
| `library_search` | Models matching words across online libraries |
| `library_files` | A model in an online library: attributes, print details, files |
| `library_fetch` | Download a model's files from an online library |
| `mesh_info` | Size, volume, and whether an STL or 3MF is closed |
| `mesh_size` | Width, depth, height of the model, its objects, and parts; how far it fits a printer |
| `mesh_transform` | Scale, rotate, mirror, move, centre, drop into a new file; returns its size, as `mesh_size` does |
| `mesh_scale` | Scale a model, objects, or parts to a factor, a size in mm, or a box, keeping proportions |
| `mesh_convert` | STL to 3MF and back; returns the size, as `mesh_size` does |
| `mesh_render` | A shaded PNG of a model in its slot colours, with a fixed frame, a mm grid, and paint ops previewed |
| `resin_slice` | Slice to `.goo`, with supports when asked |
| `resin_info` | What a slice file holds |
| `resin_layer` | One layer as a PNG |
| `resin_preview` | The stored preview picture |
| `resin_edit` | A copy with new settings |
| `resin_settings` | The settings a slice starts from |
| `resin_islands` | Regions that start in mid-air, layer by layer |
| `resin_supports` | Lift a model above a pad and hold it on a tree of supports |
| `resin_project` | A CHITUBOX project with the models placed and supports as CHITUBOX supports, and a CHITUBOX profile with the print settings |
| `fdm_project` | A multi-filament OrcaSlicer/ElegooSlicer project 3MF from files and part groups |
| `fdm_settings` | Other slicer settings on an existing project: template, stock nozzle and process, filaments; `changes` lists what now differs from the presets |
| `fdm_info` | Printer, filaments, settings that differ from the presets (`changes`), objects, and paint of a project |
| `fdm_assign` | Objects and parts on filament slots |
| `fdm_edit` | Rename, change part types, add and remove parts, per-object settings |
| `fdm_paint` | Paint triangles with a list of ops: bands, boxes, spheres, capsules, polygons and label pictures in a view, shells, bucket fills, recolouring; despeckle, grow, shrink |
| `fdm_save` | Write a project (a memory project in scripts) to a file |
| `fdm_slice` | Slice a project headless with the installed slicer; time and filament per slot |
| `fdm_layer` | One layer of G-code: line kinds, widths, and grams per slot, the separate pieces of the print and which rest on nothing, travels, and a picture with lines as wide as printed in `picture` |
| `fdm_islands` | Every layer of G-code checked for pieces printed in the air, with what hangs on each |
| `fdm_thumbnail` | A PNG thumbnail block in G-code |
| `script_list` | Scripts named in `slicecraft.yaml` |
| `script_api` | These pages |
| `script_reference` | The reference generated from the code: an index with a line per entry; with `object`, that entry's parameters, types, return type, doc comment, and the fields of its result; with `all`, every entry in full |
| `skills_install` | Write the bundled agent skills |

```rhai
let picture = resin_layer(#{ input: "part.goo", index: -1, output: "inline" });
emit(picture);

// A picture of the three places in a print that need a support most.
for i in fdm_islands(#{ input: "part.gcode" }).islands.extract(0, 3) {
    emit(fdm_layer(#{ input: "part.gcode", index: i.layer, show: "pieces", output: "inline" }).picture);
}
```
