import { askOpenUrl } from "@app/utils/safeUrl";
import DOMPurify from "dompurify";

const EXTERNAL_URL = /^(https?:|mailto:|tel:)/i;

const askOpenClickedLink = (event: React.MouseEvent<HTMLDivElement>) => {
    const url = (event.target as Element).closest("a")?.getAttribute("href");
    if (!url || url.startsWith("#")) {
        return;
    }

    event.preventDefault();
    event.stopPropagation();
    if (EXTERNAL_URL.test(url)) {
        askOpenUrl(url);
    }
};

type Props = {
    dirtyHTML: string,
};

const SanitizedHTML: React.FC<Props> = ({dirtyHTML}: Props) => {
    DOMPurify.addHook("afterSanitizeAttributes", function (node) {
        if ("target" in node) {
            node.setAttribute("target", "_blank");
            node.setAttribute("rel", "noreferrer noopener nofollow");
        }
    });

    const sanitized = DOMPurify.sanitize(dirtyHTML);

    return <div onClick={askOpenClickedLink} dangerouslySetInnerHTML={{__html: sanitized}}/>;
};

export default SanitizedHTML;