import { create } from "zustand";
import { ActiveProfile, GraphicsApi, Profile, Version, VersionList } from "./types";
import { v4 as createUUID } from "uuid";
import { settingsManager } from "@app/settings";
import { showErrorDialog } from "@app/dialogs";
import { fetchOk } from "@app/utils/fetch";
import { getErrorMessage } from "@app/utils/errors";

export interface ProfileStore {
    activeProfiles: ActiveProfile[],

    getProfileByUUID: (uuid: string) => ActiveProfile | undefined,
    anyOfProfileUUID: (uuid: string) => boolean,

    activateProfilesFromSettings: (offline: boolean) => Promise<void>,
    activateProfile: (profileUrl: string) => Promise<string | undefined>,
    removeProfile: (uuid: string) => Promise<void>,
    updateProfile: (activeProfile: ActiveProfile) => Promise<void>,
}

export const useProfileStore = create<ProfileStore>()((set, get) => ({
    activeProfiles: [],

    getProfileByUUID: (uuid) => {
        return get().activeProfiles.find(i => i.uuid === uuid);
    },
    anyOfProfileUUID: (uuid) => {
        return get().activeProfiles.some(i => i.profile.uuid === uuid);
    },

    activateProfilesFromSettings: async (offline: boolean) => {
        const activeProfiles = settingsManager.getCache("activeProfiles");
        const failures: string[] = [];

        if (!offline) {
            // Attempt to update the profiles together with their versions
            await Promise.all(activeProfiles.map(async (profile) => {
                try {
                    const newProfile = await fetchProfile(profile.originalUrl);
                    const newVersion = await fetchVersion(newProfile, profile.selectedVersion);

                    profile.profile = newProfile;
                    profile.version = newVersion;
                } catch (e) {
                    failures.push(`${profile.displayName ?? profile.profile.metadata.name}: ${getErrorMessage(e)}`);
                }
            }));
        }

        // Older profiles missing newer settings fields
        for (const profile of activeProfiles) {
            if (profile.graphicsApi === undefined) {
                profile.graphicsApi = GraphicsApi.Default;
            }
            if (profile.launchArguments === undefined) {
                profile.launchArguments = "";
            }
            if (profile.useObsVkcapture === undefined) {
                profile.useObsVkcapture = false;
            }
        }

        set({
            activeProfiles
        });

        await settingsManager.set("activeProfiles", activeProfiles);

        if (failures.length > 0) {
            showErrorDialog("One or more active application/setlist profiles could not be fetched! Do they still exist? " + failures.join(" "));
        }
    },
    activateProfile: async (profileUrl: string) => {
        const profile = await tryFetchProfile(profileUrl);
        if (profile === undefined) {
            return;
        }

        const version = await tryFetchVersion(profile);
        if (version === undefined) {
            return;
        }

        const newUUID = createUUID();
        const activeProfile: ActiveProfile = {
            uuid: newUUID,
            originalUrl: profileUrl,

            displayName: undefined,
            selectedVersion: undefined,
            launchArguments: "",
            useObsVkcapture: false,
            graphicsApi: GraphicsApi.Default,

            lastPlayed: undefined,

            profile: profile,
            version: version,
        };

        // Add to the profile state
        const profiles = get().activeProfiles;
        profiles.push(activeProfile);
        set({
            activeProfiles: profiles
        });

        await settingsManager.set("activeProfiles", profiles);

        return newUUID;
    },
    removeProfile: async (uuid: string) => {
        let profiles = get().activeProfiles;
        profiles = profiles.filter(i => i.uuid !== uuid);
        set({
            activeProfiles: profiles
        });

        await settingsManager.set("activeProfiles", profiles);
    },
    updateProfile: async (activeProfile: ActiveProfile) => {
        const profiles = get().activeProfiles;

        const index = profiles.findIndex(i => i.uuid === activeProfile.uuid);
        profiles[index] = activeProfile;

        set({
            activeProfiles: profiles
        });

        await settingsManager.set("activeProfiles", profiles);
    }
}));

export async function tryFetchProfile(profileUrl: string): Promise<Profile | undefined> {
    try {
        return await fetchProfile(profileUrl);
    } catch (e) {
        showErrorDialog(getErrorMessage(e));
        return;
    }
}

async function fetchProfile(profileUrl: string): Promise<Profile> {
    const response = await fetchOk(profileUrl, "profile");

    // TODO: Schema
    return await response.json();
}

export async function tryFetchVersion(profile: Profile, overrideVersion?: string): Promise<Version | undefined> {
    try {
        return await fetchVersion(profile, overrideVersion);
    } catch (e) {
        showErrorDialog(getErrorMessage(e));
        return;
    }
}

async function fetchVersion(profile: Profile, overrideVersion?: string): Promise<Version> {
    if (profile.version.type === "embedded") {
        return profile.version.version;
    }

    let versionUrl: string;
    if (profile.version.type === "list") {
        const response = await fetchOk(profile.version.listUrl, "version list");

        // TODO: Schema
        const list: VersionList = await response.json();

        if (list.length === 0) {
            throw new Error("Profile has an empty version list!");
        }

        // Pick either the latest version, or attempt to pick from the overridden version
        versionUrl = (list.find(i => i.uuid === overrideVersion) ?? list[0]).url;
    } else if (profile.version.type === "url") {
        versionUrl = profile.version.releaseUrl;
    } else {
        throw new Error("Unhandled version type!");
    }

    const response = await fetchOk(versionUrl, "version");

    // TODO: Schema
    return await response.json();
}
