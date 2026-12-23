use crate::{
    project::{self, Draft, Launch},
    win::{self, ChildJob, PortState},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use url::Url;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Stopped,
    Starting,
    Running,
    Stopping,
    Error,
}

impl Status {
    fn active(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Stopping)
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum HttpState {
    Idle,
    Waiting,
    Ready,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum BrowserState {
    NotRequested,
    Requested,
    Failed,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Log {
    pub id: u64,
    pub time: String,
    pub source: &'static str,
    pub text: String,
    pub tone: Option<&'static str>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    #[serde(flatten)]
    pub draft: Draft,
    pub id: String,
    pub status: Status,
    pub run_id: u64,
    pub detail: String,
    pub process_alive: bool,
    pub port_state: PortState,
    pub http_state: HttpState,
    pub browser_state: BrowserState,
    pub actual_url: Option<String>,
    pub available: bool,
    pub logs: Vec<Log>,
    #[serde(skip)]
    cancel: Option<Arc<AtomicBool>>,
    #[serde(skip)]
    open_requested: bool,
    #[serde(skip)]
    restart_requested: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Notice {
    id: u64,
    title: String,
    detail: String,
    tone: Option<&'static str>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Snapshot {
    pub revision: u64,
    pub ready: bool,
    pub projects: Vec<Project>,
    pub notice: Option<Notice>,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    id: String,
    draft: Draft,
}

#[derive(Serialize, Deserialize)]
struct Store {
    next: u64,
    projects: Vec<Stored>,
}

struct Inner {
    revision: u64,
    next: u64,
    log_id: u64,
    next_run: u64,
    shutting_down: bool,
    projects: Vec<Project>,
    grants: Vec<PathBuf>,
    notice: Option<Notice>,
}

type Publish = dyn Fn(&Snapshot) + Send + Sync;
type Browser = dyn Fn(&Url) -> Result<(), String> + Send + Sync;
pub struct Manager {
    inner: Mutex<Inner>,
    settings: PathBuf,
    event: Box<Publish>,
    browser: Box<Browser>,
    startup_limit: Duration,
}

fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn create_project(id: String, draft: Draft) -> Project {
    let available = draft.folder.is_dir();
    Project {
        id,
        draft,
        status: Status::Stopped,
        run_id: 0,
        detail: String::new(),
        process_alive: false,
        port_state: PortState::Unknown,
        http_state: HttpState::Idle,
        browser_state: BrowserState::NotRequested,
        actual_url: None,
        logs: Vec::new(),
        available,
        cancel: None,
        open_requested: false,
        restart_requested: false,
    }
}

fn idle_port_state(url: &str, rows: Option<&[win::Listener]>) -> PortState {
    project::local_url(url).map_or(PortState::Unknown, |url| win::port_state(&url, rows, None))
}

fn clock() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        % 86400;
    format!(
        "{:02}:{:02}:{:02}Z",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

impl Manager {
    pub fn migrate_legacy(settings: &Path, legacy: &Path) -> Result<(), String> {
        if settings.try_exists().map_err(message)? {
            return Ok(());
        }
        let bytes = match fs::read(legacy) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(message(error)),
        };
        serde_json::from_slice::<Store>(&bytes)
            .map_err(|error| format!("The PoC registrations could not be read: {error}"))?;
        let backup = settings.with_file_name("projects.legacy-poc.json");
        Self::write_new_file(&backup, &bytes).map_err(message)?;
        Self::write_new_file(settings, &bytes).map_err(message)
    }

    fn write_new_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        fs::create_dir_all(path.parent().expect("registration file has a parent"))?;
        let temporary = path.with_extension(format!("{}.migration", std::process::id()));
        let result = {
            let mut file = fs::File::options()
                .write(true)
                .create_new(true)
                .open(&temporary)?;
            file.write_all(bytes).and_then(|_| file.sync_all())
        };
        let result = result.and_then(|_| match fs::hard_link(&temporary, path) {
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            result => result,
        });
        let _ = fs::remove_file(&temporary);
        result
    }

    pub fn new(
        settings: PathBuf,
        event: impl Fn(&Snapshot) + Send + Sync + 'static,
        browser: impl Fn(&Url) -> Result<(), String> + Send + Sync + 'static,
        startup_limit: Duration,
    ) -> Arc<Self> {
        let (store, warning) = match fs::read(&settings) {
            Ok(bytes) => match serde_json::from_slice::<Store>(&bytes) {
                Ok(store) => (store, None),
                Err(error) => (
                    Store {
                        next: 0,
                        projects: vec![],
                    },
                    Some(error.to_string()),
                ),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (
                Store {
                    next: 0,
                    projects: vec![],
                },
                None,
            ),
            Err(error) => (
                Store {
                    next: 0,
                    projects: vec![],
                },
                Some(error.to_string()),
            ),
        };
        let mut inner = Inner {
            revision: 0,
            next: store.next,
            log_id: 0,
            next_run: 0,
            shutting_down: false,
            grants: vec![],
            projects: store
                .projects
                .into_iter()
                .map(|entry| create_project(entry.id, entry.draft))
                .collect(),
            notice: None,
        };
        if let Some(detail) = warning {
            inner.notice("Could not read Steve registrations", detail, true);
        }
        Arc::new(Self {
            inner: Mutex::new(inner),
            settings,
            event: Box::new(event),
            browser: Box::new(browser),
            startup_limit,
        })
    }

    #[cfg(test)]
    pub fn snapshot(&self) -> Snapshot {
        self.inner.lock().unwrap().snapshot()
    }

    pub fn refresh(&self) -> Snapshot {
        let mut inner = self.inner.lock().unwrap();
        let mut changed = false;
        let rows = inner
            .projects
            .iter()
            .any(|project| !project.status.active())
            .then(|| win::listeners().ok())
            .flatten();
        for project in &mut inner.projects {
            let available = project.draft.folder.is_dir();
            changed |= available != project.available;
            project.available = available;
            if !project.status.active() {
                let state = idle_port_state(&project.draft.url, rows.as_deref());
                changed |= state != project.port_state;
                project.port_state = state;
            }
        }
        if changed {
            self.publish(&mut inner);
        }
        inner.snapshot()
    }

    fn publish(&self, inner: &mut Inner) {
        inner.revision += 1;
        (self.event)(&inner.snapshot());
    }

    pub fn notice(&self, title: &str, detail: String, error: bool) {
        let mut inner = self.inner.lock().unwrap();
        inner.notice(title, detail, error);
        self.publish(&mut inner);
    }

    pub fn inspect_selected(&self, path: &Path) -> Result<Draft, String> {
        let draft = project::inspect(path)?;
        let canonical = project::canonical_folder(&draft.folder)?;
        let mut inner = self.inner.lock().unwrap();
        if !inner
            .grants
            .iter()
            .any(|grant| project::same_folder(grant, &canonical))
        {
            inner.grants.push(canonical);
        }
        Ok(draft)
    }

    fn write_settings<'a>(
        &self,
        next: u64,
        projects: impl IntoIterator<Item = &'a Project>,
    ) -> Result<(), String> {
        let parent = self
            .settings
            .parent()
            .ok_or("The settings directory is unavailable.")?;
        fs::create_dir_all(parent).map_err(message)?;
        let store = Store {
            next,
            projects: projects
                .into_iter()
                .map(|p| Stored {
                    id: p.id.clone(),
                    draft: p.draft.clone(),
                })
                .collect(),
        };
        let temp = self.settings.with_extension("tmp");
        let mut file = fs::File::create(&temp).map_err(message)?;
        serde_json::to_writer_pretty(&mut file, &store).map_err(message)?;
        file.flush().map_err(message)?;
        file.sync_all().map_err(message)?;
        drop(file);
        fs::rename(&temp, &self.settings).map_err(message)
    }

    pub fn save(&self, mut draft: Draft, id: Option<String>) -> Result<String, String> {
        draft.name = draft.name.trim().to_owned();
        draft.command = draft.command.trim().to_owned();
        if draft.name.is_empty() || draft.command.is_empty() {
            return Err("Enter a display name and a startup command.".into());
        }
        draft.url = project::local_url(&draft.url)?.to_string();
        if draft
            .startup_timeout_seconds
            .is_some_and(|seconds| !(1..=600).contains(&seconds))
        {
            return Err("Startup timeout must be between 1 and 600 seconds.".into());
        }

        let mut inner = self.inner.lock().unwrap();
        let editing = match id.as_ref() {
            Some(id) => Some(
                inner
                    .projects
                    .iter()
                    .position(|project| &project.id == id)
                    .ok_or("The project was removed.")?,
            ),
            None => None,
        };
        if editing.is_some_and(|index| inner.projects[index].status.active()) {
            return Err("Stop this project before editing it.".into());
        }
        let previously_selected = editing.is_some_and(|index| {
            project::same_folder(&inner.projects[index].draft.folder, &draft.folder)
        });
        if !previously_selected
            && !inner
                .grants
                .iter()
                .any(|grant| project::same_folder(grant, &draft.folder))
        {
            return Err("Select or drop this folder before registering it.".into());
        }
        let canonical = project::canonical_folder(&draft.folder)?;
        if !project::same_folder(&canonical, &draft.folder) {
            return Err("The folder now resolves to a different path. Select it again.".into());
        }
        draft.folder = project::display_path(&canonical);
        for (index, other) in inner.projects.iter().enumerate() {
            if Some(index) != editing && project::same_folder(&other.draft.folder, &canonical) {
                return Err("This folder is already registered.".into());
            }
        }
        let next = inner.next + u64::from(editing.is_none());
        let key = id.unwrap_or_else(|| format!("native-{next}"));
        let mut projects = inner.projects.clone();
        let mut project = create_project(key.clone(), draft);
        project.port_state = idle_port_state(&project.draft.url, win::listeners().ok().as_deref());
        if let Some(index) = editing {
            project.logs = std::mem::take(&mut projects[index].logs);
            projects[index] = project;
        } else {
            projects.push(project);
        }
        self.write_settings(next, &projects)?;
        inner.next = next;
        inner.projects = projects;
        self.publish(&mut inner);
        Ok(key)
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        let index = inner
            .projects
            .iter()
            .position(|project| project.id == id)
            .ok_or("Project unavailable.")?;
        if inner.projects[index].status.active() {
            return Err("Stop this project before removing it.".into());
        }
        let mut projects = inner.projects.clone();
        projects.remove(index);
        self.write_settings(inner.next, &projects)?;
        inner.projects = projects;
        self.publish(&mut inner);
        Ok(())
    }

    pub fn clear(&self, id: &str) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(project) = inner.project(id) {
            project.logs.clear();
            self.publish(&mut inner);
        }
    }

    pub fn reorder(&self, id: &str, target: &str) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        let position = |id: &str| {
            inner
                .projects
                .iter()
                .position(|project| project.id == id)
                .ok_or("The repository list changed. Try again.")
        };
        let from = position(id)?;
        let to = position(target)?;
        if from == to {
            return Ok(());
        }
        let mut order: Vec<_> = inner.projects.iter().collect();
        let moved = order.remove(from);
        order.insert(to, moved);
        self.write_settings(inner.next, order)?;
        if from < to {
            inner.projects[from..=to].rotate_left(1);
        } else {
            inner.projects[to..=from].rotate_right(1);
        }
        self.publish(&mut inner);
        Ok(())
    }

    pub fn start(
        self: &Arc<Self>,
        id: &str,
        confirmed_command: &str,
        confirmed_folder: &Path,
    ) -> Result<(), String> {
        let next = {
            let mut inner = self.inner.lock().unwrap();
            if inner.shutting_down {
                return Err("Steve is closing.".into());
            }
            let project = inner.project(id).ok_or("Project unavailable.")?;
            if project.status.active() {
                return Err("The project is already starting, running, or stopping.".into());
            }
            if project.draft.command != confirmed_command
                || project.draft.folder != confirmed_folder
            {
                return Err("The project changed. Review the startup command again.".into());
            }
            if !project.draft.folder.is_dir() {
                project.available = false;
                project.status = Status::Error;
                project.detail =
                    "Project folder is missing. Edit the registration to pick its new location."
                        .into();
                self.publish(&mut inner);
                return Err("Project folder is missing.".into());
            }
            let next = inner.prepare_start(id);
            self.publish(&mut inner);
            next
        };
        self.spawn_run(id, next);
        Ok(())
    }

    fn spawn_run(self: &Arc<Self>, id: &str, (run, draft, cancel): (u64, Draft, Arc<AtomicBool>)) {
        let manager = Arc::clone(self);
        let id = id.to_owned();
        thread::spawn(move || {
            let result = manager.run(&id, run, &draft, &cancel);
            manager.finish(&id, run, result, &cancel);
        });
    }

    pub fn restart(&self, id: &str, run: u64, command: &str, folder: &Path) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        if inner.shutting_down {
            return Err("Steve is closing.".into());
        }
        let project = inner.project(id).ok_or("Project unavailable.")?;
        if project.status != Status::Running || project.run_id != run {
            return Err("The running session changed. Open its actions and try again.".into());
        }
        if project.draft.command != command || project.draft.folder != folder {
            return Err("The project changed. Review the startup command again.".into());
        }
        if !project.draft.folder.is_dir() {
            return Err(
                "Project folder is missing. Stop the project and update its registration.".into(),
            );
        }
        project.restart_requested = true;
        self.request_stop(&mut inner, id, "Stopping process group for restart");
        Ok(())
    }

    pub fn stop(&self, id: &str) {
        let mut inner = self.inner.lock().unwrap();
        let Some(project) = inner.project(id) else {
            return;
        };
        if !matches!(project.status, Status::Starting | Status::Running) {
            return;
        }
        let detail = if project.status == Status::Starting {
            "Cancelling startup"
        } else {
            "Stopping process group"
        };
        self.request_stop(&mut inner, id, detail);
    }

    fn request_stop(&self, inner: &mut Inner, id: &str, detail: &str) {
        let project = inner.project(id).unwrap();
        if let Some(cancel) = &project.cancel {
            cancel.store(true, Ordering::Release);
        }
        project.status = Status::Stopping;
        project.detail = detail.into();
        project.open_requested = false;
        inner.log(id, "steve", format!("{detail}…"), Some("warning"));
        self.publish(inner);
    }

    pub fn cancel_all(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.shutting_down = true;
        for project in &mut inner.projects {
            project.restart_requested = false;
            project.open_requested = false;
            if let Some(cancel) = &project.cancel {
                cancel.store(true, Ordering::Release);
            }
        }
    }

    pub fn open(&self, id: &str) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        let project = inner.project(id).ok_or("Project unavailable.")?;
        if project.status != Status::Running
            || project.port_state != PortState::Managed
            || project.http_state != HttpState::Ready
        {
            return Err("Wait for the managed HTTP response before opening the URL.".into());
        }
        project.open_requested = true;
        Ok(())
    }

    pub fn terminal(&self, id: &str) -> Result<(), String> {
        win::open_terminal(&self.registered_folder(id)?)
    }

    pub fn editor(&self, id: &str) -> Result<(), String> {
        let registered = self.registered_folder(id)?;
        let folder = project::canonical_folder(&registered)?;
        if !project::same_folder(&folder, &registered) {
            return Err("The folder now resolves to a different path. Select it again.".into());
        }
        win::open_editor(win::Editor::VS_CODE, &folder)
    }

    fn registered_folder(&self, id: &str) -> Result<PathBuf, String> {
        let folder = self
            .inner
            .lock()
            .unwrap()
            .project(id)
            .ok_or("Project unavailable.")?
            .draft
            .folder
            .clone();
        Ok(folder)
    }

    fn dispatch_browser(&self, inner: &mut Inner, id: &str, url: &Url) {
        let result = (self.browser)(url);
        if let Some(project) = inner.project(id) {
            project.browser_state = if result.is_ok() {
                BrowserState::Requested
            } else {
                BrowserState::Failed
            };
        }
        match result {
            Ok(()) => {
                inner.log(
                    id,
                    "steve",
                    format!("Browser open requested · {url}"),
                    Some("success"),
                );
                inner.notice("Browser open requested", url.to_string(), false);
            }
            Err(error) => {
                inner.log(id, "steve", error.clone(), Some("error"));
                inner.notice("Could not open browser", error, true);
            }
        }
    }

    fn run(&self, id: &str, run: u64, draft: &Draft, cancel: &AtomicBool) -> RunResult {
        let configured = project::local_url(&draft.url).map_err(Failure::error)?;
        let folder = project::canonical_folder(&draft.folder).map_err(Failure::error)?;
        if !project::same_folder(&folder, &draft.folder) {
            return Err(Failure::error(
                "The folder now resolves to a different path. Select it again.",
            ));
        }
        if cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        self.preflight(&configured)?;
        let launch: Launch = project::resolve_launch(draft).map_err(Failure::error)?;
        if cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        let (job, stdout, stderr) = ChildJob::spawn(&launch, &folder).map_err(|error| {
            Failure::error(format!(
                "Windows could not start the managed process: {error}"
            ))
        })?;
        let (sender, receiver) = mpsc::sync_channel(512);
        let out = sender.clone();
        thread::spawn(move || pipe_lines(stdout, "stdout", out));
        thread::spawn(move || pipe_lines(stderr, "stderr", sender));
        {
            let mut inner = self.inner.lock().unwrap();
            if let Some(project) = inner.project(id) {
                project.process_alive = true;
                project.port_state = PortState::Free;
                if project.status == Status::Starting {
                    project.detail = "Waiting for owned HTTP response".into();
                }
            }
            inner.log(
                id,
                "steve",
                format!("Started root PID {} in a Windows Job.", job.pid),
                None,
            );
            self.publish(&mut inner);
        }
        let timeout = draft
            .startup_timeout_seconds
            .map(Duration::from_secs)
            .unwrap_or(self.startup_limit);
        let result = self.monitor(id, run, cancel, &job, &receiver, configured, timeout);
        let stopped = job
            .stop()
            .map_err(|error| Failure::error(format!("Could not confirm process cleanup: {error}")));
        let mut ignored = vec![];
        self.drain_logs(id, &receiver, &mut ignored, 1024);
        stopped?;
        result
    }

    fn preflight(&self, configured: &Url) -> RunResult {
        let rows = win::listeners().map_err(|error| {
            Failure::error(format!("Cannot inspect Windows TCP ownership: {error}"))
        })?;
        if win::port_state(configured, Some(&rows), None) == PortState::InUse {
            return Err(Failure::conflict(configured));
        }
        Ok(())
    }

    fn monitor(
        &self,
        id: &str,
        run: u64,
        cancel: &AtomicBool,
        job: &ChildJob,
        receiver: &Receiver<PipeLine>,
        configured: Url,
        startup_limit: Duration,
    ) -> RunResult {
        let until = Instant::now() + startup_limit;
        let mut candidates = Vec::new();
        let mut ready_once = false;
        let mut next_check = Instant::now();
        loop {
            self.drain_logs(id, receiver, &mut candidates, 256);
            if cancel.load(Ordering::Acquire) {
                return Ok(());
            }
            let exit = job.root_exit().map_err(Failure::error)?;
            if !ready_once || Instant::now() >= next_check {
                // A probe failure after startup changes health, while the Job stays owned.
                let rows = match win::listeners() {
                    Ok(rows) => Some(rows),
                    Err(error) if !ready_once => {
                        return Err(Failure::error(format!(
                            "Cannot inspect Windows TCP ownership: {error}"
                        )))
                    }
                    Err(_) => None,
                };
                let port = win::port_state(&configured, rows.as_deref(), Some(job));
                let rows = rows.as_deref().unwrap_or_default();
                if !ready_once {
                    if port == PortState::InUse {
                        return Err(Failure::conflict(&configured));
                    }
                    if let Some(code) = exit {
                        return Err(Failure::error(format!("The managed startup process exited with code {code}. Check Console output and installed dependencies.")));
                    }
                    if Instant::now() < until
                        && port == PortState::Managed
                        && win::ready(job, &configured, rows)
                        && Instant::now() < until
                    {
                        let mut inner = self.inner.lock().unwrap();
                        let project = inner
                            .project(id)
                            .ok_or_else(|| Failure::error("Project was removed."))?;
                        if project.run_id != run
                            || project.status != Status::Starting
                            || cancel.load(Ordering::Acquire)
                        {
                            return Ok(());
                        }
                        project.status = Status::Running;
                        project.port_state = port;
                        project.http_state = HttpState::Ready;
                        project.detail.clear();
                        project.actual_url = Some(configured.to_string());
                        inner.log(
                            id,
                            "steve",
                            format!("Verified owned listener and HTTP readiness at {configured}"),
                            Some("success"),
                        );
                        self.dispatch_browser(&mut inner, id, &configured);
                        self.publish(&mut inner);
                        ready_once = true;
                    } else if Instant::now() >= until {
                        if let Some(actual) = candidates.iter().find(|url| {
                            url.port_or_known_default() != configured.port_or_known_default()
                                && win::has_owned_listener(job, url, rows)
                        }) {
                            return Err(Failure::error(format!(
                                "This project opened {actual} instead of fixed URL {configured}. Update the startup command or URL, then retry."
                            )));
                        }
                        return Err(Failure::error(format!(
                            "Startup timed out after {} seconds waiting for an owned HTTP response at {configured}. Check the URL or increase Startup timeout.",
                            startup_limit.as_secs()
                        )));
                    } else {
                        let mut inner = self.inner.lock().unwrap();
                        if let Some(project) = inner.project(id) {
                            if project.run_id == run
                                && project.status == Status::Starting
                                && project.port_state != port
                            {
                                project.port_state = port;
                                self.publish(&mut inner);
                            }
                        }
                    }
                } else {
                    if let Some(code) = exit {
                        if job.active().map_err(Failure::error)? == 0 {
                            return Err(Failure::error(format!("The managed process group exited. Startup process exit code {code}.")));
                        }
                    }
                    let healthy = port == PortState::Managed && win::ready(job, &configured, rows);
                    let mut inner = self.inner.lock().unwrap();
                    let project = inner
                        .project(id)
                        .ok_or_else(|| Failure::error("Project was removed."))?;
                    if project.run_id != run
                        || project.status != Status::Running
                        || cancel.load(Ordering::Acquire)
                    {
                        return Ok(());
                    }
                    let health = if healthy {
                        HttpState::Ready
                    } else {
                        HttpState::Unavailable
                    };
                    let changed = project.http_state != health;
                    let port_changed = project.port_state != port;
                    let manual = std::mem::take(&mut project.open_requested);
                    project.http_state = health;
                    project.port_state = port;
                    if changed {
                        let summary = if healthy {
                            "HTTP response restored."
                        } else {
                            "HTTP response unavailable. Managed processes are still running."
                        };
                        inner.log(
                            id,
                            "steve",
                            format!("{summary} {configured}"),
                            Some(if healthy { "success" } else { "warning" }),
                        );
                        if !healthy {
                            inner.notice("HTTP response unavailable", configured.to_string(), true);
                        }
                    }
                    if manual {
                        if healthy {
                            self.dispatch_browser(&mut inner, id, &configured);
                        } else {
                            inner.notice(
                                "Could not open URL",
                                "Wait for the managed HTTP response to recover.".into(),
                                true,
                            );
                        }
                    }
                    if changed || port_changed || manual {
                        self.publish(&mut inner);
                    }
                }
                next_check = Instant::now() + Duration::from_millis(750);
            }
            thread::sleep(Duration::from_millis(95));
        }
    }

    fn drain_logs(
        &self,
        id: &str,
        receiver: &Receiver<PipeLine>,
        candidates: &mut Vec<Url>,
        limit: usize,
    ) {
        let lines: Vec<_> = receiver.try_iter().take(limit).collect();
        if lines.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        for (source, line) in lines {
            if candidates.len() < 6 {
                if let Some(url) = advertised_url(&line) {
                    if !candidates.contains(&url) {
                        candidates.push(url);
                    }
                }
            }
            inner.log(id, source, line, None);
        }
        self.publish(&mut inner);
    }

    fn finish(self: &Arc<Self>, id: &str, run: u64, result: RunResult, cancel: &AtomicBool) {
        let mut inner = self.inner.lock().unwrap();
        let Some(project) = inner.project(id) else {
            return;
        };
        if project.run_id != run {
            return;
        }
        let restarting = std::mem::take(&mut project.restart_requested);
        project.actual_url = None;
        project.cancel = None;
        project.open_requested = false;
        project.process_alive = false;
        project.http_state = HttpState::Idle;
        project.port_state = idle_port_state(&project.draft.url, win::listeners().ok().as_deref());
        project.available = project.draft.folder.is_dir();
        match result {
            Ok(()) => {
                project.status = Status::Stopped;
                project.detail.clear();
                let detail = if cancel.load(Ordering::Acquire) {
                    "Process group stopped."
                } else {
                    "Process finished."
                };
                inner.log(id, "steve", detail.into(), None);
                if restarting && !inner.shutting_down {
                    let next = inner.prepare_start(id);
                    self.publish(&mut inner);
                    drop(inner);
                    self.spawn_run(id, next);
                    return;
                }
            }
            Err(failure) => {
                project.status = if failure.port_conflict {
                    Status::Stopped
                } else {
                    Status::Error
                };
                if failure.port_conflict {
                    project.port_state = PortState::InUse;
                }
                let detail = if restarting {
                    format!("Restart aborted. {}", failure.detail)
                } else {
                    failure.detail
                };
                if failure.port_conflict {
                    project.detail.clear();
                } else {
                    project.detail = detail.clone();
                }
                inner.log(id, "steve", detail, Some("error"));
            }
        }
        self.publish(&mut inner);
    }
}

impl Inner {
    fn prepare_start(&mut self, id: &str) -> (u64, Draft, Arc<AtomicBool>) {
        self.next_run += 1;
        let run = self.next_run;
        let project = self.project(id).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        project.run_id = run;
        project.status = Status::Starting;
        project.cancel = Some(cancel.clone());
        project.actual_url = None;
        project.process_alive = false;
        project.port_state = PortState::Unknown;
        project.http_state = HttpState::Waiting;
        project.browser_state = BrowserState::NotRequested;
        project.detail = "Checking the configured local endpoint".into();
        let draft = project.draft.clone();
        self.log(id, "steve", format!("› {}", draft.command), Some("command"));
        (run, draft, cancel)
    }

    fn project(&mut self, id: &str) -> Option<&mut Project> {
        self.projects.iter_mut().find(|project| project.id == id)
    }
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            revision: self.revision,
            ready: true,
            projects: self.projects.clone(),
            notice: self.notice.clone(),
        }
    }
    fn log(&mut self, id: &str, source: &'static str, text: String, tone: Option<&'static str>) {
        self.log_id += 1;
        let sequence = self.log_id;
        if let Some(project) = self.project(id) {
            project.logs.push(Log {
                id: sequence,
                time: clock(),
                source,
                text,
                tone,
            });
            let excess = project.logs.len().saturating_sub(800);
            if excess > 0 {
                project.logs.drain(..excess);
            }
        }
    }

    fn notice(&mut self, title: &str, detail: String, error: bool) {
        self.log_id += 1;
        self.notice = Some(Notice {
            id: self.log_id,
            title: title.to_owned(),
            detail,
            tone: error.then_some("error"),
        });
    }
}

struct Failure {
    port_conflict: bool,
    detail: String,
}
type RunResult = Result<(), Failure>;
impl Failure {
    fn conflict(url: &Url) -> Self {
        Self {
            port_conflict: true,
            detail: format!(
                "Port already in use at {url}. Free the port yourself or edit the project URL."
            ),
        }
    }

    fn error(detail: impl std::fmt::Display) -> Self {
        Self {
            port_conflict: false,
            detail: detail.to_string(),
        }
    }
}

type PipeLine = (&'static str, String);

fn pipe_lines(mut reader: impl Read, source: &'static str, sender: SyncSender<PipeLine>) {
    const LIMIT: usize = 4096;
    let mut buffer = [0; 8192];
    let mut line = Vec::new();
    let mut truncated = false;
    loop {
        let Ok(count) = reader.read(&mut buffer) else {
            break;
        };
        if count == 0 {
            break;
        }
        for byte in buffer[..count].iter().copied() {
            if byte == b'\n' {
                if !push_line(&sender, source, &line, truncated) {
                    return;
                }
                line.clear();
                truncated = false;
            } else if line.len() < LIMIT {
                line.push(byte);
            } else {
                truncated = true;
            }
        }
    }
    if !line.is_empty() {
        push_line(&sender, source, &line, truncated);
    }
}

fn push_line(
    sender: &SyncSender<PipeLine>,
    source: &'static str,
    line: &[u8],
    truncated: bool,
) -> bool {
    let raw = String::from_utf8_lossy(line);
    let mut clean = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\u{1b}' && chars.next_if_eq(&'[').is_some() {
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else if !character.is_control() || character == '\t' {
            clean.push(character);
        }
    }
    if truncated {
        clean.push_str(" … [line truncated]");
    }
    sender.send((source, clean)).is_ok()
}

fn advertised_url(line: &str) -> Option<Url> {
    let (_, address) = line.split_once("Local:")?;
    project::local_url(address.split_whitespace().next()?).ok()
}

#[cfg(test)]
#[path = "supervisor/tests.rs"]
mod tests;
