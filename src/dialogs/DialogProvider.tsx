import * as Dialog from "@radix-ui/react-dialog";
import styles from "./DialogProvider.module.css";
import { useDialog } from ".";

function DialogComponent() {
    const dialog = useDialog();

    function prevent(e: Event) {
        e.preventDefault();
    }

    return <Dialog.Root open={dialog.open}>
        <Dialog.Portal>
            <Dialog.Overlay className={styles.overlay} />
            <Dialog.Content className={styles.content} onPointerDownOutside={prevent} onInteractOutside={prevent} onEscapeKeyDown={prevent}>
                {dialog.content ? <dialog.content key={dialog.id} {...dialog.props} /> : "No dialog assigned!"}
            </Dialog.Content>
        </Dialog.Portal>
    </Dialog.Root>;
}

export const DialogProvider: React.FC<React.PropsWithChildren> = ({ children }: React.PropsWithChildren) => {
    return <>
        {children}

        <DialogComponent />
    </>;
};