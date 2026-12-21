import { invoke } from "@tauri-apps/api/core";
import { create } from "zustand";

const CONNECTIVITY_CHECK_TIMEOUT_MS = 2000;

interface OfflineStore {
    isOffline: boolean;

    setOffline: (isOffline: boolean) => void;
}

export const useOfflineStatus = create<OfflineStore>()((set) => ({
    isOffline: false,
    setOffline: (isOffline) => {
        set({
            isOffline: isOffline
        });
    }
}));

/**
 * Checks the connection right now. A check that is too slow counts as offline.
 * Leaves the store alone, since the launcher only enters or leaves offline mode on startup.
 */
export async function isCurrentlyOffline(): Promise<boolean> {
    const connectivityCheck = invoke<boolean>("is_connected_to_internet").then(connected => !connected);
    const offlineAfterTimeout = new Promise<boolean>(resolve => {
        setTimeout(() => resolve(true), CONNECTIVITY_CHECK_TIMEOUT_MS);
    });

    return await Promise.race([connectivityCheck, offlineAfterTimeout]);
}
