import { MarketplaceProfile } from "@app/profiles/marketplace";
import { useProfileStore } from "@app/profiles/store";
import styles from "./MarketplacePopup.module.css";
import { AddIcon, CloseIcon, InformationIcon, SongIcon, TimeIcon, VerifiedIcon } from "@app/assets/Icons";
import { localizeMetadata, processAssetUrl } from "@app/profiles/utils";
import { useQuery } from "@tanstack/react-query";
import { fetchOk } from "@app/utils/fetch";
import { ApplicationMetadata, Profile, SetlistMetadata } from "@app/profiles/types";
import ProfileIcon from "@app/components/ProfileIcon";
import Button, { ButtonColor } from "@app/components/Button";
import ScreenshotSection from "@app/components/ScreenshotSection";
import { useState } from "react";
import Setlist from "@app/components/Setlist";
import Box from "@app/components/Box";
import { millisToDisplayLength } from "@app/utils/timeFormat";
import { getPathForProfile } from "@app/profiles/utils";
import { downloadAndInstall } from "@app/profiles/actions";
import { useDirectories } from "@app/profiles/directories";

interface Props {
    marketplaceProfile?: MarketplaceProfile,
    setSelectedProfile: React.Dispatch<React.SetStateAction<MarketplaceProfile | undefined>>,
}

const MarketplacePopup: React.FC<Props> = ({ marketplaceProfile, setSelectedProfile }: Props) => {
    const profiles = useProfileStore();
    const directories = useDirectories();
    const profileQuery = useQuery({
        enabled: marketplaceProfile !== undefined,
        queryKey: ["Profile", marketplaceProfile?.uuid],
        queryFn: async (): Promise<Profile> => await fetchOk((marketplaceProfile as MarketplaceProfile).url, "profile")
            .then(res => res.json())
    });

    const [loading, setLoading] = useState<boolean>(false);

    if (marketplaceProfile === undefined || profileQuery.isLoading) {
        return <></>;
    }

    const anyOfProfile = profiles.anyOfProfileUUID(marketplaceProfile.uuid);

    const profile = profileQuery.data;
    if (profileQuery.isError || profile === undefined) {
        return <>
            Error: {profileQuery.error?.message ?? "No internet connection."}
        </>;
    }

    const metadata = localizeMetadata(profile, "en-US");

    const addToLibrary = async () => {
        if (loading) {
            return;
        }

        setLoading(true);
        const uuid = await profiles.activateProfile(marketplaceProfile.url);
        if (uuid && directories.importantDirs) {
            const activeProfile = profiles.getProfileByUUID(uuid);
            if (activeProfile) {
                const path = await getPathForProfile(directories, activeProfile);
                await downloadAndInstall(activeProfile, path);
            }
        }
        setLoading(false);
        setSelectedProfile(undefined);
    };

    let button;
    if (loading) {
        button = <Button color={ButtonColor.DARK} border rounded>
            Loading...
        </Button>;
    } else if (!anyOfProfile) {
        button = <Button color={ButtonColor.GREEN} border rounded onClick={addToLibrary}>
            <AddIcon width={16} height={16} /> Add to Library
        </Button>;
    } else if (anyOfProfile && profile.type === "application") {
        button = <Button color={ButtonColor.BLUE} border rounded onClick={addToLibrary}>
            <AddIcon width={16} height={16} /> Add Another Instance
        </Button>;
    } else if (anyOfProfile && profile.type !== "application") {
        button = <Button color={ButtonColor.DARK} border rounded>
            Already Added
        </Button>;
    }

    return <div className={styles.popup}>
        <div className={styles.body}>
            <div className={styles.close} onClick={() => setSelectedProfile(undefined)}>
                <CloseIcon />
            </div>

            <div className={styles.bannerContainer}
                style={{"--bannerBack": `url(${processAssetUrl(metadata.bannerBackUrl)})`} as React.CSSProperties}>

                <div className={styles.bannerApp}>
                    <ProfileIcon className={styles.bannerAppIcon} iconUrl={metadata.iconUrl} />
                    <div>
                        {profile.metadata.badge &&
                            <div className={styles.profileBadge}>
                                {profile.metadata.badge} {profile.metadata.badge === "Official" && <VerifiedIcon />}
                            </div>
                        }
                        {metadata.name}
                    </div>
                </div>
                <div className={styles.bannerOptions}>
                    <div className={styles.bannerOptionsStats}>
                        {profile.type === "setlist" &&
                            <>
                                <div>
                                    <SongIcon />
                                    <span>
                                        <span className={styles.highlightedStat}>
                                            {(metadata as SetlistMetadata).songs.length}
                                        </span>
                                        &#32; songs
                                    </span>
                                </div>
                                <div>
                                    <TimeIcon />
                                    <span>
                                        <span className={styles.highlightedStat}>
                                            {millisToDisplayLength(
                                                (metadata as SetlistMetadata).songs.reduce((a, i) => a + i.length, 0),
                                                true)}
                                        </span>
                                        &#32; long
                                    </span>
                                </div>
                            </>
                        }
                    </div>
                    <div className={styles.bannerOptionsMain}>
                        {button}
                    </div>
                </div>
            </div>

            <div className={styles.content}>
                <Box>
                    <header>
                        <InformationIcon />
                        {profile.type === "application"
                            ? `About ${metadata.name} (${(metadata as ApplicationMetadata).releaseName})`
                            : `About ${metadata.name}`}
                    </header>

                    {metadata.description}
                </Box>

                {(profile.type === "venue" && profile.metadata.screenshots !== undefined) &&
                    <ScreenshotSection profile={profile} />
                }

                {profile.type === "setlist" &&
                    <Setlist profile={profile} />
                }
            </div>
        </div>
    </div>;
};

export default MarketplacePopup;
