# Artifact

A file a command made, held in memory. Pictures are PNG; reports can be JSON or text.

| Member | Kind | Gives |
|---|---|---|
| `name` | property | The file name, for example `part-layer-12.png` |
| `media_type` | property | `png`, `json`, `text`, or `binary` |
| `size` | property | Bytes |
| `text()` | method | The contents, when the media type is text or JSON |
| `bytes()` | method | The contents as a Blob |
| `save(path)` | method | Write it inside the directory; returns the full path |
| `rename(name)` | method | A copy under another name |

`artifact(name, text)` and `artifact(name, blob)` make one; the media type comes from the name's extension.

```rhai
let report = artifact("report.json", mesh_info(#{ input: "part.stl" }).to_json());
report.save("out/report.json");
emit(report);
```
