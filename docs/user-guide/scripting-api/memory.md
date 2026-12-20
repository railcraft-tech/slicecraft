# Memory projects

Inside a run, a path written `mem:NAME` is a project the run holds in memory instead of a file. Every tool that reads a project or a mesh (`fdm_info`, `fdm_paint`, `fdm_assign`, `fdm_edit`, `fdm_settings`, `fdm_project` inputs, `fdm_slice`, `fdm_thumbnail`, `mesh_info`, `mesh_size`, `mesh_render`, `mesh_transform`, `mesh_scale`, `mesh_convert`, `resin_slice`) takes one as `input`, and every tool that writes a project takes one as `output`.

A memory write keeps the project as the tool left it: no plate pictures, no XML, no zip. Reading it back costs nothing. On a 4.7-million-triangle figure a tool call on a file spends about 30 s reading and writing; on a memory project it spends only its own work.

- **Load once**: the first tool reads the file, for example `fdm_paint(#{ input: "work/p0.3mf", output: "mem:fig", ... })`.
- **Edit in place**: a memory name may be both `input` and `output`. The tool works on a copy (meshes and paint are shared, so the copy is cheap) and the name takes the result only when the tool succeeds. A failed call leaves the project as it was.
- **Look**: `mesh_render(#{ input: "mem:fig", view: "front", output: "inline" })` shows it without writing anything.
- **Save**: `fdm_save(#{ input: "mem:fig", output: "work/painted.3mf" })` writes the file: plate pictures, slicer metadata, and compression (`compression: "fast"` writes faster and bigger). `fdm_slice` slices a memory project directly.

Memory projects exist only for the run: when it ends, they are gone. The run's notes name every memory project changed after its last `fdm_save`. A timeout or an error loses unsaved work, so long scripts should save at milestones. Over MCP and on the CLI, `mem:` is an error.

Memory projects may hold 2 GiB together (meshes and paint). A write over that fails and names what is held.

Disk files the run reads or writes as projects are kept too (the last two), so reading the same file again does not parse it again, as long as it has not changed.

| Function | Does |
|---|---|
| `mem_list()` | The memory projects: maps of `name`, `objects`, `triangles`, `mb`, and `saved` |
| `mem_drop(name)` | Forget one (`mem:NAME` or `NAME`); returns whether there was one |

```rhai
// Paint a figure from a list of ops in one file read and one file write.
fdm_paint(#{ input: "work/p0.3mf", output: "mem:fig", ops: ARGS.ops });
emit(mesh_render(#{ input: "mem:fig", view: "front", size: 1024, output: "inline" }));
fdm_paint(#{ input: "mem:fig", output: "mem:fig", ops: [#{ despeckle: 2.0 }] });
fdm_save(#{ input: "mem:fig", output: "work/painted.3mf" });
```
