<!-- metadata
title: "Run a long task"
description: "Leave a task running, inspect it later and stop its processes."
type: how-to
-->
# Run a long task

Leave a task running and return to inspect its progress or give it more instructions.

You need kersh and signed-in Claude Code in your project directory, plus jq to extract the answer. Use interactive mode for conversation, or headless mode for a prepared task with an event stream. Headless sessions accept neither attachment for interaction nor `send`. The examples use Claude Code directly; to include an agent's instructions, put its name after `start` and keep the explicit harness and mode. kersh stores prompts and the complete login environment on disk; see [stored session data](kersh.md#storage).

In either mode, `--name` helps you find a session in `kersh ps` from a new terminal. Names can repeat; check the directory and ID. For `held` or `lost`, use [Recover a session](how-to-recover-a-session.md).

Write your task in `task.txt`, using another name if that file already holds work:

```text {filename="task.txt"}
Inspect this project's test failures. Explain the cause before changing files.
```

## Interactive work

```console
$ id=$(kersh start --harness claude-code --mode interactive --name test-failures --prompt-file task.txt)
$ kersh ps "$id"
ID            STATE    HARNESS      MODE         GROUP       NAME          DIR  PROGRESS
[..]  running  claude-code  interactive  -           test-failures  [..]
```

Attach to read the conversation:

```sh
kersh attach "$id"
```

Press `Ctrl-]` to leave, then use the same command to return.

To send instructions from that terminal, save them in `next.txt`:

```text {filename="next.txt"}
Report your current findings before continuing.
```

```console
$ kersh send "$id" --prompt-file next.txt
sent to [..]
```

## Headless work

For a prepared task, start headless instead and follow its events:

```console
$ headless=$(kersh start --harness claude-code --mode headless --name test-report --prompt-file task.txt)
$ kersh events "$headless" --text --follow
...
result: success, $0.41
```

The final line can be exactly `result: success, $0.41`, including the comma and cost. `--text` shows progress; its summaries flatten line breaks and truncate answers after 200 characters. Print the complete Claude Code answer:

```console
$ kersh events "$headless" | jq -r 'select(.kind=="result").raw.result'
The test command completed without failures, so there is no failing assertion to diagnose.
The current results do not explain the earlier failure; compare its command and environment with this run.
No files were changed. Keep the earlier failure output so its cause can be investigated.
```

An ended headless session has no screen, but its events remain readable.

## Stop

The headless task above ended normally and needs no `stop`; even calling `stop` leaves its reason unchanged:

```console
$ kersh ps "$headless" --json | jq -r .reason
exit status 0
```

Stop the interactive session. For a headless task that is still running, set `id=$headless` first:

```console
$ kersh stop "$id"
[..]
$ kersh ps "$id" --json | jq -r .reason
stopped
```

Exit zero and `ended` can leave a process running. `stop` reports its process group on stderr and in `reason`. Headless `PROGRESS` keeps the last event instead. kersh checks that the group exists and the machine has not rebooted; another program can reuse the number. Replace `N` with that number to inspect what remains:

```sh
ps -axo pgid,pid,user,command | awk '$1 == N'
```

Compare each listed command and user with the session. If they all match, use the reported `kill -- -N` command; otherwise, leave the group alone. If the process ignores it:

```sh
kill -KILL -- -N
```

If kersh reports uncertainty without a group number, identify the process before terminating it. For a session ended by `stop`, repeat the `reason` check until it says `stopped`.

Use `kersh resume "$id"` to continue a stopped interactive session. Headless continuation needs a new prompt file; follow [Recover a session](how-to-recover-a-session.md).
