# slicecraft

Prepare 3D prints yourself with the CLI, or hand them over to an AI agent through the built-in MCP server. Script longer jobs in Rhai, where every command is a function.

slicecraft is a single fast Rust binary:

- **Resin slicing** in Rust for the **Elegoo Saturn 4 Ultra 16K**: STL/3MF to `.goo` or encrypted `.ctb`, with anti-aliasing, multi-threaded and streamed layer by layer. A 1-million-triangle, 1600-layer model slices at 16K in about 1.2 s with about 60 MB of memory on 8 cores.
- **Resin slice files**: read GOO and CTB (plain v2–v5 and encrypted), show settings, export any layer or the preview as PNG, change exposure and waits, convert GOO ↔ CTB.
- **Multi-colour FDM projects** for the **Elegoo Centauri Carbon 2** with the 4-slot CANVAS: build OrcaSlicer/ElegooSlicer project 3MFs from multi-part objects (inlays, modifiers, support blockers) on filament slots, with settings from the user's saved project or the slicer's stock presets for any nozzle; edit parts and per-object settings, paint colour bands, check the plate, and slice headless with the installed slicer for time and filament per slot.
- **Models**: size, volume, and closed-mesh checks, transforms, STL ↔ 3MF, shaded renders.
- **Agents see pictures**: renders, layers, and previews come back over MCP as images.

## Commands

```text
slicecraft printers list
slicecraft printers show saturn4-ultra-16k
slicecraft mesh info model.stl
slicecraft mesh transform model.stl -o placed.3mf --step rotate=0,0,90 --step scale=50% --step drop
slicecraft mesh render model.3mf -o model.png --view iso
slicecraft resin slice model.stl                      # model.goo for the Saturn 4 Ultra 16K
slicecraft resin slice model.stl -o model.ctb --set exposure=2.5 --set bottom_layers=6
slicecraft resin info model.goo --layers
slicecraft resin layer model.goo -1 -o top.png --crop auto
slicecraft resin edit model.goo -o model.ctb --set exposure=2.1
slicecraft resin settings
slicecraft fdm project "Lid=lid.stl@1 + inlay.stl@2" "Bottom=bottom.stl@1 + blocker.stl:support_blocker" --nozzle 0.4 -o plate.3mf
slicecraft fdm project saved-in-slicer.3mf --template my-settings.3mf --filament PLA:black PLA:white -o plate.3mf
slicecraft fdm info plate.3mf --diff my-settings.3mf
slicecraft fdm edit plate.3mf -o edited.3mf --set "Lid:ironing_type=top" --type "Bottom/1=modifier"
slicecraft fdm settings edited.3mf -o fine.3mf --nozzle 0.2
slicecraft fdm paint fine.3mf -o banded.3mf --object Lid --slot 3 --z 10-12 --subdivide 0.5
slicecraft fdm slice banded.3mf -o banded.gcode
slicecraft script run --code 'resin_slice(#{ input: "a.stl" })'
slicecraft mcp
```

## MCP

### Claude Code

Build the binary, then register it with the `claude` CLI. Everything after `--` is the command Claude Code starts:

```text
make release
claude mcp add slicecraft -- "$PWD/target/release/slicecraft" mcp
```

Use an absolute path to the binary, because Claude Code may start the server from another directory. `--scope` picks where the entry is saved:

| Scope | Effect |
|---|---|
| `local` (default) | Only you, only in the current project |
| `user` | You, in every project: `claude mcp add --scope user slicecraft -- /path/to/slicecraft mcp` |
| `project` | Everyone on the project: written to `.mcp.json` in the repository, to commit |

Check it with `claude mcp list`, or `/mcp` inside a Claude Code session. `claude mcp remove slicecraft` removes it. To give the agent the workflows as well, run `slicecraft skills install` in the project; it writes the skill to `.claude/skills/`.

### Other MCP clients

```json
{
  "mcpServers": {
    "slicecraft": { "command": "/path/to/slicecraft", "args": ["mcp"] }
  }
}
```

Every tool takes `cwd`, an absolute working directory. See [docs/MCP.md](docs/MCP.md) and `slicecraft skills install` for an agent skill describing the workflows.

## Build

```text
make            # debug build
make release    # target/release/slicecraft
make test
```

## Documentation

- [User guide](docs/user-guide/README.md)
- [Architecture](ARCHITECTURE.md)
- [Plans](context/plans/)

## Licence

GPL-3.0-only. See [LICENSE.md](LICENSE.md).
