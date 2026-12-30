//! CLI and MCP entry point for `physgate`.

use clap::{Parser, Subcommand};
use physgate::adapters::AdapterConfig;
use physgate::config::config_snippet;
use physgate::contract::{GateResult, GateVerdict};
use physgate::mcp::serve_stdio;
use physgate::sandbox::PathSandbox;
use physgate::tools::{GateContext, dispatch_tool};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "physgate",
    version,
    about = "Headless physics-gate MCP server and CLI for robotic fabrication and 3D printing."
)]
struct Cli {
    /// Allowed workspace root directory for file reads/writes (repeatable; defaults to cwd).
    #[arg(long = "allow-root", global = true)]
    allow_roots: Vec<PathBuf>,
    /// Optional explicit path to `varjam-cli`.
    #[arg(long, global = true)]
    varjam_bin: Option<PathBuf>,
    /// Optional explicit path to `xvarna` / `xvarna-cli`.
    #[arg(long, global = true)]
    xvarna_bin: Option<PathBuf>,
    /// Optional explicit path to `compas-forge`.
    #[arg(long, global = true)]
    compas_forge_bin: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the MCP JSON-RPC 2.0 server over stdio.
    Mcp,

    /// Report built-in physics engines, bundled materials, and optional backends.
    Capabilities,

    /// Screen a G-code, COMPAS FAB JSON, or `RoboDK` CSV toolpath.
    CheckToolpath {
        /// Toolpath file path.
        input: PathBuf,
        /// Material preset name or custom TOML path.
        #[arg(long)]
        material: String,
        /// Target safety factor for buildability screening.
        #[arg(long, default_value_t = 1.5)]
        target_sf: f64,
        /// Buckling boundary condition (`free_wall`, `ss_wall`, `clamped_wall`, `cylinder`, `auto`).
        #[arg(long, default_value = "free_wall")]
        bc: String,
        /// Optional panel length override (mm).
        #[arg(long)]
        wall_length_mm: Option<f64>,
        /// Optional cylinder radius override (mm).
        #[arg(long)]
        wall_radius_mm: Option<f64>,
        /// Imperfection knockdown multiplier `(0, 1]`.
        #[arg(long, default_value_t = 1.0)]
        knockdown: f64,
        /// Optional lateral nozzle-drag line load (N/m).
        #[arg(long, default_value_t = 0.0)]
        nozzle_drag_n_m: f64,
        /// Half-bead horizontal cells for 2D thermal solver.
        #[arg(long, default_value_t = 5)]
        lateral_cells: usize,
        /// Optional max envelope `[x,y,z]` in mm (comma-separated, e.g. `1000,1000,500`).
        #[arg(long)]
        envelope_mm: Option<String>,
        /// Optional max average layer speed (mm/s).
        #[arg(long)]
        max_speed_mm_s: Option<f64>,
        /// Treat `warn` verdict as exit code `0`.
        #[arg(long)]
        allow_warn: bool,
    },

    /// Inject minimal `G4 S...` dwells into G-code, re-parse, and verify.
    RepairGcode {
        /// Input G-code file.
        input: PathBuf,
        /// Material preset name or custom TOML path.
        #[arg(long)]
        material: String,
        /// Destination path for patched G-code.
        #[arg(long, short)]
        output: PathBuf,
        /// Allow overwriting an existing output file.
        #[arg(long)]
        overwrite: bool,
        /// Target safety factor.
        #[arg(long, default_value_t = 1.5)]
        target_sf: f64,
        /// Maximum pause before any single layer (seconds).
        #[arg(long, default_value_t = 600.0)]
        max_dwell_s: f64,
        /// Dwell strategy (`adaptive` or `uniform`).
        #[arg(long, default_value = "adaptive")]
        dwell_strategy: String,
        /// Buckling boundary condition.
        #[arg(long, default_value = "free_wall")]
        bc: String,
        /// Half-bead horizontal cells for 2D thermal solver.
        #[arg(long, default_value_t = 5)]
        lateral_cells: usize,
    },

    /// Audit an STL (binary/ASCII), OBJ, or JSON triangle mesh.
    CheckMesh {
        /// Input mesh path.
        input: PathBuf,
        /// Optional build-volume limit `x,y,z` in mesh units.
        #[arg(long)]
        build_volume: Option<String>,
        /// Overhang angle threshold from vertical (degrees).
        #[arg(long, default_value_t = 45.0)]
        overhang_deg: f64,
        /// Downgrade open/non-manifold edges from `block` to `warn`.
        #[arg(long)]
        allow_open: bool,
        /// Treat `warn` verdict as exit code `0`.
        #[arg(long)]
        allow_warn: bool,
    },

    /// Fit a validated material TOML preset from a UCT/shear or IR cooling CSV.
    Calibrate {
        /// Mode (`buildability` or `thermal`).
        mode: String,
        /// Input CSV file.
        csv: PathBuf,
        /// Base preset name or TOML path.
        #[arg(long)]
        material: String,
        /// Destination TOML path.
        #[arg(long, short)]
        output: PathBuf,
        /// Allow overwriting an existing output file.
        #[arg(long)]
        overwrite: bool,
    },

    /// Print a ready-to-paste MCP client configuration JSON snippet.
    ConfigSnippet {
        /// Target client (`claude`, `cursor`, `vscode`, `windsurf`, `gemini`, `codex`).
        #[arg(long, default_value = "claude")]
        client: String,
        /// Path to the `physgate` binary written into the snippet.
        #[arg(long, default_value = "physgate")]
        binary: String,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => ExitCode::from(code),
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::from(2)
        }
    }
}

#[allow(clippy::too_many_lines)]
fn run(cli: Cli) -> Result<u8, String> {
    let sandbox = PathSandbox::new(&cli.allow_roots)?;
    let ctx = GateContext {
        sandbox,
        adapters: AdapterConfig {
            varjam_bin: cli.varjam_bin,
            xvarna_bin: cli.xvarna_bin,
            compas_forge_bin: cli.compas_forge_bin,
        },
    };

    match cli.command {
        Command::Mcp => {
            serve_stdio(&ctx)?;
            Ok(0)
        }
        Command::Capabilities => print_result(
            &dispatch_tool(&ctx, "physgate_capabilities", &json!({}))?,
            false,
        ),
        Command::CheckToolpath {
            input,
            material,
            target_sf,
            bc,
            wall_length_mm,
            wall_radius_mm,
            knockdown,
            nozzle_drag_n_m,
            lateral_cells,
            envelope_mm,
            max_speed_mm_s,
            allow_warn,
        } => run_check_toolpath(
            &ctx,
            &input,
            &material,
            target_sf,
            &bc,
            wall_length_mm,
            wall_radius_mm,
            knockdown,
            nozzle_drag_n_m,
            lateral_cells,
            envelope_mm.as_deref(),
            max_speed_mm_s,
            allow_warn,
        ),
        Command::RepairGcode {
            input,
            material,
            output,
            overwrite,
            target_sf,
            max_dwell_s,
            dwell_strategy,
            bc,
            lateral_cells,
        } => run_repair_gcode(
            &ctx,
            &input,
            &material,
            &output,
            overwrite,
            target_sf,
            max_dwell_s,
            &dwell_strategy,
            &bc,
            lateral_cells,
        ),
        Command::CheckMesh {
            input,
            build_volume,
            overhang_deg,
            allow_open,
            allow_warn,
        } => {
            let mut args = json!({
                "path": input.display().to_string(),
                "overhang_deg": overhang_deg,
                "require_watertight": !allow_open,
            });
            if let Some(v) = build_volume {
                args["build_volume"] = parse_csv_vec3(&v)?;
            }
            print_result(&dispatch_tool(&ctx, "gate_mesh", &args)?, allow_warn)
        }
        Command::Calibrate {
            mode,
            csv,
            material,
            output,
            overwrite,
        } => {
            let args = json!({
                "mode": mode,
                "csv_path": csv.display().to_string(),
                "base_material": material,
                "output_path": output.display().to_string(),
                "overwrite": overwrite,
            });
            print_result(&dispatch_tool(&ctx, "calibrate_material", &args)?, false)
        }
        Command::ConfigSnippet { client, binary } => {
            let root = ctx.sandbox.roots()[0].display().to_string();
            let snippet = config_snippet(&client, &binary, &root)?;
            let encoded = serde_json::to_string_pretty(&snippet)
                .map_err(|e| format!("serialize error: {e}"))?;
            println!("{encoded}");
            Ok(0)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_check_toolpath(
    ctx: &GateContext,
    input: &std::path::Path,
    material: &str,
    target_sf: f64,
    bc: &str,
    wall_length_mm: Option<f64>,
    wall_radius_mm: Option<f64>,
    knockdown: f64,
    nozzle_drag_n_m: f64,
    lateral_cells: usize,
    envelope_mm: Option<&str>,
    max_speed_mm_s: Option<f64>,
    allow_warn: bool,
) -> Result<u8, String> {
    let mut args = json!({
        "path": input.display().to_string(),
        "material": material,
        "target_sf": target_sf,
        "bc": bc,
        "knockdown": knockdown,
        "nozzle_drag_n_m": nozzle_drag_n_m,
        "lateral_cells": lateral_cells,
    });
    if let Some(v) = wall_length_mm {
        args["wall_length_mm"] = json!(v);
    }
    if let Some(v) = wall_radius_mm {
        args["wall_radius_mm"] = json!(v);
    }
    if let Some(v) = envelope_mm {
        args["envelope_mm"] = parse_csv_vec3(v)?;
    }
    if let Some(v) = max_speed_mm_s {
        args["max_speed_mm_s"] = json!(v);
    }
    print_result(
        &dispatch_tool(ctx, "gate_print_toolpath", &args)?,
        allow_warn,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_repair_gcode(
    ctx: &GateContext,
    input: &std::path::Path,
    material: &str,
    output: &std::path::Path,
    overwrite: bool,
    target_sf: f64,
    max_dwell_s: f64,
    dwell_strategy: &str,
    bc: &str,
    lateral_cells: usize,
) -> Result<u8, String> {
    let args = json!({
        "path": input.display().to_string(),
        "material": material,
        "output_path": output.display().to_string(),
        "overwrite": overwrite,
        "target_sf": target_sf,
        "max_dwell_s": max_dwell_s,
        "dwell_strategy": dwell_strategy,
        "bc": bc,
        "lateral_cells": lateral_cells,
    });
    print_result(&dispatch_tool(ctx, "repair_gcode_dwells", &args)?, false)
}

fn parse_csv_vec3(raw: &str) -> Result<Value, String> {
    let vals: Result<Vec<f64>, _> = raw.split(',').map(|s| s.trim().parse::<f64>()).collect();
    let vals = vals.map_err(|_| format!("expected 3 comma-separated numbers, got '{raw}'"))?;
    if vals.len() != 3 || !vals.iter().all(|v| v.is_finite() && *v > 0.0) {
        return Err(format!("expected 3 positive numbers, got '{raw}'"));
    }
    Ok(json!(vals))
}

fn print_result(res: &GateResult, allow_warn: bool) -> Result<u8, String> {
    let encoded = serde_json::to_string_pretty(res).map_err(|e| format!("serialize error: {e}"))?;
    println!("{encoded}");
    Ok(match res.verdict {
        GateVerdict::Pass => 0,
        GateVerdict::Warn => u8::from(!allow_warn),
        GateVerdict::Block => 1,
        GateVerdict::Unavailable => 2,
    })
}
