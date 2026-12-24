<!-- metadata
title: "Refresh the environment"
description: "Restart the host so new sessions receive changed login variables."
type: how-to
-->
# Refresh the environment

Restart the host after changing your login shell configuration so new sessions receive the changed variables.

You need kersh and a working interactive harness. Existing sessions keep their original environment after a pane restart or stop and resume, so verification requires a new session. Use a harmless variable for the check rather than printing the complete environment.

## Restart the host

Add `export PROJECT_ENV_CHECK=refreshed` to your login shell configuration, preserving its existing contents. For an installed service on macOS, restart the host with:

```sh
launchctl kickstart -k "gui/$(id -u)/kersh-host"
```

For an installed systemd user service on Linux, use:

```sh
systemctl --user restart kersh-host.service
```

If your host is unmanaged, use [the procedure below](#restart-an-unmanaged-host), then return to the verification step.

## Verify a new session

Start a session after restarting the host:

```console
$ id=$(kersh start --harness claude-code)
```

Open its pane:

```sh
kersh attach "$id"
```

Ask the harness to execute `test "$PROJECT_ENV_CHECK" = refreshed` and report its exit status. Observe the tool execution and confirm that it exits `0`; a reply that merely repeats the expected value does not check the environment. Press `Ctrl-]` to detach.

## Restart an unmanaged host

The state directory defaults to `~/.local/state/kersh/`, or `$XDG_STATE_HOME/kersh/` when set. Read the JSON lock, then use jq to extract the PID and inspect the process:

```sh
state_dir="${XDG_STATE_HOME:-$HOME/.local/state}/kersh"
cat "$state_dir/host.lock"
pid=$(jq -er '.pid' "$state_dir/host.lock")
ps -o user=,command= -p "$pid"
```

For example, the complete lock line can be:

```json
{"pid":40848,"entry":["/path/to/kersh"],"version":"0.9.0","schema":3}
```

`entry` is a list of strings that begins the host's command line. For this sample, `ps` shows your account followed by `/path/to/kersh host --state <state directory>`. Confirm that the owner is your account and the command begins with the strings in `entry`, in order, followed by `host --state` and your state directory. A stale lock can name a different process. Only after that match, send `SIGTERM`:

```sh
kill "$pid"
```

Sessions go on while the host is replaced.

With `auto_start: true`, the next `start` launches a host. If auto-start is disabled, run this in another terminal before creating the new session:

```sh
kersh host
```
