# Security Model

`physgate` is designed to sit inside an AI agent loop while limiting blast radius on local hardware and filesystems:

- **Workspace sandboxing:** In MCP mode, file paths are canonicalized and rejected if they escape configured `--allow-root` directories (default: current working directory), including symlink escapes and `..` traversal.
- **Read-only checks by default:** Every `gate_*` tool reads inputs without mutating them. `repair_gcode_dwells` writes only to a new output path unless `overwrite: true` is explicitly passed.
- **No shell interpolation:** Optional external adapters (`varjam-cli`, `xvarna-cli`, `compas-forge`) are invoked directly via `std::process::Command` argument arrays — never through `sh -c` or `cmd /C`.
- **No silent hardware clearance:** Every result carries `"certified_for_hardware": false`. Passing software checks does not authorize energized robot motion or structural loading without engineering review and physical testing.
- **No network calls or telemetry:** `physgate` runs 100% locally and emits self-contained offline HTML/SVG reports.

To report a vulnerability, open a private GitHub Security Advisory on `moaminmo/physgate`.
