```json {filename="claude-stream.jsonl"}
{"type":"system","subtype":"hook_started","hook_event":"SessionStart","hook_id":"h1","hook_name":"SessionStart:startup","session_id":"SESSION_ID","uuid":"e1"}
{"type":"system","subtype":"hook_response","hook_event":"SessionStart","hook_id":"h1","hook_name":"SessionStart:startup","exit_code":0,"outcome":"success","output":"","stdout":"","stderr":"","session_id":"SESSION_ID","uuid":"e2"}
{"type":"system","subtype":"init","session_id":"SESSION_ID","uuid":"e3","cwd":"/work","model":"fake-model","permissionMode":"default","tools":["Bash"]}
{"type":"assistant","message":{"id":"m1","type":"message","role":"assistant","model":"fake-model","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo test"}}]},"parent_tool_use_id":null,"session_id":"SESSION_ID","uuid":"e4"}
{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"ok","is_error":false}]},"parent_tool_use_id":null,"session_id":"SESSION_ID","uuid":"e5"}
{"type":"assistant","message":{"id":"m2","type":"message","role":"assistant","model":"fake-model","content":[{"type":"text","text":"The test command completed without failures, so there is no failing assertion to diagnose.\nThe current results do not explain the earlier failure; compare its command and environment with this run.\nNo files were changed. Keep the earlier failure output so its cause can be investigated."}]},"parent_tool_use_id":null,"session_id":"SESSION_ID","uuid":"e6"}
{"type":"rate_limit_event","rate_limit_info":{},"session_id":"SESSION_ID","uuid":"e7"}
{"type":"result","subtype":"success","is_error":false,"result":"The test command completed without failures, so there is no failing assertion to diagnose.\nThe current results do not explain the earlier failure; compare its command and environment with this run.\nNo files were changed. Keep the earlier failure output so its cause can be investigated.","session_id":"SESSION_ID","uuid":"e8","total_cost_usd":0.41,"num_turns":2}
```

```console
$ cp claude-stream.jsonl "$HOME/claude-stream.jsonl"
```

