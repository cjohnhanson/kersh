//! `kersh usage`: Claude Code's own `/usage` report, read with the login
//! environment, with and without a host. A fake `claude` on the login
//! `PATH` answers `auth status` and the stream-json `/usage` call; no
//! real harness runs and no token is read.

#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]

mod support;

use serde_json::Value;
use support::{Env, write_exe};

/// A fake Claude Code for the usage read. `auth status` prints
/// `$HOME/auth.json` and exits 1 when it says `"loggedIn":false`. `-p`
/// logs its arguments, its working directory, its environment, and its
/// standard input under `$HOME/usagelog/`, then prints
/// `$HOME/usage-stream.jsonl`.
const FAKE_CLAUDE: &str = r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo "2.1.999 (Claude Code)"; exit 0; fi
if [ "$1" = "auth" ] && [ "$2" = "status" ]; then
  cat "$HOME/auth.json"
  grep -q '"loggedIn":false' "$HOME/auth.json" && exit 1
  exit 0
fi
d="$HOME/usagelog"
mkdir -p "$d"
printf '%s\n' "$@" > "$d/args"
pwd -P > "$d/cwd"
env > "$d/env"
cat > "$d/stdin"
cat "$HOME/usage-stream.jsonl"
"#;

const AUTH: &str = r#"{"loggedIn":true,"authMethod":"claude.ai","email":"ana@acme.example","subscriptionType":"max"}"#;

const STREAM: &str = r#"{"type":"system","subtype":"init","session_id":"s"}
{"type":"assistant","message":{"content":[{"type":"text","text":"report"}]},"usage_report":{"session":{"total_cost_usd":0},"rate_limits":{"limits":[{"kind":"session","group":"session","percent":12,"resets_at":"2026-11-24T19:00:00+00:00","scope":null,"severity":"normal","is_active":true},{"kind":"weekly_scoped","group":"weekly","percent":63,"resets_at":null,"scope":{"model":{"display_name":"Fable"},"surface":null},"severity":"normal","is_active":false}]}}}
{"type":"result","subtype":"success","total_cost_usd":0}
"#;

fn usage_env(auth: &str) -> Env {
    let env = Env::new();
    write_exe(&env.bin().join("claude"), FAKE_CLAUDE);
    std::fs::write(env.home().join("auth.json"), auth).unwrap();
    std::fs::write(env.home().join("usage-stream.jsonl"), STREAM).unwrap();
    env
}

fn usage_json(env: &Env) -> Value {
    let out = env
        .command(&["usage", "--json"])
        .env("CALLER_ONLY", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", support::stderr(&out));
    serde_json::from_slice(&out.stdout).unwrap()
}

fn log(env: &Env, name: &str) -> String {
    std::fs::read_to_string(env.home().join("usagelog").join(name)).unwrap_or_default()
}

#[test]
fn usage_reads_the_report_with_the_login_environment() {
    let env = usage_env(AUTH);
    let usage = usage_json(&env);
    let account = &usage["accounts"][0];
    assert_eq!(account["harness"], "claude-code");
    assert_eq!(account["email"], "ana@acme.example");
    assert_eq!(account["plan"], "max");
    assert_eq!(account["error"], Value::Null);
    assert_eq!(account["windows"][0]["label"], "session");
    assert_eq!(account["windows"][0]["percent"], 12.0);
    assert_eq!(
        account["windows"][0]["resets_at"],
        "2026-11-24T19:00:00+00:00"
    );
    assert_eq!(account["windows"][1]["label"], "Fable week");
    assert_eq!(account["windows"][1]["kind"], "weekly_scoped");
    assert!(usage["as_of"].as_str().unwrap().ends_with('Z'), "{usage}");

    // The documented stream-json call, with no transcript, no MCP
    // servers, and hooks off.
    let args: Vec<String> = log(&env, "args").lines().map(str::to_owned).collect();
    assert_eq!(
        args,
        [
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--no-session-persistence",
            "--strict-mcp-config",
            "--settings",
            r#"{"disableAllHooks": true}"#,
        ]
    );
    let stdin: Value = serde_json::from_str(log(&env, "stdin").trim()).unwrap();
    assert_eq!(stdin["message"]["content"], "/usage");
    // In kersh's own directory, never the caller's.
    let cwd = log(&env, "cwd");
    assert_eq!(
        std::path::Path::new(cwd.trim()),
        std::fs::canonicalize(env.state()).unwrap()
    );
    // With the login environment, not the caller's.
    let vars = log(&env, "env");
    assert!(!vars.contains("CALLER_ONLY"), "{vars}");
}

#[test]
fn a_signed_out_harness_says_so_and_runs_no_report() {
    let env = usage_env(r#"{"loggedIn":false,"authMethod":"none"}"#);
    let account = &usage_json(&env)["accounts"][0];
    assert!(
        account["error"]
            .as_str()
            .unwrap()
            .contains("not signed in"),
        "{account}"
    );
    assert_eq!(account["windows"], serde_json::json!([]));
    assert_eq!(log(&env, "args"), "", "no report call");
}

#[test]
fn no_report_in_the_stream_is_an_error_on_the_account() {
    let env = usage_env(AUTH);
    std::fs::write(
        env.home().join("usage-stream.jsonl"),
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"text only"}]}}"#,
    )
    .unwrap();
    let account = &usage_json(&env)["accounts"][0];
    assert!(
        account["error"]
            .as_str()
            .unwrap()
            .contains("no usage report"),
        "{account}"
    );
    assert_eq!(account["email"], "ana@acme.example");
}

#[test]
fn a_missing_harness_is_an_error_on_the_account() {
    let env = usage_env(AUTH);
    std::fs::remove_file(env.bin().join("claude")).unwrap();
    let account = &usage_json(&env)["accounts"][0];
    assert!(
        account["error"]
            .as_str()
            .unwrap()
            .contains("not on the login PATH"),
        "{account}"
    );
}

#[test]
fn a_running_host_answers_the_same_read() {
    let env = usage_env(AUTH);
    env.start_host();
    assert!(env.host_pid().is_some(), "a host runs");
    let usage = usage_json(&env);
    assert_eq!(usage["accounts"][0]["windows"][1]["label"], "Fable week");
    // The host's login environment, not the caller's.
    assert!(!log(&env, "env").contains("CALLER_ONLY"));
    env.stop_host();
}

#[test]
fn the_text_form_lists_each_window() {
    let env = usage_env(AUTH);
    let out = env.kersh(&["usage"]);
    assert!(out.status.success(), "{}", support::stderr(&out));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("claude-code  ana@acme.example"), "{text}");
    assert!(
        text.contains("session  12%, resets 2026-11-24T19:00:00+00:00"),
        "{text}"
    );
    assert!(text.contains("Fable week  63%"), "{text}");
}
