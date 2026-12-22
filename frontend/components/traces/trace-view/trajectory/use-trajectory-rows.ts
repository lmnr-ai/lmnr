import { useMemo } from "react";

import { type TraceViewSpan } from "@/components/traces/trace-view/store/base";
import { buildBlocks } from "@/components/traces/trace-view/trajectory/build-blocks";
import { buildTrajectoryRows } from "@/components/traces/trace-view/trajectory/build-rows";
import { buildStepRows, type ViewRow } from "@/components/traces/trace-view/trajectory/build-steps";
import { type TrajectoryItem } from "@/lib/traces/trajectory-view";

/** The list's rows: steps grouped into cards, with subagents unfolded per `expandedGroups`. */
export const useTrajectoryRows = (
  items: TrajectoryItem[] | undefined,
  spans: TraceViewSpan[],
  visibleSpanIds: Set<string>,
  expandedGroups: Set<string>
): ViewRow[] =>
  useMemo(
    () => (items ? buildBlocks(buildStepRows(buildTrajectoryRows(items, spans, visibleSpanIds, expandedGroups))) : []),
    [items, spans, visibleSpanIds, expandedGroups]
  );
