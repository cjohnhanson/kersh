<!-- metadata
title: "What is kersh?"
description: "How agents, harnesses and persistent sessions fit together."
type: explanation
-->
# What is kersh?

An agent file defines a job. A harness calls a model and runs tools. A session keeps that harness in a terminal pane with a record that survives terminal visits.

A session is interactive or headless. An interactive session provides a screen to read; its conversation turns stay only in the harness's own conversation file, and `kersh events` prints nothing. A headless session records events and a final result line. After it ends, its events remain readable but it has no screen.

These are separate choices. A reusable reviewer can run once through rig, kersh's built-in harness, and print its answer to your shell. A Claude Code conversation can run in a persistent session without an agent file. An agent file can also supply instructions to a session.

A runtime collects execution settings such as the harness, mode and model. It lets several agents share those settings without putting their jobs in the same file. A group limits how many sessions can run together; it does not define what they do.

## The host and the pane

One host per user writes session records. It serializes changes so simultaneous clients do not write conflicting records. The session server, a separate rmux process, owns the terminal panes. The harness runs inside its pane rather than inside the terminal you used to start it.

Detaching disconnects your terminal from the pane. The harness can continue working or wait for input while you are away. Stopping asks it to end and closes the pane. Those operations have different purposes: closing your view does not mean abandoning the task.

The command line, terminal UI, MCP server and REST socket use the same core operations. They can inspect and control the same sessions. Attachment needs a terminal; a program reads an interactive session's screen or a headless session's events, and either mode's session record.

## What survives a failure

If the host stops, the separate session server and harnesses can continue. Status, events and screen reads can work without the host. A later operation that needs a writer can start another host.

Losing the session server also loses its panes. The host looks for missing panes at startup and while running, then attempts restoration unless configuration disables it. An interactive Claude Code, Codex or agy conversation can resume when its saved conversation is available. Other sessions can return as held panes awaiting a decision.

Restoration preserves the pane's directory, size and saved environment. The last screen capture appears above the restored harness, followed by a restoration message. That capture is a view of the past; it is not proof that an interrupted tool completed. The conversation can survive while the operation it described remains unfinished.

A held session retains evidence of its failure instead of disappearing immediately. A lost session has no recorded exit explaining the disappearance. If another process already runs the same conversation, kersh holds restoration to avoid concurrent copies.

## Why a changed login variable does not appear

The host captures a fresh interactive login shell's environment once at startup. For zsh, that includes `.zshrc` and `/etc/zshrc`. If interactive login capture fails, the host logs the failure and tries a plain login shell. The terminal invoking a session does not supply its environment.

Changing a shell configuration file therefore leaves the host's captured values unchanged. Restarting the host changes the values available to new sessions. Existing sessions retain their saved launch environment, including after a pane restart or resume.

## What remains on disk

Session records hold identity, execution settings and the reason for a stop or failure. When reading a headless record, kersh adds the latest event summary as `progress` if events exist; it does not store that field in the record. Prompt files retain input, screen captures retain views of interactive panes, and headless event logs retain output and the result line. Interactive conversation turns remain in the harness's own file. A requested temporary directory stays with its session instead of disappearing when you detach.

The saved login and launch environments include complete variable sets, which can contain credentials. Filesystem permissions restrict access, but do not remove those values from disk. The [storage reference](kersh.md#storage) gives paths and permissions for backup and deletion decisions.

The host prunes ended sessions 30 days after they ended, including their events, captures and temporary directories. Held and lost sessions remain. The harness's own conversation files have a separate lifetime; a kersh record cannot replace a missing conversation.
