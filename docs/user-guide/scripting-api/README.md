# Scripting API

`slicecraft script run` and the MCP tool `script_run` run a [Rhai](https://rhai.rs) script in a working directory. Every MCP tool except `script_run` is a function in it, under the same name, taking the same arguments as a map without `cwd`. A script can only use what this index lists; `slicecraft script api NAME` (MCP: `script_api`) prints one page.

`slicecraft script reference [NAME]` (MCP: `script_reference`) prints the reference generated from the code. Without a name it is an index, one line per entry; with a name that entry in full; with `--all` (MCP: `all`) every entry in full: every tool function with its arguments and the data it returns, every helper function with parameter names, types, and return type, every type's methods and properties, and every result structure with its fields — each with the doc comment written next to it in the Rust source. `--format json` gives the same as data; `--builtins` adds Rhai's own library.

| Page | What it covers |
|---|---|
| [tools.md](tools.md) | The tool functions, how they are called, and what they return |
| [Artifact.md](Artifact.md) | Files commands make in memory (PNG pictures, JSON), and `artifact()` |
| [run.md](run.md) | `ARGS`, `cwd`, `emit`, `print`, `debug` |
| [files.md](files.md) | Reading and writing files inside the directory |
| [memory.md](memory.md) | Projects held in memory between tool calls (`mem:NAME`), `mem_list`, `mem_drop` |
| [ToolError.md](ToolError.md) | What a failed tool throws |
| [language.md](language.md) | The Rhai language and the packages turned on |

```rhai
// Slice every STL in models/ and report the print time of each.
for file in list_files("models", "stl") {
    let r = resin_slice(#{ input: file, set: ["exposure=2.4"] });
    print(`${file}: ${r.layers} layers, ${r.print_seconds} s`);
}
```
