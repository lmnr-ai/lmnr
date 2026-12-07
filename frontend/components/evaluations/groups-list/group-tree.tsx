import type { GroupTreeNode } from "./tree";
import { FolderRow, LeafRow } from "./tree-rows";

export type GroupTreeContext = {
  /** Prefix for expansion keys so the same folder collapses independently per day section. */
  sectionKey: string;
  /** Day the section's runs belong to; null when not grouping by date. */
  day: string | null;
  showTimestamp: boolean;
  isSelected: (groupId: string, day: string | null) => boolean;
  isExpanded: (key: string) => boolean;
  onToggle: (key: string) => void;
  onSelect: (groupId: string, day: string | null) => void;
};

type Props = {
  nodes: GroupTreeNode[];
  depth: number;
  ctx: GroupTreeContext;
};

const GroupTree = ({ nodes, depth, ctx }: Props) => (
  <ul className="flex flex-col gap-px">
    {nodes.map((node) => {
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
              showTimestamp={ctx.showTimestamp}
              onSelect={() => ctx.onSelect(item.groupId, ctx.day)}
            />
          </li>
        );
      }

      const key = `${ctx.sectionKey}:${node.path}`;
      const expanded = ctx.isExpanded(key);
      return (
        <li key={node.path} className="flex min-w-0 flex-col gap-px">
          <FolderRow
            name={node.name}
            itemCount={node.children.length + node.groups.length}
            depth={depth}
            expanded={expanded}
            onToggle={() => ctx.onToggle(key)}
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
                        showTimestamp={ctx.showTimestamp}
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
  </ul>
);

export default GroupTree;
