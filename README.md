# kersh

kersh runs agents from Markdown files and keeps agent sessions in terminal panes on macOS and Linux.

## Highlights

- Define an agent's job, model, skill and limits in a file.
- Inspect its prompt before calling a model.
- Leave a Claude Code, Codex or agy session running, then return to its pane.
- Run headless tasks through rig, the built-in harness.

## Installation

Install from source with Rust 1.88 or newer:

```sh
git clone https://github.com/cjohnhanson/kersh.git
cd kersh
cargo install --locked --path .
kersh --version
```

For guarded sessions, install [gaff](https://github.com/cjohnhanson/gaff):

```sh
cargo install --locked --git https://github.com/cjohnhanson/gaff
```

## Example

Sessions save complete environments and prompts, which can contain credentials; read [storage and permissions](https://github.com/cjohnhanson/kersh/blob/main/docs/kersh.md#storage) before starting.

With Claude Code installed and signed in, start a session in your project. For Codex or agy, replace `--harness claude-code` with `--harness codex` or `--harness agy`:

```console
$ id=$(kersh start --harness claude-code)
$ kersh ps "$id"
ID            STATE    HARNESS      MODE         GROUP       NAME          DIR  PROGRESS
[..]  running  claude-code  interactive  -           -             [..]
```

The first command saves the session ID in `id`. [Getting started](https://github.com/cjohnhanson/kersh/blob/main/docs/getting-started.md) covers attachment, detachment and stopping.

## Documentation

- [Your first session](https://github.com/cjohnhanson/kersh/blob/main/docs/getting-started.md)
- [Review a diff](https://github.com/cjohnhanson/kersh/blob/main/docs/how-to-review-a-diff.md)
- [Run a long task](https://github.com/cjohnhanson/kersh/blob/main/docs/how-to-run-a-long-task.md)
- [Limit sessions](https://github.com/cjohnhanson/kersh/blob/main/docs/how-to-limit-sessions.md): presets and a limit on running sessions
- [Guard a session](https://github.com/cjohnhanson/kersh/blob/main/docs/how-to-guard-a-session.md)
- [Recover a session](https://github.com/cjohnhanson/kersh/blob/main/docs/how-to-recover-a-session.md)
- [Refresh the environment](https://github.com/cjohnhanson/kersh/blob/main/docs/how-to-refresh-the-environment.md)
- [Upgrade](https://github.com/cjohnhanson/kersh/blob/main/docs/how-to-upgrade.md)
- [What is kersh?](https://github.com/cjohnhanson/kersh/blob/main/docs/what-is-kersh.md): the host, the session server, what survives a failure and what is stored
- [Command and configuration reference](https://github.com/cjohnhanson/kersh/blob/main/docs/kersh.md), including MCP and REST

Print the reference offline:

```sh
kersh docs
```

`kersh prime` prints an abbreviated command list.

## Contributing

Build instructions and test commands are in [AGENTS.md](https://github.com/cjohnhanson/kersh/blob/main/AGENTS.md). The suites require gaff, missouri and jq on `PATH`.

```sh
cargo install --locked --git https://github.com/cjohnhanson/missouri
sh scripts/commit-gate.sh
sh scripts/test.sh
```

## License

[MIT](https://github.com/cjohnhanson/kersh/blob/main/LICENSE).
