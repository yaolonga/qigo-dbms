#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod transfer;
mod sync;
use db_core::{Profile, Registry, Request, Response, Result, SessionSecrets};
use std::sync::{Mutex, MutexGuard};
use tauri::{Manager, State};

struct Connections(Mutex<Registry>);

impl Connections {
    fn lock(&self) -> Result<MutexGuard<'_, Registry>> {
        self.0.lock().map_err(|_| "连接管理器不可用".into())
    }
}

#[tauri::command]
fn list_profiles(state: State<'_, Connections>) -> Result<Vec<Profile>> {
    Ok(state.lock()?.list().to_vec())
}

#[tauri::command]
fn save_profile(
    state: State<'_, Connections>,
    profile: Profile,
    password: Option<String>,
) -> Result<()> {
    state.lock()?.save(profile, password)
}

#[tauri::command]
fn delete_profile(state: State<'_, Connections>, id: String) -> Result<()> {
    state.lock()?.delete(&id)
}

#[tauri::command]
async fn test_connection(
    state: State<'_, Connections>,
    profile: Profile,
    password: Option<String>,
) -> Result<Response> {
    profile.validate()?;
    let effective_password = if password.is_some() {
        password
    } else {
        let registry = state.lock()?;
        registry.resolve(&profile.id).ok().and_then(|(old, secret)| {
            old.same_account(&profile).then_some(secret).flatten()
        })
    };
    tauri::async_runtime::spawn_blocking(move || {
        if profile.driver == db_core::Driver::Redis {
            db_drivers::run(&profile, effective_password.as_deref(), "", Request::RedisTopology)
        } else {
            db_drivers::run(&profile, effective_password.as_deref(), "", Request::Databases).map(|_| Response::Updated)
        }
    })
    .await
    .map_err(|_| "数据库测试任务中断".to_string())?
}

#[tauri::command]
async fn request_db(
    state: State<'_, Connections>,
    id: String,
    database: String,
    request: Request,
) -> Result<Response> {
    let (profile, password) = state.lock()?.resolve(&id)?;
    tauri::async_runtime::spawn_blocking(move || {
        db_drivers::run(&profile, password.as_deref(), &database, request)
    })
    .await
    .map_err(|_| "数据库任务中断".to_string())?
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(transfer::Imports::default())
        .setup(|app| {
            let path = app.path().app_config_dir()?.join("connections.json");
            let registry =
                Registry::open(path, SessionSecrets::default()).map_err(std::io::Error::other)?;
            app.manage(Connections(Mutex::new(registry)));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_profiles,
            save_profile,
            delete_profile,
            test_connection,
            request_db,
            sync::synchronize,
            transfer::preview_export,
            transfer::export_file,
            transfer::preview_import,
            transfer::import_file,
            transfer::discard_import
        ])
        .run(tauri::generate_context!())
        .expect("无法启动栖构数据库");
}
