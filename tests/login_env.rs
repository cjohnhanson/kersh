//! The login environment from a fake login shell. Each shell reads one
//! directory into `PATH` as a login shell and another only as an
//! interactive one, as zsh reads `/etc/zprofile` and `/etc/zshrc`; the Nix
//! installer on macOS puts its profile in `/etc/zshrc`.

#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

fn write_exe(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A shell that adds `/login-dir` to `PATH` for `-l` and `/rc-dir` for
/// `-i`, then runs `/bin/sh` on the rest. `on_interactive` runs first when
/// `-i` is given, so a test can make the interactive start fail.
fn fake_shell(dir: &Path, on_interactive: &str) -> std::path::PathBuf {
    let shell = dir.join("loginsh");
    write_exe(
        &shell,
        &format!(
            "#!/bin/sh\n\
             login=; interactive=\n\
             while :; do case \"$1\" in -l) login=1; shift;; -i) interactive=1; shift;; *) break;; esac; done\n\
             [ -n \"$login\" ] && PATH=\"/login-dir:$PATH\"\n\
             if [ -n \"$interactive\" ]; then {on_interactive}\n PATH=\"/rc-dir:$PATH\"; fi\n\
             export PATH\n\
             exec /bin/sh \"$@\"\n"
        ),
    );
    shell
}

fn path_of(vars: &[(String, String)]) -> String {
    vars.iter()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.clone())
        .unwrap_or_default()
}

fn entry() -> Vec<String> {
    vec![env!("CARGO_BIN_EXE_kersh").to_owned()]
}

#[test]
fn the_capture_reads_what_an_interactive_login_shell_sets() {
    let dir = tempfile::tempdir().unwrap();
    let shell = fake_shell(dir.path(), ":");
    let vars = kersh::login_env::capture_with(&shell, &entry()).unwrap();
    let path = path_of(&vars);
    assert!(path.contains("/login-dir"), "{path}");
    assert!(path.contains("/rc-dir"), "{path}");
}

#[test]
fn an_interactive_start_that_fails_falls_back_to_the_login_shell() {
    let dir = tempfile::tempdir().unwrap();
    // An rc file that hands the shell to a program that needs a terminal.
    let shell = fake_shell(dir.path(), "exit 1;");
    let vars = kersh::login_env::capture_with(&shell, &entry()).unwrap();
    let path = path_of(&vars);
    assert!(path.contains("/login-dir"), "{path}");
    assert!(!path.contains("/rc-dir"), "{path}");
}

/// An interactive shell with job control stops itself (SIGTTIN) when it
/// shares a terminal with a background process group, as a host started
/// in the background of a terminal does. The capture starts the shell in
/// a session of its own: it leads its own process group and has no
/// controlling terminal.
#[test]
fn the_interactive_shell_runs_in_a_session_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let shell = fake_shell(
        dir.path(),
        "[ \"$(ps -o pgid= -p $$ | tr -d ' ')\" = \"$$\" ] || exit 1; \
         case \"$(ps -o tty= -p $$ | tr -d ' ')\" in '?'|'??') ;; *) exit 1;; esac;",
    );
    let vars = kersh::login_env::capture_with(&shell, &entry()).unwrap();
    let path = path_of(&vars);
    assert!(path.contains("/rc-dir"), "{path}");
}
