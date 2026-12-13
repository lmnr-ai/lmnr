import { List } from "lucide-react";

import { useTraceViewTab } from "@/components/traces/trace-view/use-trace-view-tab";
import { Button } from "@/components/ui/button";
import { track } from "@/lib/posthog";

/** The trajectory shows LLM messages only; tool spans, timings and costs live in the transcript. */
export default function SwitchToTranscript({ message }: { message: string }) {
  const [, setTab] = useTraceViewTab();
  return (
    <div className="flex items-center gap-2 border-b px-3 py-1.5 text-xs text-muted-foreground">
      <span className="min-w-0 flex-1 truncate">{message}</span>
      <Button
        variant="ghost"
        className="h-6 shrink-0 px-1.5 text-xs"
        onClick={() => {
          track("traces", "view_switched", { from: "trajectory", to: "transcript" });
          setTab("transcript");
        }}
      >
        <List data-icon="inline-start" size={12} className="mr-1" />
        Switch to transcript
      </Button>
    </div>
  );
}
