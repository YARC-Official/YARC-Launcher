import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import styles from "./TitleBar.module.css";
import { CloseIcon, MinimizeIcon, RefreshIcon } from "@app/assets/Icons";
import { TryCloseDialog } from "@app/dialogs/Dialogs/TryCloseDialog";
import { useCurrentTask } from "@app/tasks";
import QueueStore from "@app/tasks/queue";
import { createAndShowDialog } from "@app/dialogs";
import YARCLogo from "@app/assets/YARCLong.svg?react";
import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import TooltipWrapper from "../TooltipWrapper";
const appWindow = getCurrentWebviewWindow();

const TitleBar: React.FC = () => {
    const [launcherVersion, setLauncherVersion] = useState("");
    const currentTask = useCurrentTask();

    useEffect(() => {
        (async () => {
            setLauncherVersion(await getVersion());
        })();
    }, []);

    useEffect(() => {
        const unlisten = appWindow.onCloseRequested(async (event) => {
            // If there is no download, just close
            if (!QueueStore.firstTask()?.startedAt) {
                return;
            }

            // If there is one, show alert
            event.preventDefault();
            const output = await createAndShowDialog(TryCloseDialog);
            if (output === "close") {
                await appWindow.destroy();
            }
        });

        return () => {
            unlisten.then(stopListening => stopListening());
        };
    }, []);

    return <div data-tauri-drag-region className={styles.titleBar}>
        <div className={styles.title}>
            <YARCLogo />
            Launcher
            {launcherVersion !== "" &&
                <div className={styles.version}>
                    {launcherVersion}
                </div>
            }
        </div>

        {!currentTask?.startedAt &&
            <TooltipWrapper text="Check for App Updates (Reload Launcher)">
                <div onClick={() => window.location.reload()} className={styles.refreshButton}>
                    <RefreshIcon />
                </div>
            </TooltipWrapper>
        }

        <div className={styles.controls}>
            <div onClick={() => appWindow.minimize()} className={styles.control}>
                <MinimizeIcon />
            </div>
            <div onClick={() => appWindow.close()} className={styles.control}>
                <CloseIcon />
            </div>
        </div>
    </div>;
};

export default TitleBar;
