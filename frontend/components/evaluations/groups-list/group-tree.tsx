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
  // At most one node per level holds the group selected on load: it starts expanded and stays in
  // view even when it sorts past the limit.
  const revealedAt = nodes.findIndex((n) => holdsGroup(n, (id) => ctx.isRevealed(id, ctx.day)));
  const shown = Math.max(limit, revealedAt + 1);
  return (
    <ul className="flex flex-col gap-px">
      {nodes.slice(0, shown).map((node, i) => {
        // A path that is exactly one group and nothing below it renders as a plain leaf.
        if (node.children.length === 0 && node.groups.length === 1) {
          const item = node.groups[0];
          return (
            <li key={node.path} className="min-w-0">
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
        const expanded = ctx.isExpanded(key, i === revealedAt);
        return (
          <li key={node.path} className="flex min-w-0 flex-col gap-px">
            <FolderRow
              name={node.name}
              depth={depth}
              expanded={expanded}
              onToggle={() => ctx.setExpanded(key, !expanded)}
            />
            {expanded && (
              <>
                {/* Groups named exactly like this folder (e.g. `daily` next to `daily/olzhas`). */}
                {node.groups.length > 0 && (
                  <ul className="flex flex-col gap-px">
                    {node.groups.map((item) => (
                      <li key={item.groupId} className="min-w-0">
                        <LeafRow
                          label={item.groupId}
                          item={item}
                          depth={depth + 1}
                          selected={ctx.isSelected(item.groupId, ctx.day)}
                          onSelect={() => ctx.onSelect(item.groupId, ctx.day)}
                        />
                      </li>
                    ))}
                  </ul>
                )}
                {node.children.length > 0 && <GroupTree nodes={node.children} depth={depth + 1} ctx={ctx} />}
              </>
            )}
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
