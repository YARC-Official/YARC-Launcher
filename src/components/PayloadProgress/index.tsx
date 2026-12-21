import { TaskPayload, calculatePayloadPercentage } from "@app/tasks/payload";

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
    const percentage = calculatePayloadPercentage(payload);
    if (percentage === undefined) {
        return <span>Downloading</span>;
    }

    return <span>
        {fullMode &&
            "Downloading "
        }
        {percentage.toFixed(0)}%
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
