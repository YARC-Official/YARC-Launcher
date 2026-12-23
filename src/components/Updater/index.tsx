import {check} from "@tauri-apps/plugin-updater";
import {relaunch} from "@tauri-apps/plugin-process";
import {confirm} from "@tauri-apps/plugin-dialog";

const UPDATE_CHECK_TIMEOUT_MS = 15 * 1000;

const updateCheckTimeout = () => new Promise<never>((_, reject) => {
    setTimeout(() => reject(new Error("The update check took too long.")), UPDATE_CHECK_TIMEOUT_MS);
});

async function CheckForUpdates() {
    const update = await Promise.race([check(), updateCheckTimeout()]);

    if (update) {
        const confirmed = await confirm("Would you like to update now?", "Launcher Update Available");
        if (confirmed) {
            await update.downloadAndInstall();
            await relaunch();
        }
    }
}

export default CheckForUpdates;