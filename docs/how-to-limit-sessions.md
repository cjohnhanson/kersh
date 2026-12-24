<!-- metadata
title: "Limit concurrent sessions"
description: "Save a runtime and enforce a group's running-session limit."
type: how-to
-->
# Limit concurrent sessions

Save a runtime for repeated use and limit a group to one running session. Once that session stops, you can start another in its place.

You need kersh and signed-in Claude Code in your project directory; for Codex or agy, put `codex` or `agy` in the preset's `harness` field instead. The example uses interactive sessions so the first stays running during the check. Use an unused runtime name and `worker.yml` file, since adding an existing runtime replaces its preset. This example assumes `review-batch` starts empty; existing running sessions count toward a group's limit, so set the number with them in mind.

## Save the runtime

Write `worker.yml`:

```yaml {filename="worker.yml"}
harness: claude-code
mode: interactive
```

```console
$ kersh runtime add worker worker.yml
[..]/runtimes.yml
$ kersh runtime show worker
worker:
  harness: claude-code
  mode: interactive
```

An agent can reuse this preset through its `runtime: worker` field. `kersh run` drops a `profile` named only in a preset; `start` uses it. Changing the preset does not change sessions already running; stop a session and start another to use the new settings. The [runtime reference](kersh.md#runtimes) lists the other fields and their precedence.

## Fill the group

Set the group's limit with the first start. A supplied limit replaces the previous value, even if that value was higher. Omitting `--max-running` reuses the saved limit.

```console
$ id=$(kersh start --runtime worker --group review-batch --max-running 1)
$ kersh start --runtime worker --group review-batch
? 3
kersh: group `review-batch` has 1 of 1 sessions running
```

Exit `3` and the full-group message confirm that kersh refused the second start without launching another session. Reducing a limit does not stop existing sessions; kersh refuses starts while the group is full.

## Release capacity

Stop the first session and check its progress before starting a replacement:

```console
$ kersh stop "$id"
[..]
$ kersh ps "$id"
ID            STATE    HARNESS      MODE         GROUP       NAME          DIR  PROGRESS
[..]  ended  claude-code  interactive  review-batch  -             [..]  stopped
```

If a process remains, finish [stopping it](how-to-run-a-long-task.md#stop) before retrying.

```console
$ id=$(kersh start --runtime worker --group review-batch)
$ kersh ps "$id"
ID            STATE    HARNESS      MODE         GROUP       NAME          DIR  PROGRESS
[..]  running  claude-code  interactive  review-batch  -             [..]
```

The replacement occupies the group's single running slot. Resuming a non-running session checks the same limit.
