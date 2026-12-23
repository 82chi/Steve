#![cfg_attr(not(test), windows_subsystem = "windows")]

mod project;
mod supervisor;
mod win;

use project::Draft;
use std::{path::PathBuf, sync::Arc, time::Duration};
use supervisor::{Manager as Supervisor, Snapshot};
use tauri::{AppHandle, DragDropEvent, Emitter, Manager, RunEvent, State, WindowEvent};
use tauri_plugin_dialog::DialogExt;

type Service<'a> = State<'a, Arc<Supervisor>>;

#[tauri::command]
async fn steve_snapshot(state: Service<'_>) -> Result<Snapshot, String> {
    let manager = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || manager.refresh())
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn steve_pick(app: AppHandle, state: Service<'_>) -> Result<Option<Draft>, String> {
    let manager = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title("Select a Steve project folder")
            .blocking_pick_folder()
            .map(|folder| {
                folder
                    .into_path()
                    .map_err(|error| error.to_string())
                    .and_then(|path| manager.inspect_selected(&path))
            })
            .transpose()
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn steve_save(
    state: Service<'_>,
    draft: Draft,
    id: Option<String>,
) -> Result<String, String> {
    let manager = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || manager.save(draft, id))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn steve_remove(state: Service<'_>, id: String) -> Result<(), String> {
    let manager = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || manager.remove(&id))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn steve_reorder(state: Service<'_>, id: String, target: String) -> Result<(), String> {
    let manager = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || manager.reorder(&id, &target))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
fn steve_start(
    state: Service<'_>,
    id: String,
    command: String,
    folder: PathBuf,
) -> Result<(), String> {
    state.inner().start(&id, &command, &folder)
}

#[tauri::command]
fn steve_stop(state: Service<'_>, id: String) {
    state.stop(&id);
}
#[tauri::command]
fn steve_restart(
    state: Service<'_>,
    id: String,
    run_id: u64,
    command: String,
    folder: PathBuf,
) -> Result<(), String> {
    state.restart(&id, run_id, &command, &folder)
}

#[tauri::command]
fn steve_open(state: Service<'_>, id: String) -> Result<(), String> {
    state.open(&id)
}
#[tauri::command]
fn steve_terminal(state: Service<'_>, id: String) -> Result<(), String> {
    state.terminal(&id)
}
#[tauri::command]
async fn steve_editor(state: Service<'_>, id: String) -> Result<(), String> {
    let manager = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || manager.editor(&id))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
fn steve_clear(state: Service<'_>, id: String) {
    state.clear(&id);
}

fn main() {
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let handle = app.handle().clone();
            let settings = app.path().app_local_data_dir()?.join("projects.json");
            let legacy = app.path().local_data_dir()?.join("local.steve.poc/projects.json");
            let migration = Supervisor::migrate_legacy(&settings, &legacy);
            let manager = Supervisor::new(
                settings,
                move |snapshot| {
                    let _ = handle.emit_to("main", "steve:snapshot", snapshot);
                },
                win::open_browser,
                Duration::from_secs(30),
            );
            if let Err(error) = migration {
                manager.notice("Could not import PoC registrations", error, true);
            }
            app.manage(manager);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) = event {
                let Some(manager) = window.try_state::<Arc<Supervisor>>() else {
                    return;
                };
                if paths.len() != 1 {
                    manager.notice(
                        "Folder selection",
                        "Drop one project folder at a time.".into(),
                        true,
                    );
                    return;
                }
                let manager = manager.inner().clone();
                let path = paths[0].clone();
                let window = window.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    match manager.inspect_selected(&path) {
                        Ok(folder) => {
                            let _ = window.emit("steve:folder", folder);
                        }
                        Err(error) => {
                            manager.notice("Could not inspect dropped folder", error, true)
                        }
                    }
                });
            }
        })
        .invoke_handler(tauri::generate_handler![
            steve_snapshot,
            steve_pick,
            steve_save,
            steve_remove,
            steve_reorder,
            steve_start,
            steve_restart,
            steve_stop,
            steve_open,
            steve_terminal,
            steve_editor,
            steve_clear
        ])
        .build(tauri::generate_context!());
    match result {
        Ok(app) => app.run(|app, event| {
            if matches!(event, RunEvent::ExitRequested { .. } | RunEvent::Exit) {
                if let Some(manager) = app.try_state::<Arc<Supervisor>>() {
                    manager.cancel_all();
                }
            }
        }),
        Err(error) => {
            eprintln!("Steve could not start: {error}");
            std::process::exit(1);
        }
    }
}
