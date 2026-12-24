<!-- metadata
title: "Your first session"
description: "Start an interactive session, leave its pane and return to it."
type: tutorial
-->
# Your first session

Start a Claude Code conversation, leave it running while you return to your shell, then open the same conversation again.

You need [installed kersh](../README.md#installation), Claude Code and a terminal in your project directory; for Codex or agy, select your harness with [`--harness codex` or `--harness agy`](kersh.md#sessions). This session uses Claude Code directly, so you don't need an agent file. Claude Code uses your account's usage allowance or billing. kersh saves prompts and complete environments on disk, including possible credentials; read [storage and permissions](kersh.md#storage) before starting.

## Sign in

Open Claude Code:

```sh
claude
```

Complete its [sign-in prompts](https://code.claude.com/docs/en/quickstart#step-2-start-your-first-session) if requested. Enter `/exit` to return to your shell before starting kersh.

## Start and inspect

Start a session and capture its 12-character ID in a shell variable. Use that ID in the following commands to keep working with the same session.

```console
$ id=$(kersh start --harness claude-code)
$ kersh ps "$id"
ID            STATE    HARNESS      MODE         GROUP       NAME          DIR  PROGRESS
[..]  running  claude-code  interactive  -           -             [..]
```

## Enter and leave the pane

Attach from your terminal:

```sh
kersh attach "$id"
```

At the Claude Code prompt, enter `Reply with hello. Do not use tools.` Read its answer, then press `Ctrl-]` to return to your shell. Detaching leaves the session running, which you can confirm with:

```console
$ kersh ps "$id"
ID            STATE    HARNESS      MODE         GROUP       NAME          DIR  PROGRESS
[..]  running  claude-code  interactive  -           -             [..]
```

Return to the pane:

```sh
kersh attach "$id"
```

The same conversation remains there. Press `Ctrl-]` again to leave it.

## Stop

Stop the session when you've finished, then check that its processes have stopped:

```console
$ kersh stop "$id"
[..]
$ kersh ps "$id"
ID            STATE    HARNESS      MODE         GROUP       NAME          DIR  PROGRESS
[..]  ended  claude-code  interactive  -           -             [..]  stopped
```

The session has stopped when `PROGRESS` says `stopped`. If it reports a remaining process, follow [the stop procedure](how-to-run-a-long-task.md#stop).
