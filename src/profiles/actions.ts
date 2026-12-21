import { DownloadAndInstallTask } from "@app/tasks/Processors/DownloadAndInstallTask";
import { ActiveProfile, LaunchOptions } from "./types";
import { addTask } from "@app/tasks";
import { UninstallTask } from "@app/tasks/Processors/UninstallTask";
import { getOS } from "@app/utils/os";
import { invoke } from "@tauri-apps/api/core";
import { useDirectories } from "./directories";
import { useProfileStore } from "./store";
import { createAndShowDialog, showErrorDialog } from "@app/dialogs";
import { isCurrentlyOffline } from "@app/hooks/useOfflineStatus";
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

const LAUNCH_ARGUMENT_TOKEN = /(?<backslashes>\\*)"|(?<separator>[ \t]+)|[^ \t"\\]+|\\+/g;

/** Splits like a Windows command line: `\"` is a literal quote, and `\\` before a quote is one backslash. */
function parseLaunchArguments(input: string): string[] {
    const launchArguments: string[] = [];
    // Undefined between arguments, since an argument can be an empty string ("")
    let current: string | undefined;
    let insideQuotes = false;

    for (const { 0: text, groups } of input.matchAll(LAUNCH_ARGUMENT_TOKEN)) {
        const backslashes = groups?.backslashes;
        const separator = groups?.separator;

        if (backslashes !== undefined) {
            const isLiteralQuote = backslashes.length % 2 === 1;
            const literalBackslashes = "\\".repeat(Math.floor(backslashes.length / 2));

            current = (current ?? "") + literalBackslashes + (isLiteralQuote ? "\"" : "");
            if (!isLiteralQuote) {
                insideQuotes = !insideQuotes;
            }
            continue;
        }

        const endsArgument = separator !== undefined && !insideQuotes;
        if (!endsArgument) {
            current = (current ?? "") + text;
            continue;
        }

        if (current !== undefined) {
            launchArguments.push(current);
            current = undefined;
        }
    }

    if (current !== undefined) {
        launchArguments.push(current);
    }
    return launchArguments;
}

function buildLaunchArguments(launchOptions: LaunchOptions, activeProfile: ActiveProfile, isOffline: boolean): string[] {
    // The server JSON is not validated, so the list may be missing
    const launchArguments = Array.isArray(launchOptions.arguments) ? [...launchOptions.arguments] : [];

    const graphicsArgument = getApiLaunchArgument(activeProfile.graphicsApi);
    if (graphicsArgument !== undefined) {
        launchArguments.push(graphicsArgument);
    }

    if (launchOptions.offlineArgument !== undefined && isOffline) {
        launchArguments.push(launchOptions.offlineArgument);
    }

    if (launchOptions.downloadLocationArgument !== undefined) {
        launchArguments.push(launchOptions.downloadLocationArgument, settingsManager.getCache("downloadLocation"));
    }

    launchArguments.push(...parseLaunchArguments(activeProfile.launchArguments));
    return launchArguments;
}

/** Launches the profile and records when it was played. Returns whether the launch succeeded. */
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

    try {
        const isOffline = await isCurrentlyOffline();
        const launchArguments = buildLaunchArguments(launchOptions, activeProfile, isOffline);

        await invoke("launch_profile", {
            profilePath: profilePath,
            execPath: launchOptions.executablePath,
            useObsVkcapture: os === "linux" && activeProfile.useObsVkcapture,
            arguments: launchArguments
        });
    } catch (e) {
        showErrorDialog(e instanceof Error ? e.message : String(e));
        return false;
    }

    activeProfile.lastPlayed = new Date().toISOString();
    await useProfileStore.getState().updateProfile(activeProfile);
    return true;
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
