import { SlidersHorizontal } from "lucide-react";

import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";

import type { GroupsGroupBy, GroupsSidebarSettings, GroupsSortBy } from "./types";

type Props = {
  settings: GroupsSidebarSettings;
  onChange: (patch: Partial<GroupsSidebarSettings>) => void;
  onReset: () => void;
  /** Project-wide `/` folder nesting; not touched by "Reset to defaults", which is per user. */
  nested: boolean;
  onNestedChange: (nested: boolean) => void;
};

const GROUP_BY_LABELS: Record<GroupsGroupBy, string> = { date: "Date", none: "None" };
const SORT_BY_LABELS: Record<GroupsSortBy, string> = { activity: "Last activity", name: "Name" };

const GroupsMenu = ({ settings, onChange, onReset, nested, onNestedChange }: Props) => (
  <DropdownMenu>
    <DropdownMenuTrigger asChild>
      <Button variant="outline" size="icon" className="size-7 shrink-0" title="Group and sort">
        <SlidersHorizontal className="size-3.5" />
      </Button>
    </DropdownMenuTrigger>
    <DropdownMenuContent align="end" className="w-48">
      <DropdownMenuLabel className="text-xs text-muted-foreground">Group by</DropdownMenuLabel>
      <DropdownMenuRadioGroup
        value={settings.groupBy}
        onValueChange={(value) => onChange({ groupBy: value as GroupsGroupBy })}
      >
        {(Object.keys(GROUP_BY_LABELS) as GroupsGroupBy[]).map((key) => (
          <DropdownMenuRadioItem key={key} value={key} className="text-xs">
            {GROUP_BY_LABELS[key]}
          </DropdownMenuRadioItem>
        ))}
      </DropdownMenuRadioGroup>
      <DropdownMenuSeparator />
      <DropdownMenuLabel className="text-xs text-muted-foreground">Sort by</DropdownMenuLabel>
      <DropdownMenuRadioGroup
        value={settings.sortBy}
        onValueChange={(value) => onChange({ sortBy: value as GroupsSortBy })}
      >
        {(Object.keys(SORT_BY_LABELS) as GroupsSortBy[]).map((key) => (
          <DropdownMenuRadioItem key={key} value={key} className="text-xs">
            {SORT_BY_LABELS[key]}
          </DropdownMenuRadioItem>
        ))}
      </DropdownMenuRadioGroup>
      <DropdownMenuSeparator />
      <DropdownMenuItem onSelect={onReset}>Reset to defaults</DropdownMenuItem>
      <DropdownMenuSeparator />
      <DropdownMenuLabel className="text-xs text-muted-foreground">Project</DropdownMenuLabel>
      <DropdownMenuCheckboxItem
        checked={nested}
        onCheckedChange={(checked) => onNestedChange(checked === true)}
        onSelect={(e) => e.preventDefault()}
        className="text-xs"
      >
        <span className="flex flex-col">
          <span>Nest groups by &quot;/&quot;</span>
          <span className="text-[11px] text-muted-foreground">Applies to everyone in the project</span>
        </span>
      </DropdownMenuCheckboxItem>
    </DropdownMenuContent>
  </DropdownMenu>
);

export default GroupsMenu;
