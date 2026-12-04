//! Structured Spotlight file search using `/usr/bin/mdfind`.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::process::Command;

use super::{Declaration, Preview, Risk, Tool, ToolResult};
use crate::llm::BoxFuture;

const DEFAULT_LIMIT: usize = 15;
const MAX_LIMIT: usize = 30;

fn escape_mdquery(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' | '"' | '\'' | '*' => {
                out.push('\\');
                out.push(ch);
            }
            '\n' | '\r' | '\0' => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

fn kind_predicate(kind: &str) -> Option<&'static str> {
    match kind {
        "pdf" => Some(r#"kMDItemContentTypeTree == "com.adobe.pdf""#),
        "image" => Some(r#"kMDItemContentTypeTree == "public.image""#),
        "document" => Some(r#"kMDItemContentTypeTree == "public.content""#),
        "folder" => Some(r#"kMDItemContentType == "public.folder""#),
        "audio" => Some(r#"kMDItemContentTypeTree == "public.audio""#),
        "video" => Some(r#"kMDItemContentTypeTree == "public.movie""#),
        "code" => Some(r#"kMDItemContentTypeTree == "public.source-code""#),
        _ => None,
    }
}

/// Builds a Spotlight predicate string from a query, optional file kind, and
/// whether to search file contents in addition to file names.
fn build_mdfind_query(query: &str, kind: Option<&str>, content: bool) -> String {
    let escaped = escape_mdquery(query.trim());
    let text_part = if escaped.is_empty() {
        None
    } else if content {
        Some(format!(
            r#"(kMDItemFSName == "*{escaped}*"cd || kMDItemTextContent == "*{escaped}*"cd)"#
        ))
    } else {
        Some(format!(r#"kMDItemFSName == "*{escaped}*"cd"#))
    };
    let kind_part = kind.and_then(kind_predicate).map(str::to_owned);

    match (text_part, kind_part) {
        (Some(t), Some(k)) => format!("({t}) && ({k})"),
        (Some(t), None) => t,
        (None, Some(k)) => k,
        (None, None) => String::new(),
    }
}

/// Resolves an optional folder filter strictly within `home`.
fn resolve_folder(folder: Option<&str>, home: &Path) -> Result<PathBuf, &'static str> {
    let Some(raw) = folder.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(home.to_path_buf());
    };
    let relative = raw
        .strip_prefix("~/")
        .or_else(|| (raw == "~").then_some(""))
        .unwrap_or(raw);
    let candidate = if Path::new(relative).is_absolute() {
        PathBuf::from(relative)
    } else {
        home.join(relative)
    };
    if candidate
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err("folder path must not contain '..'");
    }
    if !candidate.starts_with(home) {
        return Err("folder must be inside the home directory");
    }
    Ok(candidate)
}

/// Searches files on the Mac via Spotlight (`mdfind`).
pub struct SearchFiles;

impl Tool for SearchFiles {
    fn name(&self) -> &'static str {
        "search_files"
    }

    fn description(&self) -> &'static str {
        "Spotlight search in ~ by name or content, with optional kind and subfolder."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "maxLength": 120
                },
                "kind": {
                    "type": "string",
                    "enum": ["any", "pdf", "image", "document", "folder", "audio", "video", "code"]
                },
                "folder": {
                    "type": "string",
                    "maxLength": 160,
                    "description": "Subfolder under ~"
                },
                "content": {
                    "type": "boolean",
                    "description": "Search file contents too"
                },
                "limit": {
                    "type": "integer",
                    "description": "1-30, default 15"
                }
            },
            "required": ["query"]
        })
    }

    fn declaration(&self) -> Declaration {
        Declaration {
            risk: Risk::Read,
            permissions: &[],
            timeout: Duration::from_secs(15),
            output_cap: 4096,
            always_needs_approval: false,
            reads_untrusted: true,
        }
    }

    fn preview(&self, arguments: &Value) -> Preview {
        let mut parts = vec![arguments["query"].as_str().unwrap_or_default().to_owned()];
        if let Some(folder) = arguments["folder"].as_str().filter(|s| !s.is_empty()) {
            parts.push(format!("in: {folder}"));
        }
        if let Some(kind) = arguments["kind"].as_str().filter(|s| *s != "any") {
            parts.push(format!("kind: {kind}"));
        }
        if arguments["content"].as_bool() == Some(true) {
            parts.push("including file contents".into());
        }
        Preview {
            title: "Search files".into(),
            input: parts.join("\n"),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
                return ToolResult::error("no_home", "HOME is not set");
            };
            let query = arguments["query"].as_str().unwrap_or_default();
            let kind = arguments["kind"].as_str();
            let content = arguments["content"].as_bool().unwrap_or(false);
            let limit = arguments["limit"]
                .as_u64()
                .map(|n| (n as usize).clamp(1, MAX_LIMIT))
                .unwrap_or(DEFAULT_LIMIT);

            let predicate = build_mdfind_query(query, kind, content);
            if predicate.is_empty() {
                return ToolResult::error(
                    "invalid_arguments",
                    "provide a non-empty query or a specific file kind",
                );
            }

            let scope = match resolve_folder(arguments["folder"].as_str(), &home) {
                Ok(dir) => dir,
                Err(msg) => return ToolResult::error("invalid_arguments", msg),
            };
            if !scope.is_dir() {
                return ToolResult::error(
                    "folder_not_found",
                    format!("Folder {} does not exist.", scope.display()),
                );
            }

            let out = Command::new("/usr/bin/mdfind")
                .arg("-onlyin")
                .arg(&scope)
                .arg(&predicate)
                .kill_on_drop(true)
                .output()
                .await;

            match out {
                Ok(out) if out.status.success() => {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let mut paths: Vec<&str> = stdout
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .collect();
                    if paths.is_empty() {
                        return ToolResult::ok("No matching files found.");
                    }
                    let total = paths.len();
                    paths.truncate(limit);
                    let mut text = paths.join("\n");
                    if total > limit {
                        text.push_str(&format!("\n... ({} more)", total - limit));
                    }
                    ToolResult::ok(text)
                }
                Ok(out) => ToolResult::error(
                    "search_failed",
                    String::from_utf8_lossy(&out.stderr).trim().to_owned(),
                ),
                Err(e) => ToolResult::error("search_failed", e.to_string()),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::schema;

    #[test]
    fn builds_escaped_spotlight_queries() {
        assert_eq!(
            build_mdfind_query("invoice", Some("pdf"), false),
            r#"(kMDItemFSName == "*invoice*"cd) && (kMDItemContentTypeTree == "com.adobe.pdf")"#
        );
        assert_eq!(
            build_mdfind_query(r#"a"b"#, None, false),
            r#"kMDItemFSName == "*a\"b*"cd"#
        );
        assert!(build_mdfind_query("rust", None, true).contains("kMDItemTextContent"));
    }

    #[test]
    fn folder_resolution_stays_within_home() {
        let home = Path::new("/Users/tester");
        assert_eq!(resolve_folder(None, home), Ok(home.to_path_buf()));
        assert_eq!(
            resolve_folder(Some("Downloads"), home),
            Ok(PathBuf::from("/Users/tester/Downloads"))
        );
        assert_eq!(
            resolve_folder(Some("~/Documents"), home),
            Ok(PathBuf::from("/Users/tester/Documents"))
        );
        assert!(resolve_folder(Some("../etc"), home).is_err());
        assert!(resolve_folder(Some("/etc"), home).is_err());
    }

    #[test]
    fn schema_validates_search_files_arguments() {
        let s = SearchFiles.parameters_schema();
        assert!(
            schema::validate(
                &s,
                &json!({"query": "report", "kind": "pdf", "folder": "Downloads", "limit": 5})
            )
            .is_ok()
        );
        assert!(schema::validate(&s, &json!({"query": "x", "kind": "exe"})).is_err());
    }
}
