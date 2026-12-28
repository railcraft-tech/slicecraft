SliceCraft
==========

MCP server & CLI toolbox to work with Resin and FDM prints. Designed as Agent-Native integration to improve workflows with Chitubox and Elegoo Slicers.
Operates with a lightning speed on `.goo`, `.stl`, `.3mf` and `.chitubox` files.

**Features:**
- Painting the model areas in FDM (multi-color FDM)
- Generating slicer projects
- Resizing models
- Adding supports, rotating models
- Agent can export preview screenshots of his work
- Internal scripting for lightning-speed in-memory batch operations on models
- Downloads models from various public & private libraries

Prepare 3D prints yourself with the CLI, or hand them over to an AI agent through the built-in MCP server. Script longer jobs in Rhai, where every command is a function.

## Commands

```text
slicecraft printers list
slicecraft printers show saturn4-ultra-16k
slicecraft library search "cable clip"                # Printables, MakerWorld, ... at once
slicecraft library files printables:3161               # attributes, print details, files
slicecraft library fetch makerworld:40146              # models/makerworld-40146/ (needs its token)
slicecraft mesh info model.stl
slicecraft mesh transform model.stl -o placed.3mf --step rotate=0,0,90 --step scale=50% --step drop
slicecraft mesh render model.3mf -o model.png --view iso
slicecraft resin slice model.stl                      # model.goo for the Saturn 4 Ultra 16K
slicecraft resin slice model.stl -o model.goo --set exposure=2.5 --set bottom_layers=6
slicecraft resin project model.stl --supports medium   # model.chitubox + model.cfgx for CHITUBOX
slicecraft resin info model.goo --layers
slicecraft resin layer model.goo -1 -o top.png --crop auto
slicecraft resin edit model.goo -o model-2.1s.goo --set exposure=2.1
slicecraft resin settings
slicecraft fdm project "Lid=lid.stl@1 + inlay.stl@2" "Bottom=bottom.stl@1 + blocker.stl:support_blocker" --nozzle 0.4 -o plate.3mf
slicecraft fdm project saved-in-slicer.3mf --template my-settings.3mf --filament PLA:black PLA:white -o plate.3mf
slicecraft fdm info plate.3mf --diff my-settings.3mf
slicecraft fdm edit plate.3mf -o edited.3mf --set "Lid:ironing_type=top" --type "Bottom/1=modifier"
slicecraft fdm settings edited.3mf -o fine.3mf --nozzle 0.2
slicecraft fdm paint fine.3mf -o banded.3mf --object Lid --slot 3 --z 10-12 --subdivide 0.5
slicecraft fdm slice banded.3mf -o banded.gcode
slicecraft fdm islands banded.gcode
slicecraft fdm layer banded.gcode 0 --show kinds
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

## Sponsorship

Sponsored by Railcraft.tech

## Licence

GPL-3.0-only. See [LICENSE.md](LICENSE.md).
