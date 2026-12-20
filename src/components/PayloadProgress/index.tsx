import { TaskPayload } from "@app/tasks/payload";

interface Props {
    payload?: TaskPayload;
    defaultText?: string;
    fullMode?: boolean;
}

const PayloadProgress: React.FC<Props> = ({ payload, defaultText = "Loading", fullMode }: Props) => {
    if (!payload) {
        return <span>{defaultText}</span>;
    }

    switch (payload.state) {
        case "downloading":
            return <ProgressDownloading payload={payload} fullMode={fullMode} />;
        case "installing":
            return <ProgressInstalling payload={payload} fullMode={fullMode} />;
        case "verifying":
            return <ProgressVerifying />;
        default:
            return <ProgressWaiting />;
    }
};

const ProgressWaiting: React.FC = () => {
    return (<span>Queued</span>);
};

interface ProgressProps {
    payload: TaskPayload;
    fullMode?: boolean;
}

const ProgressDownloading: React.FC<ProgressProps> = ({ payload, fullMode }: ProgressProps) => {
    // total is 0 when the server doesn't report the file size up front
    const percentage = payload.total > 0
        ? `${((payload.current / payload.total) * 100).toFixed(0)}%`
        : undefined;

    return <span>
        {fullMode &&
            "Downloading "
        }
        {percentage ?? (fullMode ? undefined : "Downloading")}
    </span>;
};

const ProgressInstalling: React.FC<ProgressProps> = ({ fullMode }: ProgressProps) => {
    return <span>
        Installing
        {fullMode &&
            <>&ensp;&ndash;&ensp;This could take a while...</>
        }
    </span>;
};

const ProgressVerifying: React.FC = () => {
    return (<span>Verifying</span>);
};

export default PayloadProgress;
