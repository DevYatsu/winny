//! `run_command`: one shell command, always behind an approval.

use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use crate::core::llm::BoxFuture;
use crate::core::shell_allowlist;
use crate::core::tool::{Declaration, Preview, Risk, Tool, ToolResult};

const TIMEOUT: Duration = Duration::from_secs(60);
/// Bytes of output kept per stream.
const OUTPUT_CAP: usize = 4 * 1024;
const COMMAND_CAP: usize = 4000;

pub struct RunCommand;

/// Kills the command's whole process group unless disarmed. This is how a
/// timeout or Esc, which drop the future, stop the command and its children.
struct ProcessGroup(Option<i32>);

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if let Some(group) = self.0 {
            // SAFETY: `killpg` has no memory safety requirements.
            unsafe { libc::killpg(group, libc::SIGKILL) };
        }
    }
}

/// Reads a stream to its end, keeping only its beginning.
async fn capped(stream: Option<impl AsyncRead + Unpin>) -> std::io::Result<String> {
    let mut kept = Vec::new();
    let mut dropped = false;
    if let Some(mut stream) = stream {
        let mut chunk = [0; 4096];
        loop {
            let n = stream.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            let room = OUTPUT_CAP - kept.len();
            kept.extend_from_slice(&chunk[..n.min(room)]);
            dropped |= n > room;
        }
    }
    let mut text = String::from_utf8_lossy(&kept).into_owned();
    if dropped {
        text.push_str("\n[truncated]");
    }
    Ok(text)
}

async fn run(command: &str) -> std::io::Result<ToolResult> {
    let mut shell = Command::new("/bin/zsh");
    // A login shell, because a bundled app inherits only a minimal PATH.
    shell
        .args(["-l", "-c", command])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    if let Some(home) = std::env::var_os("HOME") {
        shell.current_dir(home);
    }
    let mut child = shell.spawn()?;
    let mut group = ProcessGroup(child.id().and_then(|id| i32::try_from(id).ok()));
    let (out, err) = tokio::try_join!(capped(child.stdout.take()), capped(child.stderr.take()))?;
    let status = child.wait().await?;
    group.0 = None;

    let mut content = out;
    if !err.is_empty() {
        content.push_str("\n[stderr]\n");
        content.push_str(&err);
    }
    Ok(if status.success() {
        ToolResult::ok(content)
    } else {
        let mut result =
            ToolResult::error("command_failed", format!("the command ended with {status}"));
        result.content = content;
        result
    })
}

impl Tool for RunCommand {
    fn name(&self) -> &'static str {
        "run_command"
    }

    fn description(&self) -> &'static str {
        "Run one zsh command from the user's home directory. Safe read-only commands (such as \
         date, ls, find without destructive flags, mdfind, git status) run right away; other \
         commands ask the user for approval. Each call is a new shell, so `cd` does not carry \
         over. For a multi-step task, call this once per step. Not for building apps, tools or \
         windows the user asks for: those are web apps made with write_window."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {"command": {"type": "string", "maxLength": COMMAND_CAP}},
            "required": ["command"],
        })
    }

    fn declaration(&self) -> Declaration {
        Declaration {
            risk: Risk::External,
            permissions: &[],
            timeout: TIMEOUT,
            output_cap: 2 * OUTPUT_CAP + 64,
            always_needs_approval: true,
            reads_untrusted: true,
        }
    }

    fn needs_approval(&self, arguments: &Value) -> bool {
        let command = arguments["command"].as_str().unwrap_or_default();
        !shell_allowlist::is_safe_read_only(command)
    }

    fn preview(&self, arguments: &Value) -> Preview {
        Preview {
            title: "Run command".into(),
            input: arguments["command"].as_str().unwrap_or_default().into(),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let command = arguments["command"].as_str().unwrap_or_default();
            run(command)
                .await
                .unwrap_or_else(|e| ToolResult::error("command_failed", e.to_string()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tool::Status;

    fn block<T>(future: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn it_always_needs_approval_and_its_output_is_untrusted() {
        let d = RunCommand.declaration();
        assert!(d.always_needs_approval && d.reads_untrusted);
        assert_eq!(d.risk, Risk::External);
        assert!(!RunCommand.needs_approval(&json!({"command": "date"})));
        assert!(!RunCommand.needs_approval(&json!({"command": "find . -name '*.rs'"})));
        assert!(RunCommand.needs_approval(&json!({"command": "find . -delete"})));
        assert!(RunCommand.needs_approval(&json!({"command": "rm -rf /tmp/x"})));
    }

    #[test]
    fn runs_from_home_and_reports_failure_with_output() {
        let ok = block(run("pwd")).unwrap();
        assert!(ok.content.contains(&std::env::var("HOME").unwrap()));
        let failed = block(run("echo oops >&2; exit 3")).unwrap();
        assert_eq!(failed.status, Status::Error);
        assert!(failed.content.contains("oops"));
    }

    #[test]
    fn output_is_capped() {
        let result = block(run("head -c 100000 /dev/zero | tr '\\0' a")).unwrap();
        assert!(result.content.len() < OUTPUT_CAP + 32);
        assert!(result.content.ends_with("[truncated]"));
    }

    #[test]
    fn dropping_the_future_stops_the_command_and_its_children() {
        let marker = std::env::temp_dir().join(format!("winny-test-{}", std::process::id()));
        let command = format!("(sleep 1; touch '{}') & wait", marker.display());
        block(async {
            let stopped = tokio::time::timeout(Duration::from_millis(300), run(&command)).await;
            assert!(stopped.is_err());
        });
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!marker.exists());
    }
}
