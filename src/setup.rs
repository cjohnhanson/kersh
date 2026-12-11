//! `kersh setup <harness>`: check and complete a harness's wiring into
//! gaff, the notes store, and the skill library.
//!
//! Registration is gaff's: setup runs `gaff init --host <harness>` and
//! writes no harness settings itself. It then checks each piece the
//! wiring needs and reports it present or missing, so a machine where a
//! piece is missing is told so instead of being told it is set up.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::session::Harness;

/// One checked piece.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupItem {
    pub piece: String,
    pub present: bool,
    pub detail: String,
}

/// What setup found, as `kersh setup --json` prints it, one item per
/// line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupReport {
    pub harness: Harness,
    pub items: Vec<SetupItem>,
}

impl SetupReport {
    /// Whether every piece is present.
    #[must_use]
    pub fn ok(&self) -> bool {
        self.items.iter().all(|item| item.present)
    }
}

/// The gaff sections the wiring carries.
const SECTIONS: &[&str] = &[
    "memory-howto",
    "agent-memories",
    "prime-tisket",
    "prime-zettel",
    "prime-gaff",
    "prime-almanac",
    "prime-tundish",
    "ecosystem",
];

/// The gaff guards the wiring carries.
const GUARDS: &[&str] = &["memory-needs-root", "no-self-approval"];

fn item(piece: &str, present: bool, detail: impl Into<String>) -> SetupItem {
    SetupItem {
        piece: piece.to_owned(),
        present,
        detail: detail.into(),
    }
}

fn gaff_config(env: &[(String, String)], home: &Path) -> PathBuf {
    env.iter()
        .find(|(key, value)| key == "XDG_CONFIG_HOME" && !value.is_empty())
        .map_or_else(|| home.join(".config"), |(_, value)| PathBuf::from(value))
        .join("gaff")
        .join("gaff.yml")
}

/// Names under a top-level list of `{name: ...}` maps in gaff's config.
fn names_in(config: &serde_yaml_ng::Value, key: &str) -> Vec<String> {
    config
        .get(key)
        .and_then(serde_yaml_ng::Value::as_sequence)
        .map(|list| {
            list.iter()
                .filter_map(|entry| entry.get("name").and_then(serde_yaml_ng::Value::as_str))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Run gaff's own registration, then check every piece.
pub fn setup(harness: Harness, cwd: &Path) -> Result<SetupReport, String> {
    if harness == Harness::Rig {
        return Err("rig calls gaff itself; it needs no setup".to_owned());
    }
    let env: Vec<(String, String)> = std::env::vars().collect();
    let home = crate::store::user_home().unwrap_or_else(|| PathBuf::from("/"));
    let mut items = vec![gaff_init(harness, cwd)];
    items.extend(harness_items(harness, &env));
    items.extend(carried(&env, &home));
    Ok(SetupReport { harness, items })
}

fn gaff_init(harness: Harness, cwd: &Path) -> SetupItem {
    let init = std::process::Command::new("gaff")
        .args(["init", "--host", harness.as_str()])
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .output();
    match init {
        Ok(output) if output.status.success() => item(
            "gaff init",
            true,
            format!(
                "`gaff init --host {harness}` ran in {}: {}",
                cwd.display(),
                String::from_utf8_lossy(&output.stdout).trim()
            ),
        ),
        Ok(output) => item(
            "gaff init",
            false,
            format!(
                "`gaff init --host {harness}` failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ),
        Err(error) => item("gaff init", false, format!("cannot run gaff: {error}")),
    }
}

/// The checks for one harness under `env`: gaff's user-level hooks, and
/// for Claude Code its auto memory. They read files and write nothing.
#[must_use]
pub fn harness_items(harness: Harness, env: &[(String, String)]) -> Vec<SetupItem> {
    let mut items = Vec::new();
    let files = crate::guard::user_hook_files(harness, env);
    let shown = files
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let registered = crate::guard::registered_for_user(harness, env);
    items.push(item(
        "user-level hooks",
        registered,
        if registered {
            format!("gaff hook registered in {shown}")
        } else {
            format!(
                "no gaff hook in {shown}; `gaff init` registers only the repository's settings, \
                 so a session outside this repository runs unguarded"
            )
        },
    ));

    if harness == Harness::ClaudeCode {
        let settings = files.first().cloned().unwrap_or_default();
        let off = std::fs::read_to_string(&settings)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|value| {
                value
                    .get("autoMemoryEnabled")
                    .and_then(serde_json::Value::as_bool)
            })
            == Some(false);
        items.push(item(
            "auto memory off",
            off,
            if off {
                format!("autoMemoryEnabled is false in {}", settings.display())
            } else {
                format!(
                    "autoMemoryEnabled is not false in {}; sessions kersh starts pass it off anyway",
                    settings.display()
                )
            },
        ));
    }
    items
}

/// The carried eng.rip rules in gaff's user config under `env`: the
/// sections, the guards, `transitions.agent_may_set`, and the tundish
/// handler. They read files and write nothing.
#[must_use]
pub fn carried(env: &[(String, String)], home: &Path) -> Vec<SetupItem> {
    let mut items = Vec::new();
    let config_path = gaff_config(env, home);
    let config = std::fs::read_to_string(&config_path)
        .ok()
        .and_then(|text| serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&text).ok());
    let sections = config
        .as_ref()
        .map(|c| names_in(c, "sections"))
        .unwrap_or_default();
    let guards = config
        .as_ref()
        .map(|c| names_in(c, "guards"))
        .unwrap_or_default();
    for section in SECTIONS {
        let present = sections.iter().any(|name| name == section);
        items.push(item(
            &format!("section {section}"),
            present,
            format!(
                "{} in {}",
                if present { "declared" } else { "not declared" },
                config_path.display()
            ),
        ));
    }
    for guard in GUARDS {
        let present = guards.iter().any(|name| name == guard);
        items.push(item(
            &format!("guard {guard}"),
            present,
            format!(
                "{} in {}",
                if present { "declared" } else { "not declared" },
                config_path.display()
            ),
        ));
    }
    let may_set = config
        .as_ref()
        .and_then(|c| c.get("transitions"))
        .and_then(|t| t.get("agent_may_set"))
        .is_some();
    items.push(item(
        "transitions.agent_may_set",
        may_set,
        format!(
            "{} in {}",
            if may_set { "declared" } else { "not declared" },
            config_path.display()
        ),
    ));

    let handlers = config_path.with_file_name("handlers.yml");
    let tundish = std::fs::read_to_string(&handlers).is_ok_and(|text| declares_tundish_pull(&text));
    items.push(item(
        "tundish handler",
        tundish,
        format!(
            "{} in {}",
            if tundish {
                "a `tundish pull` handler is declared"
            } else {
                "no `tundish pull` handler"
            },
            handlers.display()
        ),
    ));
    items
}

/// The events at which gaff flushes a handler's output into the session.
const FLUSH_EVENTS: [&str; 4] = ["session_start", "prompt", "tool_batch", "stop"];

/// Whether a gaff handlers file declares a handler that runs `tundish pull`
/// for every working agent: a top-level handler with no `when` scope that
/// gaff would run. The runnable rules follow gaff's `Handler::problems`:
/// an absolute command, flush events only, and a cadence above zero unless
/// the handler blocks the stop.
fn declares_tundish_pull(text: &str) -> bool {
    let Ok(file) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(text) else {
        return false;
    };
    let Some(handlers) = file.get("handlers").and_then(|h| h.as_sequence()) else {
        return false;
    };
    handlers.iter().any(runs_tundish_pull_everywhere)
}

fn runs_tundish_pull_everywhere(handler: &serde_yaml_ng::Value) -> bool {
    let Some(command) = handler.get("command").and_then(|c| c.as_sequence()) else {
        return false;
    };
    let Some(program) = command.first().and_then(|p| p.as_str()).map(Path::new) else {
        return false;
    };
    let runs_tundish_pull = program.is_absolute()
        && program.file_name().and_then(|name| name.to_str()) == Some("tundish")
        && command.get(1).and_then(|s| s.as_str()) == Some("pull");
    let events: Vec<&str> = handler
        .get("events")
        .and_then(|e| e.as_sequence())
        .map(|e| e.iter().filter_map(|event| event.as_str()).collect())
        .unwrap_or_default();
    let flushes = !events.is_empty() && events.iter().all(|e| FLUSH_EVENTS.contains(e));
    let cadence = |key: &str| {
        handler
            .get("every")
            .and_then(|every| every.get(key))
            .and_then(serde_yaml_ng::Value::as_u64)
    };
    let counts = [cadence("tool_calls"), cadence("prompts")];
    let blocks = handler
        .get("blocks")
        .and_then(serde_yaml_ng::Value::as_bool)
        .unwrap_or(false);
    let fires = if blocks {
        counts.iter().all(Option::is_none) && events.contains(&"stop")
    } else {
        counts.iter().any(Option::is_some) && !counts.contains(&Some(0))
    };
    runs_tundish_pull && flushes && fires && handler.get("when").is_none()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_tundish_pull_handler_is_found_in_list_form() {
        let text = "handlers:\n  - name: tundish\n    events: [tool_batch, stop]\n    command:\n      - /home/u/.nix-profile/bin/tundish\n      - pull\n      - --due\n    every:\n      tool_calls: 1\n";
        assert!(declares_tundish_pull(text));
    }

    #[test]
    fn a_comment_naming_tundish_pull_is_not_a_handler() {
        let text = "# tundish pull runs here later\nhandlers:\n  - name: other\n    command: [/usr/bin/true]\n";
        assert!(!declares_tundish_pull(text));
    }

    #[test]
    fn a_profile_only_tundish_handler_does_not_count() {
        let text =
            "handlers: []\nprofiles:\n  p:\n    - name: t\n      command: [/bin/tundish, pull]\n";
        assert!(!declares_tundish_pull(text));
    }

    #[test]
    fn another_tundish_subcommand_or_bad_yaml_does_not_count() {
        assert!(!declares_tundish_pull(
            "handlers:\n  - name: t\n    command: [/bin/tundish, push]\n"
        ));
        assert!(!declares_tundish_pull("handlers: [unclosed"));
    }

    /// One top-level handler built from its parts, for the cases gaff refuses.
    fn one(command: &str, rest: &str) -> String {
        format!("handlers:\n  - name: t\n    command: {command}\n{rest}")
    }

    const RUNNABLE: &str = "    events: [tool_batch]\n    every:\n      tool_calls: 1\n";

    #[test]
    fn a_runnable_handler_counts_and_a_blocking_stop_handler_needs_no_cadence() {
        assert!(declares_tundish_pull(&one(
            "[/bin/tundish, pull]",
            RUNNABLE
        )));
        assert!(declares_tundish_pull(&one(
            "[/bin/tundish, pull]",
            "    events: [stop]\n    blocks: true\n"
        )));
    }

    #[test]
    fn another_program_running_pull_does_not_count() {
        assert!(!declares_tundish_pull(&one(
            "[/usr/bin/other, pull]",
            RUNNABLE
        )));
    }

    #[test]
    fn a_relative_command_does_not_count_because_gaff_never_runs_it() {
        assert!(!declares_tundish_pull(&one("[tundish, pull]", RUNNABLE)));
    }

    #[test]
    fn a_handler_without_runnable_events_does_not_count() {
        let cadence = "    every:\n      tool_calls: 1\n";
        assert!(!declares_tundish_pull(&one(
            "[/bin/tundish, pull]",
            cadence
        )));
        assert!(!declares_tundish_pull(&one(
            "[/bin/tundish, pull]",
            &format!("    events: [tool_call]\n{cadence}")
        )));
    }

    #[test]
    fn a_handler_without_a_firing_cadence_does_not_count() {
        assert!(!declares_tundish_pull(&one(
            "[/bin/tundish, pull]",
            "    events: [tool_batch]\n"
        )));
        assert!(!declares_tundish_pull(&one(
            "[/bin/tundish, pull]",
            "    events: [tool_batch]\n    every:\n      tool_calls: 0\n"
        )));
    }

    #[test]
    fn a_handler_scoped_by_when_does_not_reach_every_agent() {
        assert!(!declares_tundish_pull(&one(
            "[/bin/tundish, pull]",
            &format!("{RUNNABLE}    when:\n      cwd_prefix: /repo\n")
        )));
    }

    #[test]
    fn names_are_read_from_a_list_of_maps() {
        let config: serde_yaml_ng::Value =
            serde_yaml_ng::from_str("guards:\n  - name: a\n  - name: b\nsections: []\n").unwrap();
        assert_eq!(names_in(&config, "guards"), ["a", "b"]);
        assert!(names_in(&config, "sections").is_empty());
        assert!(names_in(&config, "missing").is_empty());
    }
}
