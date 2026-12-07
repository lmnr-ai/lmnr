import { ChevronRight, Folder, FolderOpen } from "lucide-react";

import ClientTimestampFormatter from "@/components/client-timestamp-formatter";
import { cn } from "@/lib/utils";

import RunCountBadge from "./run-count-badge";
import type { GroupItem } from "./types";

// 8px base inset + 12px per level; leaves add the chevron's width so labels align with folder names.
const indent = (depth: number) => ({ paddingLeft: 8 + depth * 12 });

type FolderRowProps = {
  name: string;
  /** Direct children: subfolders plus groups, like a file explorer. */
  itemCount: number;
  depth: number;
  expanded: boolean;
  onToggle: () => void;
};

export const FolderRow = ({ name, itemCount, depth, expanded, onToggle }: FolderRowProps) => {
  const Icon = expanded ? FolderOpen : Folder;
  return (
    <button
      type="button"
      onClick={onToggle}
      aria-expanded={expanded}
      style={indent(depth)}
      className="flex w-full min-w-0 items-center gap-1.5 rounded-md py-1 pr-2 text-left text-sm text-muted-foreground transition-colors hover:overlay-hover"
    >
      <ChevronRight className={cn("size-3.5 shrink-0 transition-transform", expanded && "rotate-90")} />
      <Icon className="size-3.5 shrink-0" />
      <span className="min-w-0 flex-1 truncate">{name}</span>
      <span className="shrink-0 text-[11px] tabular-nums text-muted-foreground/80">
        {itemCount === 1 ? "1 item" : `${itemCount} items`}
      </span>
    </button>
  );
};

type LeafRowProps = {
  label: string;
  item: GroupItem;
  depth: number;
  selected: boolean;
  showTimestamp: boolean;
  onSelect: () => void;
};

export const LeafRow = ({ label, item, depth, selected, showTimestamp, onSelect }: LeafRowProps) => (
  <button
    type="button"
    onClick={onSelect}
    title={item.groupId}
    aria-current={selected ? "true" : undefined}
    style={{ paddingLeft: indent(depth).paddingLeft + 20 }}
    className={cn(
      "flex w-full min-w-0 items-center gap-2 rounded-md py-1 pr-2 text-left transition-colors",
      // Match the settings sidebar nav hover/active colors.
      selected ? "bg-surface-400" : "hover:overlay-hover active:overlay-selected"
    )}
  >
    <span className={cn("min-w-0 flex-1 truncate text-sm", selected ? "text-foreground" : "text-muted-foreground")}>
      {label}
    </span>
    {showTimestamp && (
      <ClientTimestampFormatter
        className="shrink-0 text-[11px] text-muted-foreground"
        timestamp={item.lastEvaluationCreatedAt}
      />
    )}
    <RunCountBadge count={item.runCount} selected={selected} />
  </button>
);
