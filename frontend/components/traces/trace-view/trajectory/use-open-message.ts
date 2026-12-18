import { useCallback } from "react";

import { anchorHash } from "@/components/traces/span-view/span-turn/message-anchor";
import { SPAN_TAB_PARAM } from "@/components/traces/span-view/use-span-view-tab";
import { useTraceViewBaseStore, useUrlState } from "@/components/traces/trace-view/store/base";
import { messageLinkUrl } from "@/components/traces/trace-view/trace-panel-url";

/**
 * Opens an input message in the span that received it: selects the span, then, where the page keeps the panel in the
 * URL, writes the message link (`#input-N` on the Messages tab) and remounts the span view so it scrolls there and
 * flashes the message. Elsewhere it only selects the span.
 */
export const useOpenMessage = (selectSpanId: (spanId: string) => boolean) => {
  const urlState = useUrlState();
  const bumpMessageLink = useTraceViewBaseStore((state) => state.bumpMessageLink);

  return useCallback(
    (spanId: string, position?: number) => {
      // Selecting rewrites the URL without a hash, so the link goes on after it.
      if (!selectSpanId(spanId) || !urlState || position === undefined) return;
      const url = messageLinkUrl(window.location.href, spanId, anchorHash({ section: "input", index: position }));
      url.searchParams.set(SPAN_TAB_PARAM, "content");
      window.history.replaceState(null, "", url);
      bumpMessageLink();
    },
    [selectSpanId, urlState, bumpMessageLink]
  );
};
