//! App-wide usage statistics, persisted to `~/.config/winny/stats.json`.
//!
//! Tracks sessions, model turns, token usage, response latency, and tool
//! activity. Pure data and formatting live here; macOS UI lives in
//! `crate::ui::stats_window`.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::llm::Usage;
use crate::tools::Status;

/// The tool through which the model opens the stats window.
pub const OPEN_STATS: &str = "open_stats";

/// Nouns that refer to winny's own statistics in common languages.
const NOUNS: &[&str] = &[
    "stats",
    "stat",
    "statistics",
    "statistic",
    "metrics",
    "usage",
    "usage stats",
    "app stats",
    "token usage",
    "statistiques",
    "statistique",
    "métriques",
    "metriques",
    "statistiken",
    "statistik",
    "estadísticas",
    "estadisticas",
    "statistiche",
    "estatísticas",
    "estatisticas",
    "statistieken",
    "статистика",
    "統計",
    "统计",
    "통계",
];

/// Words that may surround the noun: verbs, articles, and politeness.
const FILLERS: &[&str] = &[
    "open",
    "show",
    "view",
    "see",
    "display",
    "check",
    "the",
    "my",
    "app",
    "winny",
    "winnys",
    "please",
    "me",
    "ouvre",
    "ouvrir",
    "ouvrez",
    "affiche",
    "afficher",
    "montre",
    "montrer",
    "voir",
    "les",
    "mes",
    "la",
    "le",
    "de",
    "öffne",
    "öffnen",
    "zeige",
    "die",
    "meine",
    "bitte",
    "abre",
    "abrir",
    "muestra",
    "ver",
    "los",
    "las",
    "mis",
    "apri",
    "mostra",
    "le",
    "mie",
    "abra",
    "as",
    "minhas",
    "mostre",
    "открой",
    "покажи",
];

/// Whether the whole utterance asks to open winny's stats window. A request
/// that asks about another subject (e.g. "show NBA stats") does not match.
pub fn is_stats_request(transcript: &str) -> bool {
    let cleaned: String = transcript
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_punctuation() || "。！？、，¿¡«»…’'".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    (0..words.len()).any(|from| {
        words[..from].iter().all(|w| FILLERS.contains(w))
            && (from + 1..=words.len()).any(|to| {
                words[to..].iter().all(|w| FILLERS.contains(w))
                    && NOUNS.contains(&words[from..to].join(" ").as_str())
            })
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolStats {
    #[serde(default)]
    pub calls: u64,
    #[serde(default)]
    pub errors: u64,
    #[serde(default)]
    pub rejected: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelStats {
    #[serde(default)]
    pub turns: u64,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_write_tokens: u64,
}

impl ModelStats {
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.cache_write_tokens)
    }
}

/// Persistent cumulative app statistics.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stats {
    #[serde(default)]
    pub started_at_unix: Option<u64>,
    #[serde(default)]
    pub last_active_unix: Option<u64>,
    #[serde(default)]
    pub sessions_voice: u64,
    #[serde(default)]
    pub sessions_typed: u64,
    #[serde(default)]
    pub follow_ups: u64,
    #[serde(default)]
    pub replies_completed: u64,
    #[serde(default)]
    pub errors: u64,
    #[serde(default)]
    pub cancelled: u64,
    #[serde(default)]
    pub model_turns: u64,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_write_tokens: u64,
    #[serde(default)]
    pub first_response_ms_total: u64,
    #[serde(default)]
    pub first_response_samples: u64,
    #[serde(default)]
    pub tool_calls_ok: u64,
    #[serde(default)]
    pub tool_calls_error: u64,
    #[serde(default)]
    pub tool_calls_rejected: u64,
    #[serde(default)]
    pub by_tool: BTreeMap<String, ToolStats>,
    #[serde(default)]
    pub by_model: BTreeMap<String, ModelStats>,
}

/// Live runtime info displayed alongside persisted stats.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuntimeSnapshot {
    pub uptime_secs: u64,
    pub active_provider: String,
    pub active_model: String,
    pub custom_apps: usize,
    pub memory_entries: usize,
}

impl Stats {
    fn touch(&mut self, now: u64) {
        if self.started_at_unix.is_none() {
            self.started_at_unix = Some(now);
        }
        self.last_active_unix = Some(now);
    }

    pub fn add_voice_session(&mut self, now: u64) {
        self.touch(now);
        self.sessions_voice = self.sessions_voice.saturating_add(1);
    }

    pub fn add_typed_session(&mut self, now: u64) {
        self.touch(now);
        self.sessions_typed = self.sessions_typed.saturating_add(1);
    }

    pub fn add_follow_up(&mut self, now: u64) {
        self.touch(now);
        self.follow_ups = self.follow_ups.saturating_add(1);
    }

    pub fn add_reply_completed(&mut self, now: u64) {
        self.touch(now);
        self.replies_completed = self.replies_completed.saturating_add(1);
    }

    pub fn add_error(&mut self, now: u64) {
        self.touch(now);
        self.errors = self.errors.saturating_add(1);
    }

    pub fn add_cancelled(&mut self, now: u64) {
        self.touch(now);
        self.cancelled = self.cancelled.saturating_add(1);
    }

    pub fn add_first_response_ms(&mut self, ms: u64, now: u64) {
        self.touch(now);
        self.first_response_ms_total = self.first_response_ms_total.saturating_add(ms);
        self.first_response_samples = self.first_response_samples.saturating_add(1);
    }

    pub fn add_model_turn(&mut self, model: &str, usage: Option<Usage>, now: u64) {
        self.touch(now);
        self.model_turns = self.model_turns.saturating_add(1);
        let entry = self.by_model.entry(model.to_owned()).or_default();
        entry.turns = entry.turns.saturating_add(1);
        if let Some(u) = usage {
            self.input_tokens = self.input_tokens.saturating_add(u.input_tokens);
            self.output_tokens = self.output_tokens.saturating_add(u.output_tokens);
            self.cache_read_tokens = self.cache_read_tokens.saturating_add(u.cache_read_tokens);
            self.cache_write_tokens = self.cache_write_tokens.saturating_add(u.cache_write_tokens);
            entry.input_tokens = entry.input_tokens.saturating_add(u.input_tokens);
            entry.output_tokens = entry.output_tokens.saturating_add(u.output_tokens);
            entry.cache_read_tokens = entry.cache_read_tokens.saturating_add(u.cache_read_tokens);
            entry.cache_write_tokens = entry
                .cache_write_tokens
                .saturating_add(u.cache_write_tokens);
        }
    }

    pub fn add_tool_result(&mut self, tool: &str, status: Status, now: u64) {
        self.touch(now);
        let entry = self.by_tool.entry(tool.to_owned()).or_default();
        entry.calls = entry.calls.saturating_add(1);
        match status {
            Status::Ok => self.tool_calls_ok = self.tool_calls_ok.saturating_add(1),
            Status::Error => {
                self.tool_calls_error = self.tool_calls_error.saturating_add(1);
                entry.errors = entry.errors.saturating_add(1);
            }
            Status::Rejected => {
                self.tool_calls_rejected = self.tool_calls_rejected.saturating_add(1);
                entry.rejected = entry.rejected.saturating_add(1);
            }
            Status::Cancelled => {}
        }
    }

    pub fn add_tool_rejected(&mut self, tool: &str, now: u64) {
        self.add_tool_result(tool, Status::Rejected, now);
    }

    pub fn total_sessions(&self) -> u64 {
        self.sessions_voice.saturating_add(self.sessions_typed)
    }

    pub fn total_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.cache_write_tokens)
    }

    pub fn avg_first_response_ms(&self) -> Option<u64> {
        self.first_response_ms_total
            .checked_div(self.first_response_samples)
    }

    pub fn total_tool_calls(&self) -> u64 {
        self.tool_calls_ok
            .saturating_add(self.tool_calls_error)
            .saturating_add(self.tool_calls_rejected)
    }

    /// Top tools sorted by call count descending, then name ascending.
    pub fn top_tools(&self, limit: usize) -> Vec<(&str, &ToolStats)> {
        let mut items: Vec<(&str, &ToolStats)> =
            self.by_tool.iter().map(|(k, v)| (k.as_str(), v)).collect();
        items.sort_by(|a, b| b.1.calls.cmp(&a.1.calls).then_with(|| a.0.cmp(b.0)));
        items.truncate(limit);
        items
    }

    /// Top models sorted by total tokens descending, then turns descending, then name.
    pub fn top_models(&self, limit: usize) -> Vec<(&str, &ModelStats)> {
        let mut items: Vec<(&str, &ModelStats)> =
            self.by_model.iter().map(|(k, v)| (k.as_str(), v)).collect();
        items.sort_by(|a, b| {
            b.1.total_tokens()
                .cmp(&a.1.total_tokens())
                .then_with(|| b.1.turns.cmp(&a.1.turns))
                .then_with(|| a.0.cmp(b.0))
        });
        items.truncate(limit);
        items
    }

    /// Plain-text report suitable for copying to the clipboard.
    pub fn summary_text(&self, runtime: &RuntimeSnapshot) -> String {
        let mut out = String::from("winny Stats\n");
        if let Some(ts) = self.started_at_unix {
            out.push_str(&format!("Tracking since: {}\n", format_date(ts)));
        }
        out.push_str(&format!(
            "Uptime: {}\n",
            format_duration(runtime.uptime_secs)
        ));
        out.push_str(&format!(
            "Sessions: {} ({} voice, {} typed)\n",
            format_number(self.total_sessions()),
            format_number(self.sessions_voice),
            format_number(self.sessions_typed)
        ));
        out.push_str(&format!(
            "Follow-ups: {}\nReplies completed: {}\nErrors: {} · Cancelled: {}\n",
            format_number(self.follow_ups),
            format_number(self.replies_completed),
            format_number(self.errors),
            format_number(self.cancelled),
        ));
        if let Some(ms) = self.avg_first_response_ms() {
            out.push_str(&format!("Avg first response: {}\n", format_latency(ms)));
        }
        out.push_str(&format!(
            "Model turns: {}\nTokens: {} total ({} in, {} out, {} cache read, {} cache write)\n",
            format_number(self.model_turns),
            format_number(self.total_tokens()),
            format_number(self.input_tokens),
            format_number(self.output_tokens),
            format_number(self.cache_read_tokens),
            format_number(self.cache_write_tokens),
        ));
        out.push_str(&format!(
            "Tool calls: {} ({} ok, {} errors, {} rejected)\n",
            format_number(self.total_tool_calls()),
            format_number(self.tool_calls_ok),
            format_number(self.tool_calls_error),
            format_number(self.tool_calls_rejected),
        ));
        if !runtime.active_model.is_empty() {
            out.push_str(&format!(
                "Active model: {} / {}\n",
                runtime.active_provider, runtime.active_model
            ));
        }
        out.push_str(&format!(
            "Custom apps: {} · Saved memories: {}\n",
            runtime.custom_apps, runtime.memory_entries
        ));
        let top_tools = self.top_tools(5);
        if !top_tools.is_empty() {
            out.push_str("Top tools:\n");
            for (name, st) in top_tools {
                out.push_str(&format!("  - {name}: {}\n", format_number(st.calls)));
            }
        }
        out
    }
}

pub fn default_path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config/winny/stats.json"))
}

pub fn load_from(path: &Path) -> Result<Stats, String> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| format!("invalid stats file: {e}")),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Stats::default()),
        Err(e) => Err(format!("could not read stats file: {e}")),
    }
}

pub fn save_to(path: &Path, stats: &Stats) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("could not create config folder: {e}"))?;
    }
    let text = serde_json::to_string_pretty(stats).map_err(|e| format!("serialize failed: {e}"))?;
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("could not write stats file: {e}"))?;
        file.write_all(text.as_bytes())
            .map_err(|e| format!("could not write stats file: {e}"))?;
    }
    #[cfg(not(unix))]
    {
        fs::write(&tmp, text).map_err(|e| format!("could not write stats file: {e}"))?;
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("could not replace stats file: {e}")
    })
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

static STARTED: OnceLock<Instant> = OnceLock::new();
static STORE: OnceLock<Mutex<Stats>> = OnceLock::new();

/// Initializes the launch clock so uptime begins when winny starts.
pub fn init_clock() {
    let _ = STARTED.get_or_init(Instant::now);
}

pub fn uptime_secs() -> u64 {
    STARTED.get_or_init(Instant::now).elapsed().as_secs()
}

fn store() -> &'static Mutex<Stats> {
    STORE.get_or_init(|| {
        let loaded = default_path()
            .and_then(|p| load_from(&p).ok())
            .unwrap_or_default();
        Mutex::new(loaded)
    })
}

fn update(f: impl FnOnce(&mut Stats, u64)) {
    let Ok(mut guard) = store().lock() else {
        return;
    };
    f(&mut guard, unix_now());
    if let Some(path) = default_path() {
        let _ = save_to(&path, &guard);
    }
}

pub fn snapshot() -> Stats {
    store().lock().map(|g| g.clone()).unwrap_or_default()
}

pub fn reset() {
    let Ok(mut guard) = store().lock() else {
        return;
    };
    *guard = Stats::default();
    if let Some(path) = default_path() {
        let _ = save_to(&path, &guard);
    }
}

pub fn record_voice_session() {
    update(|s, now| s.add_voice_session(now));
}

pub fn record_typed_session() {
    update(|s, now| s.add_typed_session(now));
}

pub fn record_follow_up() {
    update(|s, now| s.add_follow_up(now));
}

pub fn record_reply_completed() {
    update(|s, now| s.add_reply_completed(now));
}

pub fn record_error() {
    update(|s, now| s.add_error(now));
}

pub fn record_cancelled() {
    update(|s, now| s.add_cancelled(now));
}

pub fn record_first_response_ms(ms: u64) {
    update(|s, now| s.add_first_response_ms(ms, now));
}

pub fn record_model_turn(model: &str, usage: Option<Usage>) {
    update(|s, now| s.add_model_turn(model, usage, now));
}

pub fn record_tool_result(tool: &str, status: Status) {
    update(|s, now| s.add_tool_result(tool, status, now));
}

pub fn record_tool_rejected(tool: &str) {
    update(|s, now| s.add_tool_rejected(tool, now));
}

/// Formats an integer with ASCII thousands separators (e.g. `124,500`).
pub fn format_number(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

/// Compact token/count formatting (e.g. `980`, `12.4k`, `1.2M`).
pub fn format_compact(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 10_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else if n >= 1_000 {
        format!("{:.2}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

pub fn format_duration(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    let rem = secs % 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else if mins > 0 {
        format!("{mins}m {rem}s")
    } else {
        format!("{rem}s")
    }
}

pub fn format_latency(ms: u64) -> String {
    if ms >= 1_000 {
        format!("{:.2} s", ms as f64 / 1_000.0)
    } else {
        format!("{ms} ms")
    }
}

/// Formats a Unix timestamp as a short local date (e.g. `Dec 4, 2026`).
#[cfg(unix)]
pub fn format_date(unix_secs: u64) -> String {
    // SAFETY: `localtime_r` and `strftime` write only to stack buffers.
    unsafe {
        let t = unix_secs as libc::time_t;
        let mut local: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut local).is_null() {
            return format!("{unix_secs}");
        }
        let mut buf = [0u8; 64];
        let n = libc::strftime(
            buf.as_mut_ptr().cast(),
            buf.len(),
            c"%b %e, %Y".as_ptr(),
            &local,
        );
        String::from_utf8_lossy(&buf[..n]).replace("  ", " ")
    }
}

#[cfg(not(unix))]
pub fn format_date(unix_secs: u64) -> String {
    format!("{unix_secs}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asking_for_stats_is_recognized_without_false_positives() {
        for yes in [
            "stats",
            "Stats.",
            "open stats",
            "show my stats",
            "show winny stats",
            "app stats",
            "usage stats",
            "token usage",
            "statistiques",
            "ouvre les statistiques",
            "affiche mes stats",
            "Statistiken öffnen",
            "estadísticas",
            "статистика",
            "統計",
        ] {
            assert!(is_stats_request(yes), "{yes}");
        }
        for no in [
            "",
            "open",
            "show NBA stats",
            "what are the stats of LeBron",
            "git stats",
            "Spotify usage",
        ] {
            assert!(!is_stats_request(no), "{no}");
        }
    }

    #[test]
    fn stats_accumulate_and_round_trip_on_disk() {
        let dir = std::env::temp_dir().join(format!("winny-stats-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("stats.json");

        assert_eq!(load_from(&path).unwrap(), Stats::default());

        let mut s = Stats::default();
        s.add_voice_session(1000);
        s.add_typed_session(1010);
        s.add_follow_up(1020);
        s.add_first_response_ms(400, 1021);
        s.add_first_response_ms(800, 1022);
        s.add_model_turn(
            "gpt-5.4",
            Some(Usage {
                input_tokens: 1_200,
                output_tokens: 300,
                cache_read_tokens: 500,
                cache_write_tokens: 50,
            }),
            1025,
        );
        s.add_tool_result("web_search", Status::Ok, 1030);
        s.add_tool_result("web_search", Status::Error, 1031);
        s.add_tool_rejected("run_command", 1032);
        s.add_reply_completed(1040);
        s.add_error(1045);
        s.add_cancelled(1050);

        save_to(&path, &s).unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded, s);
        assert_eq!(loaded.started_at_unix, Some(1000));
        assert_eq!(loaded.last_active_unix, Some(1050));
        assert_eq!(loaded.total_sessions(), 2);
        assert_eq!(loaded.total_tokens(), 1_550);
        assert_eq!(loaded.avg_first_response_ms(), Some(600));
        assert_eq!(loaded.total_tool_calls(), 3);
        assert_eq!(loaded.top_tools(2)[0].0, "web_search");
        assert_eq!(loaded.top_models(2)[0].0, "gpt-5.4");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn formatters_produce_readable_strings() {
        assert_eq!(format_number(0), "0");
        assert_eq!(format_number(999), "999");
        assert_eq!(format_number(1_234), "1,234");
        assert_eq!(format_number(12_345_678), "12,345,678");

        assert_eq!(format_compact(420), "420");
        assert_eq!(format_compact(1_250), "1.25k");
        assert_eq!(format_compact(45_600), "45.6k");
        assert_eq!(format_compact(2_500_000), "2.5M");

        assert_eq!(format_duration(45), "45s");
        assert_eq!(format_duration(125), "2m 5s");
        assert_eq!(format_duration(7_320), "2h 2m");
        assert_eq!(format_duration(90_000), "1d 1h");

        assert_eq!(format_latency(420), "420 ms");
        assert_eq!(format_latency(1_450), "1.45 s");
    }
}
