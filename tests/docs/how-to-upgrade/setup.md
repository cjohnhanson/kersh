```yaml {filename="host-config.yml"}
service_manager: none
```

```console
$ mkdir -p "$HOME/.config/kersh" && cp host-config.yml "$HOME/.config/kersh/config.yml"
$ id=$(kersh start --harness claude-code)
$ kersh ps "$id"
ID            STATE    HARNESS      MODE         GROUP       NAME          DIR  PROGRESS
[..]  running  claude-code  interactive  -           -             [..]
```
