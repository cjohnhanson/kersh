//! The docs are tests.
//!
//! Every `$ ` line of every `console` block in README.md and docs/*.md
//! runs against the built kersh, and its output must match the block.
//! Each page runs top to bottom in one environment of `support`: a temp
//! `HOME` and state directory, stand-in harnesses, no service manager.
//!
//! A line runs in `/bin/sh`, so a page can pipe and redirect. A variable
//! that a line assigns at its start, as in `id=$(kersh start ...)`, is
//! set for the lines after it. Standard error joins standard output.
//!
//! In an expected output, `[..]` matches any text in a line, `...`
//! matches any lines, and `[CWD]` is the page's directory. `? 1` before
//! the output is the exit status; without it, the line must exit 0.
//!
//! A session changes while a page reads it. A line that only reads
//! (`kersh ps`, `screen`, `events`) repeats until it matches or its time
//! is over.
//!
//! A fence with `{filename="<path>"}` in its info string is a file the
//! reader writes. It is written when the page reaches it.
//!
//! `tests/docs/<page>/setup.md` holds blocks that run before the page,
//! for examples that assume earlier state, and `tests/docs/<page>/bin/`
//! holds programs the page's `PATH` has.

#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::collections::BTreeMap;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use snapbox::IntoData as _;

/// How long a line that only reads a session may take to match.
const SETTLE: Duration = Duration::from_secs(20);

/// How long any line may run. A line that waits on a session forever fails
/// the page instead of stopping the suite.
const LIMIT: Duration = Duration::from_secs(60);

/// One page runs at a time. An environment writes programs, and on Linux a
/// child that another thread starts meanwhile keeps the file open, so the
/// program does not start: "Text file busy".
static ONE_PAGE: Mutex<()> = Mutex::new(());

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// README.md and every page in docs/, in name order.
fn pages() -> Vec<PathBuf> {
    let mut pages: Vec<PathBuf> = std::fs::read_dir(root().join("docs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
        .collect();
    pages.sort();
    pages.insert(0, root().join("README.md"));
    pages
}

/// One thing a page does.
#[derive(Debug, PartialEq)]
enum Step {
    /// Run a line; expect this status and output.
    Run {
        line: String,
        status: i32,
        output: String,
    },
    /// Write a file.
    Write { path: String, text: String },
}

/// The value of `filename="..."` in a fence's info string.
fn filename(info: &str) -> Option<&str> {
    info.split_once("filename=\"")?
        .1
        .split_once('"')
        .map(|(name, _)| name)
}

/// The steps of a page, in order. A fence ends at a line that starts with
/// its own backticks. A `> ` line continues the command above it. A fence
/// in another form is refused, so no example is skipped without a word.
fn steps(text: &str) -> Vec<Step> {
    let mut steps = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let start = line.trim_start();
        assert!(
            !start.starts_with("~~~") && (start == line || !start.starts_with("```")),
            "a fence starts at the line's first column, with backticks: {line}"
        );
        let info = line.trim_start_matches('`');
        let ticks = &line[..line.len() - info.len()];
        if ticks.len() < 3 {
            continue;
        }
        let body: Vec<&str> = lines
            .by_ref()
            .take_while(|line| !line.starts_with(ticks))
            .collect();
        if let Some(path) = filename(info) {
            steps.push(Step::Write {
                path: path.to_owned(),
                text: body.join("\n") + "\n",
            });
        } else if language(info).eq_ignore_ascii_case("console") {
            steps.extend(runs(&body));
        }
    }
    steps
}

/// The first word of an info string, in every spelling that Markdown
/// renders as that language: "console", " console", "console,x".
fn language(info: &str) -> &str {
    info.split(|c: char| !c.is_alphanumeric())
        .find(|word| !word.is_empty())
        .unwrap_or_default()
}

/// The lines a `console` block runs, each with its expected result.
fn runs(body: &[&str]) -> Vec<Step> {
    let mut runs = Vec::new();
    let mut body = body.iter().peekable();
    while let Some(first) = body.next() {
        let Some(command) = first.strip_prefix("$ ") else {
            assert!(first.is_empty(), "output before the first command: {first}");
            continue;
        };
        let mut line = command.to_owned();
        while let Some(more) = body.next_if(|next| next.starts_with("> ")) {
            line.push('\n');
            line.push_str(&more[2..]);
        }
        let status = body
            .next_if(|next| next.starts_with("? "))
            .map_or(0, |status| status[2..].trim().parse().unwrap());
        let mut output = String::new();
        while let Some(next) = body.next_if(|next| !next.starts_with("$ ")) {
            output.push_str(next);
            output.push('\n');
        }
        runs.push(Step::Run {
            line,
            status,
            output: output.trim_end().to_owned(),
        });
    }
    runs
}

/// The variable a line assigns at its start.
fn assigned(line: &str) -> Option<&str> {
    let (name, _) = line.split_once('=')?;
    let mut chars = name.chars();
    let first = chars.next()?;
    ((first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_'))
    .then_some(name)
}

/// Whether running the line again changes nothing.
fn only_reads(line: &str) -> bool {
    ["kersh ps", "kersh screen", "kersh events"]
        .iter()
        .any(|read| line.starts_with(read))
}

/// The page's environment: kersh and the stand-ins on `PATH`, with the
/// real gaff when this machine has one.
fn environment(page: &Path) -> support::Env {
    let env = support::Env::new();
    let link = |target: &Path, name: &str| {
        std::os::unix::fs::symlink(target, env.bin().join(name)).unwrap();
    };
    link(Path::new(env!("CARGO_BIN_EXE_kersh")), "kersh");
    let path = std::env::var_os("PATH").unwrap_or_default();
    for name in ["gaff", "jq"] {
        if let Some(program) = std::env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find(|program| program.is_file())
        {
            link(&program, name);
        }
    }
    let programs = fixtures(page).join("bin");
    for program in std::fs::read_dir(programs).into_iter().flatten() {
        let program = program.unwrap();
        let text = std::fs::read_to_string(program.path()).unwrap();
        support::write_exe(&env.bin().join(program.file_name()), &text);
    }
    env
}

fn fixtures(page: &Path) -> PathBuf {
    root().join("tests/docs").join(page.file_stem().unwrap())
}

/// Run one page, and return what differs, if anything.
fn run_page(page: &Path) -> Result<(), String> {
    let setup = std::fs::read_to_string(fixtures(page).join("setup.md")).unwrap_or_default();
    let _turn = ONE_PAGE.lock().unwrap_or_else(PoisonError::into_inner);
    let env = environment(page);
    let mut variables = BTreeMap::new();
    for step in steps(&setup)
        .into_iter()
        .chain(steps(&std::fs::read_to_string(page).unwrap()))
    {
        match step {
            Step::Write { path, text } => {
                let outside = path.starts_with('/') || path.split('/').any(|part| part == "..");
                assert!(!outside, "{path} is outside the page's directory");
                let target = env.work().join(path);
                std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                std::fs::write(target, text).unwrap();
            }
            Step::Run {
                line,
                status,
                output,
            } => run_line(&env, &mut variables, &line, status, &output)?,
        }
    }
    Ok(())
}

/// Run one line until it gives the expected status and output.
fn run_line(
    env: &support::Env,
    variables: &mut BTreeMap<String, String>,
    line: &str,
    status: i32,
    output: &str,
) -> Result<(), String> {
    let deadline = Instant::now() + SETTLE;
    loop {
        let result = compare(env, variables, line, status, output, LIMIT);
        if result.is_ok() || !only_reads(line) || Instant::now() > deadline {
            return result.map_err(|difference| format!("$ {line}\n{difference}"));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Run one line once, for at most `limit`.
fn compare(
    env: &support::Env,
    variables: &mut BTreeMap<String, String>,
    line: &str,
    status: i32,
    output: &str,
    limit: Duration,
) -> Result<(), String> {
    let saved = env.root.path().join("variable");
    let name = assigned(line);
    let save = name.map_or(String::new(), |name| {
        format!(
            "; code=$?; printf %s \"${name}\" >'{}'; exit $code",
            saved.display()
        )
    });
    // A file, not a pipe: a process that a line leaves behind can hold its
    // output open.
    let out = env.root.path().join("output");
    let mut run = Command::new("/bin/sh")
        .args(["-c", &format!("exec 2>&1\n{line}{save}")])
        .env_clear()
        .envs(&*variables)
        .env("HOME", env.home())
        .env("SHELL", "/bin/sh")
        .env("XDG_STATE_HOME", env.root.path().join("s"))
        .env("PATH", format!("{}:/usr/bin:/bin", env.bin().display()))
        .env("NO_COLOR", "1")
        .env("COLUMNS", "100")
        .current_dir(env.work())
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(&out).unwrap())
        .process_group(0)
        .spawn()
        .unwrap();
    let started = Instant::now();
    let ended = loop {
        if let Some(ended) = run.try_wait().unwrap() {
            break ended;
        }
        if started.elapsed() > limit {
            support::kill(-i32::try_from(run.id()).unwrap(), "KILL");
            run.wait().unwrap();
            let printed = std::fs::read_to_string(&out).unwrap();
            return Err(format!("still running after {limit:?}\n{printed}"));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    if let Some(name) = name {
        variables.insert(name.to_owned(), std::fs::read_to_string(&saved).unwrap());
    }
    let printed = std::fs::read_to_string(&out).unwrap();
    if ended.code() != Some(status) {
        return Err(format!("expected exit {status}, got {ended}\n{printed}"));
    }
    let mut paths = snapbox::Redactions::new();
    let cwd = env.work().canonicalize().unwrap();
    paths.insert("[CWD]", cwd).unwrap();
    paths.insert("[CWD]", env.work()).unwrap();
    snapbox::Assert::new()
        .redact_with(paths)
        .normalize_paths(false)
        .try_eq(None, printed.trim_end().into_data(), output.into_data())
        .map_err(|difference| difference.to_string())
}

/// Every page's examples match the binary.
#[test]
fn console_examples() {
    let failed: Vec<String> = pages()
        .iter()
        .filter_map(|page| {
            let difference = run_page(page).err()?;
            Some(format!("{}\n{difference}", page.display()))
        })
        .collect();
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

/// Every page's fixtures belong to a page.
#[test]
fn every_fixture_names_a_page() {
    let pages: Vec<PathBuf> = pages().iter().map(|page| fixtures(page)).collect();
    for entry in std::fs::read_dir(root().join("tests/docs"))
        .into_iter()
        .flatten()
    {
        let path = entry.unwrap().path();
        assert!(pages.contains(&path), "{} has no page", path.display());
    }
}

/// Write `text` as a page and run it.
fn try_page(text: &str) -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let page = dir.path().join("no-such-page.md");
    std::fs::write(&page, text).unwrap();
    run_page(&page)
}

#[test]
fn a_page_starts_a_session_and_reads_it_by_its_id() {
    try_page(
        "```text {filename=\"task.txt\"}\nwait\n```\n\n\
         ```console\n\
         $ id=$(kersh start --harness claude-code --prompt-file task.txt)\n\
         $ kersh screen \"$id\"\n\
         fake claude waiting\n\
         \n\
         $ kersh stop \"$id\"\n\
         [..]\n\
         $ kersh ps \"$id\" | sed 1d\n\
         [..]  ended  claude-code  interactive  -           -             [CWD]  stopped\n\
         ```\n",
    )
    .unwrap();
}

#[test]
fn a_wrong_output_fails_the_page() {
    let difference = try_page("```console\n$ echo one\ntwo\n```\n").unwrap_err();
    assert!(difference.contains("$ echo one"), "{difference}");
}

#[test]
fn each_spelling_of_console_runs() {
    for info in ["console", " console", "\tconsole", "Console", "console,x"] {
        let found = steps(&format!("```{info}\n$ false\n```\n"));
        assert_eq!(found.len(), 1, "{info:?}");
    }
    assert!(steps("```text\n$ false\n```\n").is_empty());
}

#[test]
#[should_panic(expected = "a fence starts at the line's first column")]
fn a_tilde_fence_is_refused() {
    steps("~~~console\n$ false\n~~~\n");
}

#[test]
#[should_panic(expected = "a fence starts at the line's first column")]
fn an_indented_fence_is_refused() {
    steps("1. Run it:\n\n   ```console\n   $ false\n   ```\n");
}

#[test]
fn a_wrong_status_fails_the_page() {
    try_page("```console\n$ false\n? 1\n```\n").unwrap();
    try_page("```console\n$ false\n```\n").unwrap_err();
    try_page("```console\n$ true\n? 1\n```\n").unwrap_err();
    try_page("```console\n$ no-such-program\n```\n").unwrap_err();
}

#[test]
fn a_failed_assignment_fails_the_page() {
    try_page("```console\n$ id=$(false)\n```\n").unwrap_err();
}

#[test]
fn a_page_sees_only_its_own_environment() {
    try_page(
        "```console\n\
         $ env | sort | sed 's/=.*//' | grep -Ev '^(_|PWD|SHLVL)$'\n\
         COLUMNS\nHOME\nNO_COLOR\nPATH\nSHELL\nXDG_STATE_HOME\n\
         $ pwd -P\n[CWD]\n\
         ```\n",
    )
    .unwrap();
}

#[test]
#[should_panic(expected = "../x is outside the page's directory")]
fn a_file_above_the_directory_is_refused() {
    let _ = try_page("```text {filename=\"../x\"}\nx\n```\n");
}

/// The file's folder does not exist, and `/dev/null` cannot hold it.
#[test]
#[should_panic(expected = "/dev/null/x is outside the page's directory")]
fn an_absolute_file_is_refused() {
    let _ = try_page("```text {filename=\"/dev/null/x\"}\nx\n```\n");
}

#[test]
#[should_panic(expected = "output before the first command: one")]
fn output_without_a_command_is_refused() {
    steps("```console\none\n$ echo one\n```\n");
}

/// The line's shell and the program below it both end.
#[test]
fn a_line_that_does_not_end_is_stopped() {
    let env = environment(Path::new("endless.md"));
    let line = "echo first; sleep 30 & echo $! >pid; wait";
    let limit = Duration::from_secs(1);
    let difference = compare(&env, &mut BTreeMap::new(), line, 0, "", limit).unwrap_err();
    assert_eq!(difference, "still running after 1s\nfirst\n");
    let pid = std::fs::read_to_string(env.work().join("pid")).unwrap();
    let deadline = Instant::now() + SETTLE;
    loop {
        let state = Command::new("/bin/ps")
            .args(["-o", "stat=", "-p", pid.trim()])
            .output()
            .unwrap();
        let state = String::from_utf8(state.stdout).unwrap();
        if state.is_empty() || state.starts_with('Z') {
            break;
        }
        assert!(Instant::now() < deadline, "{pid} still runs: {state}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn steps_reads_commands_statuses_files_and_nested_fences() {
    let page = "```sh\n$ not-run\n```\n\n\
        ````markdown\n```console\n$ inner\n```\n````\n\n\
        ```yaml {filename=\"a/b.yml\"}\nkey: 1\n```\n\n\
        ```console\n$ one \\\n> two\n? 3\nout\n\nmore\n\n$ last\n```\n";
    let run = |line: &str, status, output: &str| Step::Run {
        line: line.to_owned(),
        status,
        output: output.to_owned(),
    };
    assert_eq!(
        steps(page),
        [
            Step::Write {
                path: "a/b.yml".to_owned(),
                text: "key: 1\n".to_owned(),
            },
            run("one \\\ntwo", 3, "out\n\nmore"),
            run("last", 0, ""),
        ]
    );
}

#[test]
fn only_a_leading_assignment_sets_a_variable() {
    assert_eq!(assigned("id=$(kersh start)"), Some("id"));
    assert_eq!(assigned("kersh start --label a=b"), None);
    assert_eq!(assigned("kersh ps"), None);
}
