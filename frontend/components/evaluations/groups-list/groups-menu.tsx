import { SlidersHorizontal } from "lucide-react";

import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Switch } from "@/components/ui/switch";

import OptionSubmenu from "./option-submenu";
import type { GroupsSectionBy, GroupsSidebarSettings, GroupsSortBy } from "./types";

type Props = {
  settings: GroupsSidebarSettings;
  onChange: (patch: Partial<GroupsSidebarSettings>) => void;
  onReset: () => void;
  /** Project-wide `/` folder nesting; not touched by "Reset to defaults", which is per user. */
  nested: boolean;
  onNestedChange: (nested: boolean) => void;
};

const SECTION_BY_LABELS: Record<GroupsSectionBy, string> = { date: "Date", none: "None" };
const SORT_BY_LABELS: Record<GroupsSortBy, string> = { activity: "Last activity", name: "Name" };

const GroupsMenu = ({ settings, onChange, onReset, nested, onNestedChange }: Props) => (
  <DropdownMenu>
    <DropdownMenuTrigger asChild>
      <Button variant="outline" size="icon" className="size-7 shrink-0" title="Section and sort">
        <SlidersHorizontal className="size-3.5" />
      </Button>
    </DropdownMenuTrigger>
    <DropdownMenuContent align="end" className="w-56">
      <OptionSubmenu
        label="Section by"
        value={settings.sectionBy}
        options={SECTION_BY_LABELS}
        onChange={(sectionBy) => onChange({ sectionBy })}
      />
      <OptionSubmenu
        label="Sort by"
        value={settings.sortBy}
        options={SORT_BY_LABELS}
        onChange={(sortBy) => onChange({ sortBy })}
      />
      <DropdownMenuSeparator />
      {/* Keeps the menu open so the switch visibly flips. */}
      <DropdownMenuItem
        onSelect={(e) => {
          e.preventDefault();
          onNestedChange(!nested);
        }}
        title="Project setting: applies to everyone in the project"
        role="menuitemcheckbox"
        aria-checked={nested}
      >
        <span>Nest groups by &quot;/&quot;</span>
        <Switch checked={nested} tabIndex={-1} aria-hidden className="pointer-events-none ml-auto scale-90" />
      </DropdownMenuItem>
      <DropdownMenuSeparator />
      <DropdownMenuItem onSelect={onReset}>Reset to defaults</DropdownMenuItem>
    </DropdownMenuContent>
  </DropdownMenu>
);

export default GroupsMenu;
