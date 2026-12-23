//! The session calls on [`Client`]: one per session command, with the
//! same data the command prints as JSON.
//!
//! Writes go to the host over `host.sock`, in the protocol of
//! [`crate::proto`]; a client that needs a write and finds no host starts
//! one, unless `auto_start: false`. Reads (`ps`, `events`, `screen`) need
//! no host: they read the records and events files and the session server
//! directly. The calls block; an async caller runs them on a blocking
//! thread.

use std::io::BufRead as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use reqwest::Method;
use serde::Serialize;
use serde_json::Value;

use super::Client;
use crate::events::Event;
use crate::paths::Paths;
use crate::proto::{self, Launch, ResumeBody, SendBody};
use crate::runtime::{Config, RuntimeEntry};
use crate::session::{
    AgentRef, HarnessBuild, Mode, Record, Screen, SessionError, StartRequest, State,
};
use crate::setup::SetupReport;

/// Record changes from the host, as [`Client::ps_follow`] yields them:
/// every record first, then each change.
#[derive(Debug)]
pub struct RecordStream {
    reader: std::io::BufReader<reqwest::blocking::Response>,
}

impl Iterator for RecordStream {
    type Item = Result<Record, SessionError>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut line = String::new();
        loop {
            line.clear();
            match self.reader.read_line(&mut line) {
                Ok(0) => return None,
                Ok(_) if line.trim().is_empty() => {}
                Ok(_) => {
                    return Some(
                        serde_json::from_str(&line)
                            .map_err(|error| failed(format!("a bad record: {error}"))),
                    );
                }
                Err(error) => return Some(Err(failed(error))),
            }
        }
    }
}

/// The error a response carries, or the response.
fn checked(
    response: reqwest::blocking::Response,
) -> Result<reqwest::blocking::Response, SessionError> {
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    proto::check_schema(
        "the host's response",
        Some(header(proto::SCHEMA_HEADER).as_deref().unwrap_or("0")),
        header(proto::VERSION_HEADER).as_deref(),
    )?;
    if response.status().is_success() {
        return Ok(response);
    }
    let status = response.status();
    let text = response.text().map_err(failed)?;
    Err(serde_json::from_str::<SessionError>(&text)
        .unwrap_or_else(|_| failed(format!("the host answered {status}: {text}"))))
}

/// A response's JSON body; null for an empty one.
fn json_of(response: reqwest::blocking::Response) -> Result<Value, SessionError> {
    let bytes = response.bytes().map_err(failed)?;
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&bytes)
        .map_err(|error| failed(format!("the host sent a bad result: {error}")))
}

/// A session id as one path segment. Ids are short and safe; anything
/// else is refused before it reaches a URL.
fn segment(id: &str) -> Result<&str, SessionError> {
    if crate::runtime::safe_name(id) {
        Ok(id)
    } else {
        Err(SessionError::NotFound { id: id.to_owned() })
    }
}

fn from_value<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, SessionError> {
    serde_json::from_value(value)
        .map_err(|error| SessionError::failed(format!("the host sent a bad result: {error}")))
}

fn failed(error: impl std::fmt::Display) -> SessionError {
    SessionError::failed(error.to_string())
}

impl Client {
    /// Use these state and config directories instead of the user's.
    #[must_use]
    pub fn with_paths(mut self, paths: Paths) -> Self {
        self.paths = paths;
        self
    }

    /// The state and config directories this client uses.
    #[must_use]
    pub const fn paths(&self) -> &Paths {
        &self.paths
    }

    /// Refuse a running host of another protocol schema before anything
    /// is sent to it. A schema 1 host reads JSON lines and cannot answer
    /// HTTP, so its `host.lock` is the only place its schema shows. An
    /// older host is to be stopped; against a newer one this build is the
    /// one to update, because stopping the host would bring an older one
    /// back. A held pane's RET asks through here too.
    fn same_schema_host(&self) -> Result<(), SessionError> {
        let Some(lock) = crate::host::read_lock(&self.paths) else {
            return Ok(());
        };
        if lock.schema == proto::PROTOCOL_SCHEMA {
            return Ok(());
        }
        if lock.newer_than_this() {
            return Err(SessionError::failed(format!(
                "the running host is kersh {} (pid {}) and speaks protocol schema {}, but this \
                 kersh {} speaks schema {}; nothing was sent; update `{}` to work with the \
                 newer host",
                lock.version,
                lock.pid,
                lock.schema,
                proto::VERSION,
                proto::PROTOCOL_SCHEMA,
                crate::host::this_program()
            )));
        }
        let auto_start = Config::load(&self.paths).map_or(true, |config| config.auto_start());
        let then = if auto_start {
            "the next kersh command starts a host of this build"
        } else {
            "`kersh host` starts a host of this build"
        };
        Err(SessionError::failed(format!(
            "the running host is kersh {} (pid {}) and speaks protocol schema {}, but this \
             kersh {} speaks schema {}; stop the old host with `kill {}`, and {then}",
            lock.version,
            lock.pid,
            lock.schema,
            proto::VERSION,
            proto::PROTOCOL_SCHEMA,
            lock.pid
        )))
    }

    fn connect_host(&self, start: bool) -> Result<UnixStream, SessionError> {
        let socket = self.paths.host_sock();
        if let Ok(stream) = UnixStream::connect(&socket) {
            self.same_schema_host()?;
            return Ok(stream);
        }
        if !start {
            return Err(SessionError::failed("no host runs"));
        }
        let config = Config::load(&self.paths).map_err(SessionError::failed)?;
        if !config.auto_start() {
            return Err(SessionError::failed(
                "no host runs and auto_start is off; `kersh host` starts one",
            ));
        }
        crate::paths::private_dir(&self.paths.state).map_err(failed)?;
        let manager = config.service_manager();
        // An installed unit that does not start (launchd has not loaded
        // it, or systemd refuses it) falls back to a one-shot host. A
        // systemd unit that is only not enabled still starts here.
        // host.lock keeps a second host from running if the unit starts
        // one later. Without a systemd user manager no one-shot host can
        // start either, so the client says that once and stops.
        let unit_started = crate::service::installed_for(manager, &self.paths)
            && match crate::service::start_unit(manager) {
                Ok(()) => true,
                Err(error) => {
                    let note = crate::service::unit_start_failed(manager, &error)
                        .map_err(SessionError::failed)?;
                    eprintln!("kersh: {note}");
                    false
                }
            };
        if !unit_started {
            crate::service::spawn(
                manager,
                &crate::host::label(&self.paths, "host"),
                &crate::service::host_argv(&self.paths),
                &crate::service::host_env(),
                &self.paths.state.join("host.log"),
                &self.paths.state,
            )
            .map_err(SessionError::failed)?;
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Ok(stream) = UnixStream::connect(&socket) {
                return Ok(stream);
            }
            if Instant::now() > deadline {
                return Err(SessionError::failed(format!(
                    "the host did not start; see {}",
                    self.paths.state.join("host.log").display()
                )));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Send one request to the host, starting the host when none runs.
    fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> Result<reqwest::blocking::Response, SessionError> {
        drop(self.connect_host(true)?);
        let http = reqwest::blocking::Client::builder()
            .unix_socket(self.paths.host_sock())
            .timeout(None)
            .build()
            .map_err(failed)?;
        let mut request = http
            .request(method, format!("http://{}{path}", proto::AUTHORITY))
            .header(proto::SCHEMA_HEADER, proto::PROTOCOL_SCHEMA.to_string())
            .header(proto::VERSION_HEADER, proto::VERSION);
        if let Some(body) = body {
            request = request
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body);
        }
        checked(request.send().map_err(failed)?)
    }

    /// A call without a body; its JSON result, or null when it has none.
    fn call(&self, method: Method, path: &str) -> Result<Value, SessionError> {
        json_of(self.request(method, path, None)?)
    }

    /// A call with a JSON body.
    fn call_with(
        &self,
        method: Method,
        path: &str,
        body: &impl Serialize,
    ) -> Result<Value, SessionError> {
        let body = serde_json::to_vec(body).map_err(failed)?;
        json_of(self.request(method, path, Some(body))?)
    }

    fn record(&self, id: &str) -> Result<Record, SessionError> {
        let path = self.paths.record(id);
        if !crate::runtime::safe_name(id) || !path.is_file() {
            return Err(SessionError::NotFound { id: id.to_owned() });
        }
        crate::session::read_record(&path)
    }

    /// Sessions, from the records on disk: those named by `ids` (all when
    /// empty), in `state` when given. Each headless record carries its
    /// last progress line. `kersh ps`.
    pub fn ps(&self, ids: &[String], state: Option<State>) -> Result<Vec<Record>, SessionError> {
        let mut records = if ids.is_empty() {
            crate::session::read_records(&self.paths.sessions())?
        } else {
            ids.iter()
                .map(|id| self.record(id))
                .collect::<Result<Vec<_>, _>>()?
        };
        records.retain(|record| state.is_none_or(|state| record.state == state));
        for record in &mut records {
            record.progress = self.progress(record);
        }
        Ok(records)
    }

    fn progress(&self, record: &Record) -> Option<String> {
        if record.mode != Mode::Headless {
            return None;
        }
        crate::events::read(&self.paths.events(&record.id), 0)
            .ok()?
            .pop()
            .map(|event| event.summary)
    }

    /// Every record, then each change, from the host. `kersh ps --follow`.
    pub fn ps_follow(&self) -> Result<RecordStream, SessionError> {
        let response = self.request(Method::GET, "/v1/changes", None)?;
        Ok(RecordStream {
            reader: std::io::BufReader::new(response),
        })
    }

    /// Start a session and return its record. `kersh start`.
    ///
    /// The agent file, its skill, and the instructions file resolve here,
    /// in the caller's directory and environment; the host gets the
    /// resolved launch.
    pub fn start(&self, request: &StartRequest) -> Result<Record, SessionError> {
        let launch = self.resolve_start(request)?;
        from_value(self.call_with(Method::POST, "/v1/launches", &launch)?)
    }

    /// Resolve a start against this client's stores and runtimes, without
    /// starting it.
    pub fn resolve_start(&self, request: &StartRequest) -> Result<Launch, SessionError> {
        let agent = request
            .agent
            .as_deref()
            .map(|name| self.stores.load(name))
            .transpose()
            .map_err(|error| SessionError::usage(error.to_string()))?;
        if agent.is_none() && request.harness.is_none() && request.runtime.is_none() {
            return Err(SessionError::usage(
                "name an agent, or give --harness or --runtime",
            ));
        }
        let runtimes = crate::runtime::load_runtimes(&self.paths).map_err(SessionError::usage)?;
        let resolved = crate::runtime::resolve(agent.as_ref(), &runtimes, request)
            .map_err(SessionError::usage)?;
        if resolved.settings.harness == crate::session::Harness::Rig
            && let Some(agent) = agent.as_ref().filter(|agent| agent.meta.model.is_empty())
        {
            return Err(SessionError::usage(format!(
                "`{}` names no model, so rig cannot run it; give it a `model` or another harness",
                agent.meta.name
            )));
        }

        let mut system = String::new();
        if let Some(agent) = &agent {
            system.push_str(&agent.body);
        }
        let skill = request
            .skill
            .clone()
            .or_else(|| agent.as_ref().and_then(|agent| agent.meta.skill.clone()));
        if let Some(skill) = skill {
            let body = crate::skill::resolve(&skill).map_err(SessionError::failed)?;
            if !body.trim().is_empty() {
                if !system.is_empty() {
                    system.push_str("\n\n");
                }
                system.push_str(body.trim());
            }
        }
        if let Some(file) = &request.instructions_file {
            let text = std::fs::read_to_string(file)
                .map_err(|error| SessionError::usage(format!("{}: {error}", file.display())))?;
            if !text.trim().is_empty() {
                if !system.is_empty() {
                    system.push_str("\n\n");
                }
                system.push_str(text.trim());
            }
        }

        let cwd = match &request.cwd {
            Some(dir) => dir.clone(),
            None => std::env::current_dir().map_err(failed)?,
        };
        let cwd = std::fs::canonicalize(&cwd)
            .map_err(|error| SessionError::usage(format!("{}: {error}", cwd.display())))?;
        if let Some(name) = &request.name
            && name.trim().is_empty()
        {
            return Err(SessionError::usage("--name is empty"));
        }
        if request.labels.keys().any(String::is_empty) {
            return Err(SessionError::usage(
                "a label needs a key: --label KEY=VALUE",
            ));
        }
        Ok(Launch {
            settings: resolved.settings,
            flags: resolved.flags,
            agent: agent.as_ref().map(|agent| AgentRef {
                name: agent.meta.name.clone(),
                path: self.stores.agent_path(&agent.meta.name).unwrap_or_default(),
                overrides: resolved.overrides.clone(),
            }),
            runtime_name: request
                .runtime
                .clone()
                .or_else(|| agent.as_ref().and_then(|agent| agent.meta.runtime.clone())),
            system_text: (!system.trim().is_empty()).then_some(system),
            cwd,
            labels: request.labels.clone(),
            group: request.group.clone(),
            max_running: request.max_running,
            name: request.name.clone(),
            prompt: request.prompt.clone(),
            resume_conversation: request.resume_conversation.clone(),
            size: request.size,
        })
    }

    /// End a session and close its pane. `kersh stop`.
    pub fn stop(&self, id: &str) -> Result<Record, SessionError> {
        let path = format!("/v1/sessions/{}/stop", segment(id)?);
        from_value(self.call(Method::POST, &path)?)
    }

    /// Continue a held or ended session's conversation in a new pane;
    /// a headless session needs a prompt. `max_running`, when given,
    /// becomes the group's limit before the gate, as a start's does.
    /// `kersh resume`.
    pub fn resume(
        &self,
        id: &str,
        prompt: Option<&str>,
        max_running: Option<u32>,
    ) -> Result<Record, SessionError> {
        let path = format!("/v1/sessions/{}/resume", segment(id)?);
        let body = ResumeBody {
            prompt: prompt.map(str::to_owned),
            max_running,
        };
        from_value(self.call_with(Method::POST, &path, &body)?)
    }

    /// Restart an interactive session on its conversation. `kersh
    /// restart`.
    pub fn restart(&self, id: &str) -> Result<Record, SessionError> {
        let path = format!("/v1/sessions/{}/restart", segment(id)?);
        from_value(self.call(Method::POST, &path)?)
    }

    /// Stop the session server by its recorded pid, start a new one, and
    /// restore every session from its record and last capture. The way
    /// past a server of another rmux wire version. `kersh restart --mux`.
    pub fn restart_mux(&self) -> Result<Vec<Record>, SessionError> {
        from_value(self.call(Method::POST, "/v1/mux/restart")?)
    }

    /// RET in a held pane, from the pane's wrapper: the host runs the
    /// held command, gated like a resume.
    pub(crate) fn held_return(&self, id: &str) -> Result<(), SessionError> {
        let path = format!("/v1/sessions/{}/held-return", segment(id)?);
        self.call(Method::POST, &path).map(|_| ())
    }

    /// Type `text` into a running interactive session, then Enter.
    /// `kersh send`.
    pub fn send(&self, id: &str, text: &str) -> Result<(), SessionError> {
        self.send_body(
            id,
            &SendBody {
                text: text.to_owned(),
                ..SendBody::default()
            },
        )
    }

    /// Paste text, press named keys, or both, as `body` says. An unknown
    /// key name is refused before anything is typed. `kersh send --key`.
    pub fn send_body(&self, id: &str, body: &SendBody) -> Result<(), SessionError> {
        if let Some(key) = body.unknown_key() {
            return Err(SessionError::usage(format!(
                "`{key}` is not a key name; use a tmux name such as Enter, Escape, Up, Down, Tab, BSpace, C-c or y"
            )));
        }
        let path = format!("/v1/sessions/{}/send", segment(id)?);
        self.call_with(Method::POST, &path, body).map(|_| ())
    }

    /// A headless session's events after `since`, from its events file.
    /// `kersh events`.
    pub fn events(&self, id: &str, since: u64) -> Result<Vec<Event>, SessionError> {
        self.record(id)?;
        crate::events::read(&self.paths.events(id), since).map_err(failed)
    }

    /// A session's screen, from the session server. `kersh screen`.
    pub fn screen(&self, id: &str) -> Result<Screen, SessionError> {
        let record = self.record(id)?;
        let (size, lines) =
            crate::mux::screen_direct(&self.paths, &record.rmux_session).map_err(|error| {
                SessionError::failed(format!(
                    "session {id} ({}) has no screen to read: {error}",
                    record.state
                ))
            })?;
        Ok(Screen {
            id: id.to_owned(),
            cols: size.cols,
            rows: size.rows,
            lines,
        })
    }

    /// Delete an ended session's record, events, and temp dir. `kersh
    /// rm`.
    pub fn rm(&self, id: &str) -> Result<(), SessionError> {
        let path = format!("/v1/sessions/{}", segment(id)?);
        self.call(Method::DELETE, &path).map(|_| ())
    }

    /// Hand this terminal to the session until `C-]`. `kersh attach`.
    pub fn attach(&self, id: &str) -> Result<(), SessionError> {
        let record = self.record(id)?;
        // An ended or lost session has no pane: say so and what brings it
        // back, rather than the session server's own error.
        if matches!(record.state, State::Ended | State::Lost) {
            return Err(SessionError::failed(format!(
                "session {id} is {} and has no terminal to attach to; `kersh resume {id}` brings it back",
                record.state
            )));
        }
        let result =
            crate::mux::attach(&self.paths, &record.rmux_session).map_err(SessionError::failed);
        // A detach is one of the times the screen is captured, for a
        // restore to print above the agent. Only a running host does it.
        if let Ok(id) = segment(id)
            && self.connect_host(false).is_ok()
        {
            let _ = self.call(Method::POST, &format!("/v1/sessions/{id}/capture"));
        }
        result
    }

    /// The build each harness would run: the host's answer when one runs,
    /// else this process captures the login environment itself. `kersh
    /// harness list`.
    pub fn harness_list(&self) -> Result<Vec<HarnessBuild>, SessionError> {
        if self.connect_host(false).is_ok() {
            return from_value(self.call(Method::GET, "/v1/harnesses")?);
        }
        let env =
            crate::login_env::capture(&crate::service::entry()).map_err(SessionError::failed)?;
        Ok(crate::harness::list(&env))
    }

    /// Each signed-in harness account's plan usage, read through the
    /// harness's own `/usage` report: the host's answer when one runs,
    /// else this process captures the login environment itself. `kersh
    /// usage`.
    pub fn usage(&self) -> Result<crate::usage::Usage, SessionError> {
        if self.connect_host(false).is_ok() {
            return from_value(self.call(Method::GET, "/v1/usage")?);
        }
        let env =
            crate::login_env::capture(&crate::service::entry()).map_err(SessionError::failed)?;
        crate::paths::private_dir(&self.paths.state).map_err(failed)?;
        Ok(crate::usage::read(&env, &self.paths.state))
    }

    /// Write an agent file into the user-level store and return its path.
    /// An existing, different file is kept unless `force`. `kersh agent
    /// add`.
    pub fn agent_add(&self, file: &Path, force: bool) -> Result<PathBuf, SessionError> {
        let text = std::fs::read_to_string(file)
            .map_err(|error| SessionError::usage(format!("{}: {error}", file.display())))?;
        let name = crate::agent::declared_name(&text).ok_or_else(|| {
            SessionError::usage(format!(
                "{}: the frontmatter names no agent",
                file.display()
            ))
        })?;
        if !crate::runtime::safe_name(&name) {
            return Err(SessionError::usage(format!(
                "`{name}` is not a valid agent name"
            )));
        }
        let dir = self.paths.user_agents().join(&name);
        let path = dir.join("AGENT.md");
        crate::agent::Agent::parse(&text, &path, &name)
            .map_err(|error| SessionError::usage(error.to_string()))?;
        if let Ok(existing) = std::fs::read_to_string(&path)
            && existing != text
            && !force
        {
            return Err(SessionError::failed(format!(
                "{} exists and differs; --force replaces it",
                path.display()
            )));
        }
        std::fs::create_dir_all(&dir).map_err(failed)?;
        crate::paths::write_private(&path, text.as_bytes()).map_err(failed)?;
        Ok(path)
    }

    /// Add or replace a runtime from a YAML file. `kersh runtime add`.
    pub fn runtime_add(&self, name: &str, file: &Path) -> Result<PathBuf, SessionError> {
        crate::runtime::add(&self.paths, name, file).map_err(SessionError::usage)
    }

    /// Every runtime. `kersh runtime list`.
    pub fn runtime_list(&self) -> Result<Vec<RuntimeEntry>, SessionError> {
        crate::runtime::list(&self.paths).map_err(SessionError::failed)
    }

    /// One runtime by name. `kersh runtime show`.
    pub fn runtime_show(&self, name: &str) -> Result<RuntimeEntry, SessionError> {
        self.runtime_list()?
            .into_iter()
            .find(|entry| entry.name == name)
            .ok_or_else(|| {
                SessionError::usage(format!(
                    "no runtime `{name}` in runtimes.yml; `kersh runtime list` lists them"
                ))
            })
    }

    /// Run gaff's registration for `harness` and check each piece of its
    /// wiring. `kersh setup`.
    pub fn setup(&self, harness: crate::session::Harness) -> Result<SetupReport, SessionError> {
        let cwd = std::env::current_dir().map_err(failed)?;
        crate::setup::setup(harness, &cwd).map_err(SessionError::usage)
    }

    /// The agent-memory block, from `root` or the configured store.
    /// `kersh memories`.
    pub fn memories(&self, root: Option<&Path>) -> Result<String, SessionError> {
        let config = Config::load(&self.paths).map_err(SessionError::failed)?;
        let root = root.map(Path::to_path_buf).or(config.memory.root);
        crate::memories::generate(root.as_deref()).map_err(SessionError::failed)
    }

    /// Write and load the `kersh-host` unit, which starts the host at
    /// login. `kersh service install`.
    pub fn service_install(&self) -> Result<crate::service::ServiceStatus, SessionError> {
        let config = Config::load(&self.paths).map_err(SessionError::failed)?;
        crate::service::install(config.service_manager(), &self.paths).map_err(SessionError::failed)
    }

    /// Stop, unload, and remove the `kersh-host` unit. `kersh service
    /// stop`.
    pub fn service_stop(&self) -> Result<crate::service::ServiceStatus, SessionError> {
        let config = Config::load(&self.paths).map_err(SessionError::failed)?;
        crate::service::stop(config.service_manager()).map_err(SessionError::failed)
    }

    /// Check the harnesses, the host and server, the service unit, gaff
    /// and its registration, the guard per harness and mode, and the
    /// eng.rip tools, against the login environment. `kersh doctor`.
    pub fn doctor(&self) -> Result<crate::doctor::DoctorReport, SessionError> {
        let config = Config::load(&self.paths).map_err(SessionError::failed)?;
        let login =
            crate::login_env::capture(&crate::service::entry()).map_err(SessionError::failed)?;
        Ok(crate::doctor::doctor(&self.paths, &config, &login))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn an_id_that_is_not_one_safe_segment_is_refused() {
        assert_eq!(segment("acme-1").unwrap(), "acme-1");
        for id in ["", "a/b", "../mux/restart", "a?b", "a b", "a%2Fb"] {
            assert!(
                matches!(segment(id), Err(SessionError::NotFound { .. })),
                "{id:?} passed"
            );
        }
    }

    #[test]
    fn a_missing_runtime_points_to_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let client = Client::discover(dir.path()).with_paths(Paths::new(
            dir.path().join("state"),
            dir.path().join("config"),
        ));
        let error = client.runtime_show("nosuch").unwrap_err().to_string();
        assert!(error.contains("`kersh runtime list`"), "{error}");
    }
}
