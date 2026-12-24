```json {filename="claude-stream.jsonl"}
{"type":"system","subtype":"hook_started","hook_event":"SessionStart","hook_id":"h1","hook_name":"SessionStart:startup","session_id":"SESSION_ID","uuid":"e1"}
{"type":"system","subtype":"hook_response","hook_event":"SessionStart","hook_id":"h1","hook_name":"SessionStart:startup","exit_code":0,"outcome":"success","output":"","stdout":"","stderr":"","session_id":"SESSION_ID","uuid":"e2"}
{"type":"system","subtype":"init","session_id":"SESSION_ID","uuid":"e3","cwd":"/work","model":"fake-model","permissionMode":"default","tools":["Bash"]}
{"type":"assistant","message":{"id":"m1","type":"message","role":"assistant","model":"fake-model","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo test"}}]},"parent_tool_use_id":null,"session_id":"SESSION_ID","uuid":"e4"}
{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"ok","is_error":false}]},"parent_tool_use_id":null,"session_id":"SESSION_ID","uuid":"e5"}
{"type":"assistant","message":{"id":"m2","type":"message","role":"assistant","model":"fake-model","content":[{"type":"text","text":"Resume from the saved findings and inspect the files left by the interrupted task.\nCheck whether the interrupted command changed those files before running it again.\nKeep the original failure output with the findings so the next run can verify that the cause was corrected."}]},"parent_tool_use_id":null,"session_id":"SESSION_ID","uuid":"e6"}
{"type":"rate_limit_event","rate_limit_info":{},"session_id":"SESSION_ID","uuid":"e7"}
{"type":"result","subtype":"success","is_error":false,"result":"Resume from the saved findings and inspect the files left by the interrupted task.\nCheck whether the interrupted command changed those files before running it again.\nKeep the original failure output with the findings so the next run can verify that the cause was corrected.","session_id":"SESSION_ID","uuid":"e8","total_cost_usd":0.41,"num_turns":2}
```

```console
$ cp claude-stream.jsonl "$HOME/claude-stream.jsonl"
```

```text {filename="task.txt"}
Continue from the last result.
```

```console
$ printf exit3 > held-task.txt
$ id=$(kersh start --harness claude-code --env TASK_MODE=review --prompt-file held-task.txt)
$ kersh ps "$id"
ID            STATE    HARNESS      MODE         GROUP       NAME          DIR  PROGRESS
[..]  held  claude-code  interactive  -           -             [..]  exit status 3
$ headless=$(kersh start --harness claude-code --mode headless --prompt-file task.txt)
$ kersh events "$headless" --text --follow
...
result: success[..]
$ replacement=$(kersh start --harness claude-code --prompt-file task.txt)
```
