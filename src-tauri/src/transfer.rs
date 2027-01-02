use super::Connections;
use db_core::{Grid, Profile, Result, Table};
use db_transfer::{preview, ExportPlan, Format, ImportPlan, Preview, Progress, Report};
use serde::Serialize;
use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Read, Seek},
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
};
use tauri::{async_runtime::spawn_blocking, ipc::Channel, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

const STOPPED: &str = "文件任务中断";
const INVALID: &str = "请选择扩展名匹配的本地普通文件";
const EXPIRED: &str = "文件预览已失效，请重新选择文件";

#[derive(Default)]
pub struct Imports(Mutex<Option<Pending>>);

struct Pending {
    ticket: u64,
    profile: Profile,
    database: String,
    format: Format,
    snapshot: File,
}

#[derive(Serialize)]
pub struct Selection {
    ticket: u64,
    name: String,
    preview: Preview,
}

fn main_window(window: &WebviewWindow) -> Result<()> {
    if window.label() != "main" {
        return Err("当前窗口无文件访问权限".into());
    }
    Ok(())
}

// No IPC command accepts a file path from the WebView. Only use a native
// picker result. Never follow an existing output or overwrite another file.
fn checked_path(
    mut path: PathBuf,
    format: Format,
    save: bool,
    protected: &Path,
) -> Result<PathBuf> {
    if save && path.extension().is_none() {
        path.set_extension(format.key());
    }
    if !path.is_absolute()
        || path.components().any(|c| matches!(c, Component::ParentDir))
        || !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case(format.key()))
        || path
            .file_name()
            .is_none_or(|s| s.to_string_lossy().contains(':'))
    {
        return Err(INVALID.into());
    }
    let parent = path
        .parent()
        .ok_or(INVALID)?
        .canonicalize()
        .map_err(|_| INVALID)?;
    if !parent.is_dir()
        || parent.starts_with(protected)
        || protected
            .canonicalize()
            .is_ok_and(|p| parent.starts_with(p))
    {
        return Err(INVALID.into());
    }
    let file = parent.join(path.file_name().ok_or(INVALID)?);
    match file.symlink_metadata() {
        Ok(meta) if !save && meta.is_file() => Ok(file),
        Ok(_) if save => Err("为保护现有文件，请使用新的文件名".into()),
        Err(e) if save && e.kind() == io::ErrorKind::NotFound => Ok(file),
        _ => Err(INVALID.into()),
    }
}

fn snapshot(path: &Path, format: Format) -> Result<File> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let source = options.open(path).map_err(|_| INVALID)?;
    let meta = source.metadata().map_err(|_| INVALID)?;
    let max = format.max_bytes();
    if !meta.is_file() || meta.len() > max {
        return Err(format!("请选择不超过 {} MiB 的普通文件", max >> 20));
    }
    let mut file = tempfile::tempfile().map_err(|_| "无法暂存文件")?;
    let bytes = io::copy(&mut source.take(max + 1), &mut file).map_err(|_| "无法读取或暂存文件")?;
    if bytes != meta.len() || bytes > max {
        return Err("文件大小已变化，请重新选择".into());
    }
    file.rewind().map_err(|_| STOPPED)?;
    Ok(file)
}

#[tauri::command]
pub async fn preview_import(
    window: WebviewWindow,
    state: State<'_, Connections>,
    imports: State<'_, Imports>,
    id: String,
    database: String,
    format: Format,
) -> Result<Option<Selection>> {
    main_window(&window)?;
    let (profile, _) = state.lock()?.resolve(&id)?;
    let config = window.path().app_config_dir().map_err(|_| INVALID)?;
    let dialog = window
        .dialog()
        .file()
        .set_parent(&window)
        .add_filter(format.key(), &[format.key()]);
    let selection = spawn_blocking(move || -> Result<_> {
        let Some(path) = dialog.blocking_pick_file() else {
            return Ok(None);
        };
        let path = checked_path(
            path.into_path().map_err(|_| INVALID)?,
            format,
            false,
            &config,
        )?;
        let name = path
            .file_name()
            .ok_or(INVALID)?
            .to_string_lossy()
            .into_owned();
        let mut file = snapshot(&path, format)?;
        let sample = preview(&mut BufReader::new(&mut file), format, profile.driver)?;
        file.rewind().map_err(|_| STOPPED)?;
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
        Ok(Some((
            Selection {
                ticket,
                name,
                preview: sample,
            },
            Pending {
                ticket,
                profile,
                database,
                format,
                snapshot: file,
            },
        )))
    })
    .await
    .map_err(|_| STOPPED)??;
    let Some((sample, pending)) = selection else {
        return Ok(None);
    };
    *imports.0.lock().map_err(|_| STOPPED)? = Some(pending);
    Ok(Some(sample))
}

#[tauri::command]
pub fn discard_import(imports: State<'_, Imports>, ticket: u64) -> Result<()> {
    let mut slot = imports.0.lock().map_err(|_| STOPPED)?;
    if slot.as_ref().is_some_and(|p| p.ticket == ticket) {
        slot.take();
    }
    Ok(())
}

#[tauri::command]
pub async fn import_file(
    window: WebviewWindow,
    state: State<'_, Connections>,
    imports: State<'_, Imports>,
    ticket: u64,
    id: String,
    database: String,
    plan: ImportPlan,
    progress: Channel<Progress>,
) -> Result<Report> {
    main_window(&window)?;
    let (profile, password) = state.lock()?.resolve(&id)?;
    let pending = {
        let mut slot = imports.0.lock().map_err(|_| STOPPED)?;
        let p = slot.as_ref().ok_or(EXPIRED)?;
        if p.ticket != ticket
            || p.profile != profile
            || p.database != database
            || p.format != plan.format
        {
            return Err(EXPIRED.into());
        }
        slot.take().ok_or(EXPIRED)?
    };
    spawn_blocking(move || {
        db_drivers::transfer::import(
            &profile,
            password.as_deref(),
            &database,
            &plan,
            &mut BufReader::new(pending.snapshot),
            |p| {
                let _ = progress.send(p);
            },
        )
    })
    .await
    .map_err(|_| STOPPED)?
}

#[tauri::command]
pub async fn preview_export(
    state: State<'_, Connections>,
    id: String,
    database: String,
    table: Table,
) -> Result<Grid> {
    let (profile, password) = state.lock()?.resolve(&id)?;
    spawn_blocking(move || {
        db_drivers::transfer::sample(&profile, password.as_deref(), &database, &table)
    })
    .await
    .map_err(|_| STOPPED)?
}

#[tauri::command]
pub async fn export_file(
    window: WebviewWindow,
    state: State<'_, Connections>,
    id: String,
    database: String,
    plan: ExportPlan,
    progress: Channel<Progress>,
) -> Result<Option<Report>> {
    main_window(&window)?;
    let (profile, password) = state.lock()?.resolve(&id)?;
    let config = window.path().app_config_dir().map_err(|_| INVALID)?;
    let ext = plan.format.key();
    let dialog = window
        .dialog()
        .file()
        .set_parent(&window)
        .add_filter(ext, &[ext])
        .set_file_name(format!("qigo-export.{ext}"));
    spawn_blocking(move || {
        let Some(path) = dialog.blocking_save_file() else {
            return Ok(None);
        };
        let path = checked_path(
            path.into_path().map_err(|_| INVALID)?,
            plan.format,
            true,
            &config,
        )?;
        let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or(INVALID)?)
            .map_err(|_| "无法创建文件")?;
        let report = db_drivers::transfer::export(
            &profile,
            password.as_deref(),
            &database,
            &plan,
            &mut BufWriter::new(file.as_file_mut()),
            |p| {
                let _ = progress.send(p);
            },
        )?;
        file.as_file().sync_all().map_err(|_| "文件写入失败")?;
        file.persist_noclobber(path)
            .map_err(|_| "无法保存文件，请选择一个新文件名")?;
        Ok(Some(report))
    })
    .await
    .map_err(|_| STOPPED)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restrict_paths_and_preserve_existing_targets() {
        let root = tempfile::tempdir().unwrap();
        let protected = root.path().join("config");
        std::fs::create_dir(&protected).unwrap();
        let choose = |path: PathBuf| checked_path(path, Format::Csv, true, &protected);
        for path in [
            PathBuf::from("relative.csv"),
            root.path().join("wrong.sql"),
            protected.join("file.csv"),
            protected.join("../file.csv"),
        ] {
            assert!(choose(path).is_err());
        }
        let path = choose(root.path().join("data")).unwrap();
        assert_eq!(path.extension().unwrap(), "csv");
        std::fs::write(&path, "old").unwrap();
        assert!(choose(path.clone()).is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"old");
    }

    #[test]
    fn execution_reads_the_preview_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("test.sql");
        std::fs::write(&path, "SELECT 1").unwrap();
        let mut file = snapshot(&path, Format::Sql).unwrap();
        std::fs::write(&path, "DROP TABLE sample").unwrap();
        let mut content = String::new();
        file.read_to_string(&mut content).unwrap();
        assert_eq!(content, "SELECT 1");
        let oversized = File::create(path.clone()).unwrap();
        oversized.set_len(Format::Sql.max_bytes() + 1).unwrap();
        assert!(snapshot(&path, Format::Sql).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn no_symlink_inputs() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("file.json");
        let link = root.path().join("link.json");
        std::fs::write(&path, "[]").unwrap();
        std::os::unix::fs::symlink(path, &link).unwrap();
        assert!(snapshot(&link, Format::Json).is_err());
        assert!(checked_path(link, Format::Json, false, &root.path().join("config")).is_err());
    }
}
