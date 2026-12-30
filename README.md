# physgate

Headless physics-gate MCP server and CLI for robotic fabrication and large-format 3D printing.

Most MCP bridges in CAD/AEC focus on *generating* geometry. `physgate` sits at the other end of the loop — right before code or toolpaths reach hardware — and returns structured `pass`, `warn`, `block`, or `unavailable` verdicts with exact geometric witnesses and verified auto-repair.

![physgate MCP agent loop: BLOCK -> repair_gcode_dwells -> PASS](assets/demo.gif)

- **Zero Rhino, zero GPU, zero Python required** for core checks (`unsafe_code = "forbid"`, single Rust binary).
- **Dual MCP protocol support** over `stdio` JSON-RPC 2.0: legacy handshake clients (`2025-11-25`, `2025-06-18`, `2025-03-26`, `2024-11-05`) and stateless 2026 clients (`2026-07-28`, `server/discover`).
- **Real physics, not LLM guesswork:** powered directly by [`beadcheck`](https://github.com/moaminmo/beadcheck) (`v0.2.0`), pure-Rust mesh preflight (`STL` binary/ASCII, `OBJ`, JSON), and kinematic safety checks.
- **Optional deep backends** auto-detected on `PATH`: [`Varjam`](https://github.com/moaminmo/Varjam) (`varjam-cli`), [`compas-forge`](https://github.com/moaminmo/compas-forge), and [`Xvarna`](https://github.com/moaminmo/Xvarna) (`xvarna`). If missing, tools return `verdict: "unavailable"` with install instructions rather than failing silently or fabricating numbers.

## Install

Download a prebuilt archive from [Releases](https://github.com/moaminmo/physgate/releases) (Linux `x86_64` and Windows `x86_64` with `SHA256SUMS.txt`), or install from source on any platform (including macOS `arm64`) with Rust (edition 2024):

```sh
cargo install --git https://github.com/moaminmo/physgate.git --locked
```

Generate a ready-to-paste MCP configuration for your client:

```sh
physgate config-snippet --client claude --allow-root /path/to/your/workspace
# Supported clients: claude, cursor, vscode, windsurf, gemini, codex
```

## Example MCP session

Every tool returns the same verdict envelope with `"certified_for_hardware": false`, exact findings, witnesses, numeric metrics, and a concrete `next_action`.

1. Agent calls `gate_print_toolpath` on a fast 16-layer concrete wall (`examples/concrete_wall.gcode`, Wolfs et al. 2018):

```json
{
  "tool": "gate_print_toolpath",
  "verdict": "block",
  "certified_for_hardware": false,
  "summary": "concrete_wall.gcode (concrete-wolfs2018, 16 layers, 152.0 mm): Block",
  "findings": [
    {
      "code": "elasticbuckling",
      "severity": "error",
      "message": "buildability failed: min_plastic_sf=2.99 (L1), min_buckling_sf=1.30 (L16, bc=free_wall), target=1.50"
    }
  ],
  "next_action": "Call repair_gcode_dwells with the same material/options to inject minimal G4 pauses and re-verify."
}
```

2. Agent calls `repair_gcode_dwells` (`dwell_strategy: "adaptive"`): `physgate` inserts 2 minimal `G4` pauses (`+609.9 s`, vs 15 uniform pauses / `+762.8 s`), **re-parses the patched G-code**, re-runs the solver, and returns:

```json
{
  "tool": "repair_gcode_dwells",
  "verdict": "pass",
  "certified_for_hardware": false,
  "metrics": {
    "dwell_insertions": 2,
    "added_dwell_s": 609.9,
    "before_governing_sf": 1.30,
    "after_governing_sf": 1.50,
    "reverified": true
  }
}
```

## Tools (8 total)

| Tool | Built-in / Optional | What it checks or produces |
| --- | --- | --- |
| `physgate_capabilities` | Built-in | Active engines, bundled materials, sandbox roots, and detected external backends. |
| `gate_print_toolpath` | Built-in (`beadcheck` v0.2) | Mohr-Coulomb / Perrot plastic collapse, free/braced/shell elastic buckling (`free_wall`, `ss_wall`, `clamped_wall`, `cylinder`, `auto`), 2D half-bead transient cooling (`T_core` slump, `T_mean` cold-joint, `T_surf` IR parity), envelope & speed safety. |
| `repair_gcode_dwells` | Built-in (`beadcheck` v0.2) | Minimal `adaptive` or `uniform` `G4 S...` injection with independent re-parse and re-verification in the same call. |
| `gate_mesh` | Built-in | Binary/ASCII `STL`, `OBJ`, JSON: NaN/Inf, open boundary edges, non-manifold edges, winding conflicts, inverted normals, degenerate/duplicate faces, Kahan signed volume, overhang area fraction, build-volume fit. |
| `calibrate_material` | Built-in (`beadcheck` v0.2) | Fits validated custom TOML presets from UCT/shear (`age_s,e_kpa,c_kpa`) or single-bead IR cooling (`time_s,temp_c`) CSVs. |
| `render_gate_report` | Built-in | Self-contained offline HTML report with inline SVG plots (no CDNs or external requests). |
| `gate_solar_exposure` | Optional (`xvarna`) | Delegates `daylight-factor`, `isovist`, or `visibility-graph` checks to `xvarna` CLI. |
| `gate_motion_clearance` | Optional (`compas-forge`) | Delegates rigid-motion swept clearance verification to `compas-forge`. |

## CLI usage

Every gate is also usable directly from a terminal or CI pipeline (exit codes: `0` pass, `1` block or warn without `--allow-warn`, `2` error or unavailable optional backend):

```sh
physgate capabilities
physgate check-toolpath examples/concrete_wall.gcode --material concrete-wolfs2018
physgate repair-gcode examples/concrete_wall.gcode --material concrete-wolfs2018 -o wall_fixed.gcode
physgate check-toolpath examples/cf_abs_box.gcode --material cf-abs-baam --envelope-mm 150,150,200
physgate check-mesh examples/open_box.stl
physgate check-mesh examples/open_box.stl --allow-open --allow-warn
physgate calibrate buildability uct.csv --material clay-extrusion -o my_mix.toml
```

## Security & verification

- **Path sandboxing:** MCP file access is canonicalized and constrained to `--allow-root` directories (default: current working directory); `..` traversal and symlink escapes return `isError: true`.
- **Read-only by default:** `gate_*` tools never modify inputs; writers refuse to overwrite existing files unless `overwrite: true` is passed.
- **No shell interpolation:** optional external backends execute directly via argument arrays (`std::process::Command`).
- **No network or telemetry.**

See [SECURITY.md](SECURITY.md) for the full threat model.

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --all-targets --locked
```

[`tests/gate_integration.rs`](tests/gate_integration.rs) spawns the real `physgate mcp` binary over `stdio` covering legacy `2025-11-25` handshake, stateless `2026-07-28` `server/discover`, silent notifications, `BLOCK -> repair_gcode_dwells -> PASS` re-verification, path-traversal rejection, binary/ASCII STL and OBJ mesh checks (open box, closed cube volume/area, inverted normals, NaN coords), overwrite protection, calibration round-trip, offline HTML/SVG checks, honest `unavailable` backend responses, and CLI exit codes. Underlying buildability and 2D thermal solvers are verified in [`beadcheck`](https://github.com/moaminmo/beadcheck#verification) against Euler, Greenhill (`7.8373474`), Timoshenko (`k = 4.0`), and Heisler 2D slab (`Bi = 1.0`) analytical solutions.

## Limitations

- **Not hardware certification.** Every output sets `"certified_for_hardware": false`.
- **Mesh self-intersection:** the built-in `gate_mesh` checks topology, orientation, degenerates, overhangs, and volume; for exact-rational triangle self-intersection checks, install [`varjam-cli`](https://github.com/moaminmo/Varjam).
- **3D nonlinear phenomena:** full coupled thermo-mechanical FEM, large-strain creep, shrinkage cracking, and energized robot acceptance testing remain outside scope.
- **Illustrative presets:** presets flagged `illustrative: true` emit a warning; calibrate with `calibrate_material` before production runs.

## License

MIT — see [LICENSE](LICENSE).
