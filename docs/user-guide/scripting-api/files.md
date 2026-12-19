# Files

Paths are relative to the run's directory. An absolute path or one that climbs out with `..` is refused.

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
