# Changelog

## 0.1.0 — 2026-12-30

- Initial release of `physgate`: headless physics-gate MCP server (`stdio` JSON-RPC 2.0) and CLI (`#![forbid(unsafe_code)]`).
- Supports both MCP 2025 handshake lifecycle (`2025-11-25`, `2025-06-18`, `2025-03-26`, `2024-11-05`) and 2026 stateless requests (`2026-07-28`, `_meta` version negotiation, `server/discover`).
- Built-in zero-external-tool checks:
  - `beadcheck v0.2.0` buildability (Mohr-Coulomb, Perrot/Roussel, free/braced wall & cylindrical shell buckling) and 2D half-bead thermal cooling (`T_core`, `T_mean`, `T_surf`) with `adaptive`/`uniform` `G4` dwell auto-repair and lab CSV calibration.
  - Pure-Rust mesh preflight (`STL` binary/ASCII, `OBJ`, JSON): watertightness, non-manifold edges, winding consistency, degenerate faces, NaN/Inf, Kahan-summed signed volume, surface area, overhang screening, and build-volume fit.
  - Toolpath kinematics safety checks: work-envelope bounds, average layer speed limit, travel/print ratio, non-monotonic Z transitions, empty extrusion layers, and adjacent layer-time jumps (>4x).
- Optional subprocess adapters with explicit `verdict: "unavailable"` reporting when absent: `varjam-cli`, `xvarna` / `xvarna-cli`, and `compas-forge`.
- Workspace path sandboxing (`--allow-root`), self-contained offline HTML/SVG reporting, and `config-snippet` generator for Claude, Cursor, VS Code, Windsurf, Gemini CLI, and Codex.
