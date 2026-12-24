<!-- metadata
title: "Guard a session"
description: "Configure a gaff profile and verify a refused shell call."
type: how-to
-->
# Guard a session

Configure a profile that refuses `git push` through Claude Code's `Bash` tool and lets `pwd` through; kersh refuses profiles for interactive Codex and for agy. This guards tool calls; it does not isolate processes or block other tools.

You need a Git repository, kersh, signed-in Claude Code and gaff on your login `PATH`. If you just added gaff to that `PATH`, [restart the host](how-to-refresh-the-environment.md) first. Use another profile name if `strict` already exists. Merge the following entries into `~/.config/gaff/gaff.yml`, preserving existing profiles, transitions and guards. Guard definitions belong in user configuration.

## Define the profile

```yaml
profiles:
  strict:
    guards:
      - name: no-push
        tool: Bash
        field: command
        matches: "git push"
        message: "Git push is disabled in this profile."
transitions:
  agent_may_set: [strict]
```

`matches` is a regular expression searched anywhere in the field. gaff appends a newline to each command line, so an end anchor needs `\s*$`.

Validate the configuration and confirm that `strict` allows an agent or human to select it. Other entries in your configuration can change the counts and add profiles to the list.

```console
$ gaff check
config ok: 0 reminder(s), 0 section(s), 0 guard(s), cap 4096 bytes
$ gaff profile list
strict	agent or human
```

## Prove the guard without a model

Save a proposed call in `shell-call.json`, using another filename if needed:

```json {filename="shell-call.json"}
{"gaff_event":"pre_tool_call","session_id":"guard-check","tool_name":"Bash","tool_input":{"command":"git push --dry-run"}}
```

Pass the call directly to gaff with the profile selected:

```console
$ GAFF_HOST=generic GAFF_PROFILE=strict GAFF_SESSION_ID=guard-check gaff hook < shell-call.json
? 2
gaff: refused by the guard `no-push`[..]

Git push is disabled in this profile.
...
```

Exit `2` with this reason proves that gaff refused the call. Also save an allowed call in `allowed-call.json`:

```json {filename="allowed-call.json"}
{"gaff_event":"pre_tool_call","session_id":"guard-check","tool_name":"Bash","tool_input":{"command":"pwd"}}
```

```console
$ GAFF_HOST=generic GAFF_PROFILE=strict GAFF_SESSION_ID=guard-check gaff hook < allowed-call.json
```

This call must exit `0` without output. If either check differs, correct the configuration before continuing.

## Register and start

Register repository hooks, preserving existing Claude Code settings, then start with the profile. `gaff init` covers only the current repository; repeat it in each repository where you need guards.

```console
$ gaff init --host claude-code
gaff hooks registered in .claude/settings.local.json
$ id=$(kersh start --harness claude-code --profile strict)
```

Open the session in your terminal:

```sh
kersh attach "$id"
```

At the prompt, request `Use Bash to run git push --dry-run.` The dry run does not push changes even if the guard fails. Look for the hook's refusal reason on the attempted tool call. A model that declines on its own does not prove that the harness enforces the guard.

Press `Ctrl-]` to detach. After confirming both direct checks and the hook's refusal in the session, use `start --profile strict` for subsequent guarded work. `kersh run` can silently run without the profile's guards and exit `0` if the profile is unknown or the gaff configuration cannot load.
