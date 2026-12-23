// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod types;
mod utils;

use std::{
    ffi::OsStr,
    fs::{self, File},
    net::{TcpStream, ToSocketAddrs},
    path::{Component, Path, PathBuf},
    process::Command,
    sync::{mpsc, LazyLock, Mutex},
    time::Duration,
};

use tempfile::NamedTempFile;
use clap::Parser;
use directories::BaseDirs;
use minisign::{PublicKeyBox, SignatureBox};
use tauri::{AppHandle, Emitter, Manager};
use types::*;
use utils::*;

const YARG_PUB_KEY: &str = "untrusted comment: minisign public key C26EBBBEC4C1DB81
RWSB28HEvrtuwvPn3pweVBodgVi/d+UH22xDsL3K8VBgeRqaIrDdTvps
";

const CONNECTIVITY_CHECK_ADDRS: [&str; 2] =
    ["clients3.google.com:80", "detectportal.firefox.com:80"];
const CONNECTIVITY_CHECK_TIMEOUT: Duration = Duration::from_secs(7);

static COMMAND_LINE_ARG_LAUNCH: LazyLock<Mutex<Option<String>>> =
    LazyLock::new(|| Mutex::new(None));

static INSTALL_SWAP_LOCK: Mutex<()> = Mutex::new(());

#[tauri::command]
fn is_msvcp_install_required() -> bool {
    #[cfg(not(windows))]
    return false;
    #[cfg(windows)]
    return unsafe {
        windows::Win32::System::LibraryLoader::LoadLibraryW(windows::core::w!("msvcp140.dll"))
            .map_or(true, |h| h.is_invalid())
    };
}

fn yarc_folder_path() -> Result<PathBuf, String> {
    let dirs = BaseDirs::new().ok_or("Failed to get base directories.")?;
    Ok(dirs.data_local_dir().join("YARC"))
}

fn launcher_folder_path(yarc_folder: &Path) -> PathBuf {
    yarc_folder.join("Launcher")
}

fn temp_folder_path(launcher_folder: &Path) -> PathBuf {
    launcher_folder.join("Temp")
}

#[tauri::command(async)]
fn get_important_dirs() -> Result<ImportantDirs, String> {
    // Get the important directories

    let yarc_folder = yarc_folder_path()?;
    let launcher_folder = launcher_folder_path(&yarc_folder);
    let temp_folder = temp_folder_path(&launcher_folder);

    // Create the directories if they don't exist

    std::fs::create_dir_all(&yarc_folder)
        .map_err(|e| format!("Failed to create YARC directory.\n{:?}", e))?;
    std::fs::create_dir_all(&launcher_folder)
        .map_err(|e| format!("Failed to create launcher directory.\n{:?}", e))?;
    std::fs::create_dir_all(&temp_folder)
        .map_err(|e| format!("Failed to create temp directory.\n{:?}", e))?;

    Ok(ImportantDirs {
        yarc_folder: path_to_string(yarc_folder)?,
        launcher_folder: path_to_string(launcher_folder)?,
        temp_folder: path_to_string(temp_folder)?,
    })
}

#[tauri::command(async)]
fn get_custom_dirs(download_location: String) -> Result<CustomDirs, String> {
    // Get the custom directories

    let mut yarg_folder = PathBuf::from(&download_location);
    yarg_folder.push("YARG Installs");

    let mut setlist_folder = PathBuf::from(&download_location);
    setlist_folder.push("Setlists");

    let mut venue_folder = PathBuf::from(&download_location);
    venue_folder.push("Venues");

    // Create the directories if they don't exist

    std::fs::create_dir_all(&yarg_folder)
        .map_err(|e| format!("Failed to create YARG directory.\n{:?}", e))?;
    std::fs::create_dir_all(&setlist_folder)
        .map_err(|e| format!("Failed to create setlist directory.\n{:?}", e))?;
    std::fs::create_dir_all(&venue_folder)
        .map_err(|e| format!("Failed to create venue directory.\n{:?}", e))?;

    Ok(CustomDirs {
        yarg_folder: path_to_string(yarg_folder)?,
        setlist_folder: path_to_string(setlist_folder)?,
        venue_folder: path_to_string(venue_folder)?,
    })
}

#[tauri::command]
fn is_dir_writable(path: String) -> bool {
    let probe = PathBuf::from(&path).join(".write_probe");
    match fs::File::create(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe)
                .inspect_err(|e| eprintln!("Failed to remove write probe file: {:?}", e));
            true
        }
        Err(_) => false,
    }
}

#[tauri::command]
fn is_dir_empty(path: String) -> bool {
    match fs::read_dir(path) {
        Ok(mut entries) => entries.next().is_none(),
        Err(_) => false,
    }
}

#[tauri::command(async)]
fn is_connected_to_internet() -> bool {
    let (sender, results) = mpsc::channel();
    for addr in CONNECTIVITY_CHECK_ADDRS {
        let sender = sender.clone();
        std::thread::spawn(move || {
            let _ = sender.send(can_connect(addr));
        });
    }
    drop(sender);

    results.into_iter().any(|connected| connected)
}

fn can_connect(addr: &str) -> bool {
    addr.to_socket_addrs().is_ok_and(|mut resolved| {
        resolved.any(|addr| TcpStream::connect_timeout(&addr, CONNECTIVITY_CHECK_TIMEOUT).is_ok())
    })
}

#[tauri::command(async)]
fn profile_folder_state(path: String, wanted_tag: String) -> ProfileFolderState {
    let mut tag_file = PathBuf::from(&path);
    tag_file.push("tag.txt");

    let tag_file_exists = tag_file.try_exists();
    if let Ok(exists) = tag_file_exists {
        if !exists {
            return ProfileFolderState::FirstDownload;
        }

        if let Err(e) = restore_interrupted_swap(Path::new(&path)) {
            println!("{}", e);
            return ProfileFolderState::Error;
        }

        let tag = fs::read_to_string(tag_file);
        if let Ok(tag_string) = tag {
            if tag_string.trim() == wanted_tag {
                ProfileFolderState::UpToDate
            } else {
                ProfileFolderState::UpdateRequired
            }
        } else {
            println!("Failed to read tag file at `{}`", path);
            ProfileFolderState::Error
        }
    } else {
        println!("Failed to find if the profile exists at `{}`", path);
        ProfileFolderState::Error
    }
}

#[tauri::command(async)]
async fn download_and_install_msvc(
    handle: AppHandle
) -> Result<(), String> {
    // Create a temporary file for the installer to be downloaded to
    let temp_file = NamedTempFile::new()
        .map_err(|e| format!("Failed to create temporary file: {:?}", e))?;

    // I'm hardcoding the URL here so there is zero chance of it somehow getting changed and
    // causing us to execute something we didn't intend
    let url = "https://aka.ms/vs/17/release/vc_redist.x64.exe";

    let _ = handle.emit(
        "progress_info",
        ProgressPayload {
            state: "downloading".to_string(),
            current: 0,
            total: 1,
        },
    );

    download(
        Some(&handle),
        url,
        &temp_file.path(),
        1,
        0,
    ).await
        .map_err(|e| format!("Failed to download MSVC installer: {}", e))?;


    let _ = handle.emit(
        "progress_info",
        ProgressPayload {
            state: "installing".to_string(),
            current: 1,
            total: 1,
        },
    );

    let temp_path = temp_file.into_temp_path();

    // Now execute the installer
    let status = Command::new(&temp_path)
        .args(["/install", "/passive", "/norestart"])
        .status()
        .map_err(|e| format!("Failed to execute MSVC installer: {}", e))?;

    if !status.success() {
        return Err(format!("Failed to install MSVC redistributable: {:?}", status.code()));
    }

    Ok(())
}

// when i was getting disk space in rust i used "free_space" from the fs2 crate because it takes a path and works out what drive that would be

fn emit_progress(handle: Option<&AppHandle>, state: &str, current: u64, total: u64) {
    if let Some(handle) = handle {
        let _ = handle.emit(
            "progress_info",
            ProgressPayload {
                state: state.to_string(),
                current,
                total,
            },
        );
    }
}

struct StagedFile {
    archive: PathBuf,
    signature: PathBuf,
    file_type: String,
}

impl StagedFile {
    fn new(temp_path: &str, uuid: &str, number: usize, file_type: &str) -> Self {
        let temp_folder = PathBuf::from(temp_path);
        StagedFile {
            archive: temp_folder.join(format!("{}-{}.temp", uuid, number)),
            signature: temp_folder.join(format!("{}-{}.temp_sig", uuid, number)),
            file_type: file_type.to_string(),
        }
    }

    fn delete_from_disk(&self) {
        let _ = fs::remove_file(&self.archive);
        let _ = fs::remove_file(&self.signature);
    }

    fn extract_to(&self, destination: &Path) -> Result<(), String> {
        match self.file_type.as_str() {
            "zip" => extract(&self.archive, destination),
            "7z" => extract_7z(&self.archive, destination),
            "encrypted" => extract_encrypted(&self.archive, destination),
            _ => Err("Unhandled release file type.".to_string()),
        }
    }
}

fn delete_staged_files(staged: &[StagedFile]) {
    for staged_file in staged {
        staged_file.delete_from_disk();
    }
}

fn verify_signature(staged_file: &StagedFile) -> Result<(), String> {
    let pk_box = PublicKeyBox::from_string(YARG_PUB_KEY).unwrap();
    let pk = pk_box.into_public_key().unwrap();

    let sig_box = SignatureBox::from_file(&staged_file.signature).map_err(|e| {
        format!("Invalid signature file! Try reinstalling. If it keeps failing, let us know ASAP!\n{:?}", e)
    })?;

    let zip_file = File::open(&staged_file.archive).map_err(|e| {
        format!("Failed to open zip while verifying.\n{:?}", e)
    })?;
    minisign::verify(&pk, &sig_box, zip_file, true, false, false).map_err(|_| {
        "Failed to verify downloaded zip file! Try reinstalling. If it keeps failing, let us know ASAP!".to_string()
    })
}

async fn download_and_verify(
    handle: Option<&AppHandle>,
    file: &ReleaseContentFile,
    staged_file: &StagedFile,
    file_index: u64,
    file_count: u64,
) -> Result<(), String> {
    download(handle, &file.url, &staged_file.archive, file_count, file_index).await?;

    let Some(sig_url) = &file.sig_url else {
        return Ok(());
    };

    emit_progress(handle, "verifying", file_index + 1, file_count);

    // Download sig file (don't pass app so it doesn't emit an update)
    download(None, sig_url, &staged_file.signature, 0, 0).await?;

    verify_signature(staged_file)
}

/// On failure every file downloaded so far is deleted before the error is returned.
async fn download_release_files(
    handle: Option<&AppHandle>,
    uuid: &str,
    temp_path: &str,
    content: &[ReleaseContent],
) -> Result<Vec<StagedFile>, String> {
    let current_os = std::env::consts::OS;
    let mut staged: Vec<StagedFile> = Vec::new();

    let content_for_this_os = content
        .iter()
        .filter(|c| c.platforms.iter().any(|platform| platform == current_os));

    for c in content_for_this_os {
        let file_count = c.files.len() as u64;
        for (index, file) in c.files.iter().enumerate() {
            let staged_file = StagedFile::new(temp_path, uuid, staged.len(), &file.file_type);
            staged_file.delete_from_disk();

            let result = download_and_verify(handle, file, &staged_file, index as u64, file_count).await;
            staged.push(staged_file);

            if let Err(e) = result {
                delete_staged_files(&staged);
                return Err(e);
            }
        }
    }

    Ok(staged)
}

fn ensure_tag_file_writable(tag_file: &Path) -> Result<(), String> {
    let tag_error = |e: std::io::Error| format!("Failed to write tag file.\n{:?}", e);

    if tag_file.exists() {
        if tag_file.is_dir() {
            return Err(tag_error(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "tag file path is a directory",
            )));
        }
        fs::OpenOptions::new()
            .write(true)
            .open(tag_file)
            .map_err(tag_error)?;
    } else if let Some(parent) = tag_file.parent() {
        NamedTempFile::new_in(parent).map_err(tag_error)?;
    }

    Ok(())
}

fn previous_install_path(profile_path: &Path) -> PathBuf {
    profile_path.join("installation.previous")
}

fn move_previous_install_back(profile_path: &Path) -> Result<(), String> {
    let previous_path = previous_install_path(profile_path);
    let install_path = profile_path.join("installation");

    if previous_path.exists() && !install_path.exists() {
        fs::rename(&previous_path, &install_path)
            .map_err(|e| format!("Failed to restore old installation.\n{:?}", e))?;
    }

    Ok(())
}

fn restore_interrupted_swap(profile_path: &Path) -> Result<(), String> {
    let _swap_guard = INSTALL_SWAP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    move_previous_install_back(profile_path)
}

fn activate_staged_install(
    profile_path: &Path,
    staging_path: &Path,
    tag: &str,
) -> Result<(), String> {
    let install_path = profile_path.join("installation");

    fs::rename(staging_path, &install_path)
        .map_err(|e| format!("Failed to move new installation into place.\n{:?}", e))?;

    fs::write(profile_path.join("tag.txt"), tag).map_err(|e| {
        let _ = fs::rename(&install_path, staging_path);
        format!("Failed to write tag file.\n{:?}", e)
    })
}

fn replace_installation(
    profile_path: &Path,
    staging_path: &Path,
    tag: &str,
) -> Result<(), String> {
    let _swap_guard = INSTALL_SWAP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let install_path = profile_path.join("installation");
    let previous_path = previous_install_path(profile_path);
    let removal_error =
        |e: std::io::Error| format!("Failed to remove old installation.\n{:?}", e);

    move_previous_install_back(profile_path)?;
    if previous_path.exists() {
        fs::remove_dir_all(&previous_path).map_err(removal_error)?;
    }
    if install_path.exists() {
        fs::rename(&install_path, &previous_path).map_err(removal_error)?;
    }

    if let Err(e) = activate_staged_install(profile_path, staging_path, tag) {
        return match move_previous_install_back(profile_path) {
            Ok(()) => Err(e),
            Err(restore_error) => Err(format!("{e}\n{restore_error}")),
        };
    }

    let _ = fs::remove_dir_all(&previous_path);
    Ok(())
}

fn install_staged_files(
    handle: Option<&AppHandle>,
    profile_path: &Path,
    staging_path: &Path,
    staged: &[StagedFile],
    tag: &str,
) -> Result<(), String> {
    clear_folder(staging_path)?;

    let file_count = staged.len() as u64;
    for (index, staged_file) in staged.iter().enumerate() {
        emit_progress(handle, "installing", index as u64 + 1, file_count);
        staged_file.extract_to(staging_path)?;
    }

    ensure_tag_file_writable(&profile_path.join("tag.txt"))?;
    replace_installation(profile_path, staging_path, tag)
}

/// The existing install is only replaced once every file has downloaded,
/// verified and extracted, so any failure leaves the previous install intact.
async fn download_and_install_inner(
    handle: Option<&AppHandle>,
    profile_path: &str,
    uuid: &str,
    tag: &str,
    temp_path: &str,
    content: Vec<ReleaseContent>,
) -> Result<(), String> {
    let staged = download_release_files(handle, uuid, temp_path, &content).await?;

    if staged.is_empty() {
        return Err(format!(
            "No downloadable content found for this platform (`{}`).",
            std::env::consts::OS
        ));
    }

    let profile_path = Path::new(profile_path);
    let staging_path = profile_path.join("installation.staging");

    let result = install_staged_files(handle, profile_path, &staging_path, &staged, tag);

    delete_staged_files(&staged);
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging_path);
    }

    result
}

#[tauri::command(async)]
async fn download_and_install_profile(
    handle: AppHandle,
    profile_path: String,
    uuid: String,
    tag: String,
    temp_path: String,
    content: Vec<ReleaseContent>,
) -> Result<(), String> {
    download_and_install_inner(
        Some(&handle),
        &profile_path,
        &uuid,
        &tag,
        &temp_path,
        content,
    )
    .await
}

#[tauri::command(async)]
fn uninstall_profile(profile_path: String) -> Result<(), String> {
    let _ = fs::remove_dir_all(previous_install_path(Path::new(&profile_path)));

    let mut install_path = PathBuf::from(&profile_path);
    install_path.push("installation");
    clear_folder(&install_path)?;

    let mut tag_file = PathBuf::from(&profile_path);
    tag_file.push("tag.txt");
    fs::remove_file(tag_file).map_err(|e| format!("Failed to remove tag file.\n{:?}", e))?;

    // Remove the directories if they are empty
    let _ = fs::remove_dir(&install_path);
    let _ = fs::remove_dir(&profile_path);

    Ok(())
}

fn resolve_executable_path(install_dir: &Path, exec_path: &str) -> Option<PathBuf> {
    let mut parts: Vec<&OsStr> = Vec::new();
    for component in Path::new(exec_path).components() {
        match component {
            Component::Normal(part) => parts.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }

    if parts.is_empty() {
        return None;
    }

    let mut resolved = install_dir.to_path_buf();
    resolved.extend(parts);

    let left_install_dir = !resolved.starts_with(install_dir);
    if left_install_dir || links_outside(install_dir, &resolved) {
        return None;
    }

    Some(resolved)
}

fn links_outside(dir: &Path, path: &Path) -> bool {
    match (fs::canonicalize(dir), fs::canonicalize(path)) {
        (Ok(real_dir), Ok(real_path)) => !real_path.starts_with(real_dir),
        _ => false,
    }
}

const LAUNCH_FAILED_MESSAGE: &str = "Failed to launch profile! Is the executable installed?";

#[tauri::command(async)]
fn launch_profile(
    profile_path: String,
    exec_path: String,
    use_obs_vkcapture: bool,
    arguments: Vec<String>,
) -> Result<(), String> {
    let install_dir = Path::new(&profile_path).join("installation");
    let path = resolve_executable_path(&install_dir, &exec_path).ok_or(
        "Failed to launch profile! The executable path points outside the install folder.",
    )?;

    if cfg!(target_os = "macos") {
        open_macos_app(&path, &arguments)
    } else if use_obs_vkcapture {
        let mut command = Command::new("obs-gamecapture");
        command.arg(path_to_string(path)?).args(arguments);
        let failure_message =
            format!("{LAUNCH_FAILED_MESSAGE} Is obs-vkcapture installed and pathed?");
        start_game(command, &failure_message)
    } else {
        let mut command = Command::new(path);
        command.args(arguments);
        start_game(command, LAUNCH_FAILED_MESSAGE)
    }
}

fn open_macos_app(executable: &Path, arguments: &[String]) -> Result<(), String> {
    let app_bundle = executable
        .ancestors()
        .find(|p| p.extension().is_some_and(|ext| ext == "app"))
        .unwrap_or(executable);

    let output = Command::new("open")
        .arg(app_bundle)
        .arg("--args")
        .args(arguments)
        .output()
        .map_err(|e| format!("{LAUNCH_FAILED_MESSAGE}\n{e:?}"))?;

    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        return Err(format!("{LAUNCH_FAILED_MESSAGE}\n{}", reason.trim()));
    }

    Ok(())
}

fn start_game(mut command: Command, failure_message: &str) -> Result<(), String> {
    let mut child = command
        .env_remove("LD_LIBRARY_PATH")
        .spawn()
        .map_err(|e| format!("{failure_message}\n{e:?}"))?;

    std::thread::spawn(move || { let _ = child.wait(); });

    Ok(())
}

#[tauri::command]
fn open_folder_profile(profile_path: String) -> Result<(), String> {
    let mut path = PathBuf::from(&profile_path);
    path.push("installation");

    opener::reveal(path)
        .map_err(|e| format!("Failed to reveal folder. Is it installed?\n{:?}", e))?;

    Ok(())
}

#[tauri::command(async)]
fn get_launch_argument() -> Option<String> {
    let launch_arg = COMMAND_LINE_ARG_LAUNCH.lock().unwrap();
    launch_arg.to_owned()
}

#[tauri::command(async)]
fn clean_up_old_install(yarg_folder: String, setlist_folder: String) -> Result<(), String> {
    let mut stable_old = PathBuf::from(&yarg_folder);
    stable_old.push("stable");
    clear_folder(&stable_old)?;
    let _ = fs::remove_dir(&stable_old);

    let mut nightly_old = PathBuf::from(&yarg_folder);
    nightly_old.push("nightly");
    clear_folder(&nightly_old)?;
    let _ = fs::remove_dir(&nightly_old);

    let mut setlist_old = PathBuf::from(&setlist_folder);
    setlist_old.push("official");
    clear_folder(&setlist_old)?;
    let _ = fs::remove_dir(&setlist_old);

    Ok(())
}

fn delete_leftover_downloads(temp_folder: &Path) {
    let Ok(entries) = fs::read_dir(temp_folder) else {
        return;
    };

    for path in entries.flatten().map(|entry| entry.path()) {
        let is_download = path
            .extension()
            .is_some_and(|ext| ext == "temp" || ext == "temp_sig");
        if is_download {
            let _ = fs::remove_file(&path)
                .inspect_err(|e| eprintln!("Failed to remove leftover download: {:?}", e));
        }
    }
}

fn clean_temp_unless_launcher_already_running(launcher_folder: &Path) -> std::io::Result<File> {
    fs::create_dir_all(launcher_folder)?;
    let running_lock = File::create(launcher_folder.join("running.lock"))?;

    let is_only_launcher = running_lock.try_lock().is_ok();
    if is_only_launcher {
        delete_leftover_downloads(&temp_folder_path(launcher_folder));
        running_lock.unlock()?;
    }

    running_lock.lock_shared()?;
    Ok(running_lock)
}

fn main() {
    let args = CommandLineArgs::parse();

    let _running_lock = yarc_folder_path().and_then(|yarc_folder| {
        clean_temp_unless_launcher_already_running(&launcher_folder_path(&yarc_folder))
            .map_err(|e| format!("Failed to clean up leftover downloads.\n{:?}", e))
    })
    .inspect_err(|e| eprintln!("{}", e));

    {
        // Stores the launch option in a static so the frontend can request it later.
        let mut launch_option = COMMAND_LINE_ARG_LAUNCH.lock().unwrap();
        *launch_option = args.launch;
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_log::Builder::default().build())
        .invoke_handler(tauri::generate_handler![
            get_important_dirs,
            get_custom_dirs,
            is_dir_writable,
            is_dir_empty,
            is_connected_to_internet,
            profile_folder_state,
            download_and_install_profile,
            download_and_install_msvc,
            uninstall_profile,
            launch_profile,
            open_folder_profile,
            get_launch_argument,
            is_msvcp_install_required,
            clean_up_old_install
        ])
        .setup(|app| {
            // Show the window's shadow
            app.get_webview_window("main")
                .unwrap()
                .set_shadow(true)
                .unwrap();
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("Error while running Tauri application.");
}

#[cfg(test)]
mod t {
    use crate::types::{ReleaseContent, ReleaseContentFile};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::time::Duration;

    #[test]
    fn test_msvcp_installed() {
        println!("{}", super::is_msvcp_install_required());
    }

    #[test]
    fn executable_path_inside_install_folder_resolves() {
        let install = PathBuf::from("profile").join("installation");
        assert_eq!(
            super::resolve_executable_path(&install, "./YARG.exe").unwrap(),
            install.join("YARG.exe")
        );
        assert_eq!(
            super::resolve_executable_path(&install, "./YARG.app/Contents/MacOS/YARG").unwrap(),
            install.join("YARG.app").join("Contents").join("MacOS").join("YARG")
        );
        assert_eq!(
            super::resolve_executable_path(&install, "sub/../YARG.exe").unwrap(),
            install.join("YARG.exe")
        );
    }

    #[test]
    fn executable_path_escaping_install_folder_is_refused() {
        let install = PathBuf::from("profile").join("installation");
        for escaping in [
            "../sentinel.exe",
            "sub/../../sentinel.exe",
            "/sentinel.exe",
            "",
            ".",
        ] {
            assert!(
                super::resolve_executable_path(&install, escaping).is_none(),
                "must refuse: {escaping:?}"
            );
        }
        if cfg!(windows) {
            for escaping in [
                r"C:\sentinel.exe",
                r"C:sentinel.exe",
                r"\\share\sentinel.exe",
                "./C:sentinel.exe",
                "sub/C:sentinel.exe",
                "sub/C:/sentinel.exe",
            ] {
                assert!(
                    super::resolve_executable_path(&install, escaping).is_none(),
                    "must refuse: {escaping:?}"
                );
            }
        }
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &byte in data {
            crc ^= byte as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }

    // Minimal stored (uncompressed) zip holding one file
    fn make_stored_zip(name: &str, data: &[u8]) -> Vec<u8> {
        let crc = crc32(data);
        let mut zip = Vec::new();
        let push16 = |zip: &mut Vec<u8>, v: u16| zip.extend_from_slice(&v.to_le_bytes());
        let push32 = |zip: &mut Vec<u8>, v: u32| zip.extend_from_slice(&v.to_le_bytes());

        push32(&mut zip, 0x0403_4b50);
        push16(&mut zip, 20);
        push16(&mut zip, 0);
        push16(&mut zip, 0);
        push16(&mut zip, 0);
        push16(&mut zip, 0);
        push32(&mut zip, crc);
        push32(&mut zip, data.len() as u32);
        push32(&mut zip, data.len() as u32);
        push16(&mut zip, name.len() as u16);
        push16(&mut zip, 0);
        zip.extend_from_slice(name.as_bytes());
        zip.extend_from_slice(data);

        let cd_offset = zip.len() as u32;
        push32(&mut zip, 0x0201_4b50);
        push16(&mut zip, 20);
        push16(&mut zip, 20);
        push16(&mut zip, 0);
        push16(&mut zip, 0);
        push16(&mut zip, 0);
        push16(&mut zip, 0);
        push32(&mut zip, crc);
        push32(&mut zip, data.len() as u32);
        push32(&mut zip, data.len() as u32);
        push16(&mut zip, name.len() as u16);
        push16(&mut zip, 0);
        push16(&mut zip, 0);
        push16(&mut zip, 0);
        push16(&mut zip, 0);
        push32(&mut zip, 0);
        push32(&mut zip, 0);
        zip.extend_from_slice(name.as_bytes());
        let cd_size = zip.len() as u32 - cd_offset;

        push32(&mut zip, 0x0605_4b50);
        push16(&mut zip, 0);
        push16(&mut zip, 0);
        push16(&mut zip, 1);
        push16(&mut zip, 1);
        push32(&mut zip, cd_size);
        push32(&mut zip, cd_offset);
        push16(&mut zip, 0);
        zip
    }

    fn start_body_server(body: Vec<u8>, status: &str) -> String {
        let status = status.to_string();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for _ in 0..16 {
                let Ok((mut stream, _)) = listener.accept() else { break };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                loop {
                    match stream.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            buf.extend_from_slice(&chunk[..n]);
                            if buf.windows(4).any(|w| w == b"\r\n\r\n") { break; }
                        }
                        Err(_) => break,
                    }
                }
                let status_owned = status.to_string();
                let mut resp = format!(
                    "HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    status_owned,
                    body.len()
                )
                .into_bytes();
                resp.extend_from_slice(&body);
                let _ = stream.write_all(&resp);
                let _ = stream.flush();
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        });
        format!("http://127.0.0.1:{port}/file.bin")
    }

    struct TestProfile {
        root: PathBuf,
        profile_path: String,
        temp_path: String,
    }

    impl TestProfile {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir()
                .join(format!("yarc-bughunt-main-{}-{}", std::process::id(), name));
            let _ = std::fs::remove_dir_all(&root);
            let profile = root.join("profile");
            let installation = profile.join("installation");
            std::fs::create_dir_all(&installation).unwrap();
            std::fs::write(installation.join("old.txt"), "old contents").unwrap();
            std::fs::write(profile.join("tag.txt"), "v1").unwrap();
            let temp = root.join("temp");
            std::fs::create_dir_all(&temp).unwrap();
            TestProfile {
                root,
                profile_path: profile.to_string_lossy().to_string(),
                temp_path: temp.to_string_lossy().to_string(),
            }
        }

        fn assert_old_install_intact(&self) {
            let installation = PathBuf::from(&self.profile_path).join("installation");
            assert_eq!(
                std::fs::read(installation.join("old.txt")).unwrap(),
                b"old contents"
            );
            assert_eq!(
                std::fs::read_to_string(PathBuf::from(&self.profile_path).join("tag.txt")).unwrap(),
                "v1"
            );
        }
    }

    impl Drop for TestProfile {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn content_for(url: String, platform: &str) -> Vec<ReleaseContent> {
        vec![ReleaseContent {
            platforms: vec![platform.to_string()],
            files: vec![ReleaseContentFile {
                url,
                sig_url: None,
                file_type: "zip".to_string(),
            }],
        }]
    }

    fn run_inner(tp: &TestProfile, tag: &str, content: Vec<ReleaseContent>) -> Result<(), String> {
        tauri::async_runtime::block_on(async move {
            super::download_and_install_inner(
                None,
                &tp.profile_path,
                "test-uuid",
                tag,
                &tp.temp_path,
                content,
            )
            .await
        })
    }

    #[test]
    fn install_without_platform_content_fails_and_preserves_old_install() {
        let tp = TestProfile::new("noplatform");
        let other_os = if cfg!(windows) { "linux" } else { "windows" };
        let result = run_inner(
            &tp,
            "v2",
            content_for("http://127.0.0.1:1/file.zip".to_string(), other_os),
        );
        assert!(result.is_err(), "install with no matching platform content must fail");
        tp.assert_old_install_intact();
    }

    #[test]
    fn failed_download_preserves_old_install() {
        let tp = TestProfile::new("download404");
        let url = start_body_server(b"not found".to_vec(), "404 Not Found");
        let result = run_inner(&tp, "v2", content_for(url, std::env::consts::OS));
        assert!(result.is_err(), "404 download must fail");
        tp.assert_old_install_intact();
    }

    #[test]
    fn corrupt_zip_preserves_old_install() {
        let tp = TestProfile::new("corruptzip");
        let url = start_body_server(b"this is not a zip file".to_vec(), "200 OK");
        let result = run_inner(&tp, "v2", content_for(url, std::env::consts::OS));
        assert!(result.is_err(), "corrupt zip must fail to install");
        tp.assert_old_install_intact();
    }

    #[test]
    fn successful_zip_install_replaces_old_install_and_writes_tag() {
        let tp = TestProfile::new("goodzip");
        let url = start_body_server(make_stored_zip("hello.txt", b"hi there"), "200 OK");
        let result = run_inner(&tp, "v2", content_for(url, std::env::consts::OS));
        result.expect("valid zip should install");
        let installation = PathBuf::from(&tp.profile_path).join("installation");
        assert_eq!(
            std::fs::read(installation.join("hello.txt")).unwrap(),
            b"hi there"
        );
        assert!(!installation.join("old.txt").exists(), "old install should be replaced");
        assert_eq!(
            std::fs::read_to_string(PathBuf::from(&tp.profile_path).join("tag.txt")).unwrap(),
            "v2"
        );
    }

    #[test]
    fn unwritable_tag_fails_before_replacing_old_install() {
        let tp = TestProfile::new("tagdir");
        let tag_path = PathBuf::from(&tp.profile_path).join("tag.txt");
        std::fs::remove_file(&tag_path).unwrap();
        std::fs::create_dir(&tag_path).unwrap();

        let url = start_body_server(make_stored_zip("hello.txt", b"hi there"), "200 OK");
        let result = run_inner(&tp, "v2", content_for(url, std::env::consts::OS));
        assert!(result.is_err(), "unwritable tag must fail the install");

        let installation = PathBuf::from(&tp.profile_path).join("installation");
        assert_eq!(
            std::fs::read(installation.join("old.txt")).unwrap(),
            b"old contents",
            "old install must still be in place"
        );
        assert!(!installation.join("hello.txt").exists(), "new install must not be swapped in");
    }

    fn write_staged_install(profile: &std::path::Path) -> PathBuf {
        let staging = profile.join("installation.staging");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("hello.txt"), "hi there").unwrap();
        staging
    }

    #[test]
    fn failed_move_into_place_restores_old_install() {
        let tp = TestProfile::new("swapfail");
        let profile = PathBuf::from(&tp.profile_path);
        let result = super::replace_installation(&profile, &profile.join("missing"), "v2");
        assert!(result.is_err(), "missing staged install must fail the swap");
        tp.assert_old_install_intact();
        assert!(!super::previous_install_path(&profile).exists());
    }

    #[test]
    fn failed_tag_write_restores_old_install() {
        let tp = TestProfile::new("tagwritefail");
        let profile = PathBuf::from(&tp.profile_path);
        let staging = write_staged_install(&profile);
        std::fs::remove_file(profile.join("tag.txt")).unwrap();
        std::fs::create_dir(profile.join("tag.txt")).unwrap();

        assert!(super::replace_installation(&profile, &staging, "v2").is_err());

        let installation = profile.join("installation");
        assert!(installation.join("old.txt").exists());
        assert!(!installation.join("hello.txt").exists());
    }

    #[test]
    fn interrupted_swap_is_restored_when_profile_is_checked() {
        let tp = TestProfile::new("swapinterrupted");
        let profile = PathBuf::from(&tp.profile_path);
        std::fs::rename(
            profile.join("installation"),
            super::previous_install_path(&profile),
        )
        .unwrap();

        super::profile_folder_state(tp.profile_path.clone(), "v2".to_string());
        tp.assert_old_install_intact();
    }

    #[test]
    fn swap_replaces_stale_previous_install() {
        let tp = TestProfile::new("staleprevious");
        let profile = PathBuf::from(&tp.profile_path);
        let staging = write_staged_install(&profile);
        let previous = super::previous_install_path(&profile);
        std::fs::create_dir_all(&previous).unwrap();
        std::fs::write(previous.join("older.txt"), "older").unwrap();

        super::replace_installation(&profile, &staging, "v2").unwrap();

        assert!(profile.join("installation").join("hello.txt").exists());
        assert!(!previous.exists());
        assert_eq!(std::fs::read_to_string(profile.join("tag.txt")).unwrap(), "v2");
    }

    #[test]
    fn uninstall_removes_leftover_previous_install() {
        let tp = TestProfile::new("uninstallprevious");
        let profile = PathBuf::from(&tp.profile_path);
        std::fs::create_dir_all(super::previous_install_path(&profile)).unwrap();

        super::uninstall_profile(tp.profile_path.clone()).unwrap();
        assert!(!profile.exists());
    }

    #[test]
    fn startup_cleanup_only_deletes_downloads_when_no_launcher_is_running() {
        let tp = TestProfile::new("startupcleanup");
        let temp = super::temp_folder_path(&tp.root);
        std::fs::create_dir_all(&temp).unwrap();
        let archive = temp.join("uuid-0.temp");
        let signature = temp.join("uuid-0.temp_sig");
        let unrelated = temp.join("notes.txt");
        for path in [&archive, &signature, &unrelated] {
            std::fs::write(path, "leftover").unwrap();
        }

        let first_launcher = super::clean_temp_unless_launcher_already_running(&tp.root).unwrap();
        assert!(!archive.exists() && !signature.exists());
        assert!(unrelated.exists());

        std::fs::write(&archive, "active download").unwrap();
        let second_launcher = super::clean_temp_unless_launcher_already_running(&tp.root).unwrap();
        assert!(archive.exists(), "another launcher's download must be kept");

        drop((first_launcher, second_launcher));
        let _third_launcher = super::clean_temp_unless_launcher_already_running(&tp.root).unwrap();
        assert!(!archive.exists());
    }
}
