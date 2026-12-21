import { DownloadAndInstallTask } from "@app/tasks/Processors/DownloadAndInstallTask";
import { ActiveProfile } from "./types";
import { addTask } from "@app/tasks";
import { UninstallTask } from "@app/tasks/Processors/UninstallTask";
import { getOS } from "@app/utils/os";
import { invoke } from "@tauri-apps/api/core";
import { useDirectories } from "./directories";
import { createAndShowDialog, showErrorDialog } from "@app/dialogs";
import { useOfflineStatus } from "@app/hooks/useOfflineStatus";
import { settingsManager } from "@app/settings";
import { getApiLaunchArgument } from "@app/utils/graphicsApi";
import { MsvcDialog } from "@app/dialogs/Dialogs/MsvcDialog";
import {TaskPayload} from "@app/tasks/payload";
import {listen, UnlistenFn} from "@tauri-apps/api/event";

export const downloadAndInstall = async (profile: ActiveProfile, profilePath: string, onFinish?: () => void): Promise<void> => {
    const directories = useDirectories.getState();
    if (directories.importantDirs === undefined) {
        return;
    }

    const tempFolder = directories.importantDirs.tempFolder;
    const task = new DownloadAndInstallTask(profile, profilePath, tempFolder, onFinish);
    addTask(task);
};

export const uninstall = async (profile: ActiveProfile, profilePath: string, onFinish?: () => void): Promise<void> => {
    const directories = useDirectories.getState();
    if (directories.importantDirs === undefined) {
        return;
    }

    const task = new UninstallTask(profile, profilePath, onFinish);
    addTask(task);
};

function parseLaunchArguments(input: string): string[] {
    const args: string[] = [];
    let current = "";
    let inToken = false;
    let inDouble = false;

    for (let i = 0; i < input.length; i++) {
        const c = input[i];

        if (inDouble) {
            if (c === "\\" && input[i + 1] === "\"") {
                current += "\"";
                i++;
            } else if (c === "\"") {
                inDouble = false;
            } else {
                current += c;
            }
            continue;
        }

        if (c === " " || c === "\t") {
            if (inToken) {
                args.push(current);
                current = "";
                inToken = false;
            }
        } else if (c === "\"") {
            inDouble = true;
            inToken = true;
        } else {
            current += c;
            inToken = true;
        }
    }

    if (inToken) {
        args.push(current);
    }

    return args;
}

export const launch = async (activeProfile: ActiveProfile, profilePath: string): Promise<boolean> => {
    if (activeProfile.profile.type !== "application") {
        showErrorDialog(`Cannot launch profile of type "${activeProfile.profile.type}"!`);
        return false;
    }

    const os = await getOS();
    const launchOptions = activeProfile.version.launchOptions?.[os];
    if (launchOptions === undefined || !launchOptions.executablePath) {
        showErrorDialog(`Launch options not configured on profile for "${os}"!`);
        return false;
    }

    const customArguments = parseLaunchArguments(activeProfile.launchArguments ?? "");
    const versionArguments = Array.isArray(launchOptions.arguments) ? launchOptions.arguments : [];

    const otherArguments: string[] = [];

    const cachedConnected = !useOfflineStatus.getState().isOffline;
    const connected = await Promise.race([
        invoke<boolean>("is_connected_to_internet"),
        new Promise<boolean>((resolve) => setTimeout(() => resolve(cachedConnected), 2000))
    ]).catch(() => cachedConnected);
    const isOffline = !connected;
    useOfflineStatus.getState().setOffline(isOffline);

    if (launchOptions.offlineArgument !== undefined && isOffline) {
        otherArguments.push(launchOptions.offlineArgument);
    }

    if (launchOptions.downloadLocationArgument !== undefined) {
        otherArguments.push(launchOptions.downloadLocationArgument);
        otherArguments.push(settingsManager.getCache("downloadLocation"));
    }

    const apiArgument = getApiLaunchArgument(activeProfile.graphicsApi);
    const graphicsArguments = apiArgument === undefined ? [] : [apiArgument];

    try {
        await invoke("launch_profile", {
            profilePath: profilePath,
            execPath: launchOptions.executablePath,
            useObsVkcapture: os === "linux" && activeProfile.useObsVkcapture,
            arguments: [...versionArguments, ...graphicsArguments, ...otherArguments, ...customArguments]
        });
        return true;
    } catch (e) {
        showErrorDialog(e instanceof Error ? e.message : String(e));
        return false;
    }
};

export const openInstallFolder = async (activeProfile: ActiveProfile, profilePath: string): Promise<void> => {
    if (activeProfile.profile.type !== "application") {
        showErrorDialog(`Cannot open install folder of type "${activeProfile.profile.type}"!`);
        return;
    }

    try {
        await invoke("open_folder_profile", {
            profilePath: profilePath
        });
    } catch (e) {
        showErrorDialog(e as string);
    }
};

export const promptDownloadMsvc = async (
    onProgress?: (payload: TaskPayload) => void): Promise<boolean> => {
    const result = await createAndShowDialog(MsvcDialog);

    if (result === "continue") {
        let unlistenFn: UnlistenFn | undefined;
        try {
            if (onProgress) {
                unlistenFn = await listen("progress_info", (event) => {
                    onProgress(event.payload as TaskPayload);
                });
            }

            await invoke("download_and_install_msvc");
            return true;
        } catch (e) {
            showErrorDialog(e as string);
            return false;
        } finally {
            if (unlistenFn) {
                unlistenFn();
            }
        }
    }

    return false;
};
