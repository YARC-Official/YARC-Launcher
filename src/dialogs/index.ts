import { Component } from "react";
import { isEqual } from "lodash";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";
import { ErrorDialog } from "./Dialogs/ErrorDialog";

type DialogStore = {
    open: boolean,
    id: number,
    props?: Record<string, unknown>,
    content?: typeof Component,
}

interface RequestedDialog {
    content: typeof Component,
    props?: Record<string, unknown>,
    onClose: ((output?: string) => void)[],
}

const store = createStore<DialogStore>(
    () => ({open: false, id: 0})
);

const requestedDialogs: RequestedDialog[] = [];

const showFirstRequestedDialog = () => {
    const [first] = requestedDialogs;
    if (first === undefined) return;

    store.setState(previous => ({
        content: first.content,
        props: first.props,
        id: previous.id + 1,
        open: true,
    }));
};

export const createAndShowDialog = async (content: typeof Component, props?: Record<string, unknown>): Promise<string|undefined> => {
    return new Promise<string | undefined>(resolve => {
        const sameDialog = requestedDialogs.find(i => i.content === content && isEqual(i.props, props));
        if (sameDialog !== undefined) {
            sameDialog.onClose.push(resolve);
            return;
        }

        requestedDialogs.push({ content, props, onClose: [resolve] });
        if (requestedDialogs.length === 1) {
            showFirstRequestedDialog();
        }
    });
};

export const closeDialog = (output?: string) => {
    const closed = requestedDialogs.shift();
    if (closed === undefined) return;

    store.setState({
        open: false
    });

    closed.onClose.forEach(resolve => resolve(output));
    showFirstRequestedDialog();
};

export const useDialog = () => {
    return useStore(store);
};

// eslint-disable-next-line @typescript-eslint/no-explicit-any
export async function showErrorDialog(error: any, showRetry = false, showClose = false): Promise<string | undefined> {
    return await createAndShowDialog(ErrorDialog, { error, showRetry, showClose });
}
