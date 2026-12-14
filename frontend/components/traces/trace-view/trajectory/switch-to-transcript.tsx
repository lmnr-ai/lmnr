import { List } from "lucide-react";
import { shallow } from "zustand/shallow";

import { useTraceViewBaseStore } from "@/components/traces/trace-view/store/base";
import { useTrajectory } from "@/components/traces/trace-view/trajectory/use-trajectory";
import { useTraceViewTab } from "@/components/traces/trace-view/use-trace-view-tab";
import { Button } from "@/components/ui/button";
import { track } from "@/lib/posthog";

/** Offered only when the trajectory failed to load or looks incomplete next to the trace's LLM calls. */
export default function SwitchToTranscript() {
  const [, setTab] = useTraceViewTab();
  const { trace, spans, isSpansLoading } = useTraceViewBaseStore(
    (state) => ({ trace: state.trace, spans: state.spans, isSpansLoading: state.isSpansLoading }),
    shallow
  );
  const { incomplete } = useTrajectory(trace?.id, spans, isSpansLoading);
  if (!incomplete) return null;

  return (
    <Button
      variant="ghost"
      className="flex h-6 shrink-0 items-center bg-emphasis-1 px-1.5 hover:overlay-hover active:overlay-selected"
      onClick={() => {
        track("traces", "view_switched", { from: "trajectory", to: "transcript" });
        setTab("transcript");
      }}
    >
      <List data-icon="inline-start" size={14} className="flex-shrink-0" />
      <span className="ml-1">Show transcript</span>
    </Button>
  );
}
