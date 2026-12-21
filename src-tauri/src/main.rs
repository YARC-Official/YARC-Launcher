// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod types;
mod utils;

use std::{
    fs::{self, File},
    path::PathBuf,
    process::Command,
    sync::{LazyLock, Mutex},
};

use tempfile::NamedTempFile;
use clap::Parser;
use directories::BaseDirs;
use minisign::{PublicKeyBox, SignatureBox};
use online::check;
use tauri::{AppHandle, Emitter, Manager};
use types::*;
use utils::*;

const YARG_PUB_KEY: &str = "untrusted comment: minisign public key C26EBBBEC4C1DB81
RWSB28HEvrtuwvPn3pweVBodgVi/d+UH22xDsL3K8VBgeRqaIrDdTvps
";

static COMMAND_LINE_ARG_LAUNCH: LazyLock<Mutex<Option<String>>> =
    LazyLock::new(|| Mutex::new(None));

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

#[tauri::command(async)]
fn get_important_dirs() -> Result<ImportantDirs, String> {
    // Get the important directories

    let dirs = BaseDirs::new().ok_or("Failed to get base directories.")?;

    let mut yarc_folder = PathBuf::from(dirs.data_local_dir());
    yarc_folder.push("YARC");

    let mut launcher_folder = PathBuf::from(&yarc_folder);
    launcher_folder.push("Launcher");

    let mut temp_folder = PathBuf::from(&launcher_folder);
    temp_folder.push("Temp");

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
    match check(Some(7)) {
        Ok(()) => true,
        Err(_) => false,
    }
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

fn remove_staged_temp_files(staged: &[(PathBuf, String)]) {
    for (path, _) in staged {
        let _ = fs::remove_file(path);
        let _ = fs::remove_file(path.with_extension("temp_sig"));
    }
}

/// On failure the file's own temp files are removed and the error
/// returned; temp files staged by earlier calls are the caller's
/// to clean up.
async fn stage_release_file(
    handle: Option<&AppHandle>,
    uuid: &str,
    temp_path: &str,
    staged_index: usize,
    file: &ReleaseContentFile,
    file_index: usize,
    file_count: u64,
) -> Result<(PathBuf, String), String> {
    let mut temp_file = PathBuf::from(temp_path);
    temp_file.push(format!("{}-{}.temp", uuid, staged_index));
    let mut sig_file = PathBuf::from(temp_path);
    sig_file.push(format!("{}-{}.temp_sig", uuid, staged_index));
    let _ = fs::remove_file(&temp_file);
    let _ = fs::remove_file(&sig_file);

    let download_and_verify = async {
        download(handle, &file.url, &temp_file, file_count, file_index as u64).await?;

        if let Some(sig_url) = &file.sig_url {
            emit_progress(handle, "verifying", (file_index + 1) as u64, file_count);

            // Download sig file (don't pass app so it doesn't emit an update)
            download(None, sig_url, &sig_file, 0, 0).await?;

            let pk_box = PublicKeyBox::from_string(YARG_PUB_KEY).unwrap();
            let pk = pk_box.into_public_key().unwrap();

            let sig_box = SignatureBox::from_file(&sig_file).map_err(|e| {
                format!("Invalid signature file! Try reinstalling. If it keeps failing, let us know ASAP!\n{:?}", e)
            })?;

            let zip_file = File::open(&temp_file).map_err(|e| {
                format!("Failed to open zip while verifying.\n{:?}", e)
            })?;
            minisign::verify(&pk, &sig_box, zip_file, true, false, false).map_err(|_| {
                "Failed to verify downloaded zip file! Try reinstalling. If it keeps failing, let us know ASAP!".to_string()
            })?;
        }

        Ok::<(), String>(())
    };

    if let Err(e) = download_and_verify.await {
        let _ = fs::remove_file(&temp_file);
        let _ = fs::remove_file(&sig_file);
        return Err(e);
    }

    Ok((temp_file, file.file_type.clone()))
}

/// Fails before the old install is touched when the tag can never be
/// written, so a tag-write problem cannot strand a new install in place
/// while reporting failure.
fn ensure_tag_file_writable(tag_file: &std::path::Path) -> Result<(), String> {
    let tag_error = |e: std::io::Error| format!("Failed to write tag file.\n{:?}", e);

    if tag_file.exists() {
        if tag_file.is_dir() {
            return Err(tag_error(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "tag file path is a directory",
            )));
        }
        // Opening for write without truncating leaves the old tag untouched.
        fs::OpenOptions::new()
            .write(true)
            .open(tag_file)
            .map_err(tag_error)?;
    } else if let Some(parent) = tag_file.parent() {
        NamedTempFile::new_in(parent).map_err(tag_error)?;
    }

    Ok(())
}

async fn download_and_install_inner(
    handle: Option<&AppHandle>,
    profile_path: &str,
    uuid: &str,
    tag: &str,
    temp_path: &str,
    content: Vec<ReleaseContent>,
) -> Result<(), String> {
    // Download and verify every file into temp first. The existing install
    // is only touched once everything is ready to be extracted, so a
    // failed download or verification leaves the previous install intact.
    let current_os = std::env::consts::OS.to_string();
    let mut staged: Vec<(PathBuf, String)> = Vec::new();

    for c in content {
        if !c.platforms.contains(&current_os) {
            continue;
        }

        let file_count = c.files.len() as u64;
        for (index, file) in c.files.iter().enumerate() {
            match stage_release_file(handle, uuid, temp_path, staged.len(), file, index, file_count).await {
                Ok(staged_file) => staged.push(staged_file),
                Err(e) => {
                    remove_staged_temp_files(&staged);
                    return Err(e);
                }
            }
        }
    }

    if staged.is_empty() {
        return Err(format!(
            "No downloadable content found for this platform (`{}`).",
            current_os
        ));
    }

    let mut staging_path = PathBuf::from(profile_path);
    staging_path.push("installation.staging");
    if let Err(e) = clear_folder(&staging_path) {
        remove_staged_temp_files(&staged);
        return Err(e);
    }

    for (index, (temp_file, file_type)) in staged.iter().enumerate() {
        emit_progress(handle, "installing", (index + 1) as u64, staged.len() as u64);

        let result = if file_type == "zip" {
            extract(temp_file, &staging_path)
        } else if file_type == "7z" {
            extract_7z(temp_file, &staging_path)
        } else if file_type == "encrypted" {
            extract_encrypted(temp_file, &staging_path)
        } else {
            Err("Unhandled release file type.".to_string())
        };

        if let Err(e) = result {
            let _ = fs::remove_dir_all(&staging_path);
            remove_staged_temp_files(&staged);
            return Err(e);
        }
    }

    let mut tag_file = PathBuf::from(profile_path);
    tag_file.push("tag.txt");
    if let Err(e) = ensure_tag_file_writable(&tag_file) {
        let _ = fs::remove_dir_all(&staging_path);
        remove_staged_temp_files(&staged);
        return Err(e);
    }

    // Everything extracted cleanly, so swap the staging folder into place
    // and only then mark this version as installed.
    let mut install_path = PathBuf::from(profile_path);
    install_path.push("installation");
    if install_path.exists() {
        if let Err(e) = fs::remove_dir_all(&install_path) {
            let _ = fs::remove_dir_all(&staging_path);
            remove_staged_temp_files(&staged);
            return Err(format!("Failed to remove old installation.\n{:?}", e));
        }
    }
    if let Err(e) = fs::rename(&staging_path, &install_path) {
        let _ = fs::remove_dir_all(&staging_path);
        remove_staged_temp_files(&staged);
        return Err(format!("Failed to move new installation into place.\n{:?}", e));
    }

    remove_staged_temp_files(&staged);

    fs::write(&tag_file, tag).map_err(|e| format!("Failed to write tag file.\n{:?}", e))?;

    Ok(())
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

#[tauri::command]
fn launch_profile(
    profile_path: String,
    exec_path: String,
    use_obs_vkcapture: bool,
    arguments: Vec<String>,
) -> Result<(), String> {
    let mut path = PathBuf::from(&profile_path);
    path.push("installation");
    path.push(exec_path);

    if cfg!(target_os = "macos") {
        // Find the path to the .app bundle
        let app_path = path
            .ancestors()
            .find(|p| p.extension().is_some_and(|ext| ext == "app"))
            .unwrap_or(path.as_path());

        Command::new("open")
            .arg(app_path)
            .arg("--args")
            .args(&arguments)
            .spawn()
            .map_err(|e| format!(
                "Failed to launch profile! Is the executable installed?\n{:?}", e
            ))?;
    } else if !use_obs_vkcapture {
        let mut child = Command::new(path)
            .args(arguments)
            .env_remove("LD_LIBRARY_PATH")
            .spawn()
            .map_err(|e| {
                format!(
                    "Failed to launch profile! Is the executable installed?\n{:?}",
                    e
                )
            })?;
        std::thread::spawn(move || { let _ = child.wait(); });
    } else {
        let path_str = path_to_string(path)?;

        let mut child = Command::new("obs-gamecapture")
            .args([path_str].iter().chain(&arguments))
            .env_remove("LD_LIBRARY_PATH")
            .spawn()
            .map_err(|e| format!("Failed to launch profile! Is the executable installed? Is obs-vkcapture installed and pathed?\n{:?}", e))?;
        std::thread::spawn(move || { let _ = child.wait(); });
    }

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

fn main() {
    let args = CommandLineArgs::parse();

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
        // A directory where the tag file belongs cannot be written as a file.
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
}
