<!-- metadata
title: "Upgrade kersh"
description: "Replace the installed build and reconcile the host and session server."
type: how-to
-->
# Upgrade kersh

Update kersh, its host and its session server, then return to your conversations.

You need the source checkout at your selected revision, Rust 1.88 or newer, jq and the account running your sessions. If the host is newer than the CLI, update the CLI rather than replacing the host with an older build. Save unfinished inputs before replacing the session server; restoration cannot finish interrupted tools.

## Record the current state

```console
$ kersh --version
kersh 0.9.0
$ kersh ps
ID            STATE    HARNESS      MODE         GROUP       NAME          DIR  PROGRESS
[..]  running  claude-code  interactive  -           -             [..]
$ kersh doctor 2>&1 | grep '  host  '
ok             host     host: pid [..], kersh 0.9.0
ok             host     session server: pid [..], kersh 0.9.0, rmux wire 8
```

Record session IDs and both host lines, including their PIDs. `doctor` can exit `1` for missing gaff hooks even when versions agree; those hooks are not prerequisites for this upgrade.

Before restarting the host or running `restart --mux`, check each session with `kersh ps ID --json | jq -r .runtime.settings.resume_prompt`: restoration sends a saved prompt immediately, so work starts before attachment; without one, the session waits at its prompt.

## Install and restart

Install from your checkout:

```sh
cargo install --locked --path .
```

If an installed service's executable path changed, reinstall it first. This replaces the unit and restarts the host:

```sh
kersh service install
```

Otherwise, use the [host restart procedure](how-to-refresh-the-environment.md#restart-the-host) for your launchd service, systemd user service or unmanaged host. Skip service installation with `service_manager: none`.

In every upgrade, replace the session server:

```console
$ kersh restart --mux
[..]
```

This lists session IDs, including ended sessions; the list alone does not establish that their conversations resumed.

## Verify

```console
$ kersh --version
kersh 0.9.0
$ kersh doctor 2>&1 | grep '  host  '
ok             host     host: pid [..], kersh 0.9.0
ok             host     session server: pid [..], kersh 0.9.0, rmux wire 8
$ kersh ps
ID            STATE    HARNESS      MODE         GROUP       NAME          DIR  PROGRESS
[..]  running  claude-code  interactive  -           -             [..]
```

Compare both PIDs with the recorded ones: the host PID and session-server PID must each have changed. Two builds can report the same version, so matching versions alone do not prove replacement. Your versions may differ from `0.9.0`; confirm that the CLI, host and server agree. Return to each previously running conversation, using [Recover a session](how-to-recover-a-session.md) for held or lost sessions.
