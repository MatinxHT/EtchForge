#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use etchforge_core::{convert, formats, inspect, Image, Job, Output, Qemu};
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tauri::{ipc::Channel, AppHandle, DragDropEvent, Emitter, Manager, State, WindowEvent};

#[derive(Default)]
struct Selection {
    image: Option<Image>,
    folder: Option<PathBuf>,
    custom_folder: bool,
    dropped: Option<PathBuf>,
}

struct Desktop {
    selection: Mutex<Selection>,
    busy: AtomicBool,
    cancel: AtomicBool,
    exiting: AtomicBool,
    qemu: Option<Qemu>,
    version: String,
    settings: PathBuf,
}

type AppState<'a> = State<'a, Arc<Desktop>>;
type Reply<T> = Result<T, String>;

struct Active(Arc<Desktop>, AppHandle);
impl Active {
    fn start(state: &AppState, app: AppHandle) -> Reply<Self> {
        if state.busy.swap(true, Ordering::SeqCst) {
            return Err("Busy".into());
        }
        state.cancel.store(false, Ordering::SeqCst);
        Ok(Self(state.inner().clone(), app))
    }
}
impl Drop for Active {
    fn drop(&mut self) {
        self.0.busy.store(false, Ordering::SeqCst);
        if self.0.exiting.load(Ordering::SeqCst) {
            self.1.exit(0);
        }
    }
}

#[tauri::command]
fn startup(state: AppState) -> Value {
    let settings = fs::read(&state.settings)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    let english = settings.as_ref().is_some_and(|s| s["language"] == "en");
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "formats": formats(),
        "qemu": state.version,
        "language": if english { "en" } else { "zh" }
    })
}

#[tauri::command]
fn set_language(state: AppState, language: String) -> Reply<()> {
    if !matches!(language.as_str(), "zh" | "en") {
        return Err("Invalid language".into());
    }
    fs::create_dir_all(state.settings.parent().unwrap())
        .and_then(|_| fs::write(&state.settings, json!({"language":language}).to_string()))
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn import_image(
    app: AppHandle,
    state: AppState<'_>,
    dropped: bool,
    progress: Channel<u8>,
) -> Reply<Option<Value>> {
    let active = Active::start(&state, app)?;
    let path = if dropped {
        state.selection.lock().unwrap().dropped.take()
    } else {
        rfd::AsyncFileDialog::new()
            .add_filter(
                "Disk image",
                &[
                    "img", "raw", "dd", "ima", "bin", "iso", "vmdk", "vhd", "vhdx", "qcow2", "vdi",
                    "dmg",
                ],
            )
            .add_filter("All", &["*"])
            .pick_file()
            .await
            .map(|f| f.path().to_owned())
    };
    let Some(path) = path else { return Ok(None) };
    tauri::async_runtime::spawn_blocking(move || {
        let desktop = &active.0;
        let job = Job {
            cancel: &desktop.cancel,
            progress: &|pct| {
                let _ = progress.send(pct);
            },
        };
        let image = inspect(&path, desktop.qemu.as_ref(), &job).map_err(|e| format!("{e:#}"))?;
        let mut selection = desktop.selection.lock().unwrap();
        if !selection.custom_folder {
            selection.folder = Some(
                image
                    .path
                    .parent()
                    .ok_or("Invalid source path")?
                    .join("converted"),
            );
        }
        let payload = json!({"image":image,"folder":selection.folder});
        selection.image = Some(image);
        Ok(Some(payload))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn choose_folder(app: AppHandle, state: AppState<'_>) -> Reply<Option<PathBuf>> {
    let _active = Active::start(&state, app)?;
    let picked = rfd::AsyncFileDialog::new()
        .pick_folder()
        .await
        .map(|f| f.path().to_owned());
    if let Some(path) = &picked {
        let mut selection = state.selection.lock().unwrap();
        selection.folder = Some(path.clone());
        selection.custom_folder = true;
    }
    Ok(picked)
}

#[tauri::command]
async fn convert_image(
    app: AppHandle,
    state: AppState<'_>,
    format: String,
    progress: Channel<u8>,
) -> Reply<Output> {
    let active = Active::start(&state, app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let desktop = &active.0;
        let (image, folder) = {
            let s = desktop.selection.lock().unwrap();
            (
                s.image.clone().ok_or("No image")?,
                s.folder.clone().ok_or("No output folder")?,
            )
        };
        let job = Job {
            cancel: &desktop.cancel,
            progress: &|v| {
                let _ = progress.send(v);
            },
        };
        convert(&image, &format, &folder, desktop.qemu.as_ref(), &job).map_err(|e| format!("{e:#}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn cancel(state: AppState) {
    state.cancel.store(true, Ordering::SeqCst);
}

#[tauri::command]
fn open_output(state: AppState) -> Reply<()> {
    let path = state
        .selection
        .lock()
        .unwrap()
        .folder
        .clone()
        .filter(|p| p.is_dir())
        .ok_or("Invalid output folder")?;
    let opener = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "xdg-open"
    };
    Command::new(opener)
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let exe = std::env::current_exe()?.with_file_name(if cfg!(windows) {
        "etchforge-qemu.exe"
    } else {
        "etchforge-qemu"
    });
    // Signed macOS bundles resolve dylibs relative to the executable itself.
    let lib = if cfg!(target_os = "macos")
        && exe.parent().is_some_and(|p| p.ends_with("Contents/MacOS"))
    {
        None
    } else {
        // Portable builds keep QEMU's libraries beside the app on every platform.
        Some(exe.with_file_name("qemu").join("lib"))
    };
    let qemu = Qemu::new(exe, lib);
    let version = qemu.version().unwrap_or_default();
    app.manage(Arc::new(Desktop {
        selection: Mutex::default(),
        busy: AtomicBool::new(false),
        cancel: AtomicBool::new(false),
        exiting: AtomicBool::new(false),
        qemu: (!version.is_empty()).then_some(qemu),
        version,
        settings: app.path().config_dir()?.join("EtchForge/settings.json"),
    }));
    Ok(())
}

fn stop_if_busy(app: &AppHandle) -> bool {
    let s = app.state::<Arc<Desktop>>();
    if !s.busy.load(Ordering::SeqCst) {
        return false;
    }
    s.exiting.store(true, Ordering::SeqCst);
    s.cancel.store(true, Ordering::SeqCst);
    s.busy.load(Ordering::SeqCst)
}

fn main() {
    tauri::Builder::default()
        .setup(setup)
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } if stop_if_busy(window.app_handle()) => {
                api.prevent_close()
            }
            WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) => {
                let s = window.state::<Arc<Desktop>>();
                if !s.busy.load(Ordering::SeqCst) {
                    s.selection.lock().unwrap().dropped = paths.first().cloned();
                    let _ = window.emit("image-dropped", ());
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            startup,
            set_language,
            import_image,
            convert_image,
            choose_folder,
            cancel,
            open_output
        ])
        .build(tauri::generate_context!())
        .expect("EtchForge failed to start")
        .run(|app, event| {
            if let tauri::RunEvent::ExitRequested { api, .. } = event {
                if stop_if_busy(app) {
                    api.prevent_exit();
                }
            }
        });
}
