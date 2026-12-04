//! Model Context Protocol (MCP) stdio client configured via `~/.config/winny/mcp.toml`.
//!
//! Servers are spawned on demand (never at voice-activation time) so winny keeps
//! zero idle overhead. Listing servers and tools runs without approval; calling
//! an external MCP tool always requires user approval.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use super::{Declaration, Preview, Risk, Tool, ToolResult};
use crate::llm::BoxFuture;

const PROTOCOL_VERSION: &str = "2024-11-05";
const TIMEOUT: Duration = Duration::from_secs(45);
const OUTPUT_CAP: usize = 6 * 1024;

#[derive(Debug, Default, Deserialize)]
struct McpConfig {
    #[serde(default)]
    servers: Vec<ServerConfig>,
}

#[derive(Debug, Clone, Deserialize)]
struct ServerConfig {
    name: String,
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

fn config_path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config/winny/mcp.toml"))
}

fn load_config(path: &Path) -> Result<McpConfig, String> {
    match fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).map_err(|e| format!("invalid mcp.toml: {e}")),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(McpConfig::default()),
        Err(e) => Err(format!("could not read {}: {e}", path.display())),
    }
}

async fn send_rpc(stdin: &mut tokio::process::ChildStdin, message: &Value) -> Result<(), String> {
    let mut line = serde_json::to_string(message).map_err(|e| e.to_string())?;
    line.push('\n');
    stdin
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("failed to write to MCP server: {e}"))?;
    stdin
        .flush()
        .await
        .map_err(|e| format!("failed to flush MCP server stdin: {e}"))
}

async fn read_rpc_response(
    lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    expected_id: u64,
) -> Result<Value, String> {
    while let Some(line) = lines
        .next_line()
        .await
        .map_err(|e| format!("failed to read from MCP server: {e}"))?
    {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if msg["id"].as_u64() == Some(expected_id) {
            if let Some(err) = msg.get("error").filter(|e| !e.is_null()) {
                let message = err["message"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| err.to_string());
                return Err(format!("MCP error: {message}"));
            }
            return Ok(msg["result"].clone());
        }
    }
    Err("MCP server closed stdout before answering".into())
}

async fn run_mcp_request(
    server: &ServerConfig,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let mut cmd = Command::new(&server.command);
    cmd.args(&server.args)
        .envs(&server.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("could not start MCP server “{}”: {e}", server.name))?;

    let mut stdin = child.stdin.take().ok_or("MCP server stdin was not piped")?;
    let stdout = child
        .stdout
        .take()
        .ok_or("MCP server stdout was not piped")?;
    let mut lines = BufReader::new(stdout).lines();

    // 1. Initialize handshake.
    send_rpc(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "winny", "version": env!("CARGO_PKG_VERSION")}
            }
        }),
    )
    .await?;
    let _ = read_rpc_response(&mut lines, 1).await?;

    // 2. Notify initialized.
    send_rpc(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
    )
    .await?;

    // 3. Perform the actual request.
    send_rpc(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": method,
            "params": params
        }),
    )
    .await?;
    let result = read_rpc_response(&mut lines, 2).await?;
    drop(stdin);
    let _ = child.kill().await;
    Ok(result)
}

fn format_tool_list(result: &Value) -> String {
    let Some(tools) = result["tools"].as_array() else {
        return "No tools reported by server.".into();
    };
    if tools.is_empty() {
        return "No tools reported by server.".into();
    }
    tools
        .iter()
        .filter_map(|t| {
            let name = t["name"].as_str()?;
            let desc = t["description"].as_str().unwrap_or_default().trim();
            if desc.is_empty() {
                Some(format!("- {name}"))
            } else {
                Some(format!("- {name}: {desc}"))
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_call_result(result: &Value) -> Result<String, String> {
    let is_error = result["isError"].as_bool().unwrap_or(false);
    let text = if let Some(blocks) = result["content"].as_array() {
        blocks
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        result.to_string()
    };
    if is_error {
        Err(if text.is_empty() {
            "MCP tool returned an error.".into()
        } else {
            text
        })
    } else if text.is_empty() {
        Ok("Done.".into())
    } else {
        Ok(text)
    }
}

/// Discovers and calls tools from user-configured local MCP servers.
pub struct Mcp;

impl Tool for Mcp {
    fn name(&self) -> &'static str {
        "mcp"
    }

    fn description(&self) -> &'static str {
        "Connect to external Model Context Protocol (MCP) servers configured in \
         ~/.config/winny/mcp.toml. Use action \"list_servers\" to see configured servers, \
         \"list_tools\" with a server name to inspect its tools, and \"call_tool\" with server, \
         tool, and optional JSON string arguments. Calling a tool always asks for user approval."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["list_servers", "list_tools", "call_tool"]
                },
                "server": {
                    "type": "string",
                    "maxLength": 80,
                    "description": "Server name from mcp.toml (for list_tools and call_tool)"
                },
                "tool": {
                    "type": "string",
                    "maxLength": 120,
                    "description": "Tool name on the MCP server (for call_tool)"
                },
                "arguments": {
                    "type": "string",
                    "maxLength": 8000,
                    "description": "Optional JSON object string of arguments for call_tool"
                }
            },
            "required": ["action"]
        })
    }

    fn declaration(&self) -> Declaration {
        Declaration {
            risk: Risk::External,
            permissions: &[],
            timeout: TIMEOUT,
            output_cap: OUTPUT_CAP,
            always_needs_approval: true,
            reads_untrusted: true,
        }
    }

    fn needs_approval(&self, arguments: &Value) -> bool {
        arguments["action"].as_str() == Some("call_tool")
    }

    fn preview(&self, arguments: &Value) -> Preview {
        match arguments["action"].as_str() {
            Some("list_servers") => Preview {
                title: "List MCP servers".into(),
                input: String::new(),
            },
            Some("list_tools") => Preview {
                title: "List MCP tools".into(),
                input: arguments["server"].as_str().unwrap_or_default().into(),
            },
            _ => {
                let server = arguments["server"].as_str().unwrap_or_default();
                let tool = arguments["tool"].as_str().unwrap_or_default();
                let args = arguments["arguments"].as_str().unwrap_or_default().trim();
                Preview {
                    title: format!("MCP: {server}/{tool}"),
                    input: args.into(),
                }
            }
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let Some(path) = config_path() else {
                return ToolResult::error("no_home", "HOME is not set");
            };
            let config = match load_config(&path) {
                Ok(c) => c,
                Err(e) => return ToolResult::error("mcp_config_error", e),
            };

            match arguments["action"].as_str().unwrap_or_default() {
                "list_servers" => {
                    if config.servers.is_empty() {
                        return ToolResult::ok(
                            "No MCP servers configured. Add [[servers]] entries to ~/.config/winny/mcp.toml.",
                        );
                    }
                    let lines: Vec<String> = config
                        .servers
                        .iter()
                        .map(|s| format!("- {} ({})", s.name, s.command))
                        .collect();
                    ToolResult::ok(lines.join("\n"))
                }
                "list_tools" => {
                    let wanted = arguments["server"].as_str().unwrap_or_default().trim();
                    let Some(server) = config.servers.iter().find(|s| s.name == wanted) else {
                        return ToolResult::error(
                            "server_not_found",
                            format!("No MCP server named “{wanted}” in mcp.toml."),
                        );
                    };
                    match run_mcp_request(server, "tools/list", json!({})).await {
                        Ok(res) => ToolResult::ok(format_tool_list(&res)),
                        Err(e) => ToolResult::error("mcp_failed", e),
                    }
                }
                "call_tool" => {
                    let wanted = arguments["server"].as_str().unwrap_or_default().trim();
                    let tool_name = arguments["tool"].as_str().unwrap_or_default().trim();
                    if tool_name.is_empty() {
                        return ToolResult::error("invalid_arguments", "tool is required");
                    }
                    let Some(server) = config.servers.iter().find(|s| s.name == wanted) else {
                        return ToolResult::error(
                            "server_not_found",
                            format!("No MCP server named “{wanted}” in mcp.toml."),
                        );
                    };
                    let raw_args = arguments["arguments"].as_str().unwrap_or("{}").trim();
                    let parsed_args: Value = if raw_args.is_empty() {
                        json!({})
                    } else {
                        match serde_json::from_str::<Value>(raw_args) {
                            Ok(v) if v.is_object() => v,
                            Ok(_) => {
                                return ToolResult::error(
                                    "invalid_arguments",
                                    "arguments must be a JSON object",
                                );
                            }
                            Err(e) => {
                                return ToolResult::error(
                                    "invalid_arguments",
                                    format!("arguments is not valid JSON: {e}"),
                                );
                            }
                        }
                    };
                    match run_mcp_request(
                        server,
                        "tools/call",
                        json!({"name": tool_name, "arguments": parsed_args}),
                    )
                    .await
                    {
                        Ok(res) => match format_call_result(&res) {
                            Ok(text) => ToolResult::ok(text),
                            Err(e) => ToolResult::error("mcp_tool_error", e),
                        },
                        Err(e) => ToolResult::error("mcp_failed", e),
                    }
                }
                _ => ToolResult::error("invalid_arguments", "unknown action"),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::schema;

    #[test]
    fn parses_mcp_toml_config() {
        let path = std::env::temp_dir().join(format!("winny-mcp-test-{}.toml", std::process::id()));
        let sample = r#"
[[servers]]
name = "github"
command = "npx"
args = ["-y", "@modelcontextprotocol/server-github"]

[servers.env]
TOKEN = "abc"
"#;
        fs::write(&path, sample).unwrap();
        let cfg = load_config(&path).unwrap();
        let _ = fs::remove_file(&path);

        assert_eq!(cfg.servers.len(), 1);
        assert_eq!(cfg.servers[0].name, "github");
        assert_eq!(
            cfg.servers[0].args,
            vec!["-y", "@modelcontextprotocol/server-github"]
        );
        assert_eq!(
            cfg.servers[0].env.get("TOKEN").map(String::as_str),
            Some("abc")
        );
    }

    #[test]
    fn formats_tool_lists_and_call_results() {
        let list = format_tool_list(&json!({
            "tools": [
                {"name": "list_issues", "description": "List repository issues"},
                {"name": "ping"}
            ]
        }));
        assert_eq!(list, "- list_issues: List repository issues\n- ping");

        let ok = format_call_result(&json!({
            "content": [{"type": "text", "text": "Issue #1: Fix bug"}]
        }));
        assert_eq!(ok.as_deref(), Ok("Issue #1: Fix bug"));

        let err = format_call_result(&json!({
            "isError": true,
            "content": [{"type": "text", "text": "Not found"}]
        }));
        assert_eq!(err, Err("Not found".into()));
    }

    #[test]
    fn approval_applies_only_to_call_tool() {
        let d = Mcp.declaration();
        assert_eq!(d.risk, Risk::External);
        assert!(d.reads_untrusted);
        assert!(!Mcp.needs_approval(&json!({"action": "list_servers"})));
        assert!(!Mcp.needs_approval(&json!({"action": "list_tools", "server": "github"})));
        assert!(
            Mcp.needs_approval(&json!({"action": "call_tool", "server": "github", "tool": "x"}))
        );

        let s = Mcp.parameters_schema();
        assert!(schema::validate(&s, &json!({"action": "list_servers"})).is_ok());
        assert!(schema::validate(&s, &json!({"action": "drop"})).is_err());
    }
}
