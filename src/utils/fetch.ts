const FETCH_TIMEOUT_MS = 15 * 1000;

export const fetchOk = async (url: string, description: string): Promise<Response> => {
    const controller = new AbortController();
    setTimeout(
        () => controller.abort(new Error(`Failed to fetch ${description}! The server took too long to respond.`)),
        FETCH_TIMEOUT_MS
    );

    const response = await fetch(url, { signal: controller.signal });
    if (!response.ok) {
        throw new Error(`Failed to fetch ${description}! Response status: ${response.status}`);
    }

    return response;
};
