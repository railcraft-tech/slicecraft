# Files

Paths are relative to the run's directory. An absolute path, one that climbs out with `..`, or one that leaves the directory through a symbolic link is refused.

These limits are for the file functions on this page. Tool functions take paths as the CLI and MCP do: an absolute `output` writes there. A script can do what a sequence of MCP calls can, and no more.

| Function | Does |
|---|---|
| `read_text(path)` | The file as a string |
| `read_blob(path)` | The file as a Blob |
| `write_text(path, text)` | Writes the file, making folders; returns the full path |
| `file_exists(path)` | Whether it exists |
| `list_files(dir, extension)` | File names in `dir` ("" or "." for the run's directory), with `dir/` in front, filtered by extension ("" for all), sorted |

```rhai
for f in list_files("models", "3mf") {
    write_text(`reports/${f}.json`, mesh_info(#{ input: f }).to_json());
}
```
