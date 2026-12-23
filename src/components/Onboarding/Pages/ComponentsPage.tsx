import WarningBox from "./WarningBox";
import styles from "./Pages.module.css";
import { useQuery } from "@tanstack/react-query";
import { OnboardingIndex, OnboardingOption } from "./onboardingIndex";
import ProfileIcon from "@app/components/ProfileIcon";
import { localizeObject } from "@app/utils/localized";
import { useEffect } from "react";
import { fetchOk } from "@app/utils/fetch";
import { CheckmarkIcon } from "@app/assets/Icons";

interface ComponentProps {
    option: OnboardingOption,
    selected: boolean,
    setOption: (url: string, enabled: boolean) => void
}

const ComponentOption: React.FC<ComponentProps> = ({ option, selected, setOption }: ComponentProps) => {
    const localized = localizeObject(option, "en-US");

    return <div className={styles.componentOption} onClick={() => setOption(option.url, !selected)}>
        <div className={styles.left}>
            <ProfileIcon iconUrl={localized.iconUrl} className={styles.icon} />
            <div>
                <header>{localized.name}</header>
                <div>{localized.subText}</div>
            </div>
        </div>
        {!selected &&
            <div className={styles.unselectedIndicator} />
        }
        {selected &&
            <div className={styles.selectedIndicator}>
                <CheckmarkIcon />
            </div>
        }
    </div>;
};

interface Props {
    profileUrls?: string[],
    setProfileUrls: React.Dispatch<React.SetStateAction<string[] | undefined>>,
}

export const ComponentsPage: React.FC<Props> = ({ profileUrls, setProfileUrls }: Props) => {
    const onboardingIndexQuery = useQuery({
        queryKey: ["OnboardingIndex"],
        queryFn: async (): Promise<OnboardingIndex> => await fetchOk(`${import.meta.env.VITE_RELEASES_SERVER_URL}/profiles/onboarding.json`, "components")
            .then(res => res.json())
    });

    useEffect(() => {
        const defaultUrls = onboardingIndexQuery.data?.filter(i => i.selectedByDefault).map(i => i.url);
        setProfileUrls(previousUrls => previousUrls ?? defaultUrls);
    }, [onboardingIndexQuery.data]);

    if (onboardingIndexQuery.isLoading) {
        return <>Loading...</>;
    }

    const onboardingIndex = onboardingIndexQuery.data;
    if (onboardingIndexQuery.isError || onboardingIndex === undefined) {
        return <>
            Error: {onboardingIndexQuery.error?.message ?? "No internet connection."}
        </>;
    }

    const setOption = (url: string, enabled: boolean) => {
        setProfileUrls((previousUrls = []) => {
            const otherUrls = previousUrls.filter(i => i !== url);
            return enabled ? [...otherUrls, url] : otherUrls;
        });
    };

    const isSelected = (option: OnboardingOption) => profileUrls?.includes(option.url) ?? false;

    const applications = onboardingIndex.filter(i => i.type === "application");
    const setlists = onboardingIndex.filter(i => i.type === "setlist");
    const venues = onboardingIndex.filter(i => i.type === "venue");

    return <>
        <WarningBox>
            You can download other applications and songs at any time after the initial onboarding
            process in the &quot;Marketplace&quot;.
        </WarningBox>
        <div className={styles.componentContainer}>
            <div className={styles.componentCategory}>
                <header>Applications</header>
                <div className={styles.componentOptionContainer}>
                    {
                        applications.map(i =>
                            <ComponentOption option={i} selected={isSelected(i)} setOption={setOption} key={i.uuid} />
                        )
                    }
                </div>
            </div>
            <div className={styles.componentCategory}>
                <header>Songs</header>
                <div className={styles.componentOptionContainer}>
                    {
                        setlists.map(i =>
                            <ComponentOption option={i} selected={isSelected(i)} setOption={setOption} key={i.uuid} />
                        )
                    }
                </div>
            </div>
            { venues.length > 0 &&
                <div className={styles.componentCategory}>

                    <header>Venues</header>
                    <div className={styles.componentOptionContainer}>
                        {
                            venues.map(i =>
                                <ComponentOption option={i} selected={isSelected(i)} setOption={setOption} key={i.uuid} />
                            )
                        }
                    </div>
                </div>
            }
        </div>
    </>;
};

export default ComponentsPage;
