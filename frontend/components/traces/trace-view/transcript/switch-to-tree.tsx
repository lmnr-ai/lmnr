import { ListTree } from "lucide-react";
import { shallow } from "zustand/shallow";

import { useTraceViewBaseStore } from "@/components/traces/trace-view/store/base";
import { useTranscriptTrajectory } from "@/components/traces/trace-view/transcript/use-transcript-trajectory";
import { useTraceViewTab } from "@/components/traces/trace-view/use-trace-view-tab";
import { Button } from "@/components/ui/button";
import { track } from "@/lib/posthog";

/** Offered only when the trace made LLM calls but the trajectory holds none of their outputs. */
export default function SwitchToTree({ isShared = false }: { isShared?: boolean }) {
  const [, setTab] = useTraceViewTab();
  const { trace, spans, isSpansLoading } = useTraceViewBaseStore(
    (state) => ({ trace: state.trace, spans: state.spans, isSpansLoading: state.isSpansLoading }),
    shallow
  );
  const { isEmpty } = useTranscriptTrajectory(trace?.id, spans, isSpansLoading, isShared);
  if (!isEmpty) return null;

  return (
    <Button
      variant="ghost"
      className="flex h-6 shrink-0 items-center bg-emphasis-1 px-1.5 hover:overlay-hover active:overlay-selected"
      onClick={() => {
        track("traces", "view_switched", { from: "transcript", to: "tree" });
        setTab("tree");
      }}
    >
      <ListTree data-icon="inline-start" size={14} className="flex-shrink-0" />
      <span className="ml-1">Show spans</span>
    </Button>
  );
}
