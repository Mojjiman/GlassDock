//! How much of their plans the user's AI tools have used:
//! - Claude's limits from the usage endpoint, with the token that Claude Code keeps in its credentials file. The dock
//!   never writes that file: once the token has expired it runs `claude auth status`, and the tool renews its own login.
//! - Claude Code's tokens from its transcripts, of which only new lines are read.
//! - Codex's limits from what Codex writes into its session logs.

use crate::json::Value;
use crate::system::tenths;
use crate::{http, log, when};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

/// How often the dock looks; each source has its own pace below.
pub const EVERY: Duration = Duration::from_secs(15);
const SCAN_EVERY: Duration = Duration::from_secs(30);
/// The endpoint limits other tools than its own; those poll it about this often.
const LIMITS_EVERY: Duration = Duration::from_secs(5 * 60);
const LIMITS_REST_MOST: Duration = Duration::from_secs(60 * 60);
/// A renewal that fails keeps failing until the user signs in again.
const RENEW_EVERY: Duration = Duration::from_secs(30 * 60);
const RENEW_MOST: Duration = Duration::from_secs(30);
const RENEW_LOOK: Duration = Duration::from_millis(200);
const HTTP_TIMEOUT_MS: i32 = 10_000;
const ANSWER_MOST: usize = 1 << 20;

/// Not documented: Claude Code's own /usage reads it.
const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const OAUTH_BETA: &str = "oauth-2025-04-20";
const CLI_PAGE: &str = "https://code.claude.com/docs/en/setup";
/// The plan's short window.
const SESSION: i64 = 5 * 60 * 60;
/// Only the newest few session logs of Codex are looked at, and only their ends.
const CODEX_FILES: usize = 5;
const CODEX_TAIL: u64 = 1 << 20;

const WARN: f64 = 60.0;
const DANGER: f64 = 85.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Claude,
    Codex,
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "ChatGPT",
        }
    }

    /// Whose icon marks it; "ChatGPT" is the app that hosts Codex.
    pub fn app(self) -> &'static str {
        match self {
            Self::Claude => "Claude_pzs8sxrjxfjjc!Claude",
            Self::Codex => "OpenAI.Codex_2p2nqsd0c76g0!App",
        }
    }

    pub fn page(self) -> &'static str {
        match self {
            Self::Claude => "https://claude.ai/settings/usage",
            Self::Codex => "https://chatgpt.com/codex/settings/usage",
        }
    }
}

/// The tools to show for the chosen view; "auto" is the only one this computer has used, or both.
pub fn shown(view: &str, usage: &Usage) -> &'static [Tool] {
    const CLAUDE: &[Tool] = &[Tool::Claude];
    const CODEX: &[Tool] = &[Tool::Codex];
    match (view, usage.claude.used, usage.codex.used) {
        ("claude", ..) => CLAUDE,
        ("codex", ..) => CODEX,
        ("both", ..) => &[Tool::Claude, Tool::Codex],
        (_, true, false) => CLAUDE,
        (_, false, true) => CODEX,
        _ => &[Tool::Claude, Tool::Codex],
    }
}

/// How full a limit is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fullness {
    Fine,
    Warn,
    Danger,
}

pub fn fullness(percent: f64) -> Fullness {
    if percent >= DANGER {
        Fullness::Danger
    } else if percent >= WARN {
        Fullness::Warn
    } else {
        Fullness::Fine
    }
}

/// One window of a plan's limit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limit {
    used: f64,
    resets: Option<i64>,
}

impl Limit {
    fn left(&self) -> Option<i64> {
        self.resets
            .map(|r| r - when::now())
            .filter(|left| *left > 0)
    }

    fn over(&self) -> bool {
        self.resets.is_some() && self.left().is_none()
    }

    /// Percent; past its reset the window has started over, whatever was read last.
    pub fn percent(&self) -> f64 {
        if self.over() {
            0.0
        } else {
            self.used.clamp(0.0, 100.0)
        }
    }

    pub fn text(&self) -> String {
        format!("{:.0}%", self.percent())
    }

    /// "2h 14m", short enough for the dock.
    pub fn short(&self) -> String {
        self.left().map(short).unwrap_or_default()
    }

    /// "2시간 14분 후"; none when the reset is unknown.
    pub fn long(&self) -> Option<String> {
        self.resets?;
        Some(self.left().map_or("초기화됨".into(), long))
    }

    /// "19:20 초기화"; none when unknown or past.
    pub fn at(&self) -> Option<String> {
        self.left()?;
        Some(format!("{} 초기화", when::short(self.resets?)))
    }
}

fn parts(seconds: i64) -> (i64, i64, i64) {
    (seconds / when::DAY, seconds / 3600 % 24, seconds / 60 % 60)
}

fn short(seconds: i64) -> String {
    match parts(seconds) {
        (0, 0, m) => format!("{}m", m.max(1)),
        (0, h, m) => format!("{h}h {m}m"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

fn long(seconds: i64) -> String {
    match parts(seconds) {
        (0, 0, m) => format!("{}분 후", m.max(1)),
        (0, h, m) => format!("{h}시간 {m}분 후"),
        (d, h, _) => format!("{d}일 {h}시간 후"),
    }
}

/// "999", "12.3K", "4.5M".
pub fn tokens(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{}K", tenths(n as f64 / 1e3)),
        1_000_000..1_000_000_000 => format!("{}M", tenths(n as f64 / 1e6)),
        _ => format!("{}B", tenths(n as f64 / 1e9)),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Claude {
    /// It has left data on this computer.
    pub used: bool,
    pub session: Option<Limit>,
    pub week: Option<Limit>,
    /// Why there are no limits.
    pub note: Option<&'static str>,
    pub sign_in: bool,
    pub tokens_session: u64,
    pub tokens_today: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Codex {
    pub used: bool,
    pub session: Option<Limit>,
    pub week: Option<Limit>,
    /// When Codex wrote these.
    pub seen: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    pub claude: Claude,
    pub codex: Codex,
    pub read: i64,
}

fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").unwrap_or_default().into()
}

/// Both tools let the user move their folder.
fn folder(variable: &str, usual: &str) -> PathBuf {
    let moved = std::env::var_os(variable).filter(|v| !v.is_empty());
    moved.map_or_else(|| home().join(usual), Into::into)
}

fn claude_folder() -> PathBuf {
    folder("CLAUDE_CONFIG_DIR", ".claude")
}

fn codex_sessions() -> PathBuf {
    folder("CODEX_HOME", ".codex").join("sessions")
}

impl Usage {
    /// For checks.
    pub fn sample() -> Self {
        let limit = |used, hours: i64| {
            let resets = Some(when::now() + hours * 3600 + 14 * 60);
            Some(Limit { used, resets })
        };
        Self {
            claude: Claude {
                used: true,
                session: limit(42.0, 2),
                week: limit(87.0, 75),
                tokens_session: 1_234_000,
                tokens_today: 5_600_000,
                ..Default::default()
            },
            codex: Codex {
                used: true,
                session: limit(8.0, 4),
                week: limit(63.0, 130),
                seen: Some(when::now()),
            },
            read: when::now(),
        }
    }

    /// Which tools were used here, before anything is read.
    pub fn found() -> Self {
        let claude = claude_folder();
        let mut usage = Self::default();
        usage.claude.used =
            claude.join(".credentials.json").is_file() || claude.join("projects").is_dir();
        usage.codex.used = codex_sessions().is_dir();
        usage
    }
}

type Failure = Box<dyn std::error::Error>;

/// Reads each source when it is due.
pub struct Tracker {
    usage: Usage,
    limits_due: Instant,
    scan_due: Instant,
    codex_due: Instant,
    renew_due: Instant,
    failures: u32,
    /// When the login file that the endpoint refused was written: nothing is asked until there is another.
    refused: Option<SystemTime>,
    transcripts: Transcripts,
    codex_file: Option<(PathBuf, SystemTime)>,
}

impl Tracker {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            usage: Usage::default(),
            limits_due: now,
            scan_due: now,
            codex_due: now,
            renew_due: now,
            failures: 0,
            refused: None,
            transcripts: Transcripts::default(),
            codex_file: None,
        }
    }

    /// `asked` reads everything, but for limits that the endpoint does not want to be asked about now.
    pub fn read(&mut self, asked: bool) -> Usage {
        let now = Instant::now();
        let found = Usage::found();
        (self.usage.claude.used, self.usage.codex.used) = (found.claude.used, found.codex.used);
        // The limits come first: their reset tells the transcripts where the current window began.
        if now >= self.limits_due || (asked && self.failures == 0) {
            self.limits_due = now + LIMITS_EVERY;
            if let Err(e) = self.read_limits() {
                self.failures += 1;
                log::warn(format!("reading Claude's limits failed: {e}"));
            }
        }
        if now >= self.scan_due || asked {
            self.scan_due = now + SCAN_EVERY;
            let projects = claude_folder().join("projects");
            let claude = &mut self.usage.claude;
            (claude.tokens_session, claude.tokens_today) =
                self.transcripts.count(&projects, claude.session);
        }
        if now >= self.codex_due || asked {
            self.codex_due = now + SCAN_EVERY;
            self.read_codex();
        }
        self.usage.read = when::now();
        self.usage.clone()
    }

    // ---- Claude's limits ----------------------------------------------------------------------------

    /// Drops the last limits too: once their window is over they would read as unused.
    fn unknown(&mut self, note: &'static str, sign_in: bool) {
        let claude = &mut self.usage.claude;
        (claude.session, claude.week) = (None, None);
        (claude.note, claude.sign_in) = (Some(note), sign_in);
    }

    fn read_limits(&mut self) -> Result<(), Failure> {
        let path = claude_folder().join(".credentials.json");
        if !path.is_file() {
            self.unknown("한도를 보려면 Claude 로그인이 필요해요", true);
            return Ok(());
        }
        let written = path.metadata()?.modified()?;
        if self.refused == Some(written) {
            self.renew(&path)?;
            return Ok(());
        }
        let (token, expires) = login(&std::fs::read_to_string(&path)?)?;
        let Some(token) = token else {
            self.unknown(
                "로그인 기간이 끝났어요. 다시 로그인하면 한도가 보여요",
                true,
            );
            // Only a small file is read until the user has signed in, so every pass looks.
            self.limits_due = Instant::now();
            return Ok(());
        };
        if expires.is_some_and(|at| at <= when::now()) {
            // Who uses only the desktop app never runs the CLI, whose token would stay expired.
            if !self.renew(&path)? {
                self.unknown(
                    "Claude 로그인을 갱신하지 못했어요. 잠시 뒤 다시 시도해요",
                    false,
                );
            }
            return Ok(());
        }
        let headers = format!("Authorization: Bearer {token}\r\nanthropic-beta: {OAUTH_BETA}\r\n");
        let answer = http::get(USAGE_URL, &headers, HTTP_TIMEOUT_MS)?;
        match answer.status {
            200 => {}
            429 => {
                self.failures += 1;
                let rest = rest(self.failures);
                self.limits_due = Instant::now() + rest;
                let minutes = rest.as_secs() / 60;
                log::warn(format!(
                    "Claude's usage endpoint wants fewer questions; next in {minutes} min"
                ));
                return Ok(());
            }
            status @ (401 | 403) => {
                self.refused = Some(written);
                self.unknown(
                    "Claude가 저장된 로그인을 거절했어요. 다시 로그인해 주세요",
                    true,
                );
                log::warn(format!("Claude refused the stored login ({status})"));
                self.renew(&path)?;
                return Ok(());
            }
            status => return Err(format!("the server said {status}").into()),
        }
        let body = Value::parse(&answer.text(ANSWER_MOST)?)?;
        let claude = &mut self.usage.claude;
        claude.session = claude_limit(body.get("five_hour"));
        claude.week = claude_limit(body.get("seven_day"));
        let none = claude.session.is_none() && claude.week.is_none();
        claude.note = none.then_some("한도: 이 요금제는 사용량을 알려 주지 않음");
        claude.sign_in = false;
        self.failures = 0;
        Ok(())
    }

    /// Has the CLI renew its login; true if it wrote the file anew, which it also does when the login has ended for
    /// good and the tokens go.
    fn renew(&mut self, path: &Path) -> Result<bool, Failure> {
        if Instant::now() < self.renew_due {
            return Ok(false);
        }
        self.renew_due = Instant::now() + RENEW_EVERY;
        let Some(cli) = cli() else {
            log::info("Claude's login has expired and there is no claude CLI to renew it");
            return Ok(false);
        };
        let before = path.metadata()?.modified()?;
        // Its output has the account's address: nobody reads it.
        let mut process = Command::new(cli)
            .args(["auth", "status"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()?;
        let started = Instant::now();
        let status = loop {
            if let Some(status) = process.try_wait()? {
                break status;
            }
            if started.elapsed() > RENEW_MOST {
                process.kill()?;
                process.wait()?;
                log::warn("claude auth status took too long");
                return Ok(false);
            }
            std::thread::sleep(RENEW_LOOK);
        };
        let changed = path.metadata()?.modified()? != before;
        if !changed {
            log::warn(format!("claude auth status renewed nothing ({status})"));
            return Ok(false);
        }
        match login(&std::fs::read_to_string(path)?)?.0 {
            Some(_) => log::info("Claude's login was renewed"),
            None => log::warn("Claude's login has ended; the user has to sign in again"),
        }
        self.limits_due = Instant::now();
        Ok(true)
    }

    // ---- Codex --------------------------------------------------------------------------------------

    fn read_codex(&mut self) {
        let mut files = Vec::new();
        each_log(&codex_sessions(), &mut |path, written| {
            files.push((path, written));
        });
        files.sort_by_key(|(_, written)| std::cmp::Reverse(*written));
        for file in files.into_iter().take(CODEX_FILES) {
            // Nothing new since the last time.
            if self.codex_file.as_ref() == Some(&file) {
                return;
            }
            let end = tail(&file.0, CODEX_TAIL);
            let end = end.inspect_err(|e| log::debug(format!("a Codex log is unreadable: {e}")));
            if let Some((session, week, seen)) = end.ok().and_then(|text| codex_limits(&text)) {
                let used = self.usage.codex.used;
                self.usage.codex = Codex {
                    used,
                    session,
                    week,
                    seen,
                };
                self.codex_file = Some(file);
                return;
            }
        }
    }
}

fn rest(failures: u32) -> Duration {
    (LIMITS_EVERY * 2u32.saturating_pow(failures).min(1 << 8)).min(LIMITS_REST_MOST)
}

/// The access token and when it expires; no token once the login itself has ended.
fn login(file: &str) -> Result<(Option<String>, Option<i64>), String> {
    let all = Value::parse(file)?;
    let oauth = all.get("claudeAiOauth");
    let expires = oauth.get("expiresAt").number().filter(|ms| *ms > 0.0);
    let token = oauth.get("accessToken").text().map(Into::into);
    Ok((token, expires.map(|ms| (ms / 1000.0) as i64)))
}

/// The native installer's place, else what is on the PATH; npm makes a .cmd.
fn cli() -> Option<PathBuf> {
    let native = home().join(r".local\bin\claude.exe");
    if native.is_file() {
        return Some(native);
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .flat_map(|folder| ["claude.exe", "claude.cmd"].map(|name| folder.join(name)))
        .find(|file| file.is_file())
}

/// What signs the user in, with its arguments and folder: the CLI goes on in the browser. Its page if it is missing.
pub fn sign_in() -> (String, &'static str, String) {
    match cli() {
        Some(cli) => (
            cli.to_string_lossy().into_owned(),
            "auth login",
            home().to_string_lossy().into_owned(),
        ),
        None => (CLI_PAGE.into(), "", String::new()),
    }
}

fn claude_limit(v: &Value) -> Option<Limit> {
    let resets = v.get("resets_at");
    let resets = resets.text().and_then(when::parse);
    Some(Limit {
        used: v.get("utilization").number()?,
        resets: resets.or_else(|| v.get("resets_at").number().map(|at| at as i64)),
    })
}

type CodexRead = (Option<Limit>, Option<Limit>, Option<i64>);

/// The last limits in this text.
fn codex_limits(text: &str) -> Option<CodexRead> {
    let lines = text.lines().rev();
    let mut lines = lines.filter(|line| line.contains("\"rate_limits\""));
    lines.find_map(|line| {
        let all = Value::parse(line).ok()?;
        let limits = all.get("payload.rate_limits");
        if !matches!(limits, Value::Object(_)) {
            return None;
        }
        let seen = all.get("timestamp").text().and_then(when::parse);
        let limit = |name: &str| {
            let v = limits.get(name);
            let at = v.get("resets_at").number().map(|at| at as i64);
            // Older versions wrote how long it takes.
            let soon = || Some(seen? + v.get("resets_in_seconds").number()? as i64);
            Some(Limit {
                used: v.get("used_percent").number()?,
                resets: at.or_else(soon),
            })
        };
        Some((limit("primary"), limit("secondary"), seen))
    })
}

/// The last `most` bytes.
fn tail(path: &Path, most: u64) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let length = file.metadata()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(most)))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Visits every .jsonl file in a folder and those below it.
fn each_log(folder: &Path, visit: &mut impl FnMut(PathBuf, SystemTime)) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(about) = entry.metadata() else {
            continue;
        };
        if about.is_dir() {
            each_log(&path, visit);
        } else if path.extension().is_some_and(|e| e == "jsonl")
            && let Ok(written) = about.modified()
        {
            visit(path, written);
        }
    }
}

// ---- transcripts ------------------------------------------------------------------------------------------

/// What Claude Code has used today or in the last hours.
#[derive(Default)]
struct Transcripts {
    /// How far each file is read: up to its last whole line.
    read: HashMap<PathBuf, u64>,
    /// When and how many tokens, by message and request: one answer is written as several lines.
    messages: HashMap<String, (i64, u64)>,
}

impl Transcripts {
    /// The tokens of the plan's current window and of today.
    fn count(&mut self, projects: &Path, session: Option<Limit>) -> (u64, u64) {
        let (now, today) = (when::now(), when::today());
        let rolling = now - SESSION;
        let since = today.min(rolling);
        each_log(projects, &mut |path, written| {
            if when::of(written) < since {
                return;
            }
            if let Err(e) = self.read_new(&path, since) {
                log::debug(format!("a transcript was left out: {e}"));
            }
        });
        self.messages.retain(|_, (at, _)| *at >= since);
        // The window starts with its first message; the reset tells when that was.
        let reset = session.and_then(|s| s.resets).filter(|r| *r > now);
        let start = reset.map_or(rolling, |r| r - SESSION);
        let sum = |from| {
            let recent = self.messages.values().filter(|(at, _)| *at >= from);
            recent.map(|(_, tokens)| tokens).sum()
        };
        (sum(start), sum(today))
    }

    /// Reads what was added since the last time; a line that is still being written waits for the next.
    fn read_new(&mut self, path: &Path, since: i64) -> std::io::Result<()> {
        let mut file = std::fs::File::open(path)?;
        let length = file.metadata()?.len();
        let mut from = self.read.get(path).copied().unwrap_or(0);
        if length < from {
            from = 0;
        }
        if length == from {
            return Ok(());
        }
        file.seek(SeekFrom::Start(from))?;
        let mut reader = std::io::BufReader::new(file);
        let mut line = Vec::new();
        loop {
            line.clear();
            let n = std::io::BufRead::read_until(&mut reader, b'\n', &mut line)?;
            if n == 0 || line.last() != Some(&b'\n') {
                break;
            }
            from += n as u64;
            self.take(&String::from_utf8_lossy(&line), since);
        }
        self.read.insert(path.into(), from);
        Ok(())
    }

    fn take(&mut self, line: &str, since: i64) {
        if !line.contains("\"usage\"") || !line.contains("\"assistant\"") {
            return;
        }
        let all = match Value::parse(line) {
            Ok(all) => all,
            Err(e) => return log::debug(format!("a transcript's line was left out: {e}")),
        };
        if all.get("type").text() != Some("assistant") {
            return;
        }
        let at = all.get("timestamp").text().and_then(when::parse);
        let Some(at) = at.filter(|at| *at >= since) else {
            return;
        };
        // What came from the cache is left out: it is the whole conversation in every turn.
        let usage = all.get("message.usage");
        let parts = [
            "input_tokens",
            "output_tokens",
            "cache_creation_input_tokens",
        ];
        let count = |name: &&str| usage.get(name).number().unwrap_or(0.0) as u64;
        let tokens = parts.iter().map(count).sum();
        let text = |path: &str| all.get(path).text().unwrap_or_default().to_string();
        let key = format!("{}:{}", text("message.id"), text("requestId"));
        let seen = self.messages.entry(key).or_insert((at, 0));
        if tokens > seen.1 {
            *seen = (at, tokens);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remaining_time_is_said_shortly_and_in_words() {
        let all = [30, 59 * 60, 5 * 3600 - 60, 3 * when::DAY + 7300];
        assert_eq!(all.map(short), ["1m", "59m", "4h 59m", "3d 2h"]);
        let words = all.map(long);
        assert_eq!(
            words,
            ["1분 후", "59분 후", "4시간 59분 후", "3일 2시간 후"]
        );
        let counts = [999, 1000, 12_340, 1_500_000, 2_000_000_000];
        assert_eq!(counts.map(tokens), ["999", "1K", "12.3K", "1.5M", "2B"]);
    }

    #[test]
    fn a_window_past_its_reset_is_empty() {
        let limit = |resets| Limit {
            used: 42.4,
            resets: Some(when::now() + resets),
        };
        assert_eq!(limit(100).text(), "42%");
        assert_eq!(
            (limit(-5).text(), limit(-5).short()),
            ("0%".into(), String::new())
        );
        assert_eq!(limit(-5).long().as_deref(), Some("초기화됨"));
        assert!(limit(-5).at().is_none() && limit(100).at().is_some());
    }

    #[test]
    fn claudes_answer_has_text_or_numbers_for_the_reset() {
        let v = Value::parse(
            r#"{"a":{"utilization":12.5,"resets_at":"2024-02-29T12:00:00Z"},
                "b":{"utilization":3,"resets_at":1709208000},"c":null}"#,
        );
        let v = v.unwrap();
        let (a, b) = (claude_limit(v.get("a")), claude_limit(v.get("b")));
        assert_eq!(a.unwrap().resets, Some(1_709_208_000));
        assert_eq!(b.unwrap().resets, Some(1_709_208_000));
        assert!(claude_limit(v.get("c")).is_none());
    }

    #[test]
    fn the_last_limits_of_codex_count() {
        let text = concat!(
            r#"{"timestamp":"2024-02-29T11:00:00Z","payload":{"rate_limits":{"primary":{"used_percent":1.0}}}}"#,
            "\n",
            r#"{"timestamp":"2024-02-29T12:00:00Z","payload":{"rate_limits":{"primary":{"used_percent":7.0,"resets_in_seconds":60},"secondary":{"used_percent":9.0,"resets_at":5}}}}"#,
            "\n",
            r#"{"timestamp":"2024-02-29T12:00:01Z","payload":{"rate_limits":null}}"#,
            "\n{\"half",
        );
        let (session, week, seen) = codex_limits(text).unwrap();
        assert_eq!(seen, Some(1_709_208_000));
        assert_eq!(session.unwrap().resets, Some(1_709_208_060));
        assert_eq!((week.unwrap().used, week.unwrap().resets), (9.0, Some(5)));
    }

    #[test]
    fn transcripts_count_each_answer_once_and_wait_for_whole_lines() {
        let folder = std::env::temp_dir().join(format!("glassdock-ai-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("p")).unwrap();
        let file = folder.join("p").join("a.jsonl");
        let t = when::now();
        let s = when::local(t);
        // The clock of the machine does not matter: the offset is worked out from the two.
        let shown = format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            s.wYear, s.wMonth, s.wDay, s.wHour, s.wMinute, s.wSecond
        );
        let offset = (when::parse(&shown).unwrap() - t) / 60;
        let sign = if offset < 0 { '-' } else { '+' };
        let offset = offset.abs();
        let stamp = format!("{shown}{sign}{:02}:{:02}", offset / 60, offset % 60);
        let line = |id: &str, tokens: u64| {
            format!(
                r#"{{"type":"assistant","timestamp":"{stamp}","requestId":"r","message":{{"id":"{id}","usage":{{"input_tokens":{tokens},"output_tokens":1}}}}}}"#
            )
        };
        let (a, a_more, b) = (line("a", 9), line("a", 19), line("b", 99));
        std::fs::write(&file, format!("{a}\n{a_more}\n{}", &b[..20])).unwrap();
        let mut all = Transcripts::default();
        assert_eq!(all.count(&folder, None).0, 20);
        std::fs::write(&file, format!("{a}\n{a_more}\n{b}\n")).unwrap();
        assert_eq!(all.count(&folder, None).0, 120);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_view_follows_what_was_used() {
        let mut usage = Usage::default();
        assert_eq!(shown("auto", &usage).len(), 2);
        usage.codex.used = true;
        assert_eq!(shown("auto", &usage), [Tool::Codex]);
        assert_eq!(shown("claude", &usage), [Tool::Claude]);
        assert_eq!(rest(1), Duration::from_secs(600));
        assert_eq!(rest(9), LIMITS_REST_MOST);
    }

    #[test]
    fn a_login_without_tokens_has_ended() {
        let of = |text| login(text).unwrap();
        let file = r#"{"claudeAiOauth":{"accessToken":"x","expiresAt":1709208000000}}"#;
        assert_eq!(of(file), (Some("x".into()), Some(1_709_208_000)));
        assert_eq!(of(r#"{"claudeAiOauth":{"accessToken":""}}"#), (None, None));
    }
}
