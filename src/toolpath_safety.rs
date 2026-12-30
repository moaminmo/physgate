//! Kinematic and process-safety screening across G-code, COMPAS FAB JSON, and `RoboDK` CSV.

use crate::contract::{GateFinding, Severity};
use beadcheck::toolpath::{InputFormat, Toolpath};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Optional kinematic / workspace-safety limits (SI units: metres, m/s).
#[derive(Clone, Copy, Debug, Default)]
pub struct ToolpathSafetyLimits {
    /// Maximum allowed build-envelope extents `[x_m, y_m, z_m]`.
    pub envelope_m: Option<[f64; 3]>,
    /// Maximum allowed linear feed speed in m/s (checked on G-code / JSON / CSV moves).
    pub max_speed_m_s: Option<f64>,
    /// Flag rapid travel moves whose length exceeds this ratio over mean print length per layer.
    pub max_travel_ratio: Option<f64>,
}

/// Summary metrics emitted by [`check_toolpath_safety`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolpathSafetySummary {
    /// Maximum observed layer top height (metres).
    pub max_z_m: f64,
    /// Footprint bounding extents `[dx_m, dy_m]`.
    pub footprint_size_m: [f64; 2],
    /// Ratio of total travel distance to total print distance.
    pub travel_to_print_ratio: f64,
    /// Maximum implied average layer speed (m/s), when duration > 0.
    pub max_layer_avg_speed_m_s: f64,
    /// Number of zero-length or empty extruding layers.
    pub empty_layers: usize,
    /// Number of negative-height/non-monotonic Z jumps in source sequence.
    pub non_monotonic_z_steps: usize,
}

/// Evaluates basic kinematic and workspace bounds on a normalized `beadcheck::Toolpath`.
#[must_use]
pub fn check_toolpath_safety(
    tp: &Toolpath,
    limits: ToolpathSafetyLimits,
) -> (ToolpathSafetySummary, Vec<GateFinding>) {
    let mut empty_layers = 0usize;
    let mut non_monotonic = 0usize;
    let mut max_z = 0.0_f64;
    let mut prev_z = f64::NEG_INFINITY;
    let mut print_total = 0.0_f64;
    let mut travel_total = 0.0_f64;
    let mut max_speed = 0.0_f64;

    for layer in &tp.layers {
        max_z = max_z.max(layer.z_m);
        if layer.z_m + 1.0e-5 < prev_z {
            non_monotonic += 1;
        }
        prev_z = layer.z_m;
        if layer.print_length_m <= 1.0e-6 {
            empty_layers += 1;
        }
        print_total += layer.print_length_m;
        travel_total += layer.travel_length_m;
        if layer.duration_s > 1.0e-6 {
            let avg_v = (layer.print_length_m + layer.travel_length_m) / layer.duration_s;
            max_speed = max_speed.max(avg_v);
        }
    }

    let fp_size = tp.footprint.as_ref().map_or([0.0, 0.0], |f| f.bbox_size_m);
    let travel_ratio = if print_total > 1.0e-6 {
        travel_total / print_total
    } else {
        0.0
    };

    let findings = collect_safety_findings(
        tp,
        limits,
        fp_size,
        max_z,
        max_speed,
        travel_ratio,
        empty_layers,
        non_monotonic,
    );
    (
        ToolpathSafetySummary {
            max_z_m: max_z,
            footprint_size_m: fp_size,
            travel_to_print_ratio: travel_ratio,
            max_layer_avg_speed_m_s: max_speed,
            empty_layers,
            non_monotonic_z_steps: non_monotonic,
        },
        findings,
    )
}

#[allow(clippy::too_many_arguments)]
fn collect_safety_findings(
    tp: &Toolpath,
    limits: ToolpathSafetyLimits,
    fp_size: [f64; 2],
    max_z: f64,
    max_speed: f64,
    travel_ratio: f64,
    empty_layers: usize,
    non_monotonic: usize,
) -> Vec<GateFinding> {
    let mut findings = Vec::new();
    if non_monotonic > 0 {
        findings.push(GateFinding {
            code: "non_monotonic_z".into(),
            severity: Severity::Warn,
            message: format!("{non_monotonic} layer transition(s) move downward in Z"),
            witness: Some(json!({ "count": non_monotonic })),
        });
    }
    if empty_layers > 0 {
        findings.push(GateFinding {
            code: "empty_extrusion_layer".into(),
            severity: Severity::Warn,
            message: format!("{empty_layers} layer(s) contain negligible extrusion length"),
            witness: Some(json!({ "count": empty_layers })),
        });
    }
    if let Some(env) = limits.envelope_m
        && (fp_size[0] > env[0] || fp_size[1] > env[1] || max_z > env[2])
    {
        findings.push(GateFinding {
            code: "exceeds_work_envelope".into(),
            severity: Severity::Error,
            message: format!(
                "toolpath span [{:.1}, {:.1}, {:.1}] mm exceeds envelope [{:.1}, {:.1}, {:.1}] mm",
                fp_size[0] * 1000.0,
                fp_size[1] * 1000.0,
                max_z * 1000.0,
                env[0] * 1000.0,
                env[1] * 1000.0,
                env[2] * 1000.0,
            ),
            witness: Some(json!({
                "footprint_mm": [fp_size[0] * 1000.0, fp_size[1] * 1000.0],
                "height_mm": max_z * 1000.0
            })),
        });
    }
    if let Some(v_lim) = limits.max_speed_m_s
        && max_speed > v_lim
    {
        findings.push(GateFinding {
            code: "exceeds_speed_limit".into(),
            severity: Severity::Error,
            message: format!(
                "layer average speed {:.1} mm/s exceeds configured limit {:.1} mm/s",
                max_speed * 1000.0,
                v_lim * 1000.0
            ),
            witness: Some(json!({ "max_speed_mm_s": max_speed * 1000.0 })),
        });
    }
    if let Some(ratio_lim) = limits.max_travel_ratio
        && travel_ratio > ratio_lim
    {
        findings.push(GateFinding {
            code: "excessive_travel_ratio".into(),
            severity: Severity::Warn,
            message: format!(
                "travel/print ratio {:.2} exceeds {:.2} ({:?})",
                travel_ratio, ratio_lim, tp.format
            ),
            witness: None,
        });
    }
    if tp.format == InputFormat::Gcode && tp.layers.len() > 1 {
        let mut jump_warn = 0usize;
        for pair in tp.layers.windows(2) {
            let ratio = pair[1].duration_s / pair[0].duration_s.max(1.0e-3);
            if !(0.25..=4.0).contains(&ratio) {
                jump_warn += 1;
            }
        }
        if jump_warn > 0 {
            findings.push(GateFinding {
                code: "layer_time_jump".into(),
                severity: Severity::Warn,
                message: format!("{jump_warn} adjacent layer pair(s) differ >4x in execution time"),
                witness: None,
            });
        }
    }
    findings
}
