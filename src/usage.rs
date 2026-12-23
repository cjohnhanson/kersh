//! Plan usage of the Claude Code sign-in, read the way Claude Code
//! documents it.
//!
//! `/usage` sent as a prompt to `claude -p --input-format stream-json
//! --output-format stream-json --verbose` comes back as an assistant
//! message that carries `usage_report`, a structured copy of the report
//! (the Agent SDK reference, `SDKUsageReport`:
//! <https://code.claude.com/docs/en/agent-sdk/typescript>). `/usage` is a
//! local command, so no model turn runs. `claude auth status` names the
//! account (<https://code.claude.com/docs/en/cli-reference>).
//!
//! kersh reads no token and calls no endpoint itself: Claude Code signs
//! in and asks its own server. The read runs with the login environment,
//! in a directory of kersh's own, with no transcript, no MCP servers, and
//! hooks off, because no tool runs and nothing needs guarding.

use std::io::Read as _;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

use crate::session::Harness;

/// How long the `/usage` call may take. Claude Code reads the local
/// sessions for the report's breakdown, which takes minutes on a machine
/// with many sessions.
pub const REPORT_TIMEOUT: Duration = Duration::from_secs(300);

/// How long `claude auth status` may take.
const STATUS_TIMEOUT: Duration = Duration::from_secs(30);

/// The prompt line that asks for the report.
const USAGE_PROMPT: &str = r#"{"type":"user","message":{"role":"user","content":"/usage"}}"#;

/// The settings for the read: hooks off.
const READ_SETTINGS: &str = r#"{"disableAllHooks": true}"#;

/// `kersh usage --json`: each signed-in harness account's plan usage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Usage {
    /// When kersh read it, RFC 3339 UTC.
    pub as_of: String,
    /// One per harness kersh reads usage for: Claude Code.
    pub accounts: Vec<UsageAccount>,
}

/// One harness's signed-in account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct UsageAccount {
    pub harness: Harness,
    /// The account's email, as `claude auth status` gives it.
    pub email: Option<String>,
    /// The plan, as `claude auth status` gives it (`subscriptionType`).
    pub plan: Option<String>,
    /// Each limit window, in the server's order. Empty when `error` is
    /// set.
    pub windows: Vec<UsageWindow>,
    /// Why there is no reading.
    pub error: Option<String>,
}

/// One limit window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct UsageWindow {
    /// The server's meter kind, such as `session`, `weekly_all`, or
    /// `weekly_scoped`.
    pub kind: String,
    /// `session`, `week`, or `<scope> week` for a scoped weekly limit,
    /// such as `Fable week`.
    pub label: String,
    /// Percent of the window used, 0 to 100.
    pub percent: f64,
    /// When the window resets, RFC 3339 as the server wrote it.
    pub resets_at: Option<String>,
    /// The server's reading of the window, such as `normal`, `warning`,
    /// or `critical`.
    pub severity: Option<String>,
}

/// Read the plan usage of every harness kersh can read it for, with
/// `login_env`, in `cwd`.
#[must_use]
pub fn read(login_env: &[(String, String)], cwd: &Path) -> Usage {
    Usage {
        as_of: crate::util::now_rfc3339(),
        accounts: vec![claude(login_env, cwd)],
    }
}

/// The Claude Code account: who is signed in, then the report.
fn claude(login_env: &[(String, String)], cwd: &Path) -> UsageAccount {
    let mut account = UsageAccount {
        harness: Harness::ClaudeCode,
        email: None,
        plan: None,
        windows: Vec::new(),
        error: None,
    };
    let program = match crate::harness::resolve(Harness::ClaudeCode, login_env) {
        Ok(build) => build.path,
        Err(error) => {
            account.error = Some(error);
            return account;
        }
    };
    // `auth status` exits 1 when no one is signed in, with the JSON still
    // on standard output.
    let status = run(
        &program,
        &["auth", "status"],
        login_env,
        cwd,
        None,
        STATUS_TIMEOUT,
    );
    match status.map(|(_, out)| status_of(&out)) {
        Ok(Status {
            logged_in: false, ..
        }) => {
            account.error =
                Some("Claude Code is not signed in; run `claude auth login`".to_owned());
            return account;
        }
        Ok(Status { email, plan, .. }) => {
            account.email = email;
            account.plan = plan;
        }
        // An older build without `auth status` can still report usage.
        Err(_) => {}
    }
    let args = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--no-session-persistence",
        "--strict-mcp-config",
        "--settings",
        READ_SETTINGS,
    ];
    let mut prompt = USAGE_PROMPT.as_bytes().to_vec();
    prompt.push(b'\n');
    match run(
        &program,
        &args,
        login_env,
        cwd,
        Some(&prompt),
        REPORT_TIMEOUT,
    )
    .and_then(|(status, out)| {
        if status.success() {
            windows_of(&out)
        } else {
            Err(format!("`{} -p` failed ({status})", program.display()))
        }
    }) {
        Ok(windows) => account.windows = windows,
        Err(error) => account.error = Some(error),
    }
    account
}

/// What `claude auth status` says.
#[derive(Debug, PartialEq, Eq)]
struct Status {
    logged_in: bool,
    email: Option<String>,
    plan: Option<String>,
}

/// Parse `claude auth status`'s JSON. Output that is not JSON reads as
/// signed in with nothing known, so the report call decides.
fn status_of(out: &[u8]) -> Status {
    let value: Value = serde_json::from_slice(out).unwrap_or(Value::Null);
    let text = |key: &str| value[key].as_str().map(str::to_owned);
    Status {
        logged_in: value["loggedIn"].as_bool().unwrap_or(true),
        email: text("email"),
        plan: text("subscriptionType"),
    }
}

/// The limit windows from the `/usage` call's stream: the assistant
/// message that carries `usage_report`.
fn windows_of(out: &[u8]) -> Result<Vec<UsageWindow>, String> {
    let text = String::from_utf8_lossy(out);
    let report = text
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|message| message["type"] == "assistant")
        .find_map(|message| {
            [
                &message["usage_report"],
                &message["message"]["usage_report"],
            ]
            .into_iter()
            .find(|report| report.is_object())
            .cloned()
        })
        .ok_or_else(|| {
            "Claude Code gave no usage report; it gives one only for a claude.ai sign-in".to_owned()
        })?;
    let limits = report["rate_limits"]["limits"]
        .as_array()
        .ok_or_else(|| "Claude Code could not read the plan's usage for this sign-in".to_owned())?;
    Ok(limits.iter().filter_map(window_of).collect())
}

/// One row of `rate_limits.limits`; a row without a kind or a percent is
/// skipped.
fn window_of(row: &Value) -> Option<UsageWindow> {
    let kind = row["kind"].as_str()?.to_owned();
    let percent = row["percent"].as_f64()?;
    let scope = ["model", "surface"]
        .iter()
        .find_map(|key| row["scope"][key]["display_name"].as_str());
    let label = match (kind.as_str(), row["group"].as_str(), scope) {
        ("session", _, _) | (_, Some("session"), None) => "session".to_owned(),
        ("weekly_all", _, _) | (_, Some("weekly"), None) => "week".to_owned(),
        (_, Some("weekly"), Some(scope)) => format!("{scope} week"),
        (_, _, Some(scope)) => format!("{scope} {kind}"),
        _ => kind.clone(),
    };
    Some(UsageWindow {
        label,
        percent,
        resets_at: row["resets_at"].as_str().map(str::to_owned),
        severity: row["severity"].as_str().map(str::to_owned),
        kind,
    })
}

/// Run `program args` with exactly `env`, in `cwd`, in a process group of
/// its own, with `input` on standard input; its exit status and standard
/// output. Past `timeout` the group is killed.
fn run(
    program: &Path,
    args: &[&str],
    env: &[(String, String)],
    cwd: &Path,
    input: Option<&[u8]>,
    timeout: Duration,
) -> Result<(std::process::ExitStatus, Vec<u8>), String> {
    use std::io::Write as _;
    use std::os::unix::process::CommandExt as _;
    use std::process::Stdio;
    let shown = format!("{} {}", program.display(), args.first().unwrap_or(&""));
    let mut child = std::process::Command::new(program)
        .args(args)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .current_dir(cwd)
        .process_group(0)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("cannot run `{shown}`: {error}"))?;
    let group = i32::try_from(child.id())
        .ok()
        .and_then(rustix::process::Pid::from_raw);
    let kill = || {
        if let Some(pid) = group {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
    };
    if let (Some(bytes), Some(mut stdin)) = (input, child.stdin.take()) {
        // A program that exits without reading closes the pipe; its exit
        // status says what happened.
        let _ = stdin.write_all(bytes);
    }
    let mut stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        if let Some(stdout) = stdout.as_mut() {
            let _ = stdout.read_to_end(&mut out);
        }
        out
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => {
                kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(format!(
                    "`{shown}` did not finish in {} s",
                    timeout.as_secs()
                ));
            }
            Err(error) => {
                kill();
                let _ = child.wait();
                return Err(format!("cannot wait for `{shown}`: {error}"));
            }
        }
    };
    // A child the program left behind could hold standard output open.
    kill();
    Ok((status, reader.join().unwrap_or_default()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// The assistant message a claude.ai sign-in gets for `/usage`, with
    /// the report's rows in the documented shape.
    const STREAM: &str = r#"{"type":"system","subtype":"init","session_id":"s"}
{"type":"assistant","message":{"content":[{"type":"text","text":"report"}]},"usage_report":{"session":{"total_cost_usd":0},"rate_limits":{"limits":[{"kind":"session","group":"session","percent":12,"resets_at":"2026-11-24T19:00:00+00:00","scope":null,"severity":"normal","is_active":true},{"kind":"weekly_all","group":"weekly","percent":41.5,"resets_at":"2026-11-28T17:00:00+00:00","scope":null,"severity":"warning","is_active":false},{"kind":"weekly_scoped","group":"weekly","percent":63,"resets_at":null,"scope":{"model":{"display_name":"Fable"},"surface":null},"severity":"normal","is_active":false}],"extra_usage":null}}}
{"type":"result","subtype":"success","total_cost_usd":0}
"#;

    #[test]
    fn each_row_becomes_a_window_with_its_label() {
        let windows = windows_of(STREAM.as_bytes()).unwrap();
        let labels: Vec<_> = windows.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(labels, ["session", "week", "Fable week"]);
        assert_eq!(windows[1].percent, 41.5);
        assert_eq!(windows[1].kind, "weekly_all");
        assert_eq!(windows[1].severity.as_deref(), Some("warning"));
        assert_eq!(
            windows[0].resets_at.as_deref(),
            Some("2026-11-24T19:00:00+00:00")
        );
        assert_eq!(windows[2].resets_at, None);
    }

    #[test]
    fn the_report_may_sit_inside_the_message() {
        let stream = r#"{"type":"assistant","message":{"usage_report":{"rate_limits":{"limits":[{"kind":"session","group":"session","percent":5}]}}}}"#;
        let windows = windows_of(stream.as_bytes()).unwrap();
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].label, "session");
        assert_eq!(windows[0].severity, None);
    }

    #[test]
    fn no_report_is_an_error_that_names_the_sign_in() {
        let stream =
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"usage text"}]}}"#;
        let error = windows_of(stream.as_bytes()).unwrap_err();
        assert!(error.contains("claude.ai sign-in"), "{error}");
    }

    #[test]
    fn a_report_without_rate_limits_is_an_error() {
        let stream = r#"{"type":"assistant","usage_report":{"session":{},"rate_limits":null}}"#;
        let error = windows_of(stream.as_bytes()).unwrap_err();
        assert!(error.contains("could not read the plan"), "{error}");
    }

    #[test]
    fn an_empty_limits_array_is_no_windows() {
        let stream = r#"{"type":"assistant","usage_report":{"rate_limits":{"limits":[]}}}"#;
        assert!(windows_of(stream.as_bytes()).unwrap().is_empty());
    }

    #[test]
    fn a_surface_scope_and_an_unknown_kind_keep_their_names() {
        let surface = window_of(&serde_json::json!({
            "kind": "weekly_scoped", "group": "weekly", "percent": 1,
            "scope": {"model": null, "surface": {"display_name": "Claude Code"}}
        }))
        .unwrap();
        assert_eq!(surface.label, "Claude Code week");
        let other =
            window_of(&serde_json::json!({"kind": "monthly", "group": "monthly", "percent": 2}))
                .unwrap();
        assert_eq!(other.label, "monthly");
        assert!(window_of(&serde_json::json!({"kind": "session"})).is_none());
    }

    #[test]
    fn auth_status_gives_the_account_and_the_plan() {
        let status = status_of(
            br#"{"loggedIn":true,"authMethod":"claude.ai","email":"ana@acme.example","subscriptionType":"max"}"#,
        );
        assert_eq!(
            status,
            Status {
                logged_in: true,
                email: Some("ana@acme.example".to_owned()),
                plan: Some("max".to_owned()),
            }
        );
        assert!(!status_of(br#"{"loggedIn":false}"#).logged_in);
        assert!(status_of(b"not json").logged_in);
    }

    #[test]
    fn a_run_past_its_timeout_is_killed() {
        let tmp = tempfile::tempdir().unwrap();
        let started = Instant::now();
        let error = run(
            Path::new("/bin/sleep"),
            &["30"],
            &[],
            tmp.path(),
            None,
            Duration::from_millis(200),
        )
        .unwrap_err();
        assert!(error.contains("did not finish"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_run_gets_only_the_given_environment_and_its_input() {
        let tmp = tempfile::tempdir().unwrap();
        let out = run(
            Path::new("/bin/sh"),
            &["-c", "printf '%s:' \"$ONLY\" \"$HOME\"; cat"],
            &[("ONLY".to_owned(), "x".to_owned())],
            tmp.path(),
            Some(b"in"),
            Duration::from_secs(10),
        )
        .unwrap();
        assert!(out.0.success());
        assert_eq!(String::from_utf8(out.1).unwrap(), "x::in");
    }
}
