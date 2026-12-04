//! Conservative allow-list for read-only shell commands that can run without
//! asking the user for approval.
//!
//! Every pipeline stage must be a known read-only command with no destructive
//! flags, no file redirections (except `2>/dev/null`), no command chaining,
//! and no command or process substitution.

/// Returns `true` only when `command` is a strictly read-only command or
/// pipeline of read-only commands that cannot mutate files, execute arbitrary
/// subcommands, or chain unapproved commands.
pub fn is_safe_read_only(command: &str) -> bool {
    let Ok(stages) = parse_pipeline(command) else {
        return false;
    };
    !stages.is_empty() && stages.iter().all(|stage| is_safe_stage(stage))
}

fn parse_pipeline(input: &str) -> Result<Vec<Vec<String>>, ()> {
    let mut stages: Vec<Vec<String>> = Vec::new();
    let mut current_stage: Vec<String> = Vec::new();
    let mut current_token = String::new();
    let mut in_token = false;

    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        match c {
            '\n' | '\r' => return Err(()),
            ' ' | '\t' => {
                if in_token {
                    current_stage.push(std::mem::take(&mut current_token));
                    in_token = false;
                }
                i += 1;
            }
            '\'' => {
                in_token = true;
                i += 1;
                let mut closed = false;
                while i < chars.len() {
                    if chars[i] == '\'' {
                        closed = true;
                        i += 1;
                        break;
                    }
                    current_token.push(chars[i]);
                    i += 1;
                }
                if !closed {
                    return Err(());
                }
            }
            '"' => {
                in_token = true;
                i += 1;
                let mut closed = false;
                while i < chars.len() {
                    match chars[i] {
                        '"' => {
                            closed = true;
                            i += 1;
                            break;
                        }
                        // zsh expands command and parameter substitutions inside double quotes.
                        '`' | '$' => return Err(()),
                        '\\' => {
                            i += 1;
                            let next = *chars.get(i).ok_or(())?;
                            current_token.push(next);
                            i += 1;
                        }
                        other => {
                            current_token.push(other);
                            i += 1;
                        }
                    }
                }
                if !closed {
                    return Err(());
                }
            }
            '\\' => {
                in_token = true;
                i += 1;
                let next = *chars.get(i).ok_or(())?;
                if matches!(next, '\n' | '\r') {
                    return Err(());
                }
                current_token.push(next);
                i += 1;
            }
            '|' => {
                // Reject `||` (logical OR) and `|&`.
                if matches!(chars.get(i + 1), Some('|' | '&')) {
                    return Err(());
                }
                if in_token {
                    current_stage.push(std::mem::take(&mut current_token));
                    in_token = false;
                }
                if current_stage.is_empty() {
                    return Err(());
                }
                stages.push(std::mem::take(&mut current_stage));
                i += 1;
            }
            // Reject command chaining, subshells, substitutions, parameter expansions, and redirections.
            ';' | '&' | '(' | ')' | '{' | '}' | '`' | '<' | '$' => return Err(()),
            '>' => {
                // Allow the common `2>/dev/null` stderr discard when it appears
                // as a standalone redirection token.
                if in_token && current_token == "2" {
                    let rest: String = chars[i + 1..].iter().collect();
                    let rest_trimmed = rest.trim_start_matches([' ', '\t']);
                    let after_dev_null = rest_trimmed.strip_prefix("/dev/null");
                    if let Some(tail) = after_dev_null
                        && tail
                            .chars()
                            .next()
                            .is_none_or(|n| matches!(n, ' ' | '\t' | '|'))
                    {
                        let consumed = rest.len() - tail.len();
                        i += 1 + consumed;
                        current_token.clear();
                        in_token = false;
                        continue;
                    }
                }
                return Err(());
            }
            other => {
                in_token = true;
                current_token.push(other);
                i += 1;
            }
        }
    }

    if in_token {
        current_stage.push(current_token);
    }
    if current_stage.is_empty() {
        return Err(());
    }
    stages.push(current_stage);
    Ok(stages)
}

fn is_safe_stage(tokens: &[String]) -> bool {
    let Some((program, args)) = tokens.split_first() else {
        return false;
    };
    // Require bare command names; reject paths or inline env assignments.
    if program.is_empty() || program.contains('/') || program.contains('=') {
        return false;
    }

    match program.as_str() {
        // Pure read-only system, time, file-listing, and text utilities.
        "date" | "cal" | "uptime" | "uname" | "whoami" | "id" | "hostname" | "sw_vers" | "arch"
        | "pwd" | "ls" | "stat" | "file" | "wc" | "du" | "df" | "which" | "whereis" | "type"
        | "ps" | "pgrep" | "lsof" | "vm_stat" | "mdfind" | "mdls" | "grep" | "uniq" | "cut"
        | "tr" | "head" | "cat" | "echo" | "printf" | "basename" | "dirname" | "realpath"
        | "readlink" | "diff" | "cmp" | "shasum" | "md5" | "system_profiler" => true,

        "rg" => is_safe_rg(args),
        "find" => is_safe_find(args),
        "sort" => !args
            .iter()
            .any(|a| a == "-o" || a.starts_with("-o") || a.starts_with("--output")),
        "tail" => !args.iter().any(|a| {
            a == "-f"
                || a == "-F"
                || a == "--follow"
                || a.starts_with("--follow=")
                || (a.starts_with('-') && !a.starts_with("--") && a.contains(['f', 'F']))
        }),
        "sysctl" => !args.iter().any(|a| a == "-w" || a.contains('=')),
        "pmset" => args.first().map(String::as_str) == Some("-g"),
        "diskutil" => matches!(args.first().map(String::as_str), Some("list" | "info")),
        "scutil" => matches!(
            args.first().map(String::as_str),
            Some("--get" | "--dns" | "--proxy")
        ),
        "networksetup" => args
            .first()
            .is_some_and(|a| a.starts_with("-get") || a.starts_with("-list")),
        "brew" => matches!(
            args.first().map(String::as_str),
            Some("list" | "info" | "search" | "outdated" | "--version")
        ),
        "git" => is_safe_git(args),
        _ => false,
    }
}

fn is_safe_rg(args: &[String]) -> bool {
    // `--pre` executes an arbitrary preprocessor command for every matched file.
    !args.iter().any(|a| {
        a == "--pre"
            || a.starts_with("--pre=")
            || a == "--pre-glob"
            || a.starts_with("--pre-glob=")
    })
}

fn is_safe_find(args: &[String]) -> bool {
    const FORBIDDEN: &[&str] = &[
        "-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fprintf", "-fls",
    ];
    !args.iter().any(|a| FORBIDDEN.contains(&a.as_str()))
}

fn is_safe_git(args: &[String]) -> bool {
    // Skip leading read-only `-C <dir>` pairs.
    let mut rest = args;
    while rest.len() >= 2 && rest[0] == "-C" {
        rest = &rest[2..];
    }
    let Some((sub, sub_args)) = rest.split_first() else {
        return false;
    };
    match sub.as_str() {
        "status" | "log" | "diff" | "show" | "rev-parse" | "describe" => true,
        "branch" => !sub_args.iter().any(|a| {
            matches!(
                a.as_str(),
                "-d" | "-D" | "-m" | "-M" | "-c" | "-C" | "--delete" | "--move" | "--copy"
            )
        }),
        "tag" => sub_args.is_empty() || sub_args.iter().all(|a| a == "-l" || a == "--list"),
        "remote" => sub_args.is_empty() || sub_args == ["-v"] || sub_args == ["--verbose"],
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_safe_read_only_commands_and_pipelines() {
        for cmd in [
            "date",
            "date '+%Y-%m-%d %H:%M'",
            "pwd",
            "ls -la ~/Downloads",
            "find ~/Documents -maxdepth 2 -name '*.pdf'",
            "find . -name '*.rs' 2>/dev/null | head -n 20",
            "mdfind 'kMDItemFSName == \"*.pdf\"' | head -n 10",
            "ps aux | grep winny",
            "du -sh * | sort -hr | head -n 10",
            "git status",
            "git -C ~/Programming/winny log -n 5 --oneline",
            "git branch -a",
            "pmset -g batt",
            "diskutil list",
            "brew list",
        ] {
            assert!(is_safe_read_only(cmd), "expected allowed: {cmd}");
        }
    }

    #[test]
    fn rejects_destructive_flags_and_shell_escapes() {
        for cmd in [
            "",
            "rm -rf /tmp/foo",
            "date; rm -rf ~",
            "date && touch /tmp/x",
            "date || touch /tmp/x",
            "echo hi > /tmp/out",
            "echo hi >> /tmp/out",
            "echo $(rm -rf /tmp/x)",
            "echo \"$(whoami)\"",
            "echo $OPENAI_API_KEY",
            "echo \"$HOME\"",
            "echo `whoami`",
            "rg --pre sh foo .",
            "rg --pre=/bin/sh foo .",
            "rg --pre-glob '*.txt' foo .",
            "find . -delete",
            "find . -name '*.tmp' -exec rm {} \\;",
            "find . -ok rm {} \\;",
            "find . -fprint /tmp/list",
            "ls | xargs rm",
            "sort -o /tmp/out file.txt",
            "tail -f /var/log/system.log",
            "git branch -D feat",
            "git commit -m hi",
            "sysctl -w kern.maxfiles=100",
            "pmset displaysleepnow",
            "brew install ripgrep",
            "/bin/rm -f /tmp/x",
            "FOO=bar ls",
            "ls\nrm -rf ~",
            "ls 'unterminated",
        ] {
            assert!(!is_safe_read_only(cmd), "expected rejected: {cmd}");
        }
    }
}
