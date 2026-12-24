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

A new session takes nothing from the old one. A forgotten profile, group or harness flag removes that limit without a message.

Read the old first prompt at the path in `.first_prompt`:

```console
$ kersh ps "$id" --json | jq -r .first_prompt
[..]/prompt-1.md
```

If it is `null`, state the task yourself. Write a new prompt file with the task, surviving findings and an instruction to inspect what the interrupted work left before changing files.

Repeat the command that started the old session, with the same directory, options and flags. Supply the new file with `--prompt-file`. If you no longer have the command, [rebuild it from the record](kersh.md#rebuild-a-start-command).

Set `replacement` to the new ID. [Attach](#attach) or [read events](how-to-run-a-long-task.md#headless-work).

Compare the settings. This example shows an omitted environment setting; no output means the selected settings match:

```console
$ kersh ps "$id" "$replacement" --json | jq -s '
>   map({agent: .agent.name, harness, mode, runtime: .runtime.name,
>        model: .runtime.settings.model, profile: .runtime.settings.profile,
>        env: .runtime.settings.env, tempdir: .runtime.settings.tempdir,
>        group, cwd: .environment.cwd, name, labels, agent_flags})
>   | if length != 2 then error("Expected two session records") else . end
>   | .[0] as $old | .[1] as $new
>   | $old | to_entries[]
>   | select(.value != $new[.key])
>   | {field: .key, old: .value, new: $new[.key]}'
{
  "field": "env",
  "old": {
    "TASK_MODE": "review"
  },
  "new": {}
}
```
