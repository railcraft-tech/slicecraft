# The run

- `ARGS` is a constant map of the run's arguments: `script run --arg exposure=2.5` on the CLI, `args` over MCP.
- `cwd()` is the directory the script runs in.
- `emit(value)` adds a value to what the run returns. An [Artifact](Artifact.md) PNG comes back over MCP as an image; maps and arrays as JSON; strings as text. An array of Artifacts emits each, and a map with an Artifact in it (what `fdm_layer` returns) emits its data, then the file. The script's last value is emitted too.
- `print(text)` writes a line to the run's output; `debug(value)` writes the value with its line number.

A run stops after `timeout` seconds (300 by default) and may make at most 512 MiB of files and output. The timeout is checked between script operations: a tool call that is running (a slice, for example) finishes first. Files a tool writes to its own `output` count towards neither limit.

```rhai
let exposure = ARGS.exposure ?? 2.3;
print(`exposure ${exposure} in ${cwd()}`);
emit(#{ exposure: exposure });
```
