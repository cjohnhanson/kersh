<!-- metadata
title: "Recover a session"
description: "Find the interruption and continue a saved conversation."
type: how-to
-->
# Recover a session

Use the original account and state directory, with kersh, the harness and jq installed. Inspect files that interrupted tools may have changed. Find the session with `kersh ps`; names can repeat, so check its directory and ID.

```sh
id=SESSION_ID
```

| State or harness | Response |
| --- | --- |
| `running`, interactive pane visible | [Attach](#attach). |
| `running` or `lost`, interactive pane missing | [Restore the pane](#restore-the-pane). |
| `held` or `ended`, interactive | [Resume the conversation](#resume-the-conversation). |
| Held pane offering Return | [Resume the conversation](#resume-the-conversation). |
| Headless, except rig | [Continue headless work](#continue-headless-work). |
| rig, or missing conversation | [Start a new session](#start-a-new-session). |

## Attach

```sh
kersh attach "$id"
```

Check the conversation before giving instructions. `Ctrl-]` detaches.

## Restore the pane

Before restarting the host or running `restart --mux`, check the saved runtime's resume prompt:

```console
$ kersh ps "$id" --json | jq -r .runtime.settings.resume_prompt
null
```

Restoration sends a `resume_prompt` immediately, so work starts before attachment; without one (`null`), the session waits at its prompt.

Set `restore: true` in `~/.config/kersh/config.yml`. Then [restart the host](how-to-refresh-the-environment.md#restart-the-host). If no host runs, start it in another terminal:

```sh
kersh host
```

Attach without running `resume`:

```sh
kersh attach "$id"
```

## Resume the conversation

Read the failure:

```console
$ kersh ps "$id"
ID            STATE    HARNESS      MODE         GROUP       NAME          DIR  PROGRESS
[..]  held  claude-code  interactive  -           -             [..]  exit status 3
$ kersh screen "$id"
...
[kersh] held: exit status 3. [..]
...
```

Correct the cause, then resume and attach. A resumed session keeps its original environment and settings. A login-environment or preset correction needs a [new session](#start-a-new-session). Stop any other process holding the conversation first. Use `resume` rather than Return, which can repeat the first prompt.

```console
$ kersh resume "$id"
[..]
```

```sh
kersh attach "$id"
```

## Continue headless work

Set `headless` to its ID. If running, follow events until it ends:

```sh
headless=SESSION_ID
```

```console
$ kersh events "$headless" --text --follow
...
result: success, $0.41
```

Correct any failure. Save the last sequence number:

```console
$ since=$(kersh events "$headless" | jq -s 'map(.seq) | max // 0')
```

Write the continuation in a new `continue.txt`; keep the original `task.txt`:

```text {filename="continue.txt"}
Continue from the last result.
```

```console
$ kersh resume "$headless" --prompt-file continue.txt
[..]
$ kersh events "$headless" --since "$since" --text --follow
...
result: success, $0.41
```

`--since` excludes earlier events. `--text` shows progress; its summaries truncate answers after 200 characters and flatten line breaks. Print the complete Claude Code continuation:

```console
$ kersh events "$headless" --since "$since" | jq -r 'select(.kind=="result").raw.result'
Resume from the saved findings and inspect the files left by the interrupted task.
Check whether the interrupted command changed those files before running it again.
Keep the original failure output with the findings so the next run can verify that the cause was corrected.
```

## Start a new session

First read the old settings:

```sh
kersh ps "$id" --json | jq '{agent: .agent.name, group, harness, mode, cwd: .environment.cwd, settings: .runtime.settings}'
```

Copy its agent, profile, group, harness and mode into `start`; nothing transfers automatically. Omitting the profile or group loses its guard or limit. Replace capitals with saved values; omit `AGENT`, `--profile` or `--group` only when its value is null. Use the saved working directory.

The first prompt is in `<state directory>/sessions/ID/prompt-1.md`; see [Storage](kersh.md#storage). Read it and put its task and surviving findings after this instruction in `recover-plan.txt`:

```text {filename="recover-plan.txt"}
Read the task and findings below. Explain your understanding and propose a plan. Make no changes. Wait for my instruction to continue.
```

Start with the saved mode:

```sh
replacement=$(kersh start AGENT --profile PROFILE --group GROUP --harness HARNESS --mode MODE --cwd DIRECTORY --prompt-file recover-plan.txt)
```

If the saved mode is interactive, attach and judge the plan:

```sh
kersh attach "$replacement"
```

Press `Ctrl-]` to detach, then continue:

```sh
printf '%s\n' 'Continue with the plan.' | kersh send "$replacement"
```

If the saved mode is headless, wait for completion and read the plan from the [answer field for your harness](kersh.md#sessions):

```sh
kersh events "$replacement" --follow
```

After approving the plan, write `continue.txt`. For rig, append the task, findings and approved plan.

```text {filename="continue.txt"}
Continue with the approved plan.
```

For Claude Code, Codex or agy, continue with:

```sh
kersh resume "$replacement" --prompt-file continue.txt
```

rig cannot resume or receive `send`. Start another headless session with the saved settings:

```sh
replacement=$(kersh start AGENT --profile PROFILE --group GROUP --harness rig --mode headless --cwd DIRECTORY --prompt-file continue.txt)
```
