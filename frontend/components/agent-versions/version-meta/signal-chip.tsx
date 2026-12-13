import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";

import { type VersionSignalRate } from "../use-version-signal-rates";
import MetaChip from "./meta-chip";

/** The signal's name and event rate; hover shows the counts behind it. */
export default function SignalChip({ rate }: { rate: VersionSignalRate }) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <MetaChip className="border-primary/30 bg-primary/10 text-primary">
          {rate.name}
          <span className="font-medium tabular-nums">{((rate.events / rate.traces) * 100).toFixed(1)}%</span>
        </MetaChip>
      </TooltipTrigger>
      <TooltipContent side="bottom" align="start" className="text-xs">
        {rate.events} events / {rate.traces} traces
      </TooltipContent>
    </Tooltip>
  );
}
