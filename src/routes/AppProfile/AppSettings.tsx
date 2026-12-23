import Button, { ButtonColor } from "@app/components/Button";
import styles from "./AppSettings.module.css";
import { useEffect, useRef, useState } from "react";
import { ActiveProfile, GraphicsApi, VersionInfoList, VersionList } from "@app/profiles/types";
import { localizeMetadata } from "@app/profiles/utils";
import { tryFetchVersion, useProfileStore } from "@app/profiles/store";
import InputBox from "@app/components/InputBox";
import * as Tabs from "@radix-ui/react-tabs";
import * as ToggleGroup from "@radix-ui/react-toggle-group";
import { useOfflineStatus } from "@app/hooks/useOfflineStatus";
import { useQuery } from "@tanstack/react-query";
import { createAndShowDialog, showErrorDialog } from "@app/dialogs";
import { distanceFromToday } from "@app/utils/timeFormat";
import { OldVersionDialog } from "@app/dialogs/Dialogs/OldVersionDialog";
import { OS, getOS } from "@app/utils/os";
import { fetchOk } from "@app/utils/fetch";

interface VersionListProps {
    activeProfile: ActiveProfile,

    selectedVersion?: string,
    setSelectedVersion: React.Dispatch<React.SetStateAction<string | undefined>>
}

const VersionListComp: React.FC<VersionListProps> = ({ activeProfile, selectedVersion, setSelectedVersion }: VersionListProps) => {
    const offlineStatus = useOfflineStatus();

    const versionListQuery = useQuery({
        enabled: activeProfile.profile.version.type === "list" && !offlineStatus.isOffline,
        queryKey: ["VersionList", activeProfile.profile.uuid],
        queryFn: async (): Promise<VersionList> =>
            await fetchOk((activeProfile.profile.version as VersionInfoList).listUrl, "version list")
                .then(res => res.json())
    });

    const selectVersion = async (uuid: string, index: number) => {
        if (index !== 0) {
            const versionDialogOutput = await createAndShowDialog(OldVersionDialog);

            if (versionDialogOutput === "okay") {
                setSelectedVersion(uuid);
            }
        } else {
            setSelectedVersion(uuid);
        }
    };

    useEffect(() => {
        if (versionListQuery.error !== null) {
            showErrorDialog(versionListQuery.error.message);
        }
    }, [versionListQuery.error]);

    if (activeProfile.profile.version.type !== "list") {
        return <span className={styles.centered}>
            No version options for this profile...
        </span>;
    }

    if (offlineStatus.isOffline) {
        return <span className={styles.centered}>
            Offline
        </span>;
    }

    if (versionListQuery.isLoading) {
        return <span className={styles.centered}>
            Loading...
        </span>;
    }

    const versionList = versionListQuery.data;
    if (versionListQuery.isError || versionList === undefined) {
        return <span className={styles.centered}>
            Error
        </span>;
    }

    return <>
        <div
            data-state={selectedVersion === undefined ? "active" : "inactive"}
            onClick={() => setSelectedVersion(undefined)}>

            <header>Latest Release ({versionList.length > 0 ? versionList[0].tag : ""})</header>
            <div>Recommended</div>
        </div>
        {
            versionList.map((i, index) =>
                <div
                    data-state={selectedVersion === i.uuid ? "active" : "inactive"}
                    key={i.uuid}
                    onClick={async () => await selectVersion(i.uuid, index)}>

                    <header>{i.tag}</header>
                    <div>{distanceFromToday(i.release)}</div>
                </div>
            )
        }
    </>;
};

interface Props {
    activeProfile: ActiveProfile,
    setSettingsOpen: React.Dispatch<React.SetStateAction<boolean>>
}

const AppSettings: React.FC<Props> = ({ activeProfile, setSettingsOpen }: Props) => {
    let initalDisplayName = activeProfile.displayName;
    if (initalDisplayName === undefined) {
        initalDisplayName = localizeMetadata(activeProfile.profile, "en-US").name;
    }

    const [os, setOs] = useState<OS | undefined>();
    useEffect(() => {
        (async () => {
            setOs(await getOS());
        })();
    });

    const [displayName, setDisplayName] = useState<string>(initalDisplayName);
    const [launchArguments, setLaunchArguments] = useState<string>(activeProfile.launchArguments);
    const [obsVkcapture, setObsVkcapture] = useState<boolean>(activeProfile.useObsVkcapture);
    const [graphicsApi, setGraphicsApi] = useState<GraphicsApi>(activeProfile.graphicsApi);
    const [selectedVerison, setSelectedVersion] = useState<string | undefined>(activeProfile.selectedVersion);

    const [saving, setSaving] = useState<boolean>(false);
    const isOpenRef = useRef(false);
    useEffect(() => {
        isOpenRef.current = true;
        return () => {
            isOpenRef.current = false;
        };
    }, []);

    const save = async () => {
        // Update profile version
        if (selectedVerison !== activeProfile.selectedVersion) {
            setSaving(true);
            const newVersion = await tryFetchVersion(activeProfile.profile, selectedVerison);

            const wasDiscarded = !isOpenRef.current;
            if (wasDiscarded) {
                return;
            }

            setSaving(false);
            if (newVersion === undefined) {
                return;
            }

            activeProfile.selectedVersion = selectedVerison;
            activeProfile.version = newVersion;
        }

        // Update display name
        if (displayName.trim() === "") {
            activeProfile.displayName = undefined;
        } else if (displayName !== initalDisplayName) {
            activeProfile.displayName = displayName;
        }

        // Update other fields
        activeProfile.launchArguments = launchArguments;
        activeProfile.useObsVkcapture = obsVkcapture;

        // Update graphics api
        activeProfile.graphicsApi = graphicsApi;

        useProfileStore.getState().updateProfile(activeProfile);

        setSettingsOpen(false);
    };

    return <div className={styles.popup}>
        <div className={styles.body}>
            <Tabs.Root className={styles.tabRoot} defaultValue="settings">
                <Tabs.List className={styles.tabList}>
                    <Tabs.Trigger className={styles.tab} value="settings">
                        Settings
                    </Tabs.Trigger>
                    <Tabs.Trigger className={styles.tab} value="version">
                        Version
                    </Tabs.Trigger>
                </Tabs.List>
                <Tabs.Content className={styles.content} value="settings">
                    <div className={styles.setting}>
                        <p>Display Name</p>
                        <InputBox state={displayName} setState={setDisplayName} placeholder="Display name..." />
                    </div>
                    <div className={styles.setting}>
                        <p>Additional Launch Arguments</p>
                        <InputBox state={launchArguments} setState={setLaunchArguments} placeholder="Launch arguments..." />
                    </div>
                    {os === "linux" &&
                        <div className={[styles.setting, styles.wide].join(" ")}>
                            <p>Use obs-vkcapture wrapper (you need to have it installed)</p>
                            {obsVkcapture &&
                                <Button color={ButtonColor.GREEN} rounded border
                                    onClick={() => setObsVkcapture(false)}>

                                    Enabled
                                </Button>
                            }
                            {!obsVkcapture &&
                                <Button color={ButtonColor.LIGHT} rounded
                                    onClick={() => setObsVkcapture(true)}>

                                    Disabled
                                </Button>
                            }
                        </div>
                    }
                    <div className={styles.setting}>
                        <p>Graphics API</p>
                        <ToggleGroup.Root
                            className={styles.container}
                            type="single"
                            value={graphicsApi}
                            onValueChange={(value) => {
                                if (value) setGraphicsApi(value as GraphicsApi);
                            }}>
                            <ToggleGroup.Item className={styles.item} value={GraphicsApi.Default}>
                                Default
                            </ToggleGroup.Item>
                            <ToggleGroup.Item className={styles.item} value={GraphicsApi.VULKAN}>
                            Vulkan
                            </ToggleGroup.Item>
                            {  os === "windows" &&
                                <>
                                    <ToggleGroup.Item className={styles.item} value={GraphicsApi.D3D11}>
                                    DirectX 11
                                    </ToggleGroup.Item>
                                    <ToggleGroup.Item className={styles.item} value={GraphicsApi.D3D12}>
                                    DirectX 12
                                    </ToggleGroup.Item>
                                </>
                            }
                            {  os === "macos" &&
                                <>
                                    <ToggleGroup.Item className={styles.item} value={GraphicsApi.METAL}>
                                    Metal
                                    </ToggleGroup.Item>
                                </>
                            }
                            {  os !== "macos" &&
                                <>
                                    <ToggleGroup.Item className={styles.item} value={GraphicsApi.OPEN_GL}>
                                OpenGL
                                    </ToggleGroup.Item>
                                </>
                            }
                        </ToggleGroup.Root>
                    </div>
                </Tabs.Content>
                <Tabs.Content className={styles.versionList} value="version">
                    <VersionListComp
                        activeProfile={activeProfile}
                        selectedVersion={selectedVerison}
                        setSelectedVersion={setSelectedVersion} />
                </Tabs.Content>
            </Tabs.Root>
            <div className={styles.navigation}>
                <Button color={ButtonColor.LIGHT} rounded
                    onClick={() => setSettingsOpen(false)}>
                    Discard Changes
                </Button>
                <Button color={ButtonColor.GREEN} rounded border disabled={saving}
                    onClick={save}>
                    Save
                </Button>
            </div>
        </div>
    </div>;
};

export default AppSettings;
