//! Typed MCP tool definitions, JSON Schemas, and unified execution shared by MCP and CLI.

use crate::adapters::{
    AdapterConfig, probe_backends, run_compas_forge_clearance, run_xvarna_solar,
};
use crate::contract::{GateFinding, GateResult, GateVerdict, Severity};
use crate::mesh::{MeshCheckOptions, evaluate_mesh_gate, load_mesh};
use crate::sandbox::PathSandbox;
use crate::toolpath_safety::{ToolpathSafetyLimits, check_toolpath_safety};
use beadcheck::buildability::{BoundaryCondition, BuildabilityOptions, DwellStrategy};
use beadcheck::calibrate::{calibrate_buildability_from_csv, calibrate_thermal_from_csv};
use beadcheck::material::Material;
use beadcheck::report::render_html;
use beadcheck::thermal::ThermalOverrides;
use beadcheck::toolpath::{
    InputFormat, Toolpath, ToolpathOptions, inject_gcode_dwells, parse_gcode,
};
use beadcheck::{analyze, optimize_schedule};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

/// Runtime context passed into every tool execution.
#[derive(Clone, Debug)]
pub struct GateContext {
    /// Filesystem containment rules.
    pub sandbox: PathSandbox,
    /// Optional external backend executables.
    pub adapters: AdapterConfig,
}

/// Returns the complete list of MCP tool definitions with JSON Schemas.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "physgate_capabilities",
            "description": "Report built-in physics engines, bundled beadcheck materials, workspace sandbox roots, and detected optional external backends (varjam-cli, xvarna, compas-forge).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "gate_print_toolpath",
            "description": "Screen a G-code, COMPAS FAB JSON, or RoboDK CSV toolpath for buildability (plastic collapse, free/braced/shell elastic buckling), 2D half-bead thermal cooling (core slump & mean cold-joint), and kinematic envelope/speed safety.",
            "inputSchema": {
                "type": "object",
                "required": ["material"],
                "properties": {
                    "path": { "type": "string", "description": "Path to .gcode, .json, or .csv inside allowed workspace root." },
                    "gcode": { "type": "string", "description": "Raw G-code content (alternative to path)." },
                    "material": { "type": "string", "description": "Built-in preset (e.g. concrete-wolfs2018, cf-abs-baam, clay-extrusion) or custom TOML path." },
                    "target_sf": { "type": "number", "default": 1.5 },
                    "bc": { "type": "string", "enum": ["free_wall", "ss_wall", "clamped_wall", "cylinder", "auto"], "default": "free_wall" },
                    "wall_length_mm": { "type": "number" },
                    "wall_radius_mm": { "type": "number" },
                    "knockdown": { "type": "number", "default": 1.0 },
                    "nozzle_drag_n_m": { "type": "number", "default": 0.0 },
                    "lateral_cells": { "type": "integer", "minimum": 1, "maximum": 32, "default": 5 },
                    "bead_width_mm": { "type": "number" },
                    "layer_height_mm": { "type": "number" },
                    "fallback_speed_mm_s": { "type": "number" },
                    "ambient_c": { "type": "number" },
                    "bed_c": { "type": "number" },
                    "extrude_c": { "type": "number" },
                    "envelope_mm": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "max_speed_mm_s": { "type": "number" }
                }
            }
        }),
        json!({
            "name": "repair_gcode_dwells",
            "description": "Compute minimal adaptive or uniform G4 cooling/curing pauses, inject them into G-code, re-parse and re-verify the patched result inside the same call, and return before/after metrics plus optional output file.",
            "inputSchema": {
                "type": "object",
                "required": ["material"],
                "properties": {
                    "path": { "type": "string", "description": "Source G-code file inside allowed workspace root." },
                    "gcode": { "type": "string", "description": "Raw G-code string (alternative to path)." },
                    "output_path": { "type": "string", "description": "Optional destination path for patched G-code." },
                    "overwrite": { "type": "boolean", "default": false },
                    "material": { "type": "string" },
                    "target_sf": { "type": "number", "default": 1.5 },
                    "max_dwell_s": { "type": "number", "default": 600.0 },
                    "dwell_strategy": { "type": "string", "enum": ["adaptive", "uniform"], "default": "adaptive" },
                    "bc": { "type": "string", "enum": ["free_wall", "ss_wall", "clamped_wall", "cylinder", "auto"], "default": "free_wall" },
                    "wall_length_mm": { "type": "number" },
                    "wall_radius_mm": { "type": "number" },
                    "knockdown": { "type": "number", "default": 1.0 },
                    "nozzle_drag_n_m": { "type": "number", "default": 0.0 },
                    "lateral_cells": { "type": "integer", "minimum": 1, "maximum": 32, "default": 5 },
                    "bead_width_mm": { "type": "number" },
                    "layer_height_mm": { "type": "number" },
                    "fallback_speed_mm_s": { "type": "number" },
                    "ambient_c": { "type": "number" },
                    "bed_c": { "type": "number" },
                    "extrude_c": { "type": "number" }
                }
            }
        }),
        json!({
            "name": "gate_mesh",
            "description": "Audit a binary/ASCII STL, OBJ, or JSON triangle mesh for non-finite coords, open boundaries, non-manifold edges, winding conflicts, inverted normals, degenerate/duplicate faces, overhang fraction, and build-volume fit.",
            "inputSchema": {
                "type": "object",
                "required": ["path"],
                "properties": {
                    "path": { "type": "string" },
                    "build_volume": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "overhang_deg": { "type": "number", "default": 45.0 },
                    "require_watertight": { "type": "boolean", "default": true }
                }
            }
        }),
        json!({
            "name": "calibrate_material",
            "description": "Fit a custom validated TOML material preset from either a buildability CSV (age_s,e_kpa,c_kpa or yield_kpa) or a thermal IR cooling CSV (time_s,temp_c).",
            "inputSchema": {
                "type": "object",
                "required": ["mode", "csv_path", "base_material", "output_path"],
                "properties": {
                    "mode": { "type": "string", "enum": ["buildability", "thermal"] },
                    "csv_path": { "type": "string" },
                    "base_material": { "type": "string" },
                    "output_path": { "type": "string" },
                    "overwrite": { "type": "boolean", "default": false },
                    "bead_width_mm": { "type": "number" },
                    "layer_height_mm": { "type": "number" },
                    "ambient_c": { "type": "number" },
                    "bed_c": { "type": "number" },
                    "extrude_c": { "type": "number" },
                    "lateral_cells": { "type": "integer", "minimum": 1, "maximum": 32, "default": 5 },
                    "fit_h_only": { "type": "boolean", "default": false }
                }
            }
        }),
        json!({
            "name": "render_gate_report",
            "description": "Write a self-contained offline HTML report with inline SVG buildability/thermal plots (no external URLs or CDNs) for a toolpath.",
            "inputSchema": {
                "type": "object",
                "required": ["path", "material", "output_path"],
                "properties": {
                    "path": { "type": "string" },
                    "material": { "type": "string" },
                    "output_path": { "type": "string" },
                    "overwrite": { "type": "boolean", "default": false },
                    "target_sf": { "type": "number", "default": 1.5 },
                    "bc": { "type": "string", "enum": ["free_wall", "ss_wall", "clamped_wall", "cylinder", "auto"], "default": "free_wall" },
                    "lateral_cells": { "type": "integer", "minimum": 1, "maximum": 32, "default": 5 }
                }
            }
        }),
        json!({
            "name": "gate_solar_exposure",
            "description": "Run headless solar/daylight/visibility checks via the optional xvarna CLI backend (returns verdict=unavailable with install guidance if xvarna is not installed).",
            "inputSchema": {
                "type": "object",
                "required": ["obj_path", "mode"],
                "properties": {
                    "obj_path": { "type": "string" },
                    "mode": { "type": "string", "enum": ["daylight-factor", "isovist", "visibility-graph"] },
                    "args": { "type": "array", "items": { "type": "string" }, "default": [] }
                }
            }
        }),
        json!({
            "name": "gate_motion_clearance",
            "description": "Delegate rigid-motion swept clearance verification to the optional compas-forge backend (returns verdict=unavailable with install guidance if not installed).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "args": { "type": "array", "items": { "type": "string" }, "default": [] }
                }
            }
        }),
    ]
}

/// Dispatches one named tool call with JSON arguments.
pub fn dispatch_tool(ctx: &GateContext, name: &str, args: &Value) -> Result<GateResult, String> {
    match name {
        "physgate_capabilities" => Ok(tool_capabilities(ctx)),
        "gate_print_toolpath" => tool_gate_print(ctx, args),
        "repair_gcode_dwells" => tool_repair_gcode(ctx, args),
        "gate_mesh" => tool_gate_mesh(ctx, args),
        "calibrate_material" => tool_calibrate(ctx, args),
        "render_gate_report" => tool_render_report(ctx, args),
        "gate_solar_exposure" => tool_solar(ctx, args),
        "gate_motion_clearance" => Ok(tool_motion(ctx, args)),
        other => Err(format!("unknown tool '{other}'")),
    }
}

fn tool_capabilities(ctx: &GateContext) -> GateResult {
    let presets: Vec<Value> = Material::built_ins()
        .into_iter()
        .map(|m| {
            json!({
                "name": m.name,
                "family": m.family,
                "illustrative": m.illustrative,
                "source": m.source,
            })
        })
        .collect();
    let backends = probe_backends(&ctx.adapters);
    let roots: Vec<String> = ctx
        .sandbox
        .roots()
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    GateResult::new(
        "physgate_capabilities",
        GateVerdict::Pass,
        format!(
            "physgate {} ready ({} built-in materials, {} external backend(s) detected)",
            env!("CARGO_PKG_VERSION"),
            presets.len(),
            backends.iter().filter(|b| b.available).count()
        ),
        Vec::new(),
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "builtin_engines": ["beadcheck_v0_2", "mesh_preflight_stl_obj_json", "toolpath_safety"],
            "sandbox_roots": roots,
            "materials": presets,
            "optional_backends": backends,
        }),
        None,
    )
}

fn tool_gate_print(ctx: &GateContext, args: &Value) -> Result<GateResult, String> {
    let mat = load_material_sandboxed(ctx, req_str(args, "material")?)?;
    let (label, _raw_opt, tp) = load_toolpath_arg(ctx, args, &mat)?;
    let target_sf = opt_f64(args, "target_sf").unwrap_or(1.5);
    let build_opts = parse_build_opts(args, DwellStrategy::Adaptive)?;
    let thermal_ov = parse_thermal_ov(args);
    let rep = analyze(&label, &mat, &tp, target_sf, &build_opts, thermal_ov)?;
    let limits = ToolpathSafetyLimits {
        envelope_m: opt_vec3(args, "envelope_mm")?.map(|v| [v[0] * 1e-3, v[1] * 1e-3, v[2] * 1e-3]),
        max_speed_m_s: opt_f64(args, "max_speed_mm_s").map(|v| v * 1e-3),
        max_travel_ratio: None,
    };
    let (safety, mut findings) = check_toolpath_safety(&tp, limits);
    let (blocked, warned) = append_physics_findings(&rep, &mat, &mut findings);
    let verdict = if blocked {
        GateVerdict::Block
    } else if warned {
        GateVerdict::Warn
    } else {
        GateVerdict::Pass
    };
    let next_action = if tp.format == InputFormat::Gcode && !rep.passed {
        Some("Call repair_gcode_dwells with the same material/options to inject minimal G4 pauses and re-verify.".into())
    } else {
        None
    };
    let summary = format!(
        "{label} ({}, {} layers, {:.1} mm): {:?}",
        mat.name,
        tp.layers.len(),
        tp.total_height_m * 1000.0,
        verdict
    );
    Ok(GateResult::new(
        "gate_print_toolpath",
        verdict,
        summary,
        findings,
        json!({
            "format": tp.format,
            "footprint": tp.footprint,
            "total_height_mm": tp.total_height_m * 1000.0,
            "total_duration_s": tp.total_duration_s,
            "buildability": rep.buildability.as_ref().map(|b| json!({
                "boundary_condition": b.boundary_condition,
                "knockdown": b.knockdown,
                "min_plastic_sf": b.min_plastic_sf,
                "min_plastic_layer": b.min_plastic_layer + 1,
                "min_buckling_sf": b.min_buckling_sf,
                "min_buckling_layer": b.min_buckling_layer + 1,
                "governing_sf": b.governing_sf,
                "governing_mode": b.governing_mode,
                "passed": b.passed,
            })),
            "thermal": rep.thermal.as_ref().map(|t| json!({
                "lateral_cells": t.lateral_cells,
                "max_core_observed_c": t.max_core_observed_c,
                "min_mean_observed_c": t.min_substrate_observed_c,
                "max_mean_observed_c": t.max_substrate_observed_c,
                "min_surface_observed_c": t.min_surface_observed_c,
                "cold_joint_layers": t.cold_joint_layers,
                "slump_layers": t.slump_layers,
                "passed": t.passed,
            })),
            "safety": safety,
        }),
        next_action,
    ))
}

fn append_physics_findings(
    rep: &beadcheck::AnalysisReport,
    mat: &Material,
    findings: &mut Vec<GateFinding>,
) -> (bool, bool) {
    let mut blocked = !rep.passed || findings.iter().any(|f| f.severity == Severity::Error);
    let mut warned = findings.iter().any(|f| f.severity == Severity::Warn);
    if let Some(b) = &rep.buildability
        && !b.passed
    {
        blocked = true;
        findings.push(GateFinding {
            code: format!("{:?}", b.governing_mode).to_ascii_lowercase(),
            severity: Severity::Error,
            message: format!(
                "buildability failed: min_plastic_sf={:.2} (L{}), min_buckling_sf={:.2} (L{}, bc={}), target={:.2}",
                b.min_plastic_sf,
                b.min_plastic_layer + 1,
                b.min_buckling_sf,
                b.min_buckling_layer + 1,
                b.boundary_condition,
                b.target_sf
            ),
            witness: Some(json!({
                "min_plastic_layer": b.min_plastic_layer + 1,
                "min_buckling_layer": b.min_buckling_layer + 1,
                "governing_sf": b.governing_sf
            })),
        });
    }
    if let Some(t) = &rep.thermal {
        if t.slump_layers > 0 {
            blocked = true;
            findings.push(GateFinding {
                code: "thermal_slump_risk".into(),
                severity: Severity::Error,
                message: format!(
                    "{} layer(s) exceed core max {:.0} C (peak core {:.1} C, surf min {:.1} C)",
                    t.slump_layers,
                    t.max_substrate_temp_c,
                    t.max_core_observed_c,
                    t.min_surface_observed_c
                ),
                witness: Some(
                    json!({ "slump_layers": t.slump_layers, "max_core_c": t.max_core_observed_c }),
                ),
            });
        }
        if t.cold_joint_layers > 0 {
            blocked = true;
            findings.push(GateFinding {
                code: "thermal_cold_joint_risk".into(),
                severity: Severity::Error,
                message: format!(
                    "{} layer(s) drop below mean min {:.0} C (dwell cannot fix cooling; print faster or raise ambient)",
                    t.cold_joint_layers, t.min_substrate_temp_c
                ),
                witness: Some(json!({ "cold_joint_layers": t.cold_joint_layers })),
            });
        }
    }
    if mat.illustrative {
        warned = true;
        findings.push(GateFinding {
            code: "illustrative_material".into(),
            severity: Severity::Warn,
            message: format!(
                "preset '{}' contains illustrative parameters; run calibrate_material before hardware execution",
                mat.name
            ),
            witness: None,
        });
    }
    (blocked, warned)
}

fn tool_repair_gcode(ctx: &GateContext, args: &Value) -> Result<GateResult, String> {
    let mat = load_material_sandboxed(ctx, req_str(args, "material")?)?;
    let (label, raw_opt, tp) = load_toolpath_arg(ctx, args, &mat)?;
    if tp.format != InputFormat::Gcode {
        return Err("repair_gcode_dwells supports G-code inputs only".into());
    }
    let raw = raw_opt.ok_or("internal error: missing raw G-code text")?;
    let target_sf = opt_f64(args, "target_sf").unwrap_or(1.5);
    let max_dwell_s = opt_f64(args, "max_dwell_s").unwrap_or(600.0);
    let strategy = match opt_str(args, "dwell_strategy").unwrap_or("adaptive") {
        "adaptive" => DwellStrategy::Adaptive,
        "uniform" => DwellStrategy::Uniform,
        other => return Err(format!("invalid dwell_strategy '{other}'")),
    };
    let build_opts = parse_build_opts(args, strategy)?;
    let thermal_ov = parse_thermal_ov(args);

    let before = analyze(&label, &mat, &tp, target_sf, &build_opts, thermal_ov)?;
    let (dwells, _opt_rep) = optimize_schedule(
        &label,
        &mat,
        &tp,
        target_sf,
        max_dwell_s,
        &build_opts,
        thermal_ov,
    )?;
    let patched = inject_gcode_dwells(&raw, &tp, &dwells);

    // Independent re-parse and re-verification of the patched G-code string.
    let tp_opts = parse_tp_opts(args);
    let reparsed = parse_gcode(
        &patched,
        mat.common.default_bead_width_m,
        mat.common.default_layer_height_m,
        tp_opts,
    )?;
    let after = analyze(&label, &mat, &reparsed, target_sf, &build_opts, thermal_ov)?;

    let mut written_to = None;
    if let Some(out_raw) = opt_str(args, "output_path") {
        let overwrite = opt_bool(args, "overwrite").unwrap_or(false);
        let dest = ctx.sandbox.resolve_write(out_raw, overwrite)?;
        fs::write(&dest, &patched)
            .map_err(|e| format!("failed to write '{}': {e}", dest.display()))?;
        written_to = Some(dest.display().to_string());
    }

    let dwell_count = dwells.iter().filter(|&&d| d > 1.0e-3).count();
    let added_s: f64 = dwells.iter().sum();
    let verdict = if after.passed {
        GateVerdict::Pass
    } else {
        GateVerdict::Block
    };
    let summary = format!(
        "{label}: injected {dwell_count} G4 pause(s) (+{added_s:.1} s), re-parsed & verified -> {verdict:?}"
    );
    let mut metrics = json!({
        "dwell_insertions": dwell_count,
        "added_dwell_s": added_s,
        "before_duration_s": tp.total_duration_s,
        "after_duration_s": reparsed.total_duration_s,
        "before_passed": before.passed,
        "after_passed": after.passed,
        "reverified": true,
        "output_path": written_to,
        "before_governing_sf": before.buildability.as_ref().map(|b| b.governing_sf),
        "after_governing_sf": after.buildability.as_ref().map(|b| b.governing_sf),
        "before_max_core_c": before.thermal.as_ref().map(|t| t.max_core_observed_c),
        "after_max_core_c": after.thermal.as_ref().map(|t| t.max_core_observed_c),
        "after_min_surface_c": after.thermal.as_ref().map(|t| t.min_surface_observed_c),
    });
    if written_to.is_none() && patched.len() <= 32_768 {
        metrics["patched_gcode"] = Value::String(patched);
    }

    Ok(GateResult::new(
        "repair_gcode_dwells",
        verdict,
        summary,
        Vec::new(),
        metrics,
        if after.passed {
            None
        } else {
            Some(
                "Increase max_dwell_s, add lateral bracing (--bc), or adjust ambient/print speed."
                    .into(),
            )
        },
    ))
}

fn tool_gate_mesh(ctx: &GateContext, args: &Value) -> Result<GateResult, String> {
    let resolved = ctx.sandbox.resolve_read(req_str(args, "path")?)?;
    let mesh = load_mesh(&resolved)?;
    let opts = MeshCheckOptions {
        build_volume: opt_vec3(args, "build_volume")?,
        overhang_deg: opt_f64(args, "overhang_deg").unwrap_or(45.0),
        require_watertight: opt_bool(args, "require_watertight").unwrap_or(true),
    };
    let label = resolved
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("mesh");
    Ok(evaluate_mesh_gate(label, &mesh, opts))
}

fn tool_calibrate(ctx: &GateContext, args: &Value) -> Result<GateResult, String> {
    let mode = req_str(args, "mode")?;
    let csv_path = ctx.sandbox.resolve_read(req_str(args, "csv_path")?)?;
    let base = load_material_sandboxed(ctx, req_str(args, "base_material")?)?;
    let overwrite = opt_bool(args, "overwrite").unwrap_or(false);
    let out_path = ctx
        .sandbox
        .resolve_write(req_str(args, "output_path")?, overwrite)?;
    let csv = fs::read_to_string(&csv_path)
        .map_err(|e| format!("failed to read '{}': {e}", csv_path.display()))?;

    let (mat, summary) = match mode {
        "buildability" => calibrate_buildability_from_csv(&base, &csv)?,
        "thermal" => {
            let width_m = opt_f64(args, "bead_width_mm")
                .map_or(base.common.default_bead_width_m, |v| v * 1e-3);
            let height_m = opt_f64(args, "layer_height_mm")
                .map_or(base.common.default_layer_height_m, |v| v * 1e-3);
            let fit_h_only = opt_bool(args, "fit_h_only").unwrap_or(false);
            calibrate_thermal_from_csv(
                &base,
                &csv,
                width_m,
                height_m,
                parse_thermal_ov(args),
                fit_h_only,
            )?
        }
        other => {
            return Err(format!(
                "invalid mode '{other}'; expected buildability or thermal"
            ));
        }
    };
    let toml_text = mat.to_toml_string()?;
    fs::write(&out_path, toml_text)
        .map_err(|e| format!("failed to write '{}': {e}", out_path.display()))?;
    Ok(GateResult::new(
        "calibrate_material",
        GateVerdict::Pass,
        format!(
            "Calibrated '{}' from {} row(s) -> {}",
            base.name,
            summary.samples,
            out_path.display()
        ),
        Vec::new(),
        json!({ "output_path": out_path.display().to_string(), "summary": summary }),
        None,
    ))
}

fn tool_render_report(ctx: &GateContext, args: &Value) -> Result<GateResult, String> {
    let mat = load_material_sandboxed(ctx, req_str(args, "material")?)?;
    let (label, _raw, tp) = load_toolpath_arg(ctx, args, &mat)?;
    let overwrite = opt_bool(args, "overwrite").unwrap_or(false);
    let out_path = ctx
        .sandbox
        .resolve_write(req_str(args, "output_path")?, overwrite)?;
    let target_sf = opt_f64(args, "target_sf").unwrap_or(1.5);
    let build_opts = parse_build_opts(args, DwellStrategy::Adaptive)?;
    let rep = analyze(
        &label,
        &mat,
        &tp,
        target_sf,
        &build_opts,
        parse_thermal_ov(args),
    )?;
    let html = render_html(&rep);
    let bytes = html.len();
    fs::write(&out_path, html)
        .map_err(|e| format!("failed to write '{}': {e}", out_path.display()))?;
    Ok(GateResult::new(
        "render_gate_report",
        if rep.passed {
            GateVerdict::Pass
        } else {
            GateVerdict::Block
        },
        format!(
            "Wrote offline HTML/SVG report ({bytes} bytes) to {}",
            out_path.display()
        ),
        Vec::new(),
        json!({ "output_path": out_path.display().to_string(), "bytes": bytes, "passed": rep.passed }),
        None,
    ))
}

fn tool_solar(ctx: &GateContext, args: &Value) -> Result<GateResult, String> {
    let obj_path = ctx.sandbox.resolve_read(req_str(args, "obj_path")?)?;
    let mode = req_str(args, "mode")?;
    let extra = opt_str_vec(args, "args");
    Ok(run_xvarna_solar(&ctx.adapters, &obj_path, mode, &extra))
}

fn tool_motion(ctx: &GateContext, args: &Value) -> GateResult {
    let extra = opt_str_vec(args, "args");
    run_compas_forge_clearance(&ctx.adapters, &extra)
}

fn load_material_sandboxed(ctx: &GateContext, spec: &str) -> Result<Material, String> {
    let is_builtin = Material::built_ins().iter().any(|m| m.name == spec);
    if is_builtin {
        return Material::load(spec);
    }
    let resolved = ctx.sandbox.resolve_read(spec)?;
    Material::load(&resolved.display().to_string())
}

fn load_toolpath_arg(
    ctx: &GateContext,
    args: &Value,
    mat: &Material,
) -> Result<(String, Option<String>, Toolpath), String> {
    let tp_opts = parse_tp_opts(args);
    if let Some(raw_gcode) = opt_str(args, "gcode") {
        let tp = parse_gcode(
            raw_gcode,
            mat.common.default_bead_width_m,
            mat.common.default_layer_height_m,
            tp_opts,
        )?;
        return Ok(("inline.gcode".into(), Some(raw_gcode.to_owned()), tp));
    }
    let raw_path = req_str(args, "path")?;
    let resolved = ctx.sandbox.resolve_read(raw_path)?;
    let tp = Toolpath::load(
        &resolved,
        mat.common.default_bead_width_m,
        mat.common.default_layer_height_m,
        tp_opts,
    )?;
    let raw = if tp.format == InputFormat::Gcode {
        Some(
            fs::read_to_string(&resolved)
                .map_err(|e| format!("failed to read '{}': {e}", resolved.display()))?,
        )
    } else {
        None
    };
    let label = Path::new(&resolved)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("toolpath")
        .to_owned();
    Ok((label, raw, tp))
}

fn parse_build_opts(args: &Value, strategy: DwellStrategy) -> Result<BuildabilityOptions, String> {
    let boundary = match opt_str(args, "bc").unwrap_or("free_wall") {
        "free_wall" | "free-wall" => BoundaryCondition::FreeWall,
        "ss_wall" | "ss-wall" => BoundaryCondition::SimplySupportedWall,
        "clamped_wall" | "clamped-wall" => BoundaryCondition::ClampedWall,
        "cylinder" => BoundaryCondition::Cylinder,
        "auto" => BoundaryCondition::Auto,
        other => return Err(format!("invalid boundary condition '{other}'")),
    };
    Ok(BuildabilityOptions {
        boundary,
        wall_length_m: opt_f64(args, "wall_length_mm").map(|v| v * 1e-3),
        wall_radius_m: opt_f64(args, "wall_radius_mm").map(|v| v * 1e-3),
        knockdown: opt_f64(args, "knockdown").unwrap_or(1.0),
        nozzle_drag_n_m: opt_f64(args, "nozzle_drag_n_m").unwrap_or(0.0),
        dwell_strategy: strategy,
    })
}

fn parse_tp_opts(args: &Value) -> ToolpathOptions {
    ToolpathOptions {
        bead_width_m: opt_f64(args, "bead_width_mm").map(|v| v * 1e-3),
        layer_height_m: opt_f64(args, "layer_height_mm").map(|v| v * 1e-3),
        fallback_speed_m_s: opt_f64(args, "fallback_speed_mm_s").map(|v| v * 1e-3),
    }
}

fn parse_thermal_ov(args: &Value) -> ThermalOverrides {
    ThermalOverrides {
        extrusion_temp_c: opt_f64(args, "extrude_c"),
        bed_temp_c: opt_f64(args, "bed_c"),
        ambient_temp_c: opt_f64(args, "ambient_c"),
        lateral_cells: args
            .get("lateral_cells")
            .and_then(Value::as_u64)
            .map(|v| v as usize),
    }
}

fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing required string argument '{key}'"))
}

fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn opt_f64(args: &Value, key: &str) -> Option<f64> {
    args.get(key).and_then(Value::as_f64)
}

fn opt_bool(args: &Value, key: &str) -> Option<bool> {
    args.get(key).and_then(Value::as_bool)
}

fn opt_vec3(args: &Value, key: &str) -> Result<Option<[f64; 3]>, String> {
    let Some(val) = args.get(key) else {
        return Ok(None);
    };
    let arr = val
        .as_array()
        .ok_or_else(|| format!("argument '{key}' must be a 3-number array"))?;
    if arr.len() != 3 {
        return Err(format!("argument '{key}' must have exactly 3 numbers"));
    }
    Ok(Some([
        arr[0]
            .as_f64()
            .ok_or_else(|| format!("'{key}[0]' must be a number"))?,
        arr[1]
            .as_f64()
            .ok_or_else(|| format!("'{key}[1]' must be a number"))?,
        arr[2]
            .as_f64()
            .ok_or_else(|| format!("'{key}[2]' must be a number"))?,
    ]))
}

fn opt_str_vec(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}
