# Agent Instructions

## Commands

The toolchain is pinned in `rust-toolchain.toml`. The suites also need
`missouri` and `gaff` on `PATH`:
`cargo install --locked --git https://github.com/cjohnhanson/missouri` and
`cargo install --locked --git https://github.com/cjohnhanson/gaff`.

| Task | Command |
|------|---------|
| Format and lint, as the commit gate does | `sh scripts/commit-gate.sh` |
| Every suite, as CI does | `sh scripts/test.sh` |
| One unit or integration test | `cargo test --all-features <name>` |
| Help snapshots after a help-text change | `KERSH_UPDATE_SNAPSHOTS=1 cargo test --all-features --test help` |
| TUI snapshots after a screen change, then read the diff | `INSTA_UPDATE=always cargo test --all-features --lib tui::` |
| A build without the TUI | `cargo build --no-default-features` |
| The missouri suite | `cd tests/missouri && missouri run` |
| Install the commit and merge gates in a clone | `gaff init --git` |
| Regenerate the CI workflows after editing `.gaff/gaff.yml` | `gaff init --github` |

## Gates

| Gate | When | Runs |
|------|------|------|
| `commit-gate` | pre-commit | `scripts/commit-gate.sh`: rustfmt, clippy `-D warnings` |
| `merge-gate` | pre-push | `scripts/merge-gate.sh`: `scripts/test.sh` (cargo test, missouri, the seam against a real gaff) |
| `gate` | CI, every pull request | `scripts/merge-gate.sh` through `gaff ci`, then `gaff reviews check` on the head commit |
| `review-gate` | CI, every pull request | `.github/workflows/review-gate.yml`: main's policy judges the note on the head |
| `verify` | CI, every push | the commit gate and `scripts/test.sh` |

`gate.yml` and `verify.yml` are generated from `.gaff/gaff.yml`; `review-gate.yml` is hand-written and reads only main's files.

## Review

`.gaff/gaff.yml` requires one review, `review-code`. Tests and CI run before any reader.

1. Push the branch and open the pull request ready for review. `verify` and the test steps of `gate` are the CI-green signal; `gate` stays red until the note lands.
2. One reader, an agent that did not write the change, reads the CI-green head beside its run against `.agents/skills/review-code/SKILL.md`. It adds a line for each other vendored criterion the change touches: `review-tests`, `review-docs`, `review-deps`, `review-usability`. Add a second reader only for auth, secrets, network exposure, or data loss.
3. Fix every finding that breaks the goal, loses data, breaks execution, or leaves a gate red, with a test that failed first; decline the rest with a reason in the pull request. A new head needs a new round.
4. Write one note on the head (`git notes --ref=reviews append -m '<lines>' <sha>`, which keeps lines already there; lines `signoff[<review>] PASS <sha> <evidence>`), push `refs/notes/reviews`, and rerun `gate` and `review-gate`.
5. Merge with a squash once every required check is green.

Leave `.agents/skills` as almanac vendors it; `almanac sync --check` reports drift.

## Layout

| Path | Contents |
|------|----------|
| `src/cli.rs` | `kersh::cli::main`, the whole command surface (clap) |
| `src/client.rs` | `kersh::Client`, the library API; every method has a command with the same JSON |
| `src/agent.rs`, `src/store.rs` | agent files and their roots |
| `src/model.rs`, `src/tools.rs`, `src/hook.rs`, `src/gaff.rs`, `src/jsonl.rs` | rig, the built-in harness, its gaff governance, and the `kersh run --output jsonl` stream a rig session reads |
| `src/session.rs`, `src/events.rs`, `src/proto.rs` | the session record, the events file, and the `host.sock` protocol (HTTP, the `kersh-schema` header), each with a schema number |
| `src/host/rest.rs` | REST on `host.sock`: the routes, their handlers, and the OpenAPI document (utoipa) served at `/openapi.json` |
| `src/serve.rs` | `kersh serve`, the MCP server on stdio (rmcp); one tool per command an agent can use without a terminal |
| `src/tui/` | `kersh tui` (ratatui, the `tui` feature): the keymap sections over mdstore-core's presets, the app state behind a `Calls` trait, drawing, and TestBackend snapshots |
| `src/host.rs`, `src/wrapper.rs`, `src/mux.rs`, `src/service.rs` | the host (single writer), the pane wrapper and its exit cases, the rmux server and attach client, and how the host and server start |
| `src/host/restoring.rs`, `src/restore.rs` | restore of lost sessions, held panes and RET, screen captures, `restart --mux`; the name-only transcript and rollout checks and the 30-day prune |
| `src/harness.rs`, `src/runtime.rs`, `src/login_env.rs`, `src/guard.rs`, `src/discover.rs` | launch argv and the flag allow-list per harness, runtimes and settings order, the login environment, profile checks, and the process table: Codex conversation discovery and the check that no other harness process runs a conversation |
| `src/client/session_calls.rs`, `src/cli_sessions.rs` | the session calls on `Client` and their commands |
| `src/setup.rs`, `src/memories.rs` | `kersh setup` and `kersh memories` |
| `src/usage.rs`, `tests/usage.rs` | `kersh usage`: Claude Code's own `/usage` report, read with the login environment |
| `tests/sessions.rs`, `tests/fixtures/` | sessions end to end: a real session server on a temp socket, fake `claude` and `codex` scripts, canned streams |
| `tests/restore.rs`, `tests/support/` | restore end to end: `kill -9` of the server, one vanished session, `restart --mux`, on the same kind of harness |
| `tests/rig.rs` | rig end to end through the fake model: `--output jsonl`, the refusal of another harness, rig sessions, their limits and restore |
| `tests/mcp.rs`, `tests/rest.rs` | the front ends end to end on the same harness: MCP over stdio, REST and its OpenAPI document over `host.sock`, and no TCP listener in any process |
| `tests/help.rs`, `tests/snapshots/help/` | `--help` snapshots for every command |
| `tests/missouri/` | state-transition suites; `gaff-runner` holds gaff's hook-agent contract |
| `tests/probes/` | probes of real harnesses; they need network and a signed-in harness, so no gate runs them |

## Principles

- **`kersh run` keeps gaff's contract.** gaff's hook agents run `kersh run <name> --context-file -` with a cleared environment and a stripped `PATH` and read a verdict from stdout; the `gaff-runner` suite holds it, so stdout stays the final text only.
- **kersh knows nothing about cards.** Labels are stored and echoed, never interpreted; no code reads or writes a card.
- **Every `Client` method has a command.** The command prints the same data as JSON lines with `--json`, so anything a linked program can do also works from a shell.
- **rmux stays behind the `Sessions` interface, pinned `=0.10.0`.** An upgrade is its own change with the gate rerun.
- **A request field that changes the effect raises the protocol schema.** A host of the earlier schema ignores a field it does not know and acts on the rest, so a new field such as a send's `keys` gets `PROTOCOL_SCHEMA` raised in `src/proto.rs` and the version raised in `Cargo.toml`. The client then refuses a running host of the earlier schema before it sends anything, the host refuses a request of the earlier schema, and `kersh doctor` reports the version mismatch. The refusal tells the older side what to do: against an older host, stop it; against a newer host, update this kersh, because a stopped newer host can come back as an older one. `HostLock::newer_than_this` decides, by version and then by schema. A field that changes nothing for a host that drops it, such as a display hint, keeps the schema.
- **Every front end calls the same core.** `kersh serve`, REST on `host.sock`, and `kersh tui` call `Client` or the host's own methods, and answer the command's `--json` shapes. Nothing listens on TCP; `tests/rest.rs` holds it.
- **No credential code.** `claude-code/<model>` uses the Claude CLI's own sign-in, and rig's Anthropic provider reads its API key from the environment. Keep credential storage, creation, encryption, and enforcement out of kersh.
- **Sessions start from the login environment.** The host captures it once; the server, every pane, and every harness start from it, never from the caller's environment.
- **Tests use fixtures.** No test, probe, or capture reads a real card, note, queue, or transcript; probes read ids and event types only.

## External references

| Need | File |
|------|------|
| User docs | `README.md`, `docs/kersh.md` |
| Probe results the session code relies on | `tests/probes/RESULTS.md` |
