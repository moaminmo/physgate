//! Shared structured verdict contract returned by every `physgate` tool and CLI command.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Top-level decision emitted by a physics or geometry gate.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateVerdict {
    /// All requested checks met their configured thresholds.
    Pass,
    /// One or more non-blocking warnings were detected (for example high overhang or optional note).
    Warn,
    /// One or more hard thresholds failed; do not dispatch downstream without repair or review.
    Block,
    /// Requested optional external backend is not installed on this machine.
    Unavailable,
}

/// Severity level for individual findings.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Informational note.
    Info,
    /// Non-blocking engineering warning.
    Warn,
    /// Blocking failure condition.
    Error,
}

/// One structured diagnostic finding with an optional geometric or layer witness.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GateFinding {
    /// Stable machine-readable finding code (for example `elastic_buckling` or `open_boundary`).
    pub code: String,
    /// Finding severity.
    pub severity: Severity,
    /// Concise human-readable explanation.
    pub message: String,
    /// Optional witness metadata (layer index, coordinates, edge pair, or measured threshold).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub witness: Option<Value>,
}

/// Canonical response envelope returned across both MCP `tools/call` and CLI JSON output.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GateResult {
    /// Tool or check name.
    pub tool: String,
    /// Effective verdict.
    pub verdict: GateVerdict,
    /// Always `false`: software screening does not certify physical robot or structural safety.
    pub certified_for_hardware: bool,
    /// One-sentence summary suitable for direct display or agent reasoning.
    pub summary: String,
    /// Detailed findings and warnings.
    pub findings: Vec<GateFinding>,
    /// Numeric metrics and backend-specific outputs.
    pub metrics: Value,
    /// Concrete recommended next call or human action.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_action: Option<String>,
}

impl GateResult {
    /// Constructs a new envelope with `certified_for_hardware` locked to `false`.
    #[must_use]
    pub fn new(
        tool: impl Into<String>,
        verdict: GateVerdict,
        summary: impl Into<String>,
        findings: Vec<GateFinding>,
        metrics: Value,
        next_action: Option<String>,
    ) -> Self {
        Self {
            tool: tool.into(),
            verdict,
            certified_for_hardware: false,
            summary: summary.into(),
            findings,
            metrics,
            next_action,
        }
    }

    /// Exit code matching CLI conventions: `0` pass/warn (or `1` on warn if strict), `1` block, `2` unavailable.
    #[must_use]
    pub fn exit_code(self_verdict: GateVerdict, allow_warn: bool) -> u8 {
        match self_verdict {
            GateVerdict::Pass => 0,
            GateVerdict::Warn => u8::from(!allow_warn),
            GateVerdict::Block => 1,
            GateVerdict::Unavailable => 2,
        }
    }
}
