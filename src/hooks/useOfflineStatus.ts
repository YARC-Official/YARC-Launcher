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

/** Re-checks the connection, keeping the last known status if the check fails or is too slow. */
export async function refreshOfflineStatus(): Promise<boolean> {
    const { isOffline: lastKnownOffline, setOffline } = useOfflineStatus.getState();

    const connectivityCheck = invoke<boolean>("is_connected_to_internet").then(connected => !connected);
    const lastKnownAfterTimeout = new Promise<boolean>(resolve => {
        setTimeout(() => resolve(lastKnownOffline), CONNECTIVITY_CHECK_TIMEOUT_MS);
    });

    const isOffline = await Promise.race([connectivityCheck, lastKnownAfterTimeout]).catch(() => lastKnownOffline);
    setOffline(isOffline);
    return isOffline;
}
