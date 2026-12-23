import { fetchOk } from "@app/utils/fetch";
import { MarketplaceIndex } from "@app/profiles/marketplace";
import { useQuery } from "@tanstack/react-query";

const useMarketIndex = (enabled?: boolean) => {
    return useQuery({
        enabled: enabled,
        queryKey: ["MarketIndex"],
        queryFn: async (): Promise<MarketplaceIndex> => await fetchOk(`${import.meta.env.VITE_RELEASES_SERVER_URL}/profiles/`, "marketplace")
            .then(res => res.json())
    });
};

export default useMarketIndex;
