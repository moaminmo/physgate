//! Copy-paste MCP client configuration generator for major AI editors and CLIs.

use serde_json::{Value, json};

/// Generates a ready-to-paste MCP configuration JSON snippet for the given client.
pub fn config_snippet(client: &str, binary_path: &str, allow_root: &str) -> Result<Value, String> {
    let display_root = strip_windows_verbatim_prefix(allow_root);
    let args = vec!["mcp", "--allow-root", display_root.as_str()];
    match client.to_ascii_lowercase().as_str() {
        "claude" | "claude-desktop" | "claude-code" | "cursor" | "windsurf" | "gemini" => {
            Ok(json!({
                "mcpServers": {
                    "physgate": {
                        "command": binary_path,
                        "args": args
                    }
                }
            }))
        }
        "vscode" | "copilot" => Ok(json!({
            "servers": {
                "physgate": {
                    "type": "stdio",
                    "command": binary_path,
                    "args": args
                }
            }
        })),
        "codex" => Ok(json!({
            "mcp_servers": {
                "physgate": {
                    "command": binary_path,
                    "args": args
                }
            }
        })),
        other => Err(format!(
            "unsupported client '{other}'; expected one of: claude, cursor, vscode, windsurf, gemini, codex"
        )),
    }
}

fn strip_windows_verbatim_prefix(path: &str) -> String {
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        path.to_string()
    }
}
