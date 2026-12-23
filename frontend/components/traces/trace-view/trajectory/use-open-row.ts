import { useTraceViewBaseStore } from "@/components/traces/trace-view/store/base";

/** Whether a row is open, and its toggle. */
export const useOpenRow = (key: string) => {
  const open = useTraceViewBaseStore((state) => state.trajectoryOpenRows.has(key));
  const toggleRow = useTraceViewBaseStore((state) => state.toggleTrajectoryRow);
  return [open, () => toggleRow(key)] as const;
};
