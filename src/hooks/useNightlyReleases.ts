import { fetchOk } from "@app/utils/fetch";
import { useQuery, useQueries } from "@tanstack/react-query";
import { NightlyRelease, NightlyReleaseIndexEntry } from "@app/profiles/types";

export interface NightlyReleases {
    indexEntries: NightlyReleaseIndexEntry[]
}

export const useNightlyReleases = () => {
    const releaseIndex = useQuery({
        queryKey: ["NightlyReleaseIndex"],
        queryFn: async (): Promise<NightlyReleases> => {
            const data = await fetchOk(
                `${import.meta.env.VITE_RELEASES_SERVER_URL}/NightlyYARG/releases.json`, "nightly releases")
                .then(res => res.json());

            return { indexEntries: data };
        }
    });

    const changelogs = useQueries({
        queries: (releaseIndex.data?.indexEntries ?? []).map(entry => ({
            queryKey: ["NightlyRelease", entry.tagName],
            queryFn: async (): Promise<NightlyRelease> => {
                const res = await fetchOk(
                    `${import.meta.env.VITE_RELEASES_SERVER_URL}/changelogs/NightlyYARG/${entry.tagName}`,
                    "nightly changelog"
                );
                const data = await res.json();

                return {
                    ...data,
                    tagName: entry.tagName,
                    publishedAt: new Date(entry.publishedAt)
                };
            }
        }))
    });

    const releases = changelogs.flatMap(changelog => changelog.data ?? []);
    return {
        releases,
        isLoading: releaseIndex.isLoading || changelogs.some(changelog => changelog.isLoading),
        isError: releaseIndex.data === undefined || (changelogs.length > 0 && releases.length === 0),
    };
};
