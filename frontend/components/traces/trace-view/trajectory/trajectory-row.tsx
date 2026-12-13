import { ChevronDown, ChevronRight, SquareArrowOutUpRight } from "lucide-react";
import { memo, type ReactNode } from "react";

import { MessageWrapper } from "@/components/traces/span-view/common";
import { renderMessageContent } from "@/components/traces/span-view/messages";
import ContentRenderer from "@/components/ui/content-renderer/index";
import { spanViewTheme } from "@/components/ui/content-renderer/utils";
import { type TrajectoryRow } from "@/lib/traces/trajectory";

const PRESET_KEY = "trajectory";

interface TrajectoryRowViewProps {
  row: TrajectoryRow;
  index: number;
  toolNameMap: Map<string, string>;
  spanName?: string;
  onToggleHistory: () => void;
  onOpenSpan: (spanId: string) => void;
}

const SpanLink = ({ name, isOutput, onClick }: { name?: string; isOutput: boolean; onClick: () => void }) => (
  <button
    type="button"
    onClick={onClick}
    className="ml-auto flex min-w-0 items-center gap-1 text-xs text-muted-foreground opacity-0 transition-opacity hover:text-foreground group-hover/span-message:opacity-100"
  >
    <span className="truncate">
      {name ?? "span"} · {isOutput ? "output" : "input"}
    </span>
    <SquareArrowOutUpRight size={12} className="shrink-0" />
  </button>
);

/** Messages of a subagent sit on an indented rail; its first row carries the subagent's name. */
const GroupRail = ({ row, children }: { row: Exclude<TrajectoryRow, { kind: "history" }>; children: ReactNode }) => {
  if (!row.group) return <>{children}</>;
  return (
    <div className="ml-1 border-l-2 border-primary/30 pl-3">
      {row.groupStart && (
        <div className="pb-2 text-xs font-medium text-muted-foreground">Subagent · {row.group.name}</div>
      )}
      {children}
    </div>
  );
};

const TrajectoryRowView = ({
  row,
  index,
  toolNameMap,
  spanName,
  onToggleHistory,
  onOpenSpan,
}: TrajectoryRowViewProps) => {
  if (row.kind === "history") {
    const Icon = row.expanded ? ChevronDown : ChevronRight;
    return (
      <button
        type="button"
        onClick={onToggleHistory}
        className="flex w-full items-center gap-1.5 rounded-md border border-dashed px-3 py-2 text-sm text-secondary-foreground hover:bg-emphasis-1"
      >
        <Icon size={14} />
        {row.expanded ? "Hide" : "Show"} {row.count} earlier {row.count === 1 ? "message" : "messages"}
        <span className="text-muted-foreground">from history this trace replayed</span>
      </button>
    );
  }

  const link = <SpanLink name={spanName} isOutput={row.isOutput} onClick={() => onOpenSpan(row.spanId)} />;

  if (row.kind === "tools") {
    return (
      <GroupRail row={row}>
        <MessageWrapper role="tools" headerAction={link} maxHeight={120}>
          <ContentRenderer
            readOnly
            defaultMode="json"
            modes={["JSON"]}
            value={JSON.stringify(row.definitions, null, 2)}
            presetKey={`editor-${PRESET_KEY}-tools`}
            className="border-0"
            customTheme={spanViewTheme}
          />
        </MessageWrapper>
      </GroupRail>
    );
  }

  return (
    <GroupRail row={row}>
      <MessageWrapper role={row.role} headerAction={link}>
        {renderMessageContent(row.segment, row.localIndex, index, PRESET_KEY, toolNameMap)}
      </MessageWrapper>
    </GroupRail>
  );
};

export default memo(TrajectoryRowView);
