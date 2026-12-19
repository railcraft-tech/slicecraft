# ToolError

A tool that fails throws a map you can catch:

| Key | Holds |
|---|---|
| `tool` | The tool's name |
| `code` | 1 for a failure, 2 for bad arguments |
| `message` | What went wrong, starting with the tool's name |
| `output` | What the tool printed, if anything |

```rhai
try {
    resin_slice(#{ input: "huge.stl" });
} catch (e) {
    print(`${e.tool} failed: ${e.message}`);
}
```
