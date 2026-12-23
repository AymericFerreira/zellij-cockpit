//! cockpit-helper: collect system + per-provider usage and print one JSON line.
//!
//! Invoked by the plugin on a timer. Short-lived, no daemon.
//! Every bar runs one, but only one helper does the work at a time, for each
//! set of flags: the one that holds `helper-<flags>.lock`. It saves the
//! metrics in `metrics-<flags>.json`, and a helper that finds the lock taken
//! prints that file and ends at once.
//! A helper also ends itself after [`MAX_RUN`], or [`MAX_SCAN`] in a log scan.
//! CPU needs two `sysinfo` reads ~300ms apart; everything more expensive than
//! that is cached to `~/.cache/zellij-cockpit/usage.json` so each tick stays
//! cheap - the log scans, and Claude's real rate-limit window.
//!
//! Each tick also checks the usage alerts (see `zellij_cockpit::alert`).
//! It saves what it sends in `usage-alerts.json`, under a lock, then starts a
//! detached `cockpit-helper notify` that runs the notify hook. So the bar
//! never waits on the hook, and two helpers never send the same event.
//!
//! The two caches have different clocks on purpose. Log scans are local and only
//! cost disk, so they refresh every 30s. The live rate-limit lookup is a network
//! request against an endpoint that *rate limits* us, so it refreshes far more
//! slowly and backs off hard when it fails: a bar that ticks every 3s must not
//! turn into a hundred requests an hour.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sysinfo::System;

use zellij_cockpit::alert::{self, Pending, Provider};
use zellij_cockpit::system::{CpuUsage, MemUsage};
use zellij_cockpit::types::{Board, Metrics, ProviderUsage};
use zellij_cockpit::{claude, codex, config, pr, process, status, tree};

/// How long a local log scan stays fresh.
const LOGS_TTL: i64 = 30;
/// How long a successful live rate-limit read stays fresh.
///
/// Deliberately slow. The endpoint rate limits hard: a mere handful of requests
/// in a few minutes trips it, and it then stays tripped for a long time. Being
/// locked out is worse than being slightly stale, because a lockout costs the
/// percentage entirely and drops the bar back to the estimate.
///
/// There is also little to gain from polling fast. Quota moves slowly, and the
/// countdown to the reset stays exact between fetches because we cache the
/// absolute reset time rather than a duration. So a quota at most ten minutes old
/// costs nothing real, and ten minutes is only six requests an hour however fast
/// the bar ticks.
const LIVE_TTL: i64 = 600;
/// After a failed live read (offline, expired token), wait at least this long
/// before retrying, doubling per consecutive failure up to [`LIVE_BACKOFF_MAX`].
const LIVE_BACKOFF_BASE: i64 = 300;
const LIVE_BACKOFF_MAX: i64 = 3600;
/// A 429 is the server explicitly telling us to stop asking, so it gets a floor
/// far above the ordinary backoff. Retrying into a rate limit is how you stay
/// rate limited.
const LIVE_BACKOFF_RATE_LIMITED: i64 = 1800;
/// Never show a live window older than this: better an honest estimate than a
/// stale quota presented as current.
const LIVE_STALE: i64 = 1800;
/// A helper that runs this long ends itself. One blocked in the kernel on a
/// slow disk cannot: the bar's own check, one run at a time, covers that.
const MAX_RUN: Duration = Duration::from_secs(20);
/// A helper that scans the logs gets longer. Each scan, about every
/// [`LOGS_TTL`] seconds, reads the last 24 hours of logs, and only a
/// finished scan is saved: cut at [`MAX_RUN`], a slow scan would start over
/// at every run and never end. Only the lock holder scans,
/// so this is one helper per set of flags, not one per bar. A helper that
/// cannot take a lock at all also scans: the bar's one run at a time still
/// caps those.
const MAX_SCAN: Duration = Duration::from_secs(300);
/// How long this helper may run, in seconds. A log scan raises it.
static RUN_LIMIT_S: AtomicU64 = AtomicU64::new(MAX_RUN.as_secs());
/// The lock holder prints a metrics file this young, in ms, and does no
/// work: bars that tick at other moments do not all read again.
const FRESH_MS: i64 = 2_000;
/// A helper without the lock prints nothing from a metrics file older than
/// this, in ms. When the lock holder hangs, the bars then show
/// `metrics stuck`, not old numbers that look current.
const STALE_MS: i64 = 30_000;

/// What we cache between ticks. System metrics are absent because they're cheap
/// enough to compute fresh every time.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct CachedUsage {
    claude: ProviderUsage,
    codex: ProviderUsage,
    /// When the log scans above were taken.
    logs_at: i64,

    /// Last good live window: quota used, and when it resets (absolute).
    live_used_frac: Option<f64>,
    live_resets_at: Option<i64>,
    /// When that live window was fetched.
    live_at: i64,
    /// Earliest time we may call the endpoint again.
    live_retry_at: i64,
    /// Consecutive failed live reads, which lengthen the backoff.
    live_failures: u32,
}

impl CachedUsage {
    /// A cache stamped after `now` means the clock moved backwards (suspend, NTP
    /// correction). Its timestamps are meaningless, so it must be thrown away
    /// rather than treated as fresh until the clock catches up.
    fn is_from_the_future(&self, now: i64) -> bool {
        self.logs_at > now || self.live_at > now
    }

    /// An open window with no length was cached by an older helper, before
    /// windows had one. Scan the logs again rather than show it as 5 hours.
    fn lacks_window_length(&self) -> bool {
        [&self.claude, &self.codex]
            .iter()
            .any(|u| u.block_active && u.block_window_min <= 0.0)
    }
}

/// Back off further with each consecutive failure, so an offline laptop settles
/// into hourly retries instead of grinding away - and start far out on a 429,
/// which is the server telling us in as many words to stop.
fn backoff_secs(failures: u32, err: claude::live::FetchError) -> i64 {
    let backoff = LIVE_BACKOFF_BASE
        .saturating_mul(1i64 << failures.min(8))
        .min(LIVE_BACKOFF_MAX);
    match err {
        claude::live::FetchError::RateLimited => backoff.max(LIVE_BACKOFF_RATE_LIMITED),
        claude::live::FetchError::Unavailable => backoff,
    }
}

fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "doctor") {
        std::process::exit(run_doctor());
    }
    if args.first().map(String::as_str) == Some("notify") {
        send_alert(args.get(1).map(String::as_str).unwrap_or(""));
        return;
    }
    // Opt out of the one thing here that touches the network or credentials.
    let live = !args.iter().any(|a| a == "--no-live");
    // `--alerts=80,95`: the plugin passes the `usage_alerts` setting this
    // way. Without it, or empty, no alert: a hand run never sends one.
    let levels = args
        .iter()
        .find_map(|a| a.strip_prefix("--alerts="))
        .map(config::parse_alert_levels)
        .unwrap_or_default();

    start_run_limit();

    let flags = Flags { live, levels };
    let line = metrics_line(pr::cache_dir().as_deref(), &flags, now_ms, || {
        collect(flags.live, &flags.levels)
    });
    if let Some(line) = line {
        println!("{line}");
    }
}

/// End this helper once it ran longer than [`RUN_LIMIT_S`].
fn start_run_limit() {
    let started = std::time::Instant::now();
    std::thread::spawn(move || {
        loop {
            let limit = Duration::from_secs(RUN_LIMIT_S.load(Ordering::Relaxed));
            match limit.checked_sub(started.elapsed()) {
                Some(left) if !left.is_zero() => std::thread::sleep(left),
                _ => std::process::exit(1),
            }
        }
    });
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The settings a helper runs with. Two helpers with other settings can
/// read other numbers, so each set has its own lock and metrics file.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Flags {
    live: bool,
    levels: Vec<u32>,
}

impl Flags {
    /// The flags as a file name part: `live-80-95`, `offline`.
    fn name(&self) -> String {
        let mut name = if self.live { "live" } else { "offline" }.to_string();
        for level in &self.levels {
            name.push_str(&format!("-{level}"));
        }
        name
    }
}

/// What the metrics file holds: the metrics, and when they were saved.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Saved {
    /// When the metrics were saved, in ms since the epoch.
    at_ms: i64,
    /// `usage.json` when the metrics were saved, to see that it changed.
    usage: Option<Stamp>,
    metrics: Metrics,
}

impl Saved {
    /// Saved at most `max_ms` ago. A time ahead of now means the clock
    /// moved back: then the age is unknown, and the file is not used.
    fn younger_than(&self, now_ms: i64, max_ms: i64) -> bool {
        (0..max_ms).contains(&(now_ms - self.at_ms))
    }
}

/// When a file last changed, and its size.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified_ns: u64,
    len: u64,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(Stamp {
        modified_ns: u64::try_from(modified.as_nanos()).ok()?,
        len: meta.len(),
    })
}

/// The metrics line for the bar. One helper at a time does the work, for
/// every bar with the same flags: it holds `helper-<flags>.lock` and saves
/// the result in `metrics-<flags>.json`.
///
/// - The lock holder prints a metrics file younger than [`FRESH_MS`] and
///   does no work, when `usage.json` did not change since. Otherwise it
///   does the work and saves it.
/// - A helper that finds the lock taken never does the work. It prints the
///   metrics file when it is younger than [`STALE_MS`]. Older, or none: it
///   prints nothing.
/// - Without a cache folder or a lock, it does the work, and saves nothing.
fn metrics_line(
    dir: Option<&Path>,
    flags: &Flags,
    now_ms: impl Fn() -> i64,
    collect: impl FnOnce() -> Metrics,
) -> Option<String> {
    let line = |metrics: &Metrics| serde_json::to_string(metrics).ok();
    let Some(dir) = dir.filter(|d| pr::create_private_dir(d).is_ok()) else {
        return line(&collect());
    };
    let path = dir.join(format!("metrics-{}.json", flags.name()));
    let usage = dir.join("usage.json");
    let held = pr::Lock::try_acquire(&dir.join(format!("helper-{}.lock", flags.name())));
    let saved = || -> Option<Saved> { serde_json::from_str(&fs::read_to_string(&path).ok()?).ok() };
    match held {
        Ok(Some(_held)) => {
            if let Some(saved) =
                saved().filter(|s| s.usage == stamp(&usage) && s.younger_than(now_ms(), FRESH_MS))
            {
                return line(&saved.metrics);
            }
            let metrics = collect();
            let saved = Saved {
                at_ms: now_ms(),
                // After the work: it can save `usage.json` itself.
                usage: stamp(&usage),
                metrics,
            };
            write_atomically(&path, &saved);
            line(&saved.metrics)
        }
        // Another helper does the work right now.
        Ok(None) => saved()
            .filter(|s| s.younger_than(now_ms(), STALE_MS))
            .and_then(|s| line(&s.metrics)),
        Err(_) => line(&collect()),
    }
}

/// Read CPU, memory and usage, and send the usage alerts that are due.
fn collect(live: bool, levels: &[u32]) -> Metrics {
    // Usage first: a log scan can take long, and the CPU and memory numbers
    // must be from the end of the run, when the metrics are saved.
    let usage = cached_usage(live);
    check_alerts(&usage, levels, live);

    let mut sys = System::new();

    let mut cpu = CpuUsage::default();
    cpu.sample(&mut sys);
    std::thread::sleep(Duration::from_millis(300));
    cpu.read(&mut sys);

    let mut mem = MemUsage::default();
    mem.update(&mut sys);

    Metrics {
        cpu: cpu.total,
        mem_used: mem.used,
        mem_total: mem.total,
        swap_used: mem.swap_used,
        swap_total: mem.swap_total,
        mem_pressure: mem.pressure,
        claude: usage.claude,
        codex: usage.codex,
        board: board_now(),
    }
}

/// The bar's count from the status file, when it is fresh. A file that
/// cannot be read shows no count: the tree's footer says why.
fn board_now() -> Option<Board> {
    let path = status::file()?;
    let now = u64::try_from(now_epoch()).unwrap_or(0);
    let status = status::load(&path, now).ok()??;
    status.bar_now(now)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckStatus {
    Ok,
    Warn,
    Fail,
}

impl CheckStatus {
    fn label(self) -> &'static str {
        match self {
            CheckStatus::Ok => "OK",
            CheckStatus::Warn => "WARN",
            CheckStatus::Fail => "FAIL",
        }
    }
}

struct DoctorCheck {
    status: CheckStatus,
    name: &'static str,
    message: String,
}

impl DoctorCheck {
    fn ok(name: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: CheckStatus::Ok,
            name,
            message: message.into(),
        }
    }

    fn warn(name: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: CheckStatus::Warn,
            name,
            message: message.into(),
        }
    }

    fn fail(name: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: CheckStatus::Fail,
            name,
            message: message.into(),
        }
    }
}

fn run_doctor() -> i32 {
    let checks = doctor_checks();
    println!("zellij-cockpit doctor");
    for check in &checks {
        println!(
            "{:<4} {:<18} {}",
            check.status.label(),
            check.name,
            check.message
        );
    }

    if checks.iter().any(|c| c.status == CheckStatus::Fail) {
        1
    } else {
        0
    }
}

fn doctor_checks() -> Vec<DoctorCheck> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut checks = vec![
        check_current_helper(),
        check_cache_writable(&cache_path()),
        check_command_on_path("zellij"),
        check_memory(),
        check_claude_live(),
    ];

    match &home {
        Some(home) => {
            checks.push(check_optional_dir(
                "claude logs",
                &home.join(".claude").join("projects"),
            ));
            checks.push(check_optional_dir(
                "codex logs",
                &home.join(".codex").join("sessions"),
            ));
            checks.push(check_optional_file(
                "claude settings",
                &home.join(".claude").join("settings.json"),
            ));
            let plugin_dir = home.join(".config").join("zellij").join("plugins");
            checks.push(check_optional_file(
                "plugin wasm",
                &plugin_dir.join("zellij-cockpit.wasm"),
            ));
            checks.push(check_optional_file(
                "installed helper",
                &plugin_dir.join("cockpit-helper"),
            ));
        }
        None => checks.push(DoctorCheck::warn(
            "home",
            "HOME is not set; install path and agent log checks were skipped",
        )),
    }

    checks
}

fn check_current_helper() -> DoctorCheck {
    match std::env::current_exe() {
        Ok(path) if path.exists() => {
            DoctorCheck::ok("helper", format!("running {}", path.display()))
        }
        Ok(path) => DoctorCheck::fail("helper", format!("{} does not exist", path.display())),
        Err(err) => DoctorCheck::fail("helper", format!("could not resolve current exe: {err}")),
    }
}

/// Say whether the Claude window is the real quota or a local estimate. This is
/// the check to read when the bar's percentage disagrees with `/usage`.
fn check_claude_live() -> DoctorCheck {
    use zellij_cockpit::claude::live::{self, FetchError};

    match live::fetch_session() {
        Ok(w) => DoctorCheck::ok(
            "claude quota",
            format!(
                "live: 5h window {:.0}% used, resets in {:.0}m",
                w.used_frac * 100.0,
                w.remaining_min(now_epoch())
            ),
        ),
        Err(FetchError::RateLimited) => DoctorCheck::warn(
            "claude quota",
            "rate limited by the usage endpoint right now; the bar backs off and shows the \
             time-elapsed estimate (no percentage) until it clears",
        ),
        Err(FetchError::Unavailable) => DoctorCheck::warn(
            "claude quota",
            "no live quota (not logged in, offline, or token expired); \
             the window falls back to a time-elapsed estimate and shows no percentage",
        ),
    }
}

/// Report what the bar will actually display for memory, and which signal colors
/// it. Memory is the one metric whose meaning is platform-dependent, so this is
/// the check to read when the MEM or SWAP segment looks wrong.
fn check_memory() -> DoctorCheck {
    let mut sys = System::new();
    let mut mem = MemUsage::default();
    mem.update(&mut sys);

    if mem.total == 0 {
        return DoctorCheck::fail("memory", "total memory reported as 0");
    }

    let gb = |bytes: u64| bytes as f64 / 1e9;
    let used_pct = mem.used as f64 / mem.total as f64 * 100.0;

    let swap = if mem.swap_total == 0 {
        "no swap configured (SWAP segment hidden)".to_string()
    } else {
        format!(
            "swap {:.1}/{:.1}G used",
            gb(mem.swap_used),
            gb(mem.swap_total)
        )
    };

    // Where pressure exists it colors MEM; elsewhere used/total does, which is
    // the right signal on Linux because `used` there already excludes the
    // reclaimable page cache.
    let coloring = match mem.pressure {
        Some(p) => format!("pressure {p:.0}% (colors MEM)"),
        None => "no pressure signal on this platform; MEM colored by used/total".to_string(),
    };

    DoctorCheck::ok(
        "memory",
        format!(
            "{:.1}/{:.1}G used ({used_pct:.0}%), {swap}, {coloring}",
            gb(mem.used),
            gb(mem.total)
        ),
    )
}

fn check_cache_writable(path: &Path) -> DoctorCheck {
    let Some(dir) = path.parent() else {
        return DoctorCheck::fail("cache", "cache path has no parent directory");
    };
    if let Err(err) = fs::create_dir_all(dir) {
        return DoctorCheck::fail(
            "cache",
            format!("could not create {}: {err}", dir.display()),
        );
    }

    let probe = dir.join(".doctor-write-test");
    match fs::write(&probe, b"ok") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            DoctorCheck::ok("cache", format!("{} is writable", dir.display()))
        }
        Err(err) => DoctorCheck::fail("cache", format!("{} is not writable: {err}", dir.display())),
    }
}

fn check_command_on_path(command: &str) -> DoctorCheck {
    if command_on_path(command) {
        DoctorCheck::ok("zellij", format!("{command} found on PATH"))
    } else {
        DoctorCheck::warn(
            "zellij",
            format!("{command} was not found on PATH; hooks may not be able to pipe attention"),
        )
    }
}

fn command_on_path(command: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| {
        command_candidates(command)
            .iter()
            .any(|c| dir.join(c).is_file())
    })
}

fn command_candidates(command: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        let pathext =
            std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
        let mut candidates = vec![command.to_string()];
        candidates.extend(
            pathext
                .split(';')
                .filter(|ext| !ext.is_empty())
                .map(|ext| format!("{command}{ext}")),
        );
        candidates
    }
    #[cfg(not(windows))]
    {
        vec![command.to_string()]
    }
}

fn check_optional_dir(name: &'static str, path: &Path) -> DoctorCheck {
    if path.is_dir() {
        DoctorCheck::ok(name, format!("{} exists", path.display()))
    } else {
        DoctorCheck::warn(name, format!("{} was not found", path.display()))
    }
}

fn check_optional_file(name: &'static str, path: &Path) -> DoctorCheck {
    if path.is_file() {
        DoctorCheck::ok(name, format!("{} exists", path.display()))
    } else {
        DoctorCheck::warn(name, format!("{} was not found", path.display()))
    }
}

fn cache_path() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("zellij-cockpit").join("usage.json")
}

/// Write the cache via a temp file and a rename, so a reader never sees a
/// half-written one.
///
/// Helpers overlap in practice: every zellij session running the bar spawns one
/// every few seconds, all against this one file. A torn read parses as garbage,
/// which we would treat as "no cache" and answer by refetching - turning a
/// harmless race into extra requests against a rate-limited endpoint. `rename` is
/// atomic within a filesystem, so a reader sees either the old file or the new
/// one. The temp name carries the pid so two writers cannot collide.
fn write_cache_atomically(path: &Path, cache: &CachedUsage) {
    write_atomically(path, cache);
}

/// Write `value` as JSON through a temp file and a rename. True on success.
fn write_atomically(path: &Path, value: &impl Serialize) -> bool {
    let Some(dir) = path.parent() else {
        return false;
    };
    let _ = fs::create_dir_all(dir);

    let Ok(serialized) = serde_json::to_string(value) else {
        return false;
    };
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = dir.join(format!("{name}.{}.tmp", std::process::id()));
    if fs::write(&tmp, serialized).is_ok() && fs::rename(&tmp, path).is_ok() {
        return true;
    }
    let _ = fs::remove_file(&tmp);
    false
}

/// Provider usage for this tick: refresh whichever half of the cache is stale,
/// then overlay the real rate-limit window on Claude's estimate.
fn cached_usage(live: bool) -> CachedUsage {
    let path = cache_path();

    let mut cache = fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<CachedUsage>(&s).ok())
        .unwrap_or_default();
    // After the read: a helper that saved while this one waited on the file
    // is then never ahead of `now`, and a clock that moved back still shows.
    let now = now_epoch();

    let mut dirty = false;

    if cache.is_from_the_future(now) {
        cache = CachedUsage::default();
        dirty = true;
    }

    if now - cache.logs_at >= LOGS_TTL || cache.lacks_window_length() {
        RUN_LIMIT_S.fetch_max(MAX_SCAN.as_secs(), Ordering::Relaxed);
        cache.claude = claude::current_usage();
        cache.codex = codex::current_usage();
        // The time after the scan: a scan that took longer than LOGS_TTL
        // would otherwise be saved stale, and the next helper would scan
        // again at once.
        cache.logs_at = now_epoch();
        dirty = true;
    }
    // The live window and the overlay go by the time after the scan too.
    let now = now_epoch();

    if live {
        // Refetch once the cached window goes stale, once it has actually reset,
        // or if we have never had one - but never before the backoff expires.
        let reset_passed = cache.live_resets_at.is_some_and(|r| now >= r);
        let expired = now - cache.live_at >= LIVE_TTL;
        if (expired || reset_passed) && now >= cache.live_retry_at {
            match claude::live::fetch_session() {
                Ok(window) => {
                    cache.live_used_frac = Some(window.used_frac);
                    cache.live_resets_at = Some(window.resets_at);
                    cache.live_at = now;
                    cache.live_retry_at = 0;
                    cache.live_failures = 0;
                }
                Err(err) => {
                    cache.live_retry_at = now + backoff_secs(cache.live_failures, err);
                    cache.live_failures = cache.live_failures.saturating_add(1);
                }
            }
            dirty = true;
        }
    }

    // Persist *before* overlaying. The cache holds what the logs said; the live
    // window is layered on top only for this tick's output. Baking the overlay
    // into the cache would leave the real quota frozen in it, and we would go on
    // presenting a stale number as current long after the live read went bad.
    if dirty {
        write_cache_atomically(&path, &cache);
    }

    // Only overlay a window we still believe: fresh enough, and not already reset.
    // Otherwise Claude keeps the log-based estimate, which the bar renders without
    // a percentage precisely because it is not quota.
    if live
        && let (Some(used_frac), Some(resets_at)) = (cache.live_used_frac, cache.live_resets_at)
        && now - cache.live_at < LIVE_STALE
        && now < resets_at
    {
        let window = claude::live::Window {
            used_frac,
            resets_at,
        };
        claude::apply_live_window(&mut cache.claude, window, now);
    }

    cache
}

/// Take this tick's quota into the alert state, and start a sender for each
/// event that is due. The state is read, changed and saved under a lock, and
/// saved before anything is sent: an event is never sent twice, even by two
/// helpers at once. A busy lock means another helper is on it: skip.
fn check_alerts(usage: &CachedUsage, levels: &[u32], live: bool) {
    if levels.is_empty() {
        return;
    }
    let Some(dir) = pr::cache_dir() else { return };
    if pr::create_private_dir(&dir).is_err() {
        return;
    }
    let marker = dir.join("usage-alerts.lock-error");
    let lock = match pr::Lock::try_acquire(&dir.join("usage-alerts.lock")) {
        Ok(Some(lock)) => lock,
        // Another helper holds it: it does this tick's work.
        Ok(None) => return,
        Err(e) => {
            if first_lock_error(&marker) {
                alert_log(&format!(
                    "cannot take usage-alerts.lock, no alert until it works: {e}"
                ));
            }
            return;
        }
    };
    if marker.exists() {
        let _ = fs::remove_file(&marker);
    }
    let path = dir.join("usage-alerts.json");
    let before: alert::State = fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let mut state = before.clone();
    let now = now_epoch();
    let mut pending = Vec::new();
    for provider in Provider::ALL {
        let reading = match provider {
            Provider::Claude => claude_reading(usage, live, now),
            Provider::Codex => alert::Reading::from_usage(&usage.codex, usage.logs_at, now),
        };
        for due in alert::step(state.track_mut(provider), reading, levels, now) {
            pending.push(Pending { provider, due });
        }
    }
    if state != before && !write_atomically(&path, &state) {
        alert_log("cannot save usage-alerts.json, sending nothing");
        return;
    }
    drop(lock);
    for p in pending {
        start_sender(&p);
    }
}

/// The Claude quota for the alerts: the live window, under the same test as
/// the bar's overlay. Read from the cache fields, not from the overlay,
/// because the overlay leaves out a window at 0%. Right after a reset, 0% is
/// what ends the old window.
fn claude_reading(usage: &CachedUsage, live: bool, now: i64) -> Option<alert::Reading> {
    let (Some(used_frac), Some(resets_at)) = (usage.live_used_frac, usage.live_resets_at) else {
        return None;
    };
    (live && now - usage.live_at < LIVE_STALE && now < resets_at).then_some(alert::Reading {
        used_frac,
        resets_at,
        // The live window is Claude's 5-hour one.
        window_min: 300,
        at: usage.live_at,
    })
}

/// Start `cockpit-helper notify <json>` on its own: its own process group,
/// no stdin, stdout or stderr. The bar waits for this helper to exit and
/// reads its output, so the sender must hold none of it.
fn start_sender(pending: &Pending) {
    let Ok(json) = serde_json::to_string(pending) else {
        return;
    };
    let Ok(me) = std::env::current_exe() else {
        return;
    };
    let mut command = std::process::Command::new(me);
    command
        .arg("notify")
        .arg(json)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    if let Err(e) = command.spawn() {
        alert_log(&format!("cannot start the sender: {e}"));
    }
}

/// `cockpit-helper notify <json>`: build the event of a `Pending` and run the
/// notify hook with it. For a reset, list the panes the limit stopped first.
fn send_alert(json: &str) {
    let Ok(pending) = serde_json::from_str::<Pending>(json) else {
        alert_log(&format!("notify: not an alert: {json}"));
        return;
    };
    let (panes, complete) = match pending.due {
        alert::Due::Reset { .. } => stopped_panes(pending.provider),
        alert::Due::Level { .. } => (Vec::new(), true),
    };
    let clock = |t: i64| {
        chrono::DateTime::from_timestamp(t, 0)
            .map(|t| t.with_timezone(&chrono::Local))
            .map(|t| {
                if t.date_naive() == chrono::Local::now().date_naive() {
                    t.format("%H:%M").to_string()
                } else {
                    t.format("%b %-d %H:%M").to_string()
                }
            })
            .unwrap_or_default()
    };
    let Some(notice) = alert::notice(&pending, panes, complete, clock) else {
        alert_log(&format!(
            "{} limit reset, no pane stopped by it: nothing sent",
            pending.provider.name()
        ));
        return;
    };
    let Ok(text) = serde_json::to_string(&notice) else {
        return;
    };
    alert_log(&format!("{}: {}", notice.event, notice.message));
    match pr::ready_notify_hook() {
        Ok(Some(hook)) => {
            if let Err(e) = pr::run_notify_hook(&hook, text) {
                alert_log(&format!("notify hook failed for {}: {e}", notice.event));
            }
        }
        Ok(None) => {}
        Err(e) => alert_log(&e),
    }
}

/// The agent panes of `provider`, in every zellij session, that show the
/// line the limit printed. A pane that works again went on by itself: it is
/// left out. Only the visible screen is read, not the scrollback.
/// The bool is false when a session or a pane could not be read: the list
/// may then miss some.
fn stopped_panes(provider: Provider) -> (Vec<alert::StoppedPane>, bool) {
    const TIMEOUT: Duration = Duration::from_secs(5);
    let sessions = match process::run("zellij", &["list-sessions", "--no-formatting"], TIMEOUT) {
        Ok(list) => alert::running_sessions(&list),
        // zellij fails when no session exists at all: then no pane is missed.
        Err(e) if e.contains("No active zellij sessions") => return (Vec::new(), true),
        Err(e) => {
            alert_log(&format!("cannot list the zellij sessions: {e}"));
            return (Vec::new(), false);
        }
    };
    let mut complete = true;
    let now_ms = (now_epoch() as u64).saturating_mul(1000);
    // With the PR tags, a tagged pane's title comes without its tag.
    let tags = pr_tags();
    let mut stopped = Vec::new();
    for session in &sessions {
        let session = session.as_str();
        let Some(list) = process::run(
            "zellij",
            &[
                "--session",
                session,
                "action",
                "list-panes",
                "--json",
                "--all",
            ],
            TIMEOUT,
        )
        .ok()
        .and_then(|out| serde_json::from_str(&out).ok()) else {
            alert_log(&format!("cannot read the panes of session {session}"));
            complete = false;
            continue;
        };
        for pane in tree::panes(session, &list, &tags, now_ms) {
            if pane.app != provider.name() || pane.status == tree::Status::Working {
                continue;
            }
            let id = format!("terminal_{}", pane.id);
            let Ok(screen) = process::run(
                "zellij",
                &[
                    "--session",
                    session,
                    "action",
                    "dump-screen",
                    "--pane-id",
                    &id,
                ],
                TIMEOUT,
            ) else {
                alert_log(&format!(
                    "cannot read pane {} of session {session}",
                    pane.id
                ));
                complete = false;
                continue;
            };
            if alert::shows_limit(provider, &screen) {
                let some = |s: String| (!s.is_empty()).then_some(s);
                stopped.push(alert::StoppedPane {
                    session: pane.session,
                    tab: some(pane.tab),
                    pane_id: pane.id,
                    pane_title: some(pane.title),
                    folder: some(pane.cwd),
                });
            }
        }
    }
    (stopped, complete)
}

/// Every PR tag of `cockpit-pr`, as `cockpit-tree` reads them.
fn pr_tags() -> Vec<pr::PaneTag> {
    let Some(Ok(entries)) = pr::cache_dir().map(|d| fs::read_dir(d.join("prs"))) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .filter_map(|p| pr::load(&p))
        .collect()
}

/// True the first time a lock error happens: then it is worth a line in
/// the log. `marker` remembers it was logged, so a lock that keeps failing
/// does not add a line every few seconds. A good lock removes the marker.
fn first_lock_error(marker: &Path) -> bool {
    if marker.exists() {
        return false;
    }
    let _ = fs::write(marker, b"");
    true
}

/// One line in `~/.cache/zellij-cockpit/alerts.log`.
fn alert_log(msg: &str) {
    use std::io::Write;
    let Some(dir) = pr::cache_dir() else { return };
    if pr::create_private_dir(&dir).is_err() {
        return;
    }
    if let Ok(mut f) = pr::private_file(fs::OpenOptions::new().create(true).append(true))
        .open(dir.join("alerts.log"))
    {
        let _ = writeln!(
            f,
            "{} [{}] {msg}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
            std::process::id()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!("zellij-cockpit-{name}-{}", std::process::id()));
        path
    }

    #[test]
    fn a_cache_from_an_older_helper_is_scanned_again() {
        // An older helper wrote no window length.
        let old: CachedUsage = serde_json::from_str(
            r#"{"codex": {"present": true, "block_active": true, "block_remaining_min": 40000.0}}"#,
        )
        .unwrap();
        assert!(old.lacks_window_length());
        // A closed window needs no length, and a new cache has one.
        assert!(!CachedUsage::default().lacks_window_length());
        let mut new = old;
        new.codex.block_window_min = 43_200.0;
        assert!(!new.lacks_window_length());
    }

    const NOW: i64 = 1_800_000_000_000;

    fn bar_flags() -> Flags {
        Flags {
            live: true,
            levels: vec![80, 95],
        }
    }

    /// One helper run at `now`, whose work would read `cpu`. The CPU it
    /// printed, if any, and whether it did the work.
    fn run(dir: Option<&Path>, flags: &Flags, now: i64, cpu: f32) -> (Option<f32>, bool) {
        let mut worked = false;
        let line = metrics_line(
            dir,
            flags,
            || now,
            || {
                worked = true;
                Metrics {
                    cpu,
                    ..Default::default()
                }
            },
        );
        let printed = line.map(|l| serde_json::from_str::<Metrics>(&l).unwrap().cpu);
        (printed, worked)
    }

    fn fresh_dir(name: &str) -> PathBuf {
        let dir = temp_path(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn offline() -> Flags {
        Flags {
            live: false,
            levels: Vec::new(),
        }
    }

    fn metrics_file(dir: &Path, flags: &Flags) -> PathBuf {
        dir.join(format!("metrics-{}.json", flags.name()))
    }

    fn hold_lock(dir: &Path, flags: &Flags) -> pr::Lock {
        pr::Lock::try_acquire(&dir.join(format!("helper-{}.lock", flags.name())))
            .unwrap()
            .expect("the lock is free")
    }

    #[test]
    fn each_set_of_flags_has_its_own_files() {
        assert_eq!(bar_flags().name(), "live-80-95");
        assert_eq!(offline().name(), "offline");
        let dir = fresh_dir("helper-names");
        run(Some(&dir), &bar_flags(), NOW, 42.0);
        assert!(dir.join("helper-live-80-95.lock").exists());
        assert!(dir.join("metrics-live-80-95.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_helper_without_the_lock_prints_the_last_metrics_and_reads_no_logs() {
        let dir = fresh_dir("helper-lock-busy");
        let flags = bar_flags();
        assert_eq!(run(Some(&dir), &flags, NOW, 42.0), (Some(42.0), true));
        let held = hold_lock(&dir, &flags);

        // 10 s later, another helper works: print the saved numbers.
        assert_eq!(
            run(Some(&dir), &flags, NOW + 10_000, 7.0),
            (Some(42.0), false)
        );

        // No file: nothing to print, and still no work.
        fs::remove_file(metrics_file(&dir, &flags)).unwrap();
        assert_eq!(run(Some(&dir), &flags, NOW + 10_000, 7.0), (None, false));
        drop(held);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_helper_without_the_lock_prints_nothing_from_an_old_file() {
        let dir = fresh_dir("helper-lock-old");
        let flags = bar_flags();
        run(Some(&dir), &flags, NOW, 42.0);
        let _held = hold_lock(&dir, &flags);
        // The lock holder hangs: after 30 s, its numbers are not current.
        assert_eq!(run(Some(&dir), &flags, NOW + STALE_MS, 7.0), (None, false));
        // A clock that moved back gives no age: not used either.
        assert_eq!(run(Some(&dir), &flags, NOW - 1_000, 7.0), (None, false));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn other_flags_take_their_own_lock() {
        let dir = fresh_dir("helper-lock-flags");
        let flags = bar_flags();
        run(Some(&dir), &flags, NOW, 42.0);
        let _held = hold_lock(&dir, &flags);
        // The bar flags' lock is taken: other flags take theirs, and work.
        assert_eq!(run(Some(&dir), &offline(), NOW + 1, 7.0), (Some(7.0), true));
        let no_alerts = Flags {
            live: true,
            levels: Vec::new(),
        };
        assert_eq!(run(Some(&dir), &no_alerts, NOW + 1, 8.0), (Some(8.0), true));
        // The bar flags' helper still prints its own file, and does no work.
        assert_eq!(run(Some(&dir), &flags, NOW + 1, 9.0), (Some(42.0), false));
        // With the offline lock taken too, an offline helper prints its own.
        let _offline = hold_lock(&dir, &offline());
        assert_eq!(
            run(Some(&dir), &offline(), NOW + 2, 9.0),
            (Some(7.0), false)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_helper_with_the_lock_does_the_work_and_saves_it() {
        let dir = fresh_dir("helper-lock-free");
        let flags = bar_flags();
        assert_eq!(run(Some(&dir), &flags, NOW, 7.0), (Some(7.0), true));
        let saved: Saved =
            serde_json::from_str(&fs::read_to_string(metrics_file(&dir, &flags)).unwrap()).unwrap();
        assert_eq!((saved.at_ms, saved.metrics.cpu), (NOW, 7.0));
        // The lock is free again, and the file is 2 s old: work again.
        assert_eq!(
            run(Some(&dir), &flags, NOW + FRESH_MS, 9.0),
            (Some(9.0), true)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_helper_with_the_lock_prints_a_fresh_file_and_does_no_work() {
        let dir = fresh_dir("helper-lock-fresh");
        let flags = bar_flags();
        fs::write(dir.join("usage.json"), "{}").unwrap();
        run(Some(&dir), &flags, NOW, 42.0);
        // Another bar a second later: the numbers are fresh.
        assert_eq!(
            run(Some(&dir), &flags, NOW + 1_000, 7.0),
            (Some(42.0), false)
        );
        // Other flags have no fresh file of their own: work.
        assert_eq!(
            run(Some(&dir), &offline(), NOW + 1_000, 7.0),
            (Some(7.0), true)
        );
        // usage.json changed, as when new usage came in: work.
        fs::write(dir.join("usage.json"), r#"{"logs_at": 1}"#).unwrap();
        assert_eq!(run(Some(&dir), &flags, NOW + 1_000, 7.0), (Some(7.0), true));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_helper_without_a_cache_folder_does_the_work() {
        assert_eq!(run(None, &bar_flags(), NOW, 7.0), (Some(7.0), true));
    }

    #[test]
    fn a_lock_error_is_logged_once_until_the_lock_works() {
        let dir = temp_path("lock-error");
        fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("usage-alerts.lock-error");
        let _ = fs::remove_file(&marker);
        assert!(first_lock_error(&marker));
        assert!(!first_lock_error(&marker));
        // The lock worked again: the next error is news.
        fs::remove_file(&marker).unwrap();
        assert!(first_lock_error(&marker));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn writable_cache_check_passes_for_temp_dir() {
        let path = temp_path("cache").join("usage.json");
        let check = check_cache_writable(&path);
        assert_eq!(check.status, CheckStatus::Ok);
    }

    #[test]
    fn optional_file_warns_when_missing() {
        let check = check_optional_file("missing", &temp_path("missing-file"));
        assert_eq!(check.status, CheckStatus::Warn);
    }

    #[test]
    fn command_candidates_include_plain_command() {
        assert!(command_candidates("zellij").iter().any(|c| c == "zellij"));
    }

    #[test]
    fn cache_write_is_atomic_and_leaves_no_temp_file() {
        let dir = temp_path("atomic");
        let path = dir.join("usage.json");
        let cache = CachedUsage {
            live_used_frac: Some(0.42),
            ..Default::default()
        };
        write_cache_atomically(&path, &cache);

        let read: CachedUsage =
            serde_json::from_str(&fs::read_to_string(&path).expect("cache written")).unwrap();
        assert_eq!(read.live_used_frac, Some(0.42));

        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temp file was left behind");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn backoff_doubles_per_failure_and_is_capped() {
        use claude::live::FetchError::Unavailable;
        assert_eq!(backoff_secs(0, Unavailable), LIVE_BACKOFF_BASE);
        assert_eq!(backoff_secs(1, Unavailable), LIVE_BACKOFF_BASE * 2);
        assert_eq!(backoff_secs(2, Unavailable), LIVE_BACKOFF_BASE * 4);
        // Never grows without bound, and never overflows however long we fail.
        assert_eq!(backoff_secs(4, Unavailable), LIVE_BACKOFF_MAX);
        assert_eq!(backoff_secs(u32::MAX, Unavailable), LIVE_BACKOFF_MAX);
    }

    #[test]
    fn a_rate_limit_waits_far_longer_than_an_ordinary_failure() {
        use claude::live::FetchError::{RateLimited, Unavailable};
        // Even the very first 429 must not be retried on the ordinary schedule.
        assert!(backoff_secs(0, RateLimited) > backoff_secs(0, Unavailable));
        assert_eq!(backoff_secs(0, RateLimited), LIVE_BACKOFF_RATE_LIMITED);
        // And repeated 429s still escalate rather than pinning to the floor.
        assert_eq!(backoff_secs(u32::MAX, RateLimited), LIVE_BACKOFF_MAX);
    }

    #[test]
    fn a_cache_stamped_in_the_future_is_not_trusted() {
        // A backwards clock jump (suspend, NTP correction) would otherwise pin the
        // cache as "fresh" arbitrarily far into the future and freeze the bar.
        let now = 1_000_000;
        assert!(!CachedUsage::default().is_from_the_future(now));
        assert!(
            CachedUsage {
                logs_at: now + 10_000,
                ..Default::default()
            }
            .is_from_the_future(now)
        );
        assert!(
            CachedUsage {
                live_at: now + 10_000,
                ..Default::default()
            }
            .is_from_the_future(now)
        );
    }
}
