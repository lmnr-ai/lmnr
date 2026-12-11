import { ChevronRight, Folder, FolderOpen } from "lucide-react";

import ClientTimestampFormatter from "@/components/client-timestamp-formatter";
import { cn } from "@/lib/utils";

import MiddleTruncate from "./middle-truncate";
import RunCountBadge from "./run-count-badge";
import type { GroupItem } from "./types";

// 8px base inset + 12px per level; leaves add the chevron's width so labels align with folder names.
const indent = (depth: number, leaf = false) => ({ paddingLeft: 8 + depth * 12 + (leaf ? 20 : 0) });

type FolderRowProps = {
  name: string;
  depth: number;
  expanded: boolean;
  onToggle: () => void;
};

export const FolderRow = ({ name, depth, expanded, onToggle }: FolderRowProps) => {
  const Icon = expanded ? FolderOpen : Folder;
  return (
    <button
      type="button"
      onClick={onToggle}
      aria-expanded={expanded}
      style={indent(depth)}
      className="flex w-full min-w-0 items-center gap-1.5 rounded-md py-1.5 pr-2 text-left text-sm text-muted-foreground transition-colors hover:overlay-hover"
    >
      <ChevronRight className={cn("size-3.5 shrink-0 transition-transform", expanded && "rotate-90")} />
      <Icon className="size-3.5 shrink-0" />
      <MiddleTruncate text={name} className="flex-1" />
    </button>
  );
};

type ShowMoreRowProps = {
  count: number;
  depth: number;
  onClick: () => void;
};

export const ShowMoreRow = ({ count, depth, onClick }: ShowMoreRowProps) => (
  <button
    type="button"
    onClick={onClick}
    style={indent(depth, true)}
    className="flex w-full items-center rounded-md py-1 pr-2 text-left text-xs text-muted-foreground transition-colors hover:overlay-hover hover:text-foreground"
  >
    Show {count} more
  </button>
);

type LeafRowProps = {
  label: string;
  item: GroupItem;
  depth: number;
  selected: boolean;
  onSelect: () => void;
};

export const LeafRow = ({ label, item, depth, selected, onSelect }: LeafRowProps) => (
  <button
    type="button"
    onClick={onSelect}
    title={item.groupId}
    aria-current={selected ? "true" : undefined}
    style={indent(depth, true)}
    className={cn(
      "flex w-full min-w-0 items-center gap-2 rounded-md py-1 pr-2 text-left transition-colors",
      // Match the settings sidebar nav hover/active colors.
      selected ? "bg-surface-400" : "hover:overlay-hover active:overlay-selected"
    )}
  >
    <div className="flex min-w-0 flex-1 flex-col">
      <MiddleTruncate
        text={label}
        className={cn("text-sm font-medium", selected ? "text-foreground" : "text-muted-foreground")}
      />
      <ClientTimestampFormatter
        className="text-[11px] text-muted-foreground"
        timestamp={item.lastEvaluationCreatedAt}
      />
    </div>
    <RunCountBadge count={item.runCount} selected={selected} />
  </button>
);
