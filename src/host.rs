//! The host: the single writer of session records, one per user.
//!
//! `kersh host` takes `host.lock`, captures the login environment, starts
//! the session server when none answers, and serves REST on `host.sock`
//! ([`rest`], the protocol of [`crate::proto`]). Every write (start, stop, resume, restart, rm, and the
//! folding of each wrapper's exit note) happens under one lock, so two
//! starts cannot both take a group's last place.
//!
//! Reads do not need the host: `kersh ps`, `events`, and `screen` read the
//! files and the session server directly.
//!
//! The host holds a connection to the session server and watches it, so a
//! server that dies or a session that vanishes is restored at once, not
//! only at the next host start (see [`restoring`]).

pub mod rest;
mod restoring;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, broadcast};

use crate::harness::{self, Conversation as LaunchConversation, LaunchSpec};
use crate::mux::Rmux;
use crate::paths::Paths;
use crate::proto::{self, Launch};
use crate::runtime::Config;
use crate::session::{
    Conversation, ConversationSource, EnvironmentInfo, Harness, Mode, RECORD_SCHEMA, Record,
    RuntimeInfo, SessionError, State,
};
use crate::sessions::{SessionSpec, Sessions, Size};
use crate::wrapper::{ExitKind, LaunchFile, Note};

/// What the host writes to `host.lock`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostLock {
    pub pid: u32,
    pub entry: Vec<String>,
    pub version: String,
    pub schema: u32,
}

impl HostLock {
    /// Whether this host is a newer build than this one: by version when
    /// both versions read and differ, else by protocol schema.
    #[must_use]
    pub fn newer_than_this(&self) -> bool {
        match (
            semver::Version::parse(&self.version),
            semver::Version::parse(crate::proto::VERSION),
        ) {
            (Ok(host), Ok(this)) if host != this => host > this,
            _ => self.schema > crate::proto::PROTOCOL_SCHEMA,
        }
    }
}

/// The path of the running executable, to name the program to update: a
/// kersh built into another program is updated with that program.
#[must_use]
pub fn this_program() -> String {
    std::env::current_exe().map_or_else(|_| "kersh".to_owned(), |p| p.display().to_string())
}

/// Read `host.lock`, if a host wrote one.
#[must_use]
pub fn read_lock(paths: &Paths) -> Option<HostLock> {
    let text = std::fs::read_to_string(paths.host_lock()).ok()?;
    serde_json::from_str(&text).ok()
}

/// The launchd job label for a role in this state directory.
#[must_use]
pub fn label(paths: &Paths, role: &str) -> String {
    format!(
        "kersh.{role}.{}",
        crate::service::short_hash(&paths.state.display().to_string())
    )
}

/// Which command moves a session back into running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Relaunch {
    /// `kersh resume`: a session that is not running.
    Resume,
    /// `kersh restart`: any interactive session.
    Restart,
}

struct Host {
    paths: Paths,
    config: Config,
    entry: Vec<String>,
    login_env: Vec<(String, String)>,
    writer: Mutex<()>,
    changes: broadcast::Sender<Record>,
    /// When each interactive Codex session was last searched for its
    /// rollout file.
    searched: std::sync::Mutex<HashMap<String, Instant>>,
    /// The live session server speaks another rmux wire version: session
    /// operations are refused until `kersh restart --mux`.
    skew: AtomicBool,
    /// When the watcher last tried to restore each session, so a restore
    /// that cannot create its pane is not retried on every tick.
    attempted: std::sync::Mutex<HashMap<String, Instant>>,
    /// The record files the background paths last found unreadable, so
    /// each is logged once while it stays so.
    unread: std::sync::Mutex<HashSet<PathBuf>>,
    /// One lock per session for sends, so two sends at once reach the pane
    /// one after the other, each with its own Enter.
    sends: std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

/// Run the host until it is killed. Returns at once, successfully, when
/// another host holds the lock.
pub fn run(paths: Paths) -> Result<(), String> {
    crate::paths::private_dir(&paths.state).map_err(|error| error.to_string())?;
    crate::paths::private_dir(&paths.sessions()).map_err(|error| error.to_string())?;
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(paths.host_lock())
        .map_err(|error| format!("{}: {error}", paths.host_lock().display()))?;
    if rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).is_err() {
        eprintln!("kersh: a host already runs for {}", paths.state.display());
        return Ok(());
    }
    let entry = crate::service::entry();
    write_lock(
        &lock,
        &HostLock {
            pid: std::process::id(),
            entry: entry.clone(),
            version: proto::VERSION.to_owned(),
            schema: proto::PROTOCOL_SCHEMA,
        },
    )?;
    let config = Config::load(&paths)?;
    let login_env = crate::login_env::capture(&entry)?;
    crate::paths::write_json(&paths.login_env(), &login_env).map_err(|error| error.to_string())?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    let (changes, _) = broadcast::channel(256);
    let host = Arc::new(Host {
        paths,
        config,
        entry,
        login_env,
        writer: Mutex::new(()),
        changes,
        searched: std::sync::Mutex::new(HashMap::new()),
        skew: AtomicBool::new(false),
        attempted: std::sync::Mutex::new(HashMap::new()),
        unread: std::sync::Mutex::new(HashSet::new()),
        sends: std::sync::Mutex::new(HashMap::new()),
    });
    let result = runtime.block_on(serve(host));
    drop(lock);
    result
}

fn write_lock(file: &std::fs::File, lock: &HostLock) -> Result<(), String> {
    use std::io::{Seek as _, Write as _};
    let text = serde_json::to_string(lock).map_err(|error| error.to_string())?;
    let mut file = file;
    file.set_len(0)
        .and_then(|()| file.rewind())
        .and_then(|()| file.write_all(text.as_bytes()))
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.sync_all())
        .map_err(|error| error.to_string())
}

async fn serve(host: Arc<Host>) -> Result<(), String> {
    match host.ensure_mux().await {
        Ok((mux, started)) => {
            let _guard = host.writer.lock().await;
            host.prune_ended();
            let cause = started.then_some(restoring::SERVER_STOPPED);
            host.restore_locked(&mux, cause).await;
        }
        // A server of another wire version keeps its agents running; the
        // host lists from the records and waits for `kersh restart --mux`.
        Err(error) if host.skew.load(Ordering::SeqCst) => eprintln!("kersh host: {error}"),
        Err(error) => return Err(error),
    }
    let socket = host.paths.host_sock();
    // Under the lock, a socket file left behind is stale.
    let _ = std::fs::remove_file(&socket);
    let listener = tokio::net::UnixListener::bind(&socket)
        .map_err(|error| format!("{}: {error}", socket.display()))?;
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600));
    }
    eprintln!("kersh host {} serving {}", proto::VERSION, socket.display());
    let watcher = Arc::clone(&host);
    tokio::spawn(async move {
        let mut server = None;
        let mut captured = Instant::now();
        let mut pruned = Instant::now();
        loop {
            watcher.watch_once().await;
            watcher.watch_server(&mut server).await;
            if captured.elapsed() >= watcher.config.capture_every() {
                watcher.capture_all().await;
                captured = Instant::now();
            }
            if pruned.elapsed() >= Duration::from_secs(3600) {
                let _guard = watcher.writer.lock().await;
                watcher.prune_ended();
                pruned = Instant::now();
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    });
    axum::serve(listener, rest::router(host))
        .await
        .map_err(|error| error.to_string())
}

/// Wait up to ten seconds for process `pid`, when there is one, to exit.
async fn wait_for_exit(pid: Option<i32>) {
    let Some(pid) = pid.and_then(rustix::process::Pid::from_raw) else {
        return;
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while rustix::process::test_kill_process(pid).is_ok() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Apply a wrapper's note to its record: the pids it reported, then how
/// the harness exited. A note of an older launch changes nothing.
fn fold_note(current: &mut Record, note: Note) {
    if note.launch != current.launches {
        return;
    }
    current.wrapper_pid = Some(note.wrapper_pid);
    current.harness_pid = note.harness_pid;
    // A group of this launch that was seen empty stays forgotten.
    let emptied = current.pgid.is_none() && current.pgid_launch == Some(note.launch);
    let pgid = note.pgid.filter(|_| !emptied);
    // A held pane runs no harness; the old group stays recorded, with
    // the launch that reported it, until it is seen empty. The record's
    // boot id is its group's, so a note from another boot drops the
    // group, and a group whose boot is unknown keeps it unknown.
    let old_unknown = pgid.is_none() && current.pgid.is_some() && current.boot_id.is_none();
    if note.boot_id.is_some() && !old_unknown {
        if note.boot_id != current.boot_id {
            current.pgid = None;
            current.pgid_launch = None;
        }
        current.boot_id = note.boot_id;
    }
    if pgid.is_some() {
        current.pgid = pgid;
        current.pgid_launch = Some(note.launch);
    }
    if let Some(exit) = note.exit
        && current.state == State::Running
    {
        match exit.kind {
            ExitKind::Ended => {
                current.state = State::Ended;
                current.ended_at = Some(exit.at);
                current.exit_status = exit.status;
                current.reason = Some(exit.reason);
            }
            ExitKind::Held => {
                current.state = State::Held;
                current.exit_status = exit.status;
                current.reason = Some(exit.reason);
            }
            ExitKind::Signal => {
                current.reason = Some(exit.reason);
            }
        }
    }
}

/// Whether conversation `id` is free, from the process-table search for
/// a holder. A table that cannot be read refuses: kersh never starts a
/// second harness on a conversation it cannot see.
fn holder_verdict(id: &str, holder: Result<Option<i32>, String>) -> Result<(), SessionError> {
    match holder {
        Ok(None) => Ok(()),
        Ok(Some(pid)) => Err(SessionError::failed(format!(
            "another process (pid {pid}) already runs conversation {id}; \
             stop that process or pick another conversation"
        ))),
        Err(error) => Err(SessionError::failed(format!(
            "cannot tell whether another process runs conversation {id}: {error}; \
             check that `ps` runs for this user, then run the command again"
        ))),
    }
}

/// Refuse a rig launch that `kersh run` cannot carry: rig runs headless,
/// from an agent file that names its model, with no other model over it.
fn check_rig_launch(launch: &Launch) -> Result<(), SessionError> {
    if launch.settings.mode != Mode::Headless {
        return Err(SessionError::usage(
            "rig runs headless only; drop --mode interactive",
        ));
    }
    if launch.agent.is_none() {
        return Err(SessionError::usage(
            "a rig session runs an agent file; name the agent",
        ));
    }
    if let Some(model) = &launch.settings.model {
        return Err(SessionError::usage(format!(
            "rig takes its model from the agent file's `model`, so `{model}` cannot apply; \
             drop --model or the runtime's model"
        )));
    }
    if launch.resume_conversation.is_some() {
        return Err(SessionError::usage(
            "a rig session has no conversation to resume",
        ));
    }
    Ok(())
}

/// A rig run keeps no conversation, so it cannot be resumed or restarted.
fn refuse_rig_resume(record: &Record) -> Result<(), SessionError> {
    if record.harness != Harness::Rig {
        return Ok(());
    }
    let agent = record
        .agent
        .as_ref()
        .map_or("<agent>", |agent| agent.name.as_str());
    Err(SessionError::usage(format!(
        "a rig session keeps no conversation to continue; `kersh start {agent}` runs the agent again"
    )))
}

/// The rig part of a record's launch, for a rig record with its agent.
fn rig_run<'a>(record: &'a Record, entry: &'a [String]) -> Option<harness::RigRun<'a>> {
    if record.harness != Harness::Rig {
        return None;
    }
    let agent = record.agent.as_ref()?;
    Some(harness::RigRun {
        entry,
        agent: &agent.name,
        agent_file: &agent.path,
        profile: record.runtime.settings.profile.as_deref(),
    })
}

/// Read a session's note, if its wrapper wrote one.
fn read_note(paths: &Paths, id: &str) -> Option<Note> {
    std::fs::read_to_string(paths.note(id))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
}

impl Host {
    /// The records a background path (restore, the watcher, captures,
    /// the prune) acts on. A record that does not read is skipped and
    /// logged once while it stays unreadable; the others still go on.
    fn background_records(&self) -> Vec<Record> {
        let (records, unread) = crate::session::read_records_skipping(&self.paths.sessions());
        if let Ok(mut logged) = self.unread.lock() {
            for (path, error) in &unread {
                if !logged.contains(path) {
                    eprintln!(
                        "kersh host: skipped an unreadable record; fix or remove the file: {error}"
                    );
                }
            }
            *logged = unread.into_iter().map(|(path, _)| path).collect();
        }
        records
    }

    /// [`Self::save`] where a failure has no caller to go to: it is logged.
    fn save_or_log(&self, record: &Record) {
        if let Err(error) = self.save(record) {
            eprintln!("kersh host: session {}: {error}", record.id);
        }
    }

    fn save(&self, record: &Record) -> Result<(), SessionError> {
        crate::paths::write_json(&self.paths.record(&record.id), record)
            .map_err(|error| SessionError::failed(format!("cannot write the record: {error}")))?;
        let _ = self.changes.send(record.clone());
        Ok(())
    }

    fn load(&self, id: &str) -> Result<Record, SessionError> {
        let path = self.paths.record(id);
        if !path.is_file() || !crate::runtime::safe_name(id) {
            return Err(SessionError::NotFound { id: id.to_owned() });
        }
        crate::session::read_record(&path)
    }

    /// The session server for a session operation. A server of another
    /// wire version is refused with the way past it.
    async fn mux(&self) -> Result<Rmux, SessionError> {
        if let Err(error) = crate::mux::check_wire(&self.paths) {
            self.skew.store(true, Ordering::SeqCst);
            return Err(SessionError::failed(error));
        }
        self.skew.store(false, Ordering::SeqCst);
        match Rmux::connect(&self.paths.mux_sock()).await {
            Ok(mux) => Ok(mux),
            Err(_) => self
                .ensure_mux()
                .await
                .map(|(mux, _)| mux)
                .map_err(SessionError::failed),
        }
    }

    /// Connect to the session server, starting it when none answers. The
    /// flag says whether this call started it.
    async fn ensure_mux(&self) -> Result<(Rmux, bool), String> {
        if let Err(error) = crate::mux::check_wire(&self.paths) {
            self.skew.store(true, Ordering::SeqCst);
            return Err(error);
        }
        if let Ok(mux) = Rmux::connect(&self.paths.mux_sock()).await {
            return Ok((mux, false));
        }
        let mut argv = self.entry.clone();
        argv.extend([
            "mux".to_owned(),
            "--state".to_owned(),
            self.paths.state.display().to_string(),
        ]);
        crate::service::spawn(
            self.config.service_manager(),
            &label(&self.paths, "mux"),
            &argv,
            &self.login_env,
            &self.paths.state.join("mux.log"),
            &self.paths.state,
        )?;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Ok(mux) = Rmux::connect(&self.paths.mux_sock()).await {
                return Ok((mux, true));
            }
            if Instant::now() > deadline {
                return Err(format!(
                    "the session server did not start; see {}",
                    self.paths.state.join("mux.log").display()
                ));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Each group's limit. A missing file has none; a file that cannot be
    /// read or parsed is an error, so no limit is lifted and no write
    /// drops another group's.
    fn groups(&self) -> Result<BTreeMap<String, u32>, SessionError> {
        let path = self.paths.groups();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(BTreeMap::new());
            }
            Err(error) => {
                return Err(SessionError::failed(format!("{}: {error}", path.display())));
            }
        };
        serde_json::from_str(&text)
            .map_err(|error| SessionError::failed(format!("{}: {error}", path.display())))
    }

    /// Refuse a move into `running` at the group's limit. Called under the
    /// writer lock.
    fn gate(&self, group: Option<&str>, max: Option<u32>) -> Result<(), SessionError> {
        let Some(group) = group else {
            return Ok(());
        };
        let mut groups = self.groups()?;
        if let Some(max) = max {
            groups.insert(group.to_owned(), max);
            crate::paths::write_json(&self.paths.groups(), &groups)
                .map_err(|error| SessionError::failed(error.to_string()))?;
        }
        let Some(&max) = groups.get(group) else {
            return Ok(());
        };
        let running = crate::session::read_records(&self.paths.sessions())?
            .iter()
            .filter(|record| {
                record.group.as_deref() == Some(group) && record.state == State::Running
            })
            .count();
        let running = u32::try_from(running).unwrap_or(u32::MAX);
        if running >= max {
            return Err(SessionError::AtLimit {
                group: group.to_owned(),
                running,
                max,
            });
        }
        Ok(())
    }

    /// The session's whole environment: the login environment, then
    /// kersh's variables, then the runtime's.
    fn session_env(
        &self,
        id: &str,
        launch: &Launch,
        tempdir: Option<&Path>,
    ) -> Vec<(String, String)> {
        let mut env: BTreeMap<String, String> = self.login_env.iter().cloned().collect();
        env.remove("GAFF_PROFILE");
        env.insert("KERSH_SESSION".to_owned(), id.to_owned());
        env.insert("COLORTERM".to_owned(), "truecolor".to_owned());
        env.insert(
            "COLORFGBG".to_owned(),
            self.config
                .colorfgbg
                .clone()
                .unwrap_or_else(|| "15;0".to_owned()),
        );
        if let Some(root) = &self.config.memory.root {
            env.insert("KERSH_MEMORY_ROOT".to_owned(), root.display().to_string());
        }
        if let Some(profile) = &launch.settings.profile {
            env.insert("GAFF_PROFILE".to_owned(), profile.clone());
        }
        if let Some(dir) = tempdir {
            env.insert("TMPDIR".to_owned(), dir.display().to_string());
        }
        env.extend(launch.settings.env.clone());
        env.into_iter().collect()
    }

    #[allow(clippy::too_many_lines)] // The checks, then the files, in launch order.
    async fn start(&self, launch: Launch) -> Result<Record, SessionError> {
        let settings = &launch.settings;
        if settings.harness == Harness::Rig {
            check_rig_launch(&launch)?;
        }
        let prompt = launch.prompt.clone().filter(|text| !text.trim().is_empty());
        if settings.mode == Mode::Headless && prompt.is_none() {
            return Err(SessionError::usage(
                "a headless start needs a prompt; give --prompt-file",
            ));
        }
        if launch.max_running.is_some() && launch.group.is_none() {
            return Err(SessionError::usage("--max-running needs --group"));
        }
        if let Some(group) = &launch.group
            && !crate::runtime::safe_name(group)
        {
            return Err(SessionError::usage(format!(
                "`{group}` is not a valid group name"
            )));
        }
        if !launch.cwd.is_dir() {
            return Err(SessionError::usage(format!(
                "the directory {} does not exist",
                launch.cwd.display()
            )));
        }
        harness::check_flags(settings.harness, &launch.flags).map_err(SessionError::usage)?;
        // Any client may send settings, so the host refuses the variables
        // a runtime may not set even when the CLI already did.
        for key in settings.env.keys() {
            crate::runtime::check_env_key(key).map_err(SessionError::usage)?;
        }
        if let Some(profile) = &settings.profile {
            // The check reads the environment the harness gets, not the
            // login environment it is built from.
            let env = self.session_env("", &launch, None);
            crate::guard::check_profile(
                settings.harness,
                settings.mode,
                profile,
                &launch.cwd,
                &env,
            )
            .map_err(SessionError::failed)?;
        }
        let build = match settings.harness {
            Harness::Rig => harness::rig_build(&self.entry),
            other => harness::resolve(other, &self.login_env).map_err(SessionError::failed)?,
        };
        let mux = self.mux().await?;

        let _guard = self.writer.lock().await;
        if let Some(conversation) = &launch.resume_conversation {
            self.check_conversation_free(settings.harness, conversation, None)?;
        }
        self.gate(launch.group.as_deref(), launch.max_running)?;

        let id = loop {
            let id = crate::util::short_id();
            if !self.paths.session(&id).exists() {
                break id;
            }
        };
        let dir = self.paths.session(&id);
        crate::paths::private_dir(&dir).map_err(|error| SessionError::failed(error.to_string()))?;
        let tempdir = if settings.tempdir {
            let tmp = dir.join("tmp");
            crate::paths::private_dir(&tmp)
                .map_err(|error| SessionError::failed(error.to_string()))?;
            Some(tmp)
        } else {
            None
        };
        let system_prompt = match launch
            .system_text
            .as_deref()
            .filter(|text| !text.trim().is_empty())
        {
            Some(text) => {
                let path = dir.join("system.md");
                crate::paths::write_private(&path, text.as_bytes())
                    .map_err(|error| SessionError::failed(error.to_string()))?;
                Some(path)
            }
            None => None,
        };
        let first_prompt = match &prompt {
            Some(text) => {
                let path = dir.join("prompt-1.md");
                crate::paths::write_private(&path, text.as_bytes())
                    .map_err(|error| SessionError::failed(error.to_string()))?;
                Some(path)
            }
            None => None,
        };
        let conversation = match (&launch.resume_conversation, settings.harness) {
            (Some(id), _) => Some(Conversation {
                id: id.clone(),
                source: ConversationSource::Caller,
            }),
            (None, Harness::ClaudeCode) => Some(Conversation {
                id: uuid::Uuid::new_v4().to_string(),
                source: ConversationSource::Launch,
            }),
            (None, _) => None,
        };
        let size = launch.size.or(self.config.pane).unwrap_or_default();
        let mut record = Record {
            schema: RECORD_SCHEMA,
            id: id.clone(),
            name: launch.name.clone(),
            harness: settings.harness,
            mode: settings.mode,
            state: State::Running,
            build,
            environment: EnvironmentInfo {
                kind: settings.environment.clone(),
                cwd: launch.cwd.clone(),
                tempdir: tempdir.clone(),
            },
            agent: launch.agent.clone(),
            runtime: RuntimeInfo {
                name: launch.runtime_name.clone(),
                settings: settings.clone(),
            },
            system_prompt,
            conversation,
            agent_flags: launch.flags.clone(),
            first_prompt,
            labels: launch.labels.clone(),
            group: launch.group.clone(),
            pgid: None,
            pgid_launch: None,
            boot_id: crate::service::boot_id(),
            wrapper_pid: None,
            harness_pid: None,
            rmux_session: format!("kersh-{id}"),
            pane_size: size,
            created_at: crate::util::now_rfc3339(),
            ended_at: None,
            exit_status: None,
            reason: None,
            restores: Vec::new(),
            held_run: None,
            launches: 1,
            progress: None,
        };
        let env = self.session_env(&id, &launch, tempdir.as_deref());
        let resume = launch.resume_conversation.is_some();
        self.write_launch(
            &record,
            &env,
            prompt.as_deref(),
            resume,
            record.first_prompt.clone(),
            None,
            None,
        )?;
        self.save(&record)?;
        if let Err(error) = self.create_pane(&mux, &record).await {
            record.state = State::Ended;
            record.reason = Some(format!("the session server refused the pane: {error}"));
            record.ended_at = Some(crate::util::now_rfc3339());
            self.save(&record)?;
            return Err(SessionError::failed(
                record.reason.clone().unwrap_or_default(),
            ));
        }
        Ok(record)
    }

    /// Write `launch.json` for the record's current launch.
    #[allow(clippy::too_many_arguments)] // Each part of one launch file.
    fn write_launch(
        &self,
        record: &Record,
        env: &[(String, String)],
        prompt_arg: Option<&str>,
        resume: bool,
        stdin: Option<PathBuf>,
        preface: Option<String>,
        hold: Option<crate::wrapper::Hold>,
    ) -> Result<(), SessionError> {
        let system_text = record
            .system_prompt
            .as_ref()
            .and_then(|path| std::fs::read_to_string(path).ok());
        let conversation = match (&record.conversation, resume) {
            (Some(conversation), true) => LaunchConversation::Resume(&conversation.id),
            (Some(conversation), false) => LaunchConversation::New(Some(&conversation.id)),
            (None, _) => LaunchConversation::New(None),
        };
        // A headless harness reads its prompt file on standard input; agy
        // reads it there as one `user` event, so it gets a file of its own.
        let stdin = if (record.harness, record.mode) == (Harness::Agy, Mode::Headless) {
            match harness::agy_prompt(system_text.as_deref(), prompt_arg, resume) {
                Some(prompt) => {
                    let path = self
                        .paths
                        .session(&record.id)
                        .join(format!("agy-prompt-{}.jsonl", record.launches));
                    crate::paths::write_private(&path, harness::agy_stdin(&prompt).as_bytes())
                        .map_err(|error| SessionError::failed(error.to_string()))?;
                    Some(path)
                }
                None => None,
            }
        } else {
            stdin
        };
        let prompt_in_argv = record.mode == Mode::Interactive;
        let spec = LaunchSpec {
            harness: record.harness,
            mode: record.mode,
            program: &record.build.path,
            model: record.runtime.settings.model.as_deref(),
            system_prompt: record.system_prompt.as_deref(),
            system_text: system_text.as_deref(),
            flags: &record.agent_flags,
            conversation,
            prompt_arg: if prompt_in_argv { prompt_arg } else { None },
            rig: rig_run(record, &self.entry),
        };
        let file = LaunchFile {
            id: record.id.clone(),
            launch: record.launches,
            harness: record.harness,
            mode: record.mode,
            entry: self.entry.clone(),
            argv: harness::argv(&spec),
            env: env.to_vec(),
            cwd: record.environment.cwd.clone(),
            stdin: if prompt_in_argv { None } else { stdin },
            preface,
            hold,
        };
        crate::paths::write_json(&self.paths.launch(&record.id), &file)
            .map_err(|error| SessionError::failed(error.to_string()))
    }

    async fn create_pane(&self, mux: &impl Sessions, record: &Record) -> Result<(), String> {
        let mut argv = self.entry.clone();
        argv.extend([
            "session".to_owned(),
            "run".to_owned(),
            "--state".to_owned(),
            self.paths.state.display().to_string(),
            record.id.clone(),
        ]);
        let spec = SessionSpec {
            name: record.rmux_session.clone(),
            argv,
            env: vec![("KERSH_SESSION".to_owned(), record.id.clone())],
            cwd: record.environment.cwd.clone(),
            size: Size {
                cols: record.pane_size.cols,
                rows: record.pane_size.rows,
            },
        };
        mux.create(&spec).await.map_err(|error| error.to_string())
    }

    /// Kill the record's pane, if it exists, and wait for its wrapper. A
    /// session server that cannot answer is an error: the harness may
    /// still run. The watcher may not have folded the wrapper's note yet,
    /// so it is read here: before the kill for the wrapper to hang up,
    /// then until it names no wrapper that was not waited for.
    async fn end_pane(&self, mux: &impl Sessions, record: &mut Record) -> Result<(), SessionError> {
        self.fold_pids(record);
        self.kill_pane(mux, record).await?;
        let mut waited = None;
        loop {
            self.fold_pids(record);
            if record.wrapper_pid == waited {
                return Ok(());
            }
            waited = record.wrapper_pid;
            wait_for_exit(waited).await;
        }
    }

    async fn kill_pane(&self, mux: &impl Sessions, record: &Record) -> Result<(), SessionError> {
        let unreachable = |error: &dyn std::fmt::Display| {
            SessionError::failed(format!(
                "cannot end session {}'s pane, so it is left as it was: {error}",
                record.id
            ))
        };
        if mux
            .exists(&record.rmux_session)
            .await
            .map_err(|error| unreachable(&error))?
        {
            // The session server gives a pane 100 ms after its hang-up,
            // then kills the whole process group, with any child the
            // harness left in it. So the wrapper is hung up first, and the
            // pane is killed only once it has ended its harness and gone.
            if record.boot_id.is_some()
                && record.boot_id == crate::service::boot_id()
                && let Some(pid) = record.wrapper_pid.and_then(rustix::process::Pid::from_raw)
            {
                let _ = rustix::process::kill_process(pid, rustix::process::Signal::HUP);
                wait_for_exit(record.wrapper_pid).await;
            }
            let unconfirmed = |error: &dyn std::fmt::Display| {
                SessionError::failed(format!(
                    "the harness may have exited; cannot confirm that session {}'s pane is \
                     closed: {error}",
                    record.id
                ))
            };
            // The pane can close by itself once its wrapper has gone.
            if let Err(error) = mux.kill(&record.rmux_session).await
                && mux
                    .exists(&record.rmux_session)
                    .await
                    .map_err(|error| unconfirmed(&error))?
            {
                return Err(unconfirmed(&error));
            }
        }
        Ok(())
    }

    /// Fold the pids and the process group of the current launch's note
    /// into `record`, and leave its exit: a stop gives its own reason.
    fn fold_pids(&self, record: &mut Record) {
        if let Some(note) = read_note(&self.paths, &record.id) {
            fold_note(record, Note { exit: None, ..note });
        }
    }

    async fn stop(&self, id: &str) -> Result<Record, SessionError> {
        let mux = self.mux().await?;
        self.stop_on(&mux, id).await
    }

    async fn stop_on(&self, mux: &impl Sessions, id: &str) -> Result<Record, SessionError> {
        let _guard = self.writer.lock().await;
        let mut record = self.load(id)?;
        // A clean stop is one of the times the screen is captured.
        self.capture_one(mux, &record).await;
        self.end_pane(mux, &mut record).await?;
        if matches!(record.state, State::Running | State::Held | State::Lost) {
            // A child that ignores the hang-up outlives the pane. kersh
            // kills no process it did not start; the stop says that one
            // still runs, and the group stays recorded so a resume is
            // refused until it ends, as a restart is.
            let survives = match restoring::current_group(&record) {
                Some(pgid) => !restoring::group_empties(pgid).await,
                None => false,
            };
            let unchecked = restoring::unchecked_group_runs(&record).await;
            record.state = State::Ended;
            let reason = if survives {
                crate::restore::STOP_LEFT
            } else if unchecked {
                crate::restore::STOP_UNCHECKED
            } else {
                crate::restore::STOPPED
            };
            record.reason = Some(reason.to_owned());
            if restoring::group_emptied(&record) {
                crate::restore::forget_group(&mut record);
            }
            record.ended_at = Some(crate::util::now_rfc3339());
            record.held_run = None;
            self.save(&record)?;
        }
        Ok(record)
    }

    async fn restart(&self, id: &str) -> Result<Record, SessionError> {
        let mux = self.mux().await?;
        self.restart_on(&mux, id).await
    }

    async fn restart_on(&self, mux: &impl Sessions, id: &str) -> Result<Record, SessionError> {
        let record = self.load(id)?;
        refuse_rig_resume(&record)?;
        if record.mode == Mode::Headless {
            return Err(SessionError::usage(format!(
                "a headless session continues only with a new prompt: kersh resume {id} --prompt-file -"
            )));
        }
        self.relaunch(mux, id, None, None, Relaunch::Restart).await
    }

    async fn resume(
        &self,
        id: &str,
        prompt: Option<String>,
        max_running: Option<u32>,
    ) -> Result<Record, SessionError> {
        let mux = self.mux().await?;
        self.resume_on(&mux, id, prompt, max_running).await
    }

    /// Resume a held or ended session. `max_running`, when given, becomes
    /// the group's limit before the gate, as a start's does.
    async fn resume_on(
        &self,
        mux: &impl Sessions,
        id: &str,
        prompt: Option<String>,
        max_running: Option<u32>,
    ) -> Result<Record, SessionError> {
        let record = self.load(id)?;
        refuse_rig_resume(&record)?;
        let prompt = prompt.filter(|text| !text.trim().is_empty());
        if record.mode == Mode::Headless && prompt.is_none() {
            return Err(SessionError::usage(
                "resuming a headless session needs a prompt; give --prompt-file",
            ));
        }
        if max_running.is_some() && record.group.is_none() {
            return Err(SessionError::usage(format!(
                "--max-running needs a group; session {id} has no group"
            )));
        }
        self.relaunch(mux, id, prompt, max_running, Relaunch::Resume)
            .await
    }

    async fn relaunch(
        &self,
        mux: &impl Sessions,
        id: &str,
        prompt: Option<String>,
        max_running: Option<u32>,
        kind: Relaunch,
    ) -> Result<Record, SessionError> {
        let _guard = self.writer.lock().await;
        let mut record = self.load(id)?;
        // The checks below need the session's own pids, which the watcher
        // may not have folded yet.
        self.fold_pids(&mut record);
        // The state is read under the lock, so a session cannot move into
        // or out of running between the check and the launch.
        if kind == Relaunch::Resume && record.state == State::Running {
            return Err(SessionError::usage(format!(
                "session {id} is running; `kersh restart {id}` restarts it"
            )));
        }
        // A running session already holds its place, so its restart is
        // not gated; any other move into running is.
        if record.state != State::Running {
            self.gate(record.group.as_deref(), max_running)?;
        }
        if record.conversation.is_none() {
            record.conversation = self.discover_conversation(&record);
        }
        let Some(conversation) = &record.conversation else {
            return Err(SessionError::failed(format!(
                "session {id} has no {} conversation to resume yet",
                record.harness
            )));
        };
        // Before the pane goes: a refused relaunch leaves the session as
        // it was.
        self.check_conversation_free(record.harness, &conversation.id, Some(&record))?;
        // A group of an earlier launch (a pane a restore holds runs no
        // harness) is the old session's: it is checked, and the pane
        // stays on a refusal. The current launch's group (a running
        // harness, or a wrapper that held its own pane) empties once its
        // pane ends.
        if let Some(pgid) = restoring::old_group(&record)
            && crate::restore::group_alive(pgid)
        {
            return Err(restoring::old_group_runs(pgid));
        }
        self.end_pane(mux, &mut record).await?;
        if let Some(pgid) = restoring::current_group(&record)
            && !restoring::group_empties(pgid).await
        {
            return Err(restoring::group_outlives_pane(id, pgid));
        }
        self.launch_again(mux, &mut record, restoring::How::Resume { prompt }, None)
            .await?;
        Ok(record)
    }

    /// Refuse a conversation that another live record holds, or that a
    /// harness process runs other than `own`'s own launch: its wrapper and
    /// the wrapper's descendants, when `own` is running or held and from
    /// this boot, and its harness's process group, when `own` is running.
    /// A held pane runs no harness, so its recorded group is the old
    /// session's and a harness in it still counts. A process table that
    /// cannot be read refuses too. Called under the writer lock.
    fn check_conversation_free(
        &self,
        harness: Harness,
        id: &str,
        own: Option<&Record>,
    ) -> Result<(), SessionError> {
        let records = crate::session::read_records(&self.paths.sessions())?;
        conversation_free_among(&records, harness, id, own)
    }
}

/// [`Host::check_conversation_free`] against `records`.
fn conversation_free_among(
    records: &[Record],
    harness: Harness,
    id: &str,
    own: Option<&Record>,
) -> Result<(), SessionError> {
    if let Some(other) = records.iter().find(|record| {
        Some(record.id.as_str()) != own.map(|own| own.id.as_str())
            && matches!(record.state, State::Running | State::Held)
            && record
                .conversation
                .as_ref()
                .is_some_and(|conversation| conversation.id == id)
    }) {
        return Err(SessionError::failed(format!(
            "session {} already holds conversation {id}",
            other.id
        )));
    }
    // Only a live record's process ids are its own: an ended record's
    // may name other processes now, and so may ids from another boot
    // or from a boot either side cannot name.
    let boot = crate::service::boot_id();
    let own = own
        .filter(|record| matches!(record.state, State::Running | State::Held))
        .filter(|record| match (&record.boot_id, &boot) {
            (Some(then), Some(now)) => then == now,
            _ => false,
        })
        .map(|record| crate::discover::Own {
            roots: record
                .wrapper_pid
                .into_iter()
                .chain(record.harness_pid)
                .collect(),
            pgid: record.pgid.filter(|_| record.state == State::Running),
        })
        .unwrap_or_default();
    holder_verdict(id, crate::discover::holder(harness.program(), id, &own))
}

impl Host {
    /// The environment of a relaunch: the last launch's, which already
    /// holds the login environment and kersh's variables. Without one, the
    /// login environment.
    fn relaunch_env(&self, record: &Record) -> Vec<(String, String)> {
        let env = std::fs::read_to_string(self.paths.launch(&record.id))
            .ok()
            .and_then(|text| serde_json::from_str::<LaunchFile>(&text).ok())
            .map_or_else(|| self.login_env.clone(), |file| file.env);
        let mut env: BTreeMap<String, String> = env.into_iter().collect();
        env.insert("KERSH_SESSION".to_owned(), record.id.clone());
        env.into_iter().collect()
    }

    async fn send(&self, id: &str, body: &proto::SendBody) -> Result<(), SessionError> {
        if let Some(key) = body.unknown_key() {
            return Err(SessionError::usage(format!(
                "`{key}` is not a key name; use a tmux name such as Enter, Escape, Up, Down, Tab, BSpace, C-c or y"
            )));
        }
        let lock = self
            .sends
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(id.to_owned())
            .or_default()
            .clone();
        let _one = lock.lock().await;
        let record = self.load(id)?;
        if record.mode != Mode::Interactive || record.state != State::Running {
            return Err(SessionError::failed(format!(
                "session {id} is {} {}; send types only into a running interactive session",
                record.state, record.mode
            )));
        }
        let mux = self.mux().await?;
        let failed = |error: crate::mux::MuxError| SessionError::failed(error.to_string());
        if !body.text.is_empty() || body.keys.is_empty() {
            mux.send_text(
                &record.rmux_session,
                &format!("\u{1b}[200~{}\u{1b}[201~", body.paste()),
            )
            .await
            .map_err(failed)?;
            if !body.no_enter {
                mux.send_key(&record.rmux_session, "Enter")
                    .await
                    .map_err(failed)?;
            }
        }
        for key in &body.keys {
            mux.send_key(&record.rmux_session, key)
                .await
                .map_err(failed)?;
        }
        Ok(())
    }

    async fn rm(&self, id: &str) -> Result<(), SessionError> {
        let _guard = self.writer.lock().await;
        let record = self.load(id)?;
        if !matches!(record.state, State::Ended | State::Lost) {
            return Err(SessionError::failed(format!(
                "session {id} is {}; `kersh stop {id}` ends it first",
                record.state
            )));
        }
        std::fs::remove_dir_all(self.paths.session(id))
            .map_err(|error| SessionError::failed(error.to_string()))
    }

    /// The conversation a harness reported, for a record that has none.
    fn discover_conversation(&self, record: &Record) -> Option<Conversation> {
        if !matches!(record.harness, Harness::Codex | Harness::Agy) {
            return None;
        }
        match record.mode {
            Mode::Headless => crate::events::read(&self.paths.events(&record.id), 0)
                .ok()?
                .into_iter()
                .find_map(|event| event.conversation)
                .map(|id| Conversation {
                    id,
                    source: ConversationSource::Stream,
                }),
            Mode::Interactive => {
                let pid = record.harness_pid?;
                let found = if record.harness == Harness::Agy {
                    crate::discover::agy_conversation(pid)
                } else {
                    crate::discover::codex_rollout(pid)
                };
                found.map(|id| Conversation {
                    id,
                    source: ConversationSource::Rollout,
                })
            }
        }
    }

    /// Fold every live session's note into its record, and forget each
    /// process group that has emptied since its harness ended.
    async fn watch_once(&self) {
        for record in self.background_records() {
            if restoring::group_emptied(&record) {
                let _guard = self.writer.lock().await;
                if let Ok(mut current) = self.load(&record.id)
                    && current == record
                {
                    crate::restore::forget_group(&mut current);
                    self.save_or_log(&current);
                }
                continue;
            }
            if !matches!(record.state, State::Running | State::Held) {
                continue;
            }
            let note = std::fs::read_to_string(self.paths.note(&record.id))
                .ok()
                .and_then(|text| serde_json::from_str::<Note>(&text).ok());
            let wants_conversation = record.conversation.is_none()
                && matches!(record.harness, Harness::Codex | Harness::Agy);
            let note_changes = note.as_ref().is_some_and(|note| {
                let unfolded_exit = note.exit.as_ref().is_some_and(|exit| {
                    record.state == State::Running
                        && !(exit.kind == ExitKind::Signal
                            && record.reason.as_deref() == Some(exit.reason.as_str()))
                });
                note.launch == record.launches
                    && (record.wrapper_pid != Some(note.wrapper_pid)
                        || record.harness_pid != note.harness_pid
                        || unfolded_exit)
            });
            if !note_changes && !wants_conversation {
                continue;
            }
            if wants_conversation && !note_changes && !self.due_for_search(&record.id) {
                continue;
            }
            let _guard = self.writer.lock().await;
            let Ok(mut current) = self.load(&record.id) else {
                continue;
            };
            if current != record {
                continue;
            }
            if let Some(note) = note {
                fold_note(&mut current, note);
            }
            if current.conversation.is_none() {
                current.conversation = self.discover_conversation(&current);
            }
            if current != record {
                let _ = self.save(&current);
            }
        }
    }

    fn due_for_search(&self, id: &str) -> bool {
        let Ok(mut searched) = self.searched.lock() else {
            return false;
        };
        let now = Instant::now();
        match searched.get(id) {
            Some(last) if now.duration_since(*last) < Duration::from_secs(1) => false,
            _ => {
                searched.insert(id.to_owned(), now);
                true
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::session::Build;

    #[derive(Debug, thiserror::Error)]
    #[error("fake session server: {0}")]
    struct FakeError(&'static str);

    /// A session server that records kills and creates, and fails every
    /// call when `fail` is set.
    #[derive(Default)]
    struct Fake {
        fail: bool,
        killed: std::sync::Mutex<Vec<String>>,
        created: std::sync::Mutex<Vec<String>>,
        /// A note and its path, written as the pane is killed.
        note_on_kill: Option<(PathBuf, Note)>,
        /// Fail each kill, and then say whether the pane exists.
        exists_after_failed_kill: Option<bool>,
    }

    impl Fake {
        fn check(&self) -> Result<(), FakeError> {
            if self.fail {
                Err(FakeError("unreachable"))
            } else {
                Ok(())
            }
        }
    }

    // The double answers at once; `async fn` keeps it shaped like the
    // real implementation.
    #[allow(clippy::unused_async_trait_impl)]
    impl Sessions for Fake {
        type Error = FakeError;

        async fn create(&self, spec: &SessionSpec) -> Result<(), FakeError> {
            self.check()?;
            self.created.lock().unwrap().push(spec.name.clone());
            Ok(())
        }

        async fn list(&self) -> Result<Vec<crate::sessions::SessionInfo>, FakeError> {
            self.check().map(|()| Vec::new())
        }

        async fn exists(&self, _name: &str) -> Result<bool, FakeError> {
            self.check()?;
            let tried = !self.killed.lock().unwrap().is_empty();
            Ok(!tried || self.exists_after_failed_kill != Some(false))
        }

        async fn snapshot(&self, _name: &str) -> Result<Vec<String>, FakeError> {
            self.check().map(|()| Vec::new())
        }

        async fn send_text(&self, _name: &str, _text: &str) -> Result<(), FakeError> {
            self.check()
        }

        async fn send_key(&self, _name: &str, _key: &str) -> Result<(), FakeError> {
            self.check()
        }

        async fn kill(&self, name: &str) -> Result<(), FakeError> {
            self.check()?;
            self.killed.lock().unwrap().push(name.to_owned());
            if self.exists_after_failed_kill.is_some() {
                return Err(FakeError("kill refused"));
            }
            if let Some((path, note)) = &self.note_on_kill {
                crate::paths::write_json(path, note).unwrap();
            }
            Ok(())
        }
    }

    fn host(dir: &Path) -> Host {
        let paths = Paths::new(dir.join("state"), dir.join("config"));
        crate::paths::private_dir(&paths.state).unwrap();
        crate::paths::private_dir(&paths.sessions()).unwrap();
        Host {
            paths,
            config: Config::default(),
            entry: vec!["/usr/bin/false".to_owned()],
            login_env: Vec::new(),
            writer: Mutex::new(()),
            changes: broadcast::channel(16).0,
            searched: std::sync::Mutex::new(HashMap::new()),
            skew: AtomicBool::new(false),
            attempted: std::sync::Mutex::new(HashMap::new()),
            unread: std::sync::Mutex::new(HashSet::new()),
            sends: std::sync::Mutex::new(HashMap::new()),
        }
    }

    fn record(id: &str, state: State, group: Option<&str>, conversation: &str) -> Record {
        Record {
            schema: RECORD_SCHEMA,
            id: id.to_owned(),
            name: None,
            harness: Harness::ClaudeCode,
            mode: Mode::Interactive,
            state,
            build: Build {
                installer: "path".to_owned(),
                path: PathBuf::from("/usr/bin/false"),
                version: "0".to_owned(),
            },
            environment: EnvironmentInfo {
                kind: "local".to_owned(),
                cwd: PathBuf::from("/"),
                tempdir: None,
            },
            agent: None,
            runtime: RuntimeInfo {
                name: None,
                settings: crate::session::Settings {
                    harness: Harness::ClaudeCode,
                    mode: Mode::Interactive,
                    model: None,
                    environment: "local".to_owned(),
                    profile: None,
                    resume_prompt: None,
                    tempdir: false,
                    env: BTreeMap::new(),
                },
            },
            system_prompt: None,
            conversation: Some(Conversation {
                id: conversation.to_owned(),
                source: ConversationSource::Launch,
            }),
            agent_flags: Vec::new(),
            first_prompt: None,
            labels: BTreeMap::new(),
            group: group.map(str::to_owned),
            pgid: None,
            pgid_launch: None,
            boot_id: None,
            wrapper_pid: None,
            harness_pid: None,
            rmux_session: format!("kersh-{id}"),
            pane_size: crate::session::PaneSize::default(),
            created_at: crate::util::now_rfc3339(),
            ended_at: None,
            exit_status: None,
            reason: None,
            restores: Vec::new(),
            held_run: None,
            launches: 1,
            progress: None,
        }
    }

    /// Save `record` with a launch file, as a start leaves it.
    fn put(host: &Host, record: &Record) {
        crate::paths::private_dir(&host.paths.session(&record.id)).unwrap();
        host.write_launch(record, &[], None, false, None, None, None)
            .unwrap();
        host.save(record).unwrap();
    }

    fn conversation_id() -> String {
        uuid::Uuid::new_v4().to_string()
    }

    #[tokio::test]
    async fn a_stop_the_session_server_cannot_answer_leaves_the_record_running() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        let running = record("a", State::Running, Some("g"), &conversation_id());
        put(&host, &running);
        let fake = Fake {
            fail: true,
            ..Fake::default()
        };
        let error = host.stop_on(&fake, "a").await.unwrap_err();
        assert!(error.to_string().contains("unreachable"), "{error}");
        assert_eq!(host.load("a").unwrap(), running);
    }

    #[tokio::test]
    async fn a_failed_pane_kill_fails_the_stop_only_while_the_pane_exists() {
        for exists in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let host = host(tmp.path());
            let running = record("a", State::Running, None, &conversation_id());
            put(&host, &running);
            let fake = Fake {
                exists_after_failed_kill: Some(exists),
                ..Fake::default()
            };
            let stopped = host.stop_on(&fake, "a").await;
            let after = host.load("a").unwrap();
            if exists {
                let error = stopped.unwrap_err().to_string();
                assert!(error.contains("kill refused"), "{error}");
                assert!(!error.contains("left as it was"), "{error}");
                assert_eq!(after, running);
            } else {
                assert_eq!(stopped.unwrap().state, State::Ended);
                assert_eq!(after.state, State::Ended);
            }
        }
    }

    /// A pid from another boot, or from one that is not known, can be any
    /// process now, so the stop does not signal it.
    #[tokio::test]
    async fn a_stop_does_not_signal_a_pid_from_another_or_an_unknown_boot() {
        for boot in [Some("another-boot"), None] {
            let tmp = tempfile::tempdir().unwrap();
            let host = host(tmp.path());
            let (mut unrelated, pid) = own_group("/bin/sleep", &["60"]);
            let mut running = record("a", State::Running, None, &conversation_id());
            running.wrapper_pid = Some(pid);
            running.boot_id = boot.map(str::to_owned);
            put(&host, &running);
            let stopped = host.stop_on(&Fake::default(), "a").await;
            let ended = unrelated.try_wait().unwrap();
            end_group(unrelated, pid);
            stopped.unwrap();
            assert_eq!(ended, None, "{boot:?}: the stop signalled the process");
        }
    }

    #[test]
    fn a_process_table_that_cannot_be_read_refuses_the_conversation() {
        holder_verdict("c", Ok(None)).unwrap();
        let held = holder_verdict("c", Ok(Some(42))).unwrap_err();
        assert!(held.to_string().contains("pid 42"), "{held}");
        let unread = holder_verdict("c", Err("no ps".to_owned())).unwrap_err();
        assert!(unread.to_string().contains("no ps"), "{unread}");
        assert!(unread.to_string().contains("`ps` runs"), "{unread}");
    }

    #[test]
    fn an_unreadable_groups_file_is_an_error_and_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        host.gate(Some("g"), None).unwrap();
        std::fs::write(host.paths.groups(), "{not json").unwrap();
        let error = host.gate(Some("g"), None).unwrap_err();
        assert!(error.to_string().contains("groups.json"), "{error}");
        assert!(host.gate(Some("other"), Some(2)).is_err());
        assert_eq!(
            std::fs::read_to_string(host.paths.groups()).unwrap(),
            "{not json"
        );
    }

    #[test]
    fn an_id_that_leaves_the_sessions_directory_is_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        let outside = host.paths.state.join("evil");
        std::fs::create_dir_all(&outside).unwrap();
        let ended = record("../evil", State::Ended, None, &conversation_id());
        crate::paths::write_json(&outside.join("record.json"), &ended).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let error = runtime.block_on(host.rm("../evil")).unwrap_err();
        assert!(matches!(error, SessionError::NotFound { .. }), "{error:?}");
        assert!(outside.join("record.json").is_file());
    }

    #[tokio::test]
    async fn resume_refuses_a_session_that_became_running_while_it_waited() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        let held = record("a", State::Held, None, &conversation_id());
        put(&host, &held);
        let fake = Fake::default();
        let guard = host.writer.lock().await;
        let (result, ()) = tokio::join!(host.resume_on(&fake, "a", None, None), async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let mut running = held.clone();
            running.state = State::Running;
            host.save(&running).unwrap();
            drop(guard);
        });
        let error = result.unwrap_err();
        assert!(error.to_string().contains("is running"), "{error}");
        assert!(fake.killed.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn restart_gates_a_session_that_stopped_running_while_it_waited() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        host.gate(Some("g"), Some(1)).unwrap();
        let first = record("a", State::Running, Some("g"), &conversation_id());
        put(&host, &first);
        let fake = Fake::default();
        let guard = host.writer.lock().await;
        let (result, ()) = tokio::join!(host.restart_on(&fake, "a"), async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let mut held = first.clone();
            held.state = State::Held;
            host.save(&held).unwrap();
            put(
                &host,
                &record("b", State::Running, Some("g"), &conversation_id()),
            );
            drop(guard);
        });
        let error = result.unwrap_err();
        assert!(matches!(error, SessionError::AtLimit { .. }), "{error:?}");
    }

    #[tokio::test]
    async fn a_resume_onto_a_held_conversation_leaves_the_pane_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        let shared = conversation_id();
        put(&host, &record("a", State::Held, None, &shared));
        put(&host, &record("b", State::Running, None, &shared));
        let fake = Fake::default();
        let error = host.resume_on(&fake, "a", None, None).await.unwrap_err();
        assert!(error.to_string().contains("already holds"), "{error}");
        assert!(
            fake.killed.lock().unwrap().is_empty(),
            "the pane was killed"
        );
        assert_eq!(host.load("a").unwrap().state, State::Held);
    }

    /// A process in a process group of its own, as an old session's
    /// group is.
    fn own_group(program: &str, args: &[&str]) -> (std::process::Child, i32) {
        use std::os::unix::process::CommandExt as _;
        let child = std::process::Command::new(program)
            .args(args)
            .process_group(0)
            .spawn()
            .unwrap();
        let pgid = i32::try_from(child.id()).unwrap();
        (child, pgid)
    }

    fn end_group(mut child: std::process::Child, pgid: i32) {
        if let Some(pid) = rustix::process::Pid::from_raw(pgid) {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
        let _ = child.wait();
    }

    #[tokio::test]
    async fn a_resume_refused_for_the_old_group_leaves_the_pane_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        let (child, pgid) = own_group("/bin/sleep", &["30"]);
        let mut held = record("a", State::Held, None, &conversation_id());
        held.pgid = Some(pgid);
        held.boot_id = crate::service::boot_id();
        put(&host, &held);
        let fake = Fake::default();
        let result = host.resume_on(&fake, "a", None, None).await;
        end_group(child, pgid);
        let error = result.unwrap_err();
        assert!(
            error.to_string().contains(&format!("kill -- -{pgid}")),
            "{error}"
        );
        assert!(
            fake.killed.lock().unwrap().is_empty(),
            "the pane was killed"
        );
        assert_eq!(host.load("a").unwrap(), held);
    }

    #[tokio::test]
    async fn a_restart_waits_for_its_group_and_refuses_one_that_stays() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        let fake = Fake::default();

        // A group that empties within the wait: the restart goes on.
        let (mut child, pgid) = own_group("/bin/sleep", &["1"]);
        let reaper = std::thread::spawn(move || child.wait());
        let mut running = record("a", State::Running, None, &conversation_id());
        running.pgid = Some(pgid);
        running.boot_id = crate::service::boot_id();
        put(&host, &running);
        let restarted = host.restart_on(&fake, "a").await;
        let _ = reaper.join();
        let restarted = restarted.unwrap();
        assert_eq!((restarted.state, restarted.launches), (State::Running, 2));

        // A group that outlives the wait: refused after the pane ended,
        // naming the restore that then holds the session.
        let (child, pgid) = own_group("/bin/sleep", &["60"]);
        let mut running = record("b", State::Running, None, &conversation_id());
        running.pgid = Some(pgid);
        running.boot_id = crate::service::boot_id();
        put(&host, &running);
        let result = host.restart_on(&fake, "b").await;
        end_group(child, pgid);
        let error = result.unwrap_err();
        assert!(
            error.to_string().contains(&format!("kill -- -{pgid}")),
            "{error}"
        );
        assert!(error.to_string().contains("restore holds"), "{error}");
        assert!(fake.killed.lock().unwrap().contains(&"kersh-b".to_owned()));
        assert_eq!(host.load("b").unwrap(), running);
    }

    /// The note of `launch`, whose wrapper has already exited.
    fn note(launch: u32, pgid: Option<i32>) -> Note {
        let (mut wrapper, wrapper_pid) = own_group("/usr/bin/true", &[]);
        wrapper.wait().unwrap();
        Note {
            launch,
            wrapper_pid,
            harness_pid: pgid,
            pgid,
            boot_id: crate::service::boot_id(),
            exit: None,
        }
    }

    /// No watcher runs in this test, so the note is never folded before
    /// the stop: the stop reads it.
    #[tokio::test]
    async fn a_stop_before_the_first_poll_names_and_records_the_surviving_group() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        let fake = Fake::default();
        let (child, pgid) = own_group("/bin/sleep", &["60"]);
        put(
            &host,
            &record("a", State::Running, None, &conversation_id()),
        );
        crate::paths::write_json(&host.paths.note("a"), &note(1, Some(pgid))).unwrap();
        let stopped = host.stop_on(&fake, "a").await.map(crate::restore::shown);
        let resumed = host.resume_on(&fake, "a", None, None).await;
        end_group(child, pgid);

        let stopped = stopped.unwrap();
        assert_eq!(stopped.state, State::Ended);
        let reason = stopped.reason.unwrap();
        assert!(reason.ends_with(&format!("kill -- -{pgid}")), "{reason}");
        assert_eq!(host.load("a").unwrap().pgid, Some(pgid));
        let error = resumed.unwrap_err();
        assert!(
            error.to_string().contains(&format!("kill -- -{pgid}")),
            "{error}"
        );
    }

    /// The wrapper writes the group after its first note, so it can report
    /// it only while the pane ends.
    #[tokio::test]
    async fn a_stop_names_a_group_reported_while_the_pane_ended() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        let (child, pgid) = own_group("/bin/sleep", &["60"]);
        put(
            &host,
            &record("a", State::Running, None, &conversation_id()),
        );
        crate::paths::write_json(&host.paths.note("a"), &note(1, None)).unwrap();
        let mut last = note(1, Some(pgid));
        last.exit = Some(crate::wrapper::Exit {
            kind: ExitKind::Ended,
            status: Some(0),
            reason: "exit status 0".to_owned(),
            at: crate::util::now_rfc3339(),
        });
        let fake = Fake {
            note_on_kill: Some((host.paths.note("a"), last)),
            ..Fake::default()
        };
        let stopped = host.stop_on(&fake, "a").await.map(crate::restore::shown);
        end_group(child, pgid);
        let reason = stopped.unwrap().reason.unwrap();
        assert!(reason.ends_with(&format!("kill -- -{pgid}")), "{reason}");
    }

    /// The wrapper outlives the pane and reports the group as its last
    /// act, so the stop waits for the wrapper its first note names.
    #[tokio::test]
    async fn a_stop_waits_for_a_wrapper_only_the_note_names() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        let (child, pgid) = own_group("/bin/sleep", &["60"]);
        put(
            &host,
            &record("a", State::Running, None, &conversation_id()),
        );
        let path = host.paths.note("a");
        let ready = tmp.path().join("ready");
        let last = tmp.path().join("last.json");
        // Once it is hung up, it moves the last note into place, and
        // `exec` makes that move its exit. Without a hang-up it ends by
        // itself after some 30 seconds.
        let (mut wrapper, wrapper_pid) = own_group(
            "/bin/sh",
            &[
                "-c",
                r#"trap 'sleep 0.5; exec mv "$2" "$3"' HUP; : > "$1"
                i=0; while [ "$i" -lt 500 ]; do i=$((i + 1)); sleep 0.05; done"#,
                "wrapper",
                ready.to_str().unwrap(),
                last.to_str().unwrap(),
                path.to_str().unwrap(),
            ],
        );
        while !ready.exists() {
            std::thread::sleep(Duration::from_millis(20));
        }
        let by_wrapper = |pgid| Note {
            wrapper_pid,
            ..note(1, pgid)
        };
        crate::paths::write_json(&path, &by_wrapper(None)).unwrap();
        crate::paths::write_json(&last, &by_wrapper(Some(pgid))).unwrap();
        let reaper = std::thread::spawn(move || wrapper.wait());
        let stopped = host
            .stop_on(&Fake::default(), "a")
            .await
            .map(crate::restore::shown);
        let _ = reaper.join();
        end_group(child, pgid);
        let reason = stopped.unwrap().reason.unwrap();
        assert!(reason.ends_with(&format!("kill -- -{pgid}")), "{reason}");
    }

    /// The wrapper writes its first note only as the pane is killed, and
    /// the group as its last act: a restart waits for that wrapper too.
    #[tokio::test]
    async fn a_restart_waits_for_a_wrapper_first_named_as_the_pane_is_killed() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        let (child, pgid) = own_group("/bin/sleep", &["60"]);
        put(
            &host,
            &record("a", State::Running, None, &conversation_id()),
        );
        let path = host.paths.note("a");
        let last = tmp.path().join("last.json");
        let (mut wrapper, wrapper_pid) = own_group(
            "/bin/sh",
            &[
                "-c",
                r#"until [ -f "$1" ]; do sleep 0.02; done; sleep 0.5; exec mv "$2" "$1""#,
                "wrapper",
                path.to_str().unwrap(),
                last.to_str().unwrap(),
            ],
        );
        let reaper = std::thread::spawn(move || wrapper.wait());
        let by_wrapper = |pgid| Note {
            wrapper_pid,
            ..note(1, pgid)
        };
        crate::paths::write_json(&last, &by_wrapper(Some(pgid))).unwrap();
        let fake = Fake {
            note_on_kill: Some((path, by_wrapper(None))),
            ..Fake::default()
        };
        let restarted = host.restart_on(&fake, "a").await;
        let _ = reaper.join();
        end_group(child, pgid);
        assert!(
            fake.created.lock().unwrap().is_empty(),
            "a second launch while the first one ends"
        );
        let error = restarted.unwrap_err();
        assert!(
            error.to_string().contains(&format!("kill -- -{pgid}")),
            "{error}"
        );
    }

    /// A group number means nothing on another boot: a process that has it
    /// now is not the session's, whatever a later note says of this boot.
    #[tokio::test]
    async fn a_group_from_another_or_an_unknown_boot_is_never_named() {
        for (boot, noted) in [(Some("earlier"), true), (None, true), (None, false)] {
            let tmp = tempfile::tempdir().unwrap();
            let host = host(tmp.path());
            let (unrelated, pgid) = own_group("/bin/sleep", &["60"]);
            let mut held = record("a", State::Held, None, &conversation_id());
            held.launches = 2;
            held.pgid = Some(pgid);
            held.pgid_launch = Some(1);
            held.boot_id = boot.map(str::to_owned);
            put(&host, &held);
            if noted {
                crate::paths::write_json(&host.paths.note("a"), &note(2, None)).unwrap();
            }
            let resumed = host.resume_on(&Fake::default(), "a", None, None).await;
            end_group(unrelated, pgid);
            let resumed = resumed.unwrap_or_else(|error| panic!("{boot:?} {noted}: {error}"));
            assert_eq!((resumed.launches, resumed.pgid), (3, None));
            // Only an unknown boot leaves something to say.
            let said = preface(&host, "a").contains("couldn't check");
            assert_eq!(said, boot.is_none(), "{boot:?} {noted}");
        }
    }

    /// What the last launch prints above the agent.
    fn preface(host: &Host, id: &str) -> String {
        let launch = std::fs::read_to_string(host.paths.launch(id)).unwrap();
        let launch: LaunchFile = serde_json::from_str(&launch).unwrap();
        launch.preface.unwrap_or_default()
    }

    /// A held pane starts nothing, so it does not say that a check for
    /// another process did not run; the launch after it does.
    #[tokio::test]
    async fn a_held_pane_does_not_warn_of_an_unchecked_group() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        let (unrelated, pgid) = own_group("/bin/sleep", &["60"]);
        let mut lost = record("a", State::Lost, None, &conversation_id());
        lost.pgid = Some(pgid);
        put(&host, &lost);
        let how = restoring::How::Hold {
            message: String::new(),
            ret: None,
        };
        host.launch_again(&Fake::default(), &mut lost, how, None)
            .await
            .unwrap();
        end_group(unrelated, pgid);
        assert_eq!(preface(&host, "a"), "");
        assert_eq!(lost.pgid, Some(pgid), "the next launch needs it");
    }

    /// A number of a group that was seen empty is forgotten, and the note
    /// that names it does not bring it back: a later group can have it.
    #[tokio::test]
    async fn a_group_seen_empty_is_forgotten() {
        for by in ["stop", "ended", "held"] {
            let tmp = tempfile::tempdir().unwrap();
            let host = host(tmp.path());
            put(
                &host,
                &record("a", State::Running, None, &conversation_id()),
            );
            let (child, pgid) = own_group("/bin/sleep", &["60"]);
            let mut last = note(1, Some(pgid));
            let kind = match by {
                "stop" => None,
                "ended" => Some(ExitKind::Ended),
                _ => Some(ExitKind::Held),
            };
            last.exit = kind.map(|kind| crate::wrapper::Exit {
                kind,
                status: Some(0),
                reason: "exit status 0".to_owned(),
                at: crate::util::now_rfc3339(),
            });
            crate::paths::write_json(&host.paths.note("a"), &last).unwrap();
            host.watch_once().await;
            host.watch_once().await;
            assert_eq!(host.load("a").unwrap().pgid, Some(pgid), "{by}: it runs");
            end_group(child, pgid);
            if by == "stop" {
                host.watch_once().await;
                let running = host.load("a").unwrap();
                assert_eq!(running.pgid, Some(pgid), "the session still runs");
                host.stop_on(&Fake::default(), "a").await.unwrap();
            } else {
                host.watch_once().await;
            }
            assert_eq!(host.load("a").unwrap().pgid, None, "{by}");

            // An unrelated group gets the number.
            let (unrelated, reused) = own_group("/bin/sleep", &["60"]);
            last.pgid = Some(reused);
            crate::paths::write_json(&host.paths.note("a"), &last).unwrap();
            let begun = Instant::now();
            let resumed = host.resume_on(&Fake::default(), "a", None, None).await;
            let took = begun.elapsed();
            end_group(unrelated, reused);
            assert_eq!(resumed.unwrap().launches, 2, "{by}");
            assert!(took < crate::restore::GROUP_WAIT, "{by}: waited {took:?}");
        }
    }

    /// Without a boot id nothing ties a group to the session. While a
    /// group with its number runs, a stop and a resume say that the check
    /// did not run, and give no number; with none, there is nothing to say.
    #[tokio::test]
    async fn a_group_check_that_could_not_run_is_said() {
        for runs in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let host = host(tmp.path());
            let (child, pgid) = own_group("/bin/sleep", &["60"]);
            let mut child = Some(child);
            if !runs {
                end_group(child.take().unwrap(), pgid);
            }
            let mut held = record("a", State::Held, None, &conversation_id());
            held.pgid = Some(pgid);
            held.pgid_launch = Some(held.launches);
            put(&host, &held);
            let stopped = host.stop_on(&Fake::default(), "a").await;
            let resumed = host.resume_on(&Fake::default(), "a", None, None).await;
            if let Some(child) = child {
                end_group(child, pgid);
            }
            resumed.unwrap();
            let reason = stopped.unwrap().reason.unwrap();
            let shown = preface(&host, "a");
            for text in [&reason, &shown] {
                assert_eq!(text.contains("couldn't check"), runs, "{text}");
                assert!(!text.contains(&pgid.to_string()), "{text}");
            }
        }
    }

    /// A group an earlier launch reported is not the stopped launch's, so
    /// the stop neither waits on it nor names it.
    #[tokio::test]
    async fn a_stop_ignores_the_note_of_an_older_launch() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        let fake = Fake::default();
        let (child, pgid) = own_group("/bin/sleep", &["60"]);
        let mut running = record("a", State::Running, None, &conversation_id());
        running.launches = 2;
        put(&host, &running);
        crate::paths::write_json(&host.paths.note("a"), &note(1, Some(pgid))).unwrap();
        let started = Instant::now();
        let stopped = host.stop_on(&fake, "a").await;
        let took = started.elapsed();
        end_group(child, pgid);
        let stopped = stopped.unwrap();
        assert_eq!(stopped.reason.as_deref(), Some("stopped"));
        assert_eq!(stopped.pgid, None);
        assert!(took < crate::restore::GROUP_WAIT, "waited {took:?}");
    }

    /// No watcher runs in this test, so the relaunch itself must read
    /// which group its launch left, before the pane ends or while it does.
    #[tokio::test]
    async fn a_relaunch_before_the_first_poll_is_refused_beside_a_surviving_child() {
        for (state, while_ending) in [
            (State::Running, false),
            (State::Running, true),
            (State::Held, false),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let host = host(tmp.path());
            let (child, pgid) = own_group("/bin/sleep", &["60"]);
            put(&host, &record("a", state, None, &conversation_id()));
            let path = host.paths.note("a");
            let reported = note(1, Some(pgid));
            let mut fake = Fake::default();
            if while_ending {
                crate::paths::write_json(&path, &note(1, None)).unwrap();
                fake.note_on_kill = Some((path, reported));
            } else {
                crate::paths::write_json(&path, &reported).unwrap();
            }
            let result = if state == State::Running {
                host.restart_on(&fake, "a").await
            } else {
                host.resume_on(&fake, "a", None, None).await
            };
            end_group(child, pgid);
            assert!(
                fake.created.lock().unwrap().is_empty(),
                "{state} {while_ending}: a second launch beside the child"
            );
            let error = result.unwrap_err();
            assert!(
                error.to_string().contains(&format!("kill -- -{pgid}")),
                "{error}"
            );
        }
    }

    /// The session's own harness runs its conversation; before the first
    /// poll only the note says that the process is its own.
    #[tokio::test]
    async fn a_restart_before_the_first_poll_knows_its_own_harness() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        let script = tmp.path().join("claude");
        std::fs::write(&script, "while :; do sleep 1; done\n").unwrap();
        let conversation = conversation_id();
        let (child, pgid) = own_group(
            "/bin/sh",
            &[script.to_str().unwrap(), "--session-id", &conversation],
        );
        let mut running = record("a", State::Running, None, &conversation);
        running.boot_id = crate::service::boot_id();
        put(&host, &running);
        crate::paths::write_json(&host.paths.note("a"), &note(1, Some(pgid))).unwrap();
        let fake = Fake::default();
        let result = host.restart_on(&fake, "a").await;
        end_group(child, pgid);
        // The fake pane ends no process, so the harness outlives it.
        let error = result.unwrap_err();
        assert!(error.to_string().contains("pane ended"), "{error}");
        assert_eq!(*fake.killed.lock().unwrap(), ["kersh-a"]);
    }

    #[test]
    fn a_held_record_does_not_own_its_old_group() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        let script = tmp.path().join("claude");
        std::fs::write(&script, "while :; do sleep 1; done\n").unwrap();
        let conversation = conversation_id();
        let (child, pgid) = own_group(
            "/bin/sh",
            &[script.to_str().unwrap(), "--resume", &conversation],
        );
        let mut held = record("a", State::Held, None, &conversation);
        held.pgid = Some(pgid);
        held.boot_id = crate::service::boot_id();
        let as_held = host.check_conversation_free(Harness::ClaudeCode, &conversation, Some(&held));
        let mut running = held.clone();
        running.state = State::Running;
        let as_running =
            host.check_conversation_free(Harness::ClaudeCode, &conversation, Some(&running));
        end_group(child, pgid);
        let error = as_held.unwrap_err();
        assert!(
            error.to_string().contains(&format!("pid {pgid}")),
            "{error}"
        );
        as_running.unwrap();
    }

    #[tokio::test]
    async fn resume_and_restart_relaunch_through_the_session_server() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        put(&host, &record("a", State::Held, None, &conversation_id()));
        let fake = Fake::default();
        let resumed = host.resume_on(&fake, "a", None, None).await.unwrap();
        assert_eq!((resumed.state, resumed.launches), (State::Running, 2));
        assert_eq!(*fake.killed.lock().unwrap(), ["kersh-a"]);
        assert_eq!(*fake.created.lock().unwrap(), ["kersh-a"]);
        let error = host.resume_on(&fake, "a", None, None).await.unwrap_err();
        assert!(error.to_string().contains("is running"), "{error}");
        let restarted = host.restart_on(&fake, "a").await.unwrap();
        assert_eq!(restarted.launches, 3);
    }

    /// A resume that gives a limit stores it for the group before the gate,
    /// as a start does, so it replaces a limit an earlier start stored.
    #[tokio::test]
    async fn a_resume_that_gives_a_limit_replaces_the_stored_one() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        host.gate(Some("g"), Some(1)).unwrap();
        put(
            &host,
            &record("a", State::Held, Some("g"), &conversation_id()),
        );
        put(
            &host,
            &record("b", State::Running, Some("g"), &conversation_id()),
        );
        let fake = Fake::default();
        let error = host.resume_on(&fake, "a", None, None).await.unwrap_err();
        assert!(matches!(error, SessionError::AtLimit { .. }), "{error:?}");
        let resumed = host.resume_on(&fake, "a", None, Some(5)).await.unwrap();
        assert_eq!(resumed.state, State::Running);
        assert_eq!(host.groups().unwrap().get("g"), Some(&5));
    }

    /// A limit needs a group, on a resume as on a start.
    #[tokio::test]
    async fn a_resume_that_gives_a_limit_to_a_session_with_no_group_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let host = host(tmp.path());
        put(&host, &record("a", State::Held, None, &conversation_id()));
        let fake = Fake::default();
        let error = host.resume_on(&fake, "a", None, Some(5)).await.unwrap_err();
        assert!(matches!(error, SessionError::Usage { .. }), "{error:?}");
        assert!(error.to_string().contains("no group"), "{error}");
        assert!(fake.created.lock().unwrap().is_empty());
    }
}
