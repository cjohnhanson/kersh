```yaml {filename="strict-profile.yml"}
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

```console
$ mkdir -p "$HOME/.config/gaff" && cp strict-profile.yml "$HOME/.config/gaff/gaff.yml"
```
