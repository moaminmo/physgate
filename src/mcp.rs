//! Minimal zero-dependency MCP JSON-RPC 2.0 `stdio` server.
//!
//! Supports both:
//! - Legacy handshake clients (`2025-11-25`, `2025-06-18`, `2025-03-26`, `2024-11-05`)
//! - Stateless 2026 clients (`2026-07-28` via `_meta["io.modelcontextprotocol/protocolVersion"]`
//!   and optional `server/discover`)

use crate::tools::{GateContext, dispatch_tool, tool_definitions};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

const LEGACY_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const MODERN_VERSION: &str = "2026-07-28";

/// Runs the MCP server loop over `stdin` / `stdout` (one JSON-RPC message per line).
pub fn serve_stdio(ctx: &GateContext) -> Result<(), String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    for line in stdin.lock().lines() {
        let raw = line.map_err(|e| format!("stdin read error: {e}"))?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = jsonrpc_error(&Value::Null, -32700, &format!("parse error: {e}"));
                write_json_line(&mut out, &err_resp)?;
                continue;
            }
        };
        if let Some(resp) = handle_message(ctx, &msg) {
            write_json_line(&mut out, &resp)?;
        }
    }
    Ok(())
}

/// Processes one parsed JSON-RPC 2.0 message, returning `None` for notifications.
#[must_use]
pub fn handle_message(ctx: &GateContext, msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        return id.map(|req_id| jsonrpc_error(&req_id, -32600, "missing method"));
    };
    let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

    // JSON-RPC notifications omit `id` and must never receive a response.
    let req_id = id?;

    let response = match method {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("2025-11-25");
            let negotiated = if LEGACY_VERSIONS.contains(&requested) {
                requested
            } else {
                "2025-11-25"
            };
            jsonrpc_ok(
                &req_id,
                &json!({
                    "protocolVersion": negotiated,
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name": "physgate",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    "instructions": "Headless pre-print and fabrication physics gate. Gate tools are read-only and never certify physical hardware safety. Use repair_gcode_dwells to auto-inject and re-verify G4 pauses."
                }),
            )
        }
        "server/discover" => jsonrpc_ok(
            &req_id,
            &json!({
                "protocolVersion": MODERN_VERSION,
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "physgate",
                    "version": env!("CARGO_PKG_VERSION"),
                },
                "tools": tool_definitions(),
            }),
        ),
        "ping" => jsonrpc_ok(&req_id, &json!({})),
        "tools/list" => jsonrpc_ok(&req_id, &json!({ "tools": tool_definitions() })),
        "tools/call" => {
            let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
                return Some(jsonrpc_error(&req_id, -32602, "tools/call requires 'name'"));
            };
            let tool_args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match dispatch_tool(ctx, tool_name, &tool_args) {
                Ok(result) => {
                    let structured = serde_json::to_value(&result).unwrap_or_default();
                    let text = serde_json::to_string_pretty(&result).unwrap_or_default();
                    jsonrpc_ok(
                        &req_id,
                        &json!({
                            "content": [{ "type": "text", "text": text }],
                            "structuredContent": structured,
                            "isError": false
                        }),
                    )
                }
                Err(err_msg) => jsonrpc_ok(
                    &req_id,
                    &json!({
                        "content": [{ "type": "text", "text": err_msg }],
                        "isError": true
                    }),
                ),
            }
        }
        other => jsonrpc_error(&req_id, -32601, &format!("method not found: '{other}'")),
    };
    Some(response)
}

fn jsonrpc_ok(id: &Value, result: &Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn jsonrpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        }
    })
}

fn write_json_line<W: Write>(out: &mut W, value: &Value) -> Result<(), String> {
    let encoded = serde_json::to_string(value).map_err(|e| format!("serialize error: {e}"))?;
    writeln!(out, "{encoded}").map_err(|e| format!("stdout write error: {e}"))?;
    out.flush().map_err(|e| format!("stdout flush error: {e}"))
}
