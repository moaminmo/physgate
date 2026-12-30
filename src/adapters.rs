//! Auto-detection and direct subprocess adapters for optional external engines:
//! `varjam-cli`, `xvarna-cli`, and `compas-forge`.
//!
//! Commands are always spawned directly with argument arrays (never via a shell). When a
//! backend is absent, callers receive an explicit `GateVerdict::Unavailable` with install
//! instructions instead of fabricated output.

use crate::contract::{GateFinding, GateResult, GateVerdict, Severity};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Availability status for one optional backend.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BackendStatus {
    /// Logical backend identifier.
    pub name: String,
    /// True when the executable responded cleanly to a lightweight version probe.
    pub available: bool,
    /// Resolved executable path or command string, if found.
    pub path: Option<String>,
    /// Version banner reported by the backend, if available.
    pub version: Option<String>,
    /// Repository / install link when missing.
    pub install_hint: String,
}

/// Optional explicit executable paths overriding `PATH` discovery.
#[derive(Clone, Debug, Default)]
pub struct AdapterConfig {
    /// Optional path to `varjam-cli`.
    pub varjam_bin: Option<PathBuf>,
    /// Optional path to `xvarna` / `xvarna-cli`.
    pub xvarna_bin: Option<PathBuf>,
    /// Optional path to `compas-forge` CLI or Python interpreter with `compas_forge` installed.
    pub compas_forge_bin: Option<PathBuf>,
}

/// Probes all optional backends without raising errors when absent.
#[must_use]
pub fn probe_backends(cfg: &AdapterConfig) -> Vec<BackendStatus> {
    vec![
        probe_cli(
            "varjam-cli",
            cfg.varjam_bin.as_deref(),
            &["varjam-cli"],
            &["--version"],
            "https://github.com/moaminmo/Varjam (cargo build --release -p varjam-cli)",
        ),
        probe_cli(
            "xvarna",
            cfg.xvarna_bin.as_deref(),
            &["xvarna", "xvarna-cli"],
            &["--version"],
            "https://github.com/moaminmo/Xvarna (cargo build --release -p xvarna-cli)",
        ),
        probe_cli(
            "compas-forge",
            cfg.compas_forge_bin.as_deref(),
            &["compas-forge"],
            &["--help"],
            "https://github.com/moaminmo/compas-forge (pip install compas-forge)",
        ),
    ]
}

fn probe_cli(
    name: &str,
    explicit: Option<&Path>,
    candidates: &[&str],
    probe_args: &[&str],
    install_hint: &str,
) -> BackendStatus {
    let tries: Vec<String> = if let Some(path) = explicit {
        vec![path.display().to_string()]
    } else {
        candidates.iter().map(|s| (*s).to_owned()).collect()
    };
    for bin in tries {
        if let Ok(out) = Command::new(&bin).args(probe_args).output()
            && out.status.success()
        {
            let banner = String::from_utf8_lossy(&out.stdout)
                .lines()
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            return BackendStatus {
                name: name.into(),
                available: true,
                path: Some(bin),
                version: banner,
                install_hint: install_hint.into(),
            };
        }
    }
    BackendStatus {
        name: name.into(),
        available: false,
        path: None,
        version: None,
        install_hint: install_hint.into(),
    }
}

/// Runs a `varjam-cli` JSON request file when `varjam-cli` is installed.
#[must_use]
pub fn run_varjam_request(cfg: &AdapterConfig, request_json_path: &Path) -> GateResult {
    let status = probe_cli(
        "varjam-cli",
        cfg.varjam_bin.as_deref(),
        &["varjam-cli"],
        &["--version"],
        "https://github.com/moaminmo/Varjam",
    );
    let Some(bin) = status.path else {
        return unavailable("gate_mesh_exact", "varjam-cli", &status.install_hint);
    };
    let out = match Command::new(bin).arg(request_json_path).output() {
        Ok(o) => o,
        Err(e) => return adapter_error("gate_mesh_exact", &format!("varjam-cli failed: {e}")),
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed: Value = match serde_json::from_str(&stdout) {
        Ok(v) => v,
        Err(e) => {
            return adapter_error(
                "gate_mesh_exact",
                &format!(
                    "varjam-cli returned non-JSON output (exit {:?}): {e}",
                    out.status.code()
                ),
            );
        }
    };
    let code = parsed.get("code").and_then(Value::as_str).unwrap_or("");
    let ok = out.status.success() && code == "ok";
    let verdict = if ok {
        GateVerdict::Pass
    } else {
        GateVerdict::Block
    };
    GateResult::new(
        "gate_mesh_exact",
        verdict,
        format!("varjam-cli exact request finished with code='{code}'"),
        Vec::new(),
        parsed,
        None,
    )
}

/// Runs `xvarna daylight-factor`, `isovist`, or `annual-daylight` when `xvarna` is installed.
#[must_use]
pub fn run_xvarna_solar(
    cfg: &AdapterConfig,
    obj_path: &Path,
    mode: &str,
    extra_args: &[String],
) -> GateResult {
    let status = probe_cli(
        "xvarna",
        cfg.xvarna_bin.as_deref(),
        &["xvarna", "xvarna-cli"],
        &["--version"],
        "https://github.com/moaminmo/Xvarna",
    );
    let Some(bin) = status.path else {
        return unavailable("gate_solar_exposure", "xvarna", &status.install_hint);
    };
    let mut cmd = Command::new(bin);
    cmd.arg(mode).arg(obj_path);
    for a in extra_args {
        cmd.arg(a);
    }
    cmd.arg("--json");
    let out = match cmd.output() {
        Ok(o) => o,
        Err(e) => return adapter_error("gate_solar_exposure", &format!("xvarna failed: {e}")),
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        return adapter_error(
            "gate_solar_exposure",
            &format!("xvarna {mode} failed: {}", stderr.trim()),
        );
    }
    let parsed: Value = serde_json::from_str(&stdout).unwrap_or_else(|_| json!({ "raw": stdout }));
    GateResult::new(
        "gate_solar_exposure",
        GateVerdict::Pass,
        format!("xvarna {mode} completed on '{}'", obj_path.display()),
        Vec::new(),
        parsed,
        None,
    )
}

/// Runs `compas-forge` preflight when installed, or reports `unavailable` honestly.
#[must_use]
pub fn run_compas_forge_clearance(cfg: &AdapterConfig, script_or_args: &[String]) -> GateResult {
    let status = probe_cli(
        "compas-forge",
        cfg.compas_forge_bin.as_deref(),
        &["compas-forge"],
        &["--help"],
        "https://github.com/moaminmo/compas-forge (pip install compas-forge)",
    );
    let Some(bin) = status.path else {
        return unavailable(
            "gate_motion_clearance",
            "compas-forge",
            &status.install_hint,
        );
    };
    let out = match Command::new(bin).args(script_or_args).output() {
        Ok(o) => o,
        Err(e) => {
            return adapter_error(
                "gate_motion_clearance",
                &format!("compas-forge failed: {e}"),
            );
        }
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let verdict = if out.status.success() {
        GateVerdict::Pass
    } else {
        GateVerdict::Block
    };
    let metrics = serde_json::from_str::<Value>(&stdout)
        .unwrap_or_else(|_| json!({ "stdout": stdout, "stderr": stderr }));
    GateResult::new(
        "gate_motion_clearance",
        verdict,
        format!("compas-forge exited with {:?}", out.status.code()),
        Vec::new(),
        metrics,
        None,
    )
}

fn unavailable(tool: &str, name: &str, install_hint: &str) -> GateResult {
    GateResult::new(
        tool,
        GateVerdict::Unavailable,
        format!("Optional backend '{name}' is not installed on PATH."),
        vec![GateFinding {
            code: "backend_unavailable".into(),
            severity: Severity::Warn,
            message: format!("Install {name} ({install_hint}) or pass explicit binary path."),
            witness: None,
        }],
        json!({ "backend": name, "available": false, "install_hint": install_hint }),
        Some(format!("Install from {install_hint}")),
    )
}

fn adapter_error(tool: &str, message: &str) -> GateResult {
    GateResult::new(
        tool,
        GateVerdict::Block,
        message,
        vec![GateFinding {
            code: "backend_error".into(),
            severity: Severity::Error,
            message: message.into(),
            witness: None,
        }],
        json!({}),
        None,
    )
}
