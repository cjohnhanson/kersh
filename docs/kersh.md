<!-- metadata
title: "Command and configuration reference"
description: "Agent files, session commands, configuration and local APIs."
type: reference
-->
# Command and configuration reference

Configure agents and sessions. `kersh docs` prints this compiled-in page without a topic; `kersh prime` abbreviates the command list. Command-specific `--help` lists flags.

## Commands

| Command | Purpose |
| --- | --- |
| `init [NAME]` | Create a root and starter agent; default name `reviewer`; preserve existing files. |
| `list`, `show NAME`, `check` | List descriptions, show settings and system prompt, validate definitions. |
| `agent add FILE [--force]` | Copy an agent into the user store; `--force` replaces differing contents. |
| `render NAME [PROMPT]` | Print composed input without calling a model. |
| `run NAME [PROMPT]` | Run through rig. |
| `start [AGENT]` | Start a session; print its 12-character ID. |
| `ps [IDS...]` | List records; `--state` filters; `--follow` streams changes. |
| `attach ID`, `screen ID` | Attach or read pane text. |
| `send ID`, `events ID` | Supply interactive input, or read headless events. |
| `stop ID`, `rm ID` | Stop execution or remove ended sessions. |
| `resume ID`, `restart ID` | Resume, or restart an interactive conversation. |
| `restart --mux` | Replace the session server and restore sessions. |
| `runtime add NAME FILE`, `runtime list`, `runtime show NAME` | Replace, list or inspect presets. |
| `host`, `service install`, `service stop` | Manage the host and service. |
| `doctor`, `harness list` | Diagnose installation or list harness paths/versions. |
| `setup HARNESS` | Run gaff registration and check wiring. |
| `serve`, `tui`, `memories` | Run MCP, TUI or memory retrieval. |

## Agent files and roots

A root contains `kersh.yml` and `agents/<name>/AGENT.md`. Discovery searches the nearest ancestor root before `~/.config/kersh/agents/`, so project names win collisions. `--root` selects the root for `list`, `show`, `check`, `render` and `run`, or the creation directory for `init`.

```markdown {filename="agents/reviewer/AGENT.md"}
---
name: reviewer
description: Review supplied changes.
model: claude-code/haiku
max_turns: 4
timeout: 120s
---
Report defects in the supplied changes. Do not edit files.
```

| Field | Meaning and default |
| --- | --- |
| `name` | The required name matches the directory. |
| `description` | The list description defaults to empty. |
| `model` | Set rig's provider/model; omit it for another harness. |
| `runtime`, `skill`, `profile` | Select an optional preset, almanac skill and gaff profile. |
| `max_turns` | rig limits model turns to `4` by default. |
| `timeout` | Defaults to `120s`; accepts `2m`, `1h` or quoted seconds. Limits each `claude-code/` call, but only the whole run for `anthropic/`. Both have a whole-run limit of `timeout × (max_turns + 1) + 5s × (3 × max_turns + 1)`. |

The body becomes the system prompt; input supplies task context. Model components accept lowercase letters, digits, `.`, `_`, `-`, without leading dashes. `KERSH_ALMANAC`, default `almanac`, resolves skills, which append to the body. Resolution failure aborts rendering or execution; `check` validates discovered agents without resolving skills.

`check` rejects unknown fields. A valid definition produces:

```console
$ kersh check
ok: 1 agent(s)
```

## Inputs and run

`--context-file PATH` reads context; `run --prompt-file PATH` reads a prompt. Either accepts `-` for stdin, but not together. A pipe without either option supplies nothing. `--` precedes prompts beginning with a dash.

`render` prints system and first-user-turn headings, with context before the prompt. A random delimiter and data-not-instructions warning mark context without providing a security boundary. `start` accepts `--prompt-file`, not `--context-file`, without that marker.

Without a profile, `run` requires a prompt or context. It uses rig: `claude-code/<model>` invokes the signed-in Claude CLI; `anthropic/<model>` uses an environment API key. Selecting another harness through a runtime exits `1`. rig's `bash` executes `sh -c` in the current directory or `--root`, with a 64 KiB output cap. After 30 seconds, it reports an unfinished command to the model; the command can keep changing files.

## Sessions

`start` requires an agent, `--harness` or `--runtime`. rig, the default harness, requires an agent and runs headless. Claude Code, Codex and agy (the Antigravity CLI) default to interactive mode.

A headless start requires `--prompt-file` for harness stdin and has no controlling terminal. `ps --follow` prints records, then changes until interrupted.

`--cwd` selects the directory; `--instructions-file` appends instructions; `--skill` replaces the skill. `--resume-conversation` selects an existing harness conversation. `--name` names the session; repeated `--label KEY=VALUE` values are stored without interpretation. `--tempdir` creates `tmp` inside the session directory.

| State | Meaning |
| --- | --- |
| `running` | Executing, or awaiting restoration after a signal or terminal loss. |
| `held` | Failed or interrupted; awaits intervention. |
| `ended` | Exit zero or an explicit stop. |
| `lost` | Disappeared without an exit note. |

`kersh ps "$id" --json` prints one session object per line. This example shows the fields needed to identify and inspect a session; other fields exist:

```json
{"id":"b53e98684ba6","name":"test-failures","harness":"claude-code","mode":"interactive","state":"held","group":null,"labels":{},"environment":{"cwd":"/path/to/project"},"conversation":{"id":"..."},"created_at":"...","ended_at":null,"exit_status":3,"reason":"exit status 3"}
```

### Rebuild a start command

| Record field | Argument to `kersh start` |
| --- | --- |
| `.agent.name` | Positional `AGENT`; omit when `null`. |
| `.harness` | `--harness HARNESS` |
| `.mode` | `--mode MODE` |
| `.runtime.name` | `--runtime NAME`; omit when `null`. |
| `.runtime.settings.model` | `--model MODEL`; omit when `null`. |
| `.runtime.settings.profile` | `--profile PROFILE`; omit when `null`. |
| `.runtime.settings.env` | `--env KEY=VALUE`, once per entry. |
| `.runtime.settings.tempdir` | `--tempdir` when `true`; omit when `false`. |
| `.group` | `--group GROUP`; omit when `null`. |
| `.environment.cwd` | `--cwd DIRECTORY` |
| `.name` | `--name NAME`; omit when `null`. |
| `.labels` | `--label KEY=VALUE`, once per entry. |
| `.agent_flags` | Skip the runtime's leading flags; pass the rest after `--`, in order. |
| `.agent.overrides.instructions_file` | With an agent: `--instructions-file FILE`; omit when absent. |
| `.agent.overrides.skill` | With an agent: `--skill SKILL`; omit when absent. |
| `.system_prompt` | Without an agent: `--instructions-file FILE`, using this path; omit when `null`. |
| `.first_prompt` | Path to the saved first prompt, or `null` without a prompt. Supply a new file with `--prompt-file FILE`; include the task, surviving findings and an instruction to inspect interrupted work before changing files. |

`name` is `null` without `--name`. A held session has no end time: `ended_at` is `null`. `reason` explains a stop or failure, including any process a stopped session left running. `progress` holds the latest event summary for a headless session with events; it is absent for interactive sessions. The `PROGRESS` column shows `progress` when present, otherwise `reason`. REST and MCP return the same objects: `GET /v1/sessions/{id}` returns this record, and `kersh_ps` embeds it as JSON-lines text in `result.content[0].text`.

`attach` needs a terminal; `Ctrl-]` detaches. `send` types text, Enter and repeated `--key` values into running interactive sessions. `--prompt-file PATH|-` supplies text, defaulting to stdin; `--no-enter` suppresses Enter.

Keys alone need no stdin: `--key Down --key Enter` selects a menu item. Other names include `Escape`, `Up`, `Tab`, `BSpace`, `C-c` and `y`. Unknown keys exit `2` before typing. Sends run serially and remove end-of-paste sequences.

`events` emits JSON lines. In these headless Claude Code examples, only the result shows `raw`:

```json
{"seq":4,"ts":"...","kind":"tool","summary":"tool Bash: cargo test","tool":"Bash","input":"cargo test"}
{"seq":6,"ts":"...","kind":"text","summary":"All tests pass."}
{"seq":8,"ts":"...","kind":"result","summary":"result: success, $0.41","status":"success","is_error":false,"cost_usd":0.41,"raw":{"type":"result","subtype":"success","is_error":false,"result":"All tests pass.","session_id":"...","uuid":"e8","total_cost_usd":0.41,"num_turns":2}}
```

Summaries flatten line breaks and truncate answers after 200 characters. Use `events --text` for progress only. Read the complete answer from `raw`, using the field for the session's harness:

| Harness | Event `kind` | Answer field |
| --- | --- | --- |
| Claude Code | `result` | `.raw.result` |
| rig | `result` | `.raw.text` |
| Codex | `text` | `.raw.item.text` (each message) |
| agy | `result` | `.raw.result.response` |

For Claude Code:

```sh
kersh events "$id" | jq -r 'select(.kind=="result").raw.result'
```

Success means the last event has `kind: "result"` and `is_error: false`. `--since N` returns events after sequence `N`, default `0`; use the last sequence before a resume to exclude old events. `--text` prints summaries; `--follow` ends when the session stops running. An ended headless session has no screen; `screen --follow` follows an existing pane.

`stop` waits up to ten seconds each for the wrapper and process group. Surviving processes appear on stderr and in `reason`; group numbers require verified boot identity. Headless `PROGRESS` keeps its latest event. For a session ended by `stop`, check `kersh ps ID --json | jq -r .reason`: `stopped` means the group disappeared or the machine rebooted. A headless task that exits successfully needs no stop; its `reason` remains `exit status 0`. `KERSH_SESSION` supplies the ID for self-stop.

`resume` continues held or ended conversations, except rig; headless resumes require `--prompt-file PATH|-`. Return in a held pane runs its displayed command, which can repeat the first prompt. Automatic restoration covers missing running/lost panes, resuming saved interactive conversations and holding other cases. Concurrent conversation ownership prevents restoration.

Before restarting the host or running `restart --mux`, check `kersh ps ID --json | jq -r .runtime.settings.resume_prompt`. Restoration sends a saved `resume_prompt` immediately, so work starts before attachment; without one, the session waits at its prompt.

## Runtimes

Presets live in `~/.config/kersh/runtimes.yml`, keyed by name.

```yaml
worker:
  harness: claude-code
  mode: headless
  model: opus
  environment: local
  tempdir: true
  env:
    PROJECT_MODE: review
```

Additional fields are `profile`, `resume_prompt` and `flags`. `environment` accepts `local`; `resume_prompt` supplies interactive resume input where supported. `flags` is an array of harness arguments, equivalent to CLI arguments after `--`; `env` holds literal variable values. Unknown fields fail validation.

Settings apply in order: defaults, agent runtime, agent fields, `--runtime`, individual flags. For `start`, later profiles replace earlier ones but cannot remove them. `run` drops profiles found only in agent runtimes; see [Gaff](#gaff). Repeated `--env KEY=VALUE` overrides runtime `env`.

Reserved variable names are `HOME`, `PATH`, `SHELL`, `COLORTERM`, `COLORFGBG`. Reserved prefixes are `CLAUDE_`, `CODEX_`, `AGY_`, `ANTIGRAVITY_`, `ANTHROPIC_`, `OPENAI_`, `GAFF_`, `KERSH_`, `XDG_`, `LD_`, `DYLD_`, `BUN_`, `NODE_`. These restrictions are not a process sandbox. Harness flags must pass an allow-list; hook-replacement and hook-bypass options are excluded. Excluded Claude Code flags include `--bare`, `--setting-sources` and `--settings`. Codex excludes `--dangerously-bypass-hook-trust`, `--enable`, `--disable` and `-c` keys under `features` or `hooks`. agy excludes `--dangerously-skip-permissions`, `--settings`, `--remote-agent` and `--remote-control`.

`--group` selects the group whose stored `--max-running` limit refuses starts with exit `3`. A supplied limit replaces the previous one. Non-running resumes and restarts check it too; `resume --max-running N` updates it before checking.

## Configuration

`~/.config/kersh/config.yml` ignores `XDG_CONFIG_HOME`.

```yaml
auto_start: true
restore: true
capture_seconds: 180
colorfgbg: "15;0"
pane:
  cols: 100
  rows: 30
memory:
  root: /path/to/notes
```

`pane` sizes starts outside terminals; `memory.root` also supplies `KERSH_MEMORY_ROOT`. `colorfgbg` supplies pane `COLORFGBG`; `15;0` means light on dark. `capture_seconds` sets screen-capture intervals, with a one-second minimum.

`restore: false` disables automatic restoration. The shown `auto_start`, `restore`, capture interval and color are defaults. `service_manager` defaults to launchd on macOS, systemd with a Linux user manager, otherwise `none`.

## Storage

State lives at `$XDG_STATE_HOME/kersh/`, default `~/.local/state/kersh/`, containing locks, sockets, `groups.json`, logs, `login-env` and `sessions/<id>/`. Session files include `record.json`, `launch.json`, `note.json`, `system.md`, `prompt-1.md`, `events.jsonl` and `capture.txt`.

`login-env` and `launch.json` save complete environments, including credentials. Permissions are `0700` for the state directory, `0644` for `host.log`/`mux.log` and `0600` for the listed data files. kersh has no credential-management API.

`rm` deletes an ended session's record, events, captures and temporary directory; running removal fails. The host prunes ended sessions after 30 days, retaining held and lost sessions.

## Gaff

User configuration at `~/.config/gaff/gaff.yml` defines profile guards:

```yaml
profiles:
  strict:
    guards:
      - name: no-push
        tool: Bash
        field: command
        matches: "git push"
        message: "Git push is disabled in this profile."
transitions:
  agent_may_set: [strict]
```

`matches` searches a regular expression anywhere in the field. gaff appends newlines to command lines; end anchors need `\s*$`. See [gaff configuration](https://gaff.eng.rip/configuration/).

`gaff init --host claude-code` registers repository hooks. `start --profile` checks configuration, profile and hooks before launch, using gaff from the login `PATH`. Without a profile, only other harness controls apply.

Profiled interactive Codex starts are refused because hook execution is unverified; profiled agy starts are refused because nonzero hook exits fail open. `run` silently omits guards for unknown profiles, unloadable configuration and runtime-only profiles. `KERSH_GAFF` affects only `run`.

`setup` registers repository hooks but can fail on missing user hooks or other configuration. `doctor` requires user hooks even with guarded repository starts. Merge the `hooks` object from `.claude/settings.local.json`, written by `gaff init --host claude-code`, into `~/.claude/settings.json` to satisfy doctor's Claude Code hook check. Preserve existing settings and hooks; gaff cannot write this user file.

rig invokes `gaff hook` with `GAFF_HOST=generic` and `GAFF_PROFILE`. Profiles require `transitions.agent_may_set`; unconfigured gaff does nothing. Exit `2` refuses calls or stops, giving reasons on stderr. `Bash`/`command` guards cover rig's `bash`; other tool guards do not. Context arrives on stdout only at session start.

gaff hook agents invoke `kersh run NAME --context-file -` with cleared environment and stripped `PATH`, reading final verdicts from stdout.

## Host and diagnostics

`host` runs in the foreground, starting a missing session server. `service install` writes and loads `kersh-host` for startup now and at login. Changed text, including the executable path, replaces the unit and restarts the host; identical text only loads an unloaded unit. `service stop` removes it while sessions continue. launchd uses `~/Library/LaunchAgents`; systemd uses `$XDG_CONFIG_HOME/systemd/user`, default `~/.config/systemd/user`.

With auto-start enabled, writes and `ps --follow` start a missing host; `ps`, `events` and `screen` can read without it. Failed or absent installed units use the configured manager's one-shot startup.

A masked systemd unit needs `systemctl --user unmask kersh-host.service`. Both systemd routes require a user manager; log in to start one if absent. Alternatively, `service_manager: none` in `config.yml` permits detached startup but refuses persistent installation.

`doctor` requires kersh/gaff on the login `PATH` and user hooks for detected harnesses. Without writes, it checks host/server versions, service status, per-mode guards and optional integrations: zettel memory, almanac skills, tisket tasks/plans and tundish delivery.

`doctor --json` reports `area`, `check`, `state`, `required` and `detail`. Only missing required checks cause exit `1`. Stop older hosts; update older CLIs. The host captures login variables once; changes require a host restart and new session.

## Output

Results use stdout; errors use stderr. `--json` emits JSON-lines objects matching `Client` methods; each has a command. `run` defaults to `--output text`: the complete final answer. `check --json` ends with `kind`, `agents`, `problems`, `ok`, `roots`; roots run nearest outward.

`run --output jsonl` emits `init`, `turn`, `text`, `tool`, `tool_result`, then `result` with answer text or an error. Tool-result status is `success`, `error` or `refused`; preflight refusal emits only `result`.

| Exit | Meaning |
| --- | --- |
| `0` | Success; includes empty lists. |
| `1` | Refused `send` outside a running interactive session; `screen` without a screen; unknown session; refused profile; missing run input; agent absent from all stores in `show`, `render` or `run`; other execution failures. |
| `2` | Wrong option value; agent absent from all stores in `start`; interactive rig; other parsing/usage errors. |
| `3` | Group limit reached. |

## MCP

An MCP client launches `kersh serve` and owns its stdio. Each line is one JSON-RPC message. Tool results contain JSON-lines text; failures set `isError`.

| Tools | Arguments |
| --- | --- |
| `kersh_ps` | Optional `ids`, `state`. |
| `kersh_start` | Start fields below; agent, harness or runtime required. |
| `kersh_stop`, `kersh_restart`, `kersh_screen` | `id`. |
| `kersh_resume` | `id`; optional `prompt`, `max_running`. |
| `kersh_send` | `id`; optional `text`, `keys` (array of strings), `no_enter`. |
| `kersh_events` | `id`; optional `since`, default `0`. |
| `kersh_agent_list`, `kersh_runtime_list`, `kersh_harness_list` | None. |
| `kersh_agent_show`, `kersh_runtime_show` | `name`. |
| `kersh_setup` | `harness`. |

MCP omits `rm`, `attach`, `doctor` and `run`. Start offers `rig`, `claude-code` and `codex`; setup offers the latter two. Start uses underscored CLI names: `prompt` contains text, `labels`/`env` are objects, `harness_flags` an array. `cwd` defaults to the server's directory; headless mode requires `prompt`.

Wait for numbered responses. `notifications/initialized` gets no response; send request `2` next. Replace `SESSION_ID` with the start response's text-object ID. Repeat screen/status calls for progress.

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"project-client","version":"1.0.0"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kersh_start","arguments":{"harness":"claude-code","cwd":"/path/to/project"}}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kersh_screen","arguments":{"id":"SESSION_ID"}}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"kersh_ps","arguments":{"ids":["SESSION_ID"]}}}
{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"kersh_stop","arguments":{"id":"SESSION_ID"}}}
```

Request `2` returns this framing; `...` abbreviates session text:

```json
{"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"{\"schema\":1,\"id\":\"b53e98684ba6\",...}"}]}}
```

## REST

The host serves HTTP/1.1 on `host.sock`, without TCP. The `0700` state directory controls access; application authentication is absent. Bodies match CLI JSON objects; lists are arrays; errors contain `code`. `GET /openapi.json` supplies schemas.

| Method | Route | Result |
| --- | --- | --- |
| GET | `/v1/version`, `/v1/harnesses`, `/v1/runtimes`, `/v1/runtimes/{name}` | Version/schema or requested entries. |
| GET, POST | `/v1/sessions` | List records, or start (`201`). |
| GET, DELETE | `/v1/sessions/{id}` | Record, or delete (`204`). |
| POST | `/v1/sessions/{id}/stop`, `/v1/sessions/{id}/resume`, `/v1/sessions/{id}/restart` | Record. |
| POST | `/v1/sessions/{id}/send`, `/v1/sessions/{id}/held-return`, `/v1/sessions/{id}/capture` | No content (`204`). |
| GET | `/v1/sessions/{id}/events`, `/v1/sessions/{id}/screen` | Events array or screen object. |
| GET | `/v1/changes` | Records, then changes as NDJSON. |
| POST | `/v1/mux/restart` | Records array. |
| POST | `/v1/launches` | Pre-resolved library launch (`201`). |

Session lists accept comma-separated `ids` and `state`; events accept `since`. Start requires absolute `cwd`; remaining fields match MCP, plus optional `size: {cols, rows}`. Resume accepts `{prompt, max_running}`; send accepts `{text, keys, no_enter}`; `keys` is an array of strings. `held-return` runs the pane wrapper's Return action.

Requests and responses use `kersh-schema`/`kersh-version` for protocol/build (schema `3`). Missing schema defaults to the host's; linked clients reject mismatches. Hosts reject mismatches before handling with `400`, naming supplied versions. Missing sessions return `404`, full groups `409`, execution failures `500`.

Using curl and jq with a running host:

```sh
set -eu
socket="${XDG_STATE_HOME:-$HOME/.local/state}/kersh/host.sock"
body=$(jq -n --arg cwd "$PWD" '{harness:"claude-code",cwd:$cwd}')
record=$(curl --fail --silent --show-error --unix-socket "$socket" -H 'Content-Type: application/json' -H 'kersh-schema: 3' --data "$body" http://kersh/v1/sessions)
id=$(printf '%s\n' "$record" | jq -er .id)
curl --fail --silent --show-error --unix-socket "$socket" "http://kersh/v1/sessions/$id/screen"
curl --fail --silent --show-error --unix-socket "$socket" "http://kersh/v1/sessions/$id"
curl --fail --silent --show-error --unix-socket "$socket" -X POST "http://kersh/v1/sessions/$id/stop"
```

Missing curl/jq or a failed request stops the block.

## Terminal UI and memory

`~/.config/kersh/keys.yml` changes these default `tui` bindings and help:

| Keys | Command |
| --- | --- |
| `j`, Down / `k`, Up | `next-session` / `previous-session` |
| Home / End | `first-session` / `last-session` |
| `s` / `x` | `start` / `stop` |
| `r` / `R` | `resume` / `restart` |
| `a`, Return | `attach` |
| `i` / `d` | `send` / `remove` (ended sessions) |
| `v` / `g` | `view-screen` / `refresh` |
| `?` / `q` | `help` / `quit` |

YAML requires `format: 1`; optional `preset` accepts `default` or `emacs`. Sections map quoted keys to commands; `unbound` removes bindings. The table gives `list` commands:

```yaml
format: 1
preset: default
list:
  "C-x C-c": quit
  "q": unbound
attach: {}
form: {}
editor: {}
```

Attachment runs a foreground child; `Ctrl-]` returns to the list. Building with `--no-default-features` omits the TUI.

`memories` calls `zettel note list --format json` for tags `agent-memory` and `agent-memory-processed`, without opening note files. Its context block is capped at 4,000 bytes; `--root` overrides `memory.root`. Missing zettel exits `1`.
