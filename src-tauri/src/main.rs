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
    // Checked at the same time, so a network that blocks one address still answers quickly.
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

#[tauri::command(async)]
async fn download_and_install_profile(
    handle: AppHandle,
    profile_path: String,
    uuid: String,
    tag: String,
    temp_path: String,
    content: Vec<ReleaseContent>,
) -> Result<(), String> {
    let mut temp_file = PathBuf::from(&temp_path);
    temp_file.push(format!("{}.temp", uuid));
    let _ = fs::remove_file(&temp_file);

    let mut sig_file = PathBuf::from(&temp_path);
    sig_file.push(format!("{}.temp_sig", uuid));
    let _ = fs::remove_file(&sig_file);

    let mut install_path = PathBuf::from(&profile_path);
    install_path.push("installation");
    clear_folder(&install_path)?;

    // Download and install all content
    let current_os = std::env::consts::OS.to_string();
    for c in content {
        // Skip release content that is not for this OS
        if !c.platforms.contains(&current_os) {
            continue;
        }

        let file_count = c.files.len() as u64;
        for (index, file) in c.files.iter().enumerate() {
            // Download

            download(
                Some(&handle),
                &file.url,
                &temp_file,
                file_count,
                index as u64,
            )
            .await?;

            let payload_current = (index + 1) as u64;

            // Verify (if signature is provided)

            if let Some(sig_url) = &file.sig_url {
                // Emit the verification
                let _ = &handle.emit(
                    "progress_info",
                    ProgressPayload {
                        state: "verifying".to_string(),
                        current: payload_current,
                        total: file_count,
                    },
                );

                // Download sig file (don't pass app so it doesn't emit an update)
                download(None, sig_url, &sig_file, 0, 0).await?;

                // Convert public key
                let pk_box = PublicKeyBox::from_string(YARG_PUB_KEY).unwrap();
                let pk = pk_box.into_public_key().unwrap();

                // Create the signature box
                let sig_box = SignatureBox::from_file(&sig_file)
                    .map_err(|e| format!("Invalid signature file! Try reinstalling. If it keeps failing, let us know ASAP!\n{:?}", e))?;

                // Verify
                let zip_file = File::open(&temp_file)
                    .map_err(|e| format!("Failed to open zip while verifying.\n{:?}", e))?;
                minisign::verify(&pk, &sig_box, zip_file, true, false, false)
                    .map_err(|_| "Failed to verify downloaded zip file! Try reinstalling. If it keeps failing, let us know ASAP!")?;
            }

            // Extract/install

            let _ = handle.emit(
                "progress_info",
                ProgressPayload {
                    state: "installing".to_string(),
                    current: payload_current,
                    total: file_count,
                },
            );

            if file.file_type == "zip" {
                extract(&temp_file, &install_path)?;
            } else if file.file_type == "7z" {
                extract_7z(&temp_file, &install_path)?;
            } else if file.file_type == "encrypted" {
                extract_encrypted(&temp_file, &install_path)?;
            } else {
                return Err("Unhandled release file type.".to_string());
            }

            // Clean up

            let _ = fs::remove_file(&temp_file);
            let _ = fs::remove_file(&sig_file);
        }
    }

    let mut tag_file = PathBuf::from(&profile_path);
    tag_file.push("tag.txt");
    fs::write(&tag_file, tag).map_err(|e| format!("Failed to write tag file.\n{:?}", e))?;

    Ok(())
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

const EXECUTABLE_OUTSIDE_INSTALL_MESSAGE: &str =
    "Failed to launch profile! The executable path points outside the install folder.";

/// Resolves the server-supplied `exec_path`, refusing any path that leaves `install_dir`.
fn resolve_executable_path(install_dir: &Path, exec_path: &str) -> Result<PathBuf, String> {
    let mut parts: Vec<&OsStr> = Vec::new();
    for component in Path::new(exec_path).components() {
        match component {
            Component::Normal(part) => parts.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop().ok_or(EXECUTABLE_OUTSIDE_INSTALL_MESSAGE)?;
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(EXECUTABLE_OUTSIDE_INSTALL_MESSAGE.to_string());
            }
        }
    }

    if parts.is_empty() {
        return Err(EXECUTABLE_OUTSIDE_INSTALL_MESSAGE.to_string());
    }

    let mut resolved = install_dir.to_path_buf();
    resolved.extend(parts);

    // On Windows, appending a part like `C:foo` replaces the whole path instead of extending it.
    let left_install_dir = !resolved.starts_with(install_dir);
    if left_install_dir || links_outside(install_dir, &resolved) {
        return Err(EXECUTABLE_OUTSIDE_INSTALL_MESSAGE.to_string());
    }

    Ok(resolved)
}

/// Whether symlinks make `path` point outside `dir`. A path that doesn't exist links nowhere.
fn links_outside(dir: &Path, path: &Path) -> bool {
    match (fs::canonicalize(dir), fs::canonicalize(path)) {
        (Ok(real_dir), Ok(real_path)) => !real_path.starts_with(real_dir),
        _ => false,
    }
}

#[tauri::command(async)]
fn launch_profile(
    profile_path: String,
    exec_path: String,
    use_obs_vkcapture: bool,
    arguments: Vec<String>,
) -> Result<(), String> {
    let install_dir = Path::new(&profile_path).join("installation");
    let path = resolve_executable_path(&install_dir, &exec_path)?;

    if cfg!(target_os = "macos") {
        // Find the path to the .app bundle
        let app_path = path
            .ancestors()
            .find(|p| p.extension().is_some_and(|ext| ext == "app"))
            .unwrap_or(path.as_path());

        // `open` exits once the app has started, and fails if the app is missing or broken.
        let output = Command::new("open")
            .arg(app_path)
            .arg("--args")
            .args(&arguments)
            .output()
            .map_err(|e| format!(
                "Failed to launch profile! Is the executable installed?\n{:?}", e
            ))?;
        if !output.status.success() {
            return Err(format!(
                "Failed to launch profile! Is the executable installed?\n{}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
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
    use std::path::PathBuf;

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
                super::resolve_executable_path(&install, escaping).is_err(),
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
                    super::resolve_executable_path(&install, escaping).is_err(),
                    "must refuse: {escaping:?}"
                );
            }
        }
    }
}
