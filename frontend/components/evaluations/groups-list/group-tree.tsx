import { useState } from "react";

import { type GroupTreeNode, holdsGroup } from "./tree";
import { FolderRow, LeafRow, ShowMoreRow } from "./tree-rows";

const PAGE_SIZE = 50;

export type GroupTreeContext = {
  /** Prefix for expansion keys so the same folder collapses independently per day section. */
  sectionKey: string;
  /** Day the section's runs belong to; null when not sectioned by date. */
  day: string | null;
  isSelected: (groupId: string, day: string | null) => boolean;
  /** Whether this is the group selected on load, whose folders start expanded. */
  isRevealed: (groupId: string, day: string | null) => boolean;
  isExpanded: (key: string, byDefault: boolean) => boolean;
  setExpanded: (key: string, expanded: boolean) => void;
  onSelect: (groupId: string, day: string | null) => void;
};

type Props = {
  nodes: GroupTreeNode[];
  depth: number;
  ctx: GroupTreeContext;
};

const GroupTree = ({ nodes, depth, ctx }: Props) => {
  const [limit, setLimit] = useState(PAGE_SIZE);
  const isRevealed = (groupId: string) => ctx.isRevealed(groupId, ctx.day);
  // At most one entry per level holds the group selected on load: it stays in view even when it sorts
  // past the limit, and starts expanded when it is a folder.
  const revealedAt = nodes.findIndex((n) => holdsGroup(n, isRevealed));
  const shown = Math.max(limit, revealedAt + 1);
  return (
    <ul className="flex flex-col gap-px">
      {nodes.slice(0, shown).map((node) => {
        if (node.kind === "group") {
          const { item } = node;
          return (
            <li key={`group:${item.groupId}`} className="min-w-0">
              <LeafRow
                label={node.name}
                item={item}
                depth={depth}
                selected={ctx.isSelected(item.groupId, ctx.day)}
                onSelect={() => ctx.onSelect(item.groupId, ctx.day)}
              />
            </li>
          );
        }

        const key = `${ctx.sectionKey}:${node.path}`;
        const expanded = ctx.isExpanded(key, holdsGroup(node, isRevealed));
        return (
          <li key={`folder:${node.path}`} className="flex min-w-0 flex-col gap-px">
            <FolderRow
              name={node.name}
              depth={depth}
              expanded={expanded}
              onToggle={() => ctx.setExpanded(key, !expanded)}
            />
            {expanded && <GroupTree nodes={node.children} depth={depth + 1} ctx={ctx} />}
          </li>
        );
      })}
      {nodes.length > shown && (
        <li>
          <ShowMoreRow
            count={Math.min(PAGE_SIZE, nodes.length - shown)}
            depth={depth}
            onClick={() => setLimit(shown + PAGE_SIZE)}
          />
        </li>
      )}
    </ul>
  );
};

export default GroupTree;
