use super::*;
use std::{net::TcpListener, sync::atomic::AtomicU64};

static NEXT: AtomicU64 = AtomicU64::new(1);
type Opens = Arc<Mutex<Vec<String>>>;

struct Harness {
    manager: Arc<Manager>,
    folder: PathBuf,
    opens: Opens,
}

impl Harness {
    fn new(should_fail_browser: bool) -> Self {
        Self::with_limit(should_fail_browser, Duration::from_secs(3))
    }
    fn with_limit(should_fail_browser: bool, startup_limit: Duration) -> Self {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../.poc-tests")
            .join(format!(
                "{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&folder).unwrap();
        let opens = Opens::default();
        let messages = opens.clone();
        let manager = Manager::new(
            folder.join("settings.json"),
            |_| {},
            move |url| {
                let mut log = messages.lock().unwrap();
                log.push(url.to_string());
                if should_fail_browser && log.len() == 1 {
                    Err("Injected failure from the browser dispatcher.".into())
                } else {
                    Ok(())
                }
            },
            startup_limit,
        );
        Self {
            manager,
            folder,
            opens,
        }
    }

    fn fixture(&self, name: &str) -> PathBuf {
        let path = self.folder.join(name);
        fs::create_dir(&path).unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/node");
        for file in ["package.json", "server.cjs"] {
            fs::copy(source.join(file), path.join(file)).unwrap();
        }
        path
    }

    fn add(&self, folder: &Path, command: &str, port: u16) -> (String, Draft) {
        let mut draft = self.manager.inspect_selected(folder).unwrap();
        draft.command = command.into();
        draft.url = endpoint(port);
        let id = self.manager.save(draft.clone(), None).unwrap();
        (id, draft)
    }

    fn await_status(&self, id: &str, status: Status) -> Project {
        self.await_project(id, |project| project.status == status)
    }

    fn await_project(&self, id: &str, condition: impl Fn(&Project) -> bool) -> Project {
        let until = Instant::now() + Duration::from_secs(24);
        loop {
            let project = self
                .manager
                .snapshot()
                .projects
                .into_iter()
                .find(|project| project.id == id)
                .unwrap();
            if condition(&project) {
                return project;
            }
            assert!(
                Instant::now() < until,
                "Unexpected state {:?}: {}\n{:?}",
                project.status,
                project.detail,
                project
                    .logs
                    .iter()
                    .rev()
                    .take(12)
                    .map(|line| &line.text)
                    .collect::<Vec<_>>()
            );
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn start(&self, id: &str, draft: &Draft) {
        self.manager
            .start(id, &draft.command, &draft.folder)
            .unwrap();
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.manager.cancel_all();
        let deadline = Instant::now() + Duration::from_secs(5);
        while self
            .manager
            .snapshot()
            .projects
            .iter()
            .any(|project| project.status.active())
            && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(30));
        }
    }
}

fn endpoint(port: u16) -> String {
    format!("http://127.0.0.1:{port}/")
}
fn bind() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").unwrap()
}
fn spare_port() -> u16 {
    bind().local_addr().unwrap().port()
}

#[test]
fn idle_port_occupancy_updates_without_starting_or_probing_an_external_server() {
    let h = Harness::new(false);
    let port = spare_port();
    let (id, draft) = h.add(
        &h.fixture("idle port monitor"),
        &format!("node server.cjs --port={port}"),
        port,
    );
    let state = || {
        h.manager
            .refresh()
            .projects
            .into_iter()
            .find(|p| p.id == id)
            .unwrap()
    };
    let initial = state();
    assert_eq!(initial.port_state, PortState::Free);
    let external = TcpListener::bind(("127.0.0.1", port)).unwrap();
    external.set_nonblocking(true).unwrap();
    let occupied = state();
    assert_eq!(occupied.port_state, PortState::InUse);
    assert_eq!(occupied.status, Status::Stopped);
    assert_eq!(occupied.run_id, 0);
    assert!(!occupied.process_alive);
    assert_eq!(occupied.http_state, HttpState::Idle);
    assert_eq!(occupied.browser_state, BrowserState::NotRequested);
    assert_eq!(
        external.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert!(h
        .manager
        .restart(&id, 0, &draft.command, &draft.folder)
        .is_err());
    assert!(h.manager.open(&id).is_err());
    h.manager.stop(&id);
    assert_eq!(state().port_state, PortState::InUse);
    assert!(h.opens.lock().unwrap().is_empty());
    drop(external);
    assert_eq!(state().port_state, PortState::Free);
    assert_eq!(state().run_id, 0);
    assert!(state().logs.is_empty());
    h.start(&id, &draft);
    let ready = h.await_status(&id, Status::Running);
    assert_eq!(ready.port_state, PortState::Managed);
    assert_eq!(ready.http_state, HttpState::Ready);
    h.manager.stop(&id);
    assert_eq!(
        h.await_status(&id, Status::Stopped).port_state,
        PortState::Free
    );
}

#[test]
fn tcp_table_failure_and_unverified_owners_do_not_imply_managed_or_free() {
    let url = project::local_url("http://127.0.0.1:55555/").unwrap();
    assert_eq!(win::port_state(&url, None, None), PortState::Unknown);
    let unknown_owner = win::Listener {
        address: "[::ffff:127.0.0.1]:55555".parse().unwrap(),
        pid: 0,
    };
    assert_eq!(
        win::port_state(&url, Some(&[unknown_owner]), None),
        PortState::InUse
    );
    let other_endpoint = win::Listener {
        address: "192.0.2.1:55555".parse().unwrap(),
        pid: 4321,
    };
    assert_eq!(
        win::port_state(&url, Some(&[other_endpoint]), None),
        PortState::Free
    );
}

#[test]
fn legacy_migration_backups_registrations_and_preserves_new_settings() {
    let h = Harness::new(false);
    let (id, _) = h.add(&h.fixture("legacy project"), "npm run dev", spare_port());
    let legacy = h.folder.join("settings.json");
    let target = h.folder.join("rc/projects.json");
    let original = fs::read(&legacy).unwrap();
    Manager::migrate_legacy(&target, &legacy).unwrap();
    let backup = target.with_file_name("projects.legacy-poc.json");
    assert_eq!(fs::read(&backup).unwrap(), original);
    let migrated = Manager::new(target.clone(), |_| {}, |_| Ok(()), Duration::from_secs(3));
    assert_eq!(migrated.snapshot().projects[0].id, id);
    migrated.remove(&id).unwrap();
    Manager::migrate_legacy(&target, &legacy).unwrap();
    assert_eq!(fs::read(&legacy).unwrap(), original);
    assert_eq!(fs::read(&backup).unwrap(), original);
    assert!(serde_json::from_slice::<Store>(&fs::read(&target).unwrap())
        .unwrap()
        .projects
        .is_empty());
    let invalid = h.folder.join("invalid.json");
    fs::write(&invalid, b"incomplete json").unwrap();
    let clean = h.folder.join("clean/projects.json");
    assert!(Manager::migrate_legacy(&clean, &invalid).is_err());
    assert!(!clean.exists());
    assert!(!clean.with_file_name("projects.legacy-poc.json").exists());
    Manager::migrate_legacy(&clean, &h.folder.join("absent.json")).unwrap();
    assert!(!clean.exists());
}

#[test]
fn existing_rc_settings_are_loaded_without_writing_or_importing_again() {
    let h = Harness::new(false);
    let first = h.fixture("RC first project");
    let second = h.fixture("RC second project");
    let file = h.folder.join("existing-rc.json");
    let document = serde_json::json!({
        "next": 9,
        "projects": [
            { "id": "native-9", "draft": {
                "name": "RC second project", "folder": second, "command": "npm run dev",
                "url": "http://127.0.0.1:3000/", "startupTimeoutSeconds": 60
            }},
            { "id": "native-2", "draft": {
                "name": "RC first project", "folder": first, "command": "npm run dev",
                "url": "http://127.0.0.1:3001/"
            }}
        ]
    });
    let bytes = serde_json::to_vec_pretty(&document).unwrap();
    fs::write(&file, &bytes).unwrap();
    let legacy = h.folder.join("unexpected-legacy.json");
    fs::write(&legacy, b"existing settings take precedence").unwrap();
    Manager::migrate_legacy(&file, &legacy).unwrap();

    let restored = Manager::new(file.clone(), |_| {}, |_| Ok(()), Duration::from_secs(3));
    let snapshot = restored.snapshot();
    assert_eq!(snapshot.projects[0].id, "native-9");
    assert_eq!(snapshot.projects[1].id, "native-2");
    assert_eq!(snapshot.projects[0].draft.folder, second);
    assert_eq!(snapshot.projects[0].draft.url, "http://127.0.0.1:3000/");
    assert_eq!(snapshot.projects[0].draft.startup_timeout_seconds, Some(60));
    assert!(snapshot.projects.iter().all(|project| project.status == Status::Stopped));
    assert_eq!(fs::read(file).unwrap(), bytes);
}

#[test]
fn restart_waits_for_the_job_tree_and_allocates_one_new_session() {
    let h = Harness::with_limit(false, Duration::from_secs(8));
    let port = spare_port();
    let (id, draft) = h.add(
        &h.fixture("再起動 & spaces"),
        &format!("node server.cjs --port={port}"),
        port,
    );
    h.start(&id, &draft);
    let first = h.await_status(&id, Status::Running);
    let old = pids(&first);
    assert_eq!(old.len(), 3);
    h.manager
        .restart(&id, first.run_id, &draft.command, &draft.folder)
        .unwrap();
    assert!(h
        .manager
        .restart(&id, first.run_id, &draft.command, &draft.folder)
        .is_err());
    assert!(h.manager.start(&id, &draft.command, &draft.folder).is_err());
    let next = h.await_project(&id, |p| {
        p.status == Status::Running && p.run_id != first.run_id
    });
    assert_eq!(pids(&next).len(), 6);
    assert!(old.iter().all(|pid| !win::process_alive(*pid)));
    assert_eq!(
        h.opens.lock().unwrap().as_slice(),
        [endpoint(port), endpoint(port)]
    );
    assert!(h
        .manager
        .restart(&id, first.run_id, &draft.command, &draft.folder)
        .is_err());
    h.manager.stop(&id);
    h.await_status(&id, Status::Stopped);
    assert!(pids(&next).iter().all(|pid| !win::process_alive(*pid)));
    assert!(!win::occupied(
        &project::local_url(&draft.url).unwrap(),
        &win::listeners().unwrap()
    ));
}

#[test]
fn restart_aborts_when_the_previous_cleanup_fails() {
    let h = Harness::new(false);
    let (id, draft) = h.add(&h.fixture("cleanup failure"), "npm run dev", spare_port());
    // Inject the supervisor result at the boundary used after Windows Job cleanup.
    let (run, _, cancel) = {
        let mut inner = h.manager.inner.lock().unwrap();
        let prepared = inner.prepare_start(&id);
        inner.project(&id).unwrap().status = Status::Running;
        prepared
    };
    h.manager
        .restart(&id, run, &draft.command, &draft.folder)
        .unwrap();
    h.manager.finish(
        &id,
        run,
        Err(Failure::error("Could not confirm process cleanup")),
        &cancel,
    );
    let state = h.await_status(&id, Status::Error);
    assert_eq!(state.run_id, run);
    assert!(state
        .detail
        .contains("Restart aborted. Could not confirm process cleanup"));
    assert!(h.opens.lock().unwrap().is_empty());
}

#[test]
fn restart_leaves_an_outside_listener_that_takes_the_port_untouched() {
    let h = Harness::with_limit(false, Duration::from_secs(8));
    let port = spare_port();
    let outside = Arc::new(Mutex::new(None));
    let reserve = outside.clone();
    let opens = h.opens.clone();
    let settings = h.folder.join("settings.json");
    let manager = Manager::new(
        settings,
        move |snapshot| {
            let mut listener = reserve.lock().unwrap();
            if listener.is_none()
                && snapshot
                    .projects
                    .iter()
                    .any(|p| p.run_id == 2 && p.status == Status::Starting)
            {
                *listener = Some(TcpListener::bind(("127.0.0.1", port)).unwrap());
            }
        },
        move |url| {
            opens.lock().unwrap().push(url.to_string());
            Ok(())
        },
        Duration::from_secs(8),
    );
    let h = Harness {
        manager,
        folder: h.folder.clone(),
        opens: h.opens.clone(),
    };
    let (id, draft) = h.add(
        &h.fixture("restart conflict"),
        &format!("node server.cjs --port={port}"),
        port,
    );
    h.start(&id, &draft);
    let first = h.await_status(&id, Status::Running);
    h.manager
        .restart(&id, first.run_id, &draft.command, &draft.folder)
        .unwrap();
    let conflict = h.await_project(&id, |p| {
        p.status == Status::Stopped && p.port_state == PortState::InUse
    });
    assert!(!conflict.process_alive);
    assert!(conflict.logs.iter().any(
        |line| line.text.contains(&endpoint(port)) && line.text.contains("Port already in use")
    ));
    assert!(pids(&first).iter().all(|pid| !win::process_alive(*pid)));
    let addr = outside
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .local_addr()
        .unwrap();
    assert!(std::net::TcpStream::connect(addr).is_ok());
    assert_eq!(h.opens.lock().unwrap().as_slice(), [endpoint(port)]);
}

#[test]
fn order_persists_without_replacing_live_sessions_or_logs() {
    let h = Harness::new(false);
    let port = spare_port();
    let (running, draft) = h.add(
        &h.fixture("running"),
        &format!("node server.cjs --port={port}"),
        port,
    );
    let (other, _) = h.add(&h.fixture("other"), "npm run dev", spare_port());
    h.start(&running, &draft);
    let before = h.await_status(&running, Status::Running);
    h.manager.reorder(&running, &other).unwrap();
    assert!(h.manager.reorder(&running, "missing").is_err());
    let snapshot = h.manager.snapshot();
    assert_eq!(snapshot.projects[0].id, other);
    let after = &snapshot.projects[1];
    assert_eq!(after.run_id, before.run_id);
    assert_eq!(after.status, Status::Running);
    assert_eq!(pids(after), pids(&before));
    let restored = Manager::new(
        h.folder.join("settings.json"),
        |_| {},
        |_| Ok(()),
        Duration::from_secs(3),
    );
    let restored = restored.snapshot();
    assert_eq!(restored.projects[0].id, other);
    assert_eq!(restored.projects[1].id, running);
    assert_eq!(restored.projects[1].status, Status::Stopped);
    h.manager.stop(&running);
    h.await_status(&running, Status::Stopped);
}

#[test]
fn editor_looks_up_an_executable_instead_of_running_a_shell_shim() {
    let h = Harness::new(false);
    let editor = win::Editor::VS_CODE;
    let installation = h.folder.join("Microsoft VS Code");
    let bin = installation.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("code.cmd"), "").unwrap();
    let missing = editor.find([h.folder.clone()], [bin.clone()]).unwrap_err();
    assert!(missing.contains("VS Code was not found"));
    let executable = installation.join("Code.exe");
    fs::write(&executable, "").unwrap();
    assert_eq!(editor.find([], [bin]).unwrap(), executable);
    assert_eq!(editor.find([h.folder.clone()], []).unwrap(), executable);
    assert!(h
        .manager
        .editor("unknown")
        .unwrap_err()
        .contains("Project unavailable"));
}

fn pids(project: &Project) -> Vec<u32> {
    project
        .logs
        .iter()
        .filter_map(|line| {
            line.text
                .split_once("PID=")?
                .1
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        })
        .collect()
}

#[test]
fn selected_metadata_duplicate_missing_and_persistence() {
    let h = Harness::new(false);
    let folder = h.fixture("日本語 & space");
    let manifest = folder.join("package.json");
    let before = fs::read(&manifest).unwrap();
    let mut selected = h.manager.inspect_selected(&folder).unwrap();
    let analysis = selected.analysis.as_ref().unwrap();
    assert_eq!(analysis.language.as_deref(), Some("JavaScript"));
    assert_eq!(analysis.framework, None);
    assert_eq!(analysis.styling, None);
    assert_eq!(analysis.package_manager.as_deref(), Some("npm"));
    assert_eq!(
        analysis.recommended_url.as_deref(),
        Some("http://localhost:45173")
    );
    assert_eq!(selected.command, "npm run dev");
    assert_eq!(analysis.scripts.len(), 3);
    let id = h.manager.save(selected.clone(), None).unwrap();
    assert_eq!(fs::read(&manifest).unwrap(), before);
    assert!(h
        .manager
        .save(selected.clone(), None)
        .unwrap_err()
        .contains("already registered"));
    selected.name = "edited".into();
    h.manager.save(selected.clone(), Some(id.clone())).unwrap();
    let unrelated = h.fixture("not selected");
    selected.folder = unrelated;
    assert!(h
        .manager
        .save(selected, None)
        .unwrap_err()
        .contains("Select or drop"));
    let recovered = Manager::new(
        h.folder.join("settings.json"),
        |_| {},
        |_| Ok(()),
        Duration::from_secs(1),
    );
    assert_eq!(recovered.snapshot().projects[0].draft.name, "edited");
    fs::rename(&folder, h.folder.join("moved")).unwrap();
    assert!(!h.manager.refresh().projects[0].available);
    assert!(h
        .manager
        .start(
            &id,
            &recovered.snapshot().projects[0].draft.command,
            &recovered.snapshot().projects[0].draft.folder
        )
        .is_err());
}

#[test]
fn analysis_uses_manifest_evidence_and_warns_about_conflicting_lockfiles() {
    let h = Harness::new(false);
    let folder = h.folder.join("analysis");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("package.json"), r#"{"name":"nuxt","dependencies":{"nuxt":"*","vue":"*"},"devDependencies":{"tailwindcss":"*"},"scripts":{"dev":"nuxt dev --port 47891"}}"#).unwrap();
    for filename in ["tsconfig.json", "yarn.lock", "pnpm-lock.yaml"] {
        fs::write(folder.join(filename), "{}").unwrap();
    }
    let detected = project::inspect(&folder).unwrap();
    let evidence = detected.analysis.unwrap();
    assert_eq!(evidence.framework.as_deref(), Some("Nuxt / Vue"));
    assert_eq!(evidence.styling.as_deref(), Some("Tailwind CSS"));
    assert_eq!(evidence.language.as_deref(), Some("TypeScript"));
    assert_eq!(evidence.package_manager, None);
    assert_eq!(
        evidence.recommended_url.as_deref(),
        Some("http://localhost:47891")
    );
    assert_eq!(evidence.warnings.len(), 1);
    assert!(detected.command.is_empty());

    for (name, dependency, manager, expected_port) in [
        ("next", "next", "yarn", 3000),
        ("vite", "vite", "pnpm", 5173),
        ("vue", "vue", "npm", 0),
        ("react", "react", "npm", 0),
    ] {
        fs::write(folder.join("package.json"), format!(r#"{{"name":"{name}","packageManager":"{manager}@1","dependencies":{{"{dependency}":"*"}},"scripts":{{"dev":"some-tool"}}}}"#)).unwrap();
        let result = project::inspect(&folder).unwrap();
        assert_eq!(result.command, format!("{manager} run dev"));
        let expected = match name {
            "next" => "Next.js",
            "vite" => "Vite",
            "vue" => "Vue",
            _ => "React",
        };
        assert_eq!(
            result.analysis.unwrap().framework.as_deref(),
            Some(expected)
        );
        if expected_port > 0 {
            assert_eq!(result.url, format!("http://localhost:{expected_port}"));
        } else {
            assert!(result.url.is_empty());
        }
    }
}

#[test]
fn npm_default_port_job_tree_and_stop() {
    let h = Harness::with_limit(false, Duration::from_secs(20));
    let folder = h.fixture("実プロジェクト & spaces");
    let port = 45173;
    let (id, draft) = h.add(&folder, "npm run dev", port);
    h.start(&id, &draft);
    assert!(h.manager.start(&id, &draft.command, &draft.folder).is_err());
    let ready = h.await_status(&id, Status::Running);
    assert_eq!(ready.actual_url.as_deref(), Some(endpoint(port).as_str()));
    assert!(ready
        .logs
        .iter()
        .any(|line| line.source == "stderr" && line.text.contains("test diagnostic")));
    let all_pids = pids(&ready);
    assert_eq!(all_pids.len(), 3);
    assert!(all_pids.iter().all(|pid| win::process_alive(*pid)));
    assert_eq!(h.opens.lock().unwrap().as_slice(), [endpoint(port)]);
    h.manager.stop(&id);
    assert!(h.manager.start(&id, &draft.command, &draft.folder).is_err());
    h.await_status(&id, Status::Stopped);
    assert!(all_pids.iter().all(|pid| !win::process_alive(*pid)));
    assert!(!win::occupied(
        &project::local_url(&endpoint(port)).unwrap(),
        &win::listeners().unwrap()
    ));
}

#[test]
fn real_external_listener_is_detected_and_left_running() {
    let h = Harness::new(false);
    let external = bind();
    let port = external.local_addr().unwrap().port();
    let (id, draft) = h.add(
        &h.fixture("conflict"),
        &format!("node server.cjs --port={port}"),
        port,
    );
    h.start(&id, &draft);
    let state = h.await_project(&id, |p| {
        p.status == Status::Stopped && p.port_state == PortState::InUse
    });
    assert!(state.logs.iter().any(
        |line| line.text.contains(&endpoint(port)) && line.text.contains("Port already in use")
    ));
    h.manager.stop(&id);
    assert!(std::net::TcpStream::connect(external.local_addr().unwrap()).is_ok());
    assert!(h.opens.lock().unwrap().is_empty());
}

#[test]
fn parallel_projects_keep_logs_and_fixed_endpoints_separate() {
    let h = Harness::new(false);
    let reservations = [bind(), bind()];
    let [one, two] = reservations
        .each_ref()
        .map(|socket| socket.local_addr().unwrap().port());
    drop(reservations);
    let (a, da) = h.add(
        &h.fixture("a"),
        &format!("node server.cjs --port={one} --mode=listener --tag=FIRST"),
        one,
    );
    let (b, db) = h.add(
        &h.fixture("b"),
        &format!("node server.cjs --port={two} --mode=listener --tag=SECOND"),
        two,
    );
    h.start(&a, &da);
    h.start(&b, &db);
    let a_ready = h.await_status(&a, Status::Running);
    let b_ready = h.await_status(&b, Status::Running);
    assert_eq!(b_ready.actual_url.as_deref(), Some(endpoint(two).as_str()));
    assert!(a_ready
        .logs
        .iter()
        .all(|line| !line.text.contains("SECOND")));
    assert!(b_ready.logs.iter().all(|line| !line.text.contains("FIRST")));
    assert!(h.opens.lock().unwrap().contains(&endpoint(two)));
    h.manager.stop(&a);
    h.await_status(&a, Status::Stopped);
    assert_eq!(h.await_status(&b, Status::Running).id, b);
    h.manager.stop(&b);
    h.await_status(&b, Status::Stopped);
}

#[test]
fn crash_and_initial_failure_have_distinct_exit_codes() {
    let h = Harness::new(false);
    let port = spare_port();
    let (id, mut draft) = h.add(&h.fixture("failure"), "node server.cjs --mode=fail", port);
    h.start(&id, &draft);
    assert!(h
        .await_status(&id, Status::Error)
        .detail
        .contains("code 27"));
    assert!(h.opens.lock().unwrap().is_empty());
    draft.command = format!("node server.cjs --port={port} --mode=crash");
    h.manager.save(draft.clone(), Some(id.clone())).unwrap();
    h.start(&id, &draft);
    h.await_status(&id, Status::Running);
    assert!(h
        .await_status(&id, Status::Error)
        .detail
        .contains("code 31"));
    assert_eq!(h.opens.lock().unwrap().len(), 1);
}

#[test]
fn cancellation_and_timeout_do_not_open_browser() {
    let h = Harness::new(false);
    let port = spare_port();
    let (id, mut draft) = h.add(
        &h.fixture("slow"),
        &format!("node server.cjs --port={port} --delay=1500"),
        port,
    );
    h.start(&id, &draft);
    h.await_project(&id, |project| {
        project
            .logs
            .iter()
            .any(|line| line.text.contains("Started root PID"))
    });
    h.manager.stop(&id);
    h.await_status(&id, Status::Stopped);
    assert!(h.opens.lock().unwrap().is_empty());
    draft.command = "node server.cjs --mode=never".into();
    h.manager.save(draft.clone(), Some(id.clone())).unwrap();
    h.start(&id, &draft);
    assert!(h
        .await_status(&id, Status::Error)
        .detail
        .contains("timed out"));
    assert!(h.opens.lock().unwrap().is_empty());
}

#[test]
fn browser_failure_preserves_running_and_manual_retry_and_burst_stays_bounded() {
    let h = Harness::new(true);
    let port = spare_port();
    let (id, draft) = h.add(
        &h.fixture("burst"),
        &format!("node server.cjs --port={port} --mode=burst"),
        port,
    );
    h.start(&id, &draft);
    assert_eq!(
        h.await_status(&id, Status::Running).browser_state,
        BrowserState::Failed
    );
    let burst = h.await_project(&id, |project| {
        project
            .logs
            .iter()
            .any(|line| line.text.contains("BURST 2449"))
    });
    assert_eq!(burst.logs.len(), 800);
    h.manager.open(&id).unwrap();
    h.await_project(&id, |project| {
        project.browser_state == BrowserState::Requested && project.status == Status::Running
    });
    assert_eq!(
        h.opens.lock().unwrap().as_slice(),
        [endpoint(port), endpoint(port)]
    );
    h.manager.clear(&id);
    assert!(h.manager.snapshot().projects[0].logs.is_empty());
    h.manager.stop(&id);
    h.await_status(&id, Status::Stopped);
}

#[test]
fn dropping_last_job_handle_kills_tree_without_explicit_stop() {
    let h = Harness::new(false);
    let folder = h.fixture("kill-on-close");
    let port = spare_port();
    let mut draft = project::inspect(&folder).unwrap();
    draft.command = format!("node server.cjs --port={port}");
    let (job, stdout, stderr) =
        ChildJob::spawn(&project::resolve_launch(&draft).unwrap(), &folder).unwrap();
    let (sender, receiver) = mpsc::sync_channel(32);
    let out = sender.clone();
    thread::spawn(move || pipe_lines(stdout, "stdout", out));
    thread::spawn(move || pipe_lines(stderr, "stderr", sender));
    let mut pids = Vec::new();
    while pids.len() < 3 {
        let (_, line) = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
        if let Some((_, rest)) = line.split_once("PID=") {
            pids.push(
                rest.split_whitespace()
                    .next()
                    .unwrap()
                    .parse::<u32>()
                    .unwrap(),
            );
        }
    }
    assert!(pids.iter().all(|pid| job.contains(*pid)));
    drop(job);
    let until = Instant::now() + Duration::from_secs(4);
    while pids.iter().any(|pid| win::process_alive(*pid)) {
        assert!(
            Instant::now() < until,
            "Job-owned PIDs remained running: {pids:?}"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "opens an isolated fixture URL in the Windows default browser"]
fn windows_default_browser_loads_the_owned_fixture() {
    let h = Harness::new(false);
    let manager = Manager::new(
        h.folder.join("real-browser.json"),
        |_| {},
        win::open_browser,
        Duration::from_secs(15),
    );
    let h = Harness {
        manager,
        folder: h.folder.clone(),
        opens: Opens::default(),
    };
    let port = spare_port();
    let (id, draft) = h.add(
        &h.fixture("browser"),
        &format!("node server.cjs --port={port} --mode=browser-check"),
        port,
    );
    h.start(&id, &draft);
    let state = h.await_status(&id, Status::Running);
    assert_eq!(
        state.browser_state,
        BrowserState::Requested,
        "{:?}",
        state.logs
    );
    h.await_project(&id, |state| {
        state
            .logs
            .iter()
            .any(|log| log.text.contains("BROWSER_HTTP_REQUEST"))
    });
    h.manager.stop(&id);
    h.await_status(&id, Status::Stopped);
}

#[test]
fn fixed_port_never_follows_alternate_listener() {
    let h = Harness::new(false);
    let reservations = [bind(), bind()];
    let [configured, other] = reservations
        .each_ref()
        .map(|socket| socket.local_addr().unwrap().port());
    drop(reservations);
    let (id, draft) = h.add(
        &h.fixture("wrong-port"),
        &format!("node server.cjs --port={other}"),
        configured,
    );
    h.start(&id, &draft);
    let stopped = h.await_status(&id, Status::Error);
    assert!(
        stopped.detail.contains("instead of fixed URL"),
        "{}",
        stopped.detail
    );
    assert!(stopped.actual_url.is_none());
    assert!(!stopped.process_alive);
    assert!(h.opens.lock().unwrap().is_empty());
    assert!(!win::occupied(
        &project::local_url(&endpoint(other)).unwrap(),
        &win::listeners().unwrap()
    ));
}

#[test]
fn http_loss_and_recovery_keep_same_process_running() {
    let h = Harness::new(false);
    let port = spare_port();
    let (id, draft) = h.add(
        &h.fixture("health"),
        &format!("node server.cjs --port={port} --mode=outage"),
        port,
    );
    h.start(&id, &draft);
    let ready = h.await_status(&id, Status::Running);
    let pid = pids(&ready)[0];
    let unhealthy = h.await_project(&id, |p| p.http_state == HttpState::Unavailable);
    assert_eq!(unhealthy.status, Status::Running);
    assert!(unhealthy.process_alive && win::process_alive(pid));
    let recovered = h.await_project(&id, |p| p.http_state == HttpState::Ready);
    assert_eq!(recovered.run_id, ready.run_id);
    assert_eq!(recovered.browser_state, BrowserState::Requested);
    assert!(win::process_alive(pid));
    assert_eq!(h.opens.lock().unwrap().as_slice(), [endpoint(port)]);
    h.manager.stop(&id);
    h.await_status(&id, Status::Stopped);
}

#[test]
fn configured_timeout_and_restart_after_cancel_are_run_scoped() {
    let h = Harness::new(false);
    let port = spare_port();
    let (id, mut draft) = h.add(
        &h.fixture("delayed"),
        &format!("node server.cjs --port={port} --delay=1450"),
        port,
    );
    draft.startup_timeout_seconds = Some(0);
    assert!(h.manager.save(draft.clone(), Some(id.clone())).is_err());
    draft.startup_timeout_seconds = Some(1);
    h.manager.save(draft.clone(), Some(id.clone())).unwrap();
    h.start(&id, &draft);
    assert!(h
        .await_status(&id, Status::Error)
        .detail
        .contains("after 1 seconds"));
    assert!(h.opens.lock().unwrap().is_empty());
    draft.startup_timeout_seconds = Some(6);
    h.manager.save(draft.clone(), Some(id.clone())).unwrap();
    h.start(&id, &draft);
    let first = h.await_project(&id, |p| p.process_alive && p.status == Status::Starting);
    h.manager.stop(&id);
    h.await_status(&id, Status::Stopped);
    h.start(&id, &draft);
    let second = h.await_status(&id, Status::Running);
    assert_ne!(first.run_id, second.run_id);
    assert_eq!(h.opens.lock().unwrap().as_slice(), [endpoint(port)]);
    h.manager.stop(&id);
    h.await_status(&id, Status::Stopped);
}

#[test]
fn missing_command_and_dependency_are_reported_without_starting_browser() {
    let h = Harness::with_limit(false, Duration::from_secs(12));
    let port = spare_port();
    let folder = h.fixture("missing-dependency");
    assert!(!folder.join("node_modules").exists());
    fs::write(folder.join("package.json"), r#"{"name":"missing-dependency","scripts":{"dev":"node -e \"require('steve-fixture-dependency-not-installed')\""}} "#).unwrap();
    let (id, mut draft) = h.add(&folder, "node does-not-exist.cjs", port);
    h.start(&id, &draft);
    assert!(h
        .await_status(&id, Status::Error)
        .detail
        .contains("Select a Node script"));
    draft.command = "npm run dev".into();
    h.manager.save(draft.clone(), Some(id.clone())).unwrap();
    h.start(&id, &draft);
    let failed = h.await_status(&id, Status::Error);
    assert!(failed
        .logs
        .iter()
        .any(|line| line.text.contains("MODULE_NOT_FOUND")));
    assert!(h.opens.lock().unwrap().is_empty());
}

#[test]
fn external_listener_appearing_during_startup_is_not_stopped() {
    let h = Harness::new(false);
    let port = spare_port();
    let (id, draft) = h.add(
        &h.fixture("late-conflict"),
        "node server.cjs --mode=never",
        port,
    );
    h.start(&id, &draft);
    h.await_project(&id, |p| p.process_alive);
    let external = TcpListener::bind(("127.0.0.1", port)).unwrap();
    let state = h.await_project(&id, |p| {
        p.status == Status::Stopped && p.port_state == PortState::InUse
    });
    assert!(!state.process_alive);
    assert!(std::net::TcpStream::connect(external.local_addr().unwrap()).is_ok());
    assert!(h.opens.lock().unwrap().is_empty());
}
