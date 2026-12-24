```text {filename="task.txt"}
Continue from the last result.
```

```console
$ printf exit3 > held-task.txt
$ id=$(kersh start --harness claude-code --prompt-file held-task.txt)
$ kersh ps "$id"
ID            STATE    HARNESS      MODE         GROUP       NAME          DIR  PROGRESS
[..]  held  claude-code  interactive  -           -             [..]  exit status 3
$ headless=$(kersh start --harness claude-code --mode headless --prompt-file task.txt)
$ kersh events "$headless" --text --follow
...
result: success[..]
```
