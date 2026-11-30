import { LEVEL_COLORS } from "../rule-chart/series";

/** A threshold with the dot its chart line is drawn in. */
export default function LevelValue({ level, value }: { level: "warning" | "critical"; value: string }) {
  return (
    <span className="inline-flex items-baseline gap-1.5 font-medium text-foreground tabular-nums">
      <span className="size-2 -translate-y-px rounded-full" style={{ backgroundColor: LEVEL_COLORS[level] }} />
      {value}
    </span>
  );
}
