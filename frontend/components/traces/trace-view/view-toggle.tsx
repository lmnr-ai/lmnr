import {
  ChevronDown,
  Eye,
  EyeOff,
  LayoutTemplate,
  List,
  ListTree,
  type LucideIcon,
  StretchHorizontal,
} from "lucide-react";

import { Button } from "@/components/ui/button.tsx";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { cn } from "@/lib/utils.ts";

export type ViewTab = "tree" | "transcript" | "trajectory" | "custom";

export const viewOptions: Record<ViewTab, { icon: LucideIcon; label: string }> = {
  tree: { icon: ListTree, label: "Tree" },
  transcript: { icon: List, label: "Transcript" },
  trajectory: { icon: StretchHorizontal, label: "Trajectory" },
  custom: { icon: LayoutTemplate, label: "Custom" },
};

interface ViewToggleProps<Tab extends ViewTab> {
  tab: Tab;
  onTabChange: (tab: Tab) => void;
  showContent: boolean;
  onToggleContent: () => void;
  /** Offered in the dropdown. Any other `tab` shows as the first one. */
  tabs: Tab[];
}

/** Presentational view dropdown + Content eye-toggle. Fully
 *  controlled — no store, no analytics. `ViewDropdown` wires it to the
 *  trace-view store; the session control bar wires it to per-trace state. */
export default function ViewToggle<Tab extends ViewTab>({
  tab,
  onTabChange,
  showContent,
  onToggleContent,
  tabs,
}: ViewToggleProps<Tab>) {
  const currentView = viewOptions[tabs.includes(tab) ? tab : tabs[0]];
  const CurrentIcon = currentView.icon;
  const isTreeView = tab === "tree";

  return (
    <div className="flex items-center min-w-0 gap-px overflow-hidden rounded-md bg-surface-200">
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button
            variant="ghost"
            className={cn(
              "flex h-[26px] items-center bg-emphasis-1 hover:overlay-hover active:overlay-selected data-[state=open]:overlay-selected",
              isTreeView && "rounded-r-none"
            )}
          >
            <CurrentIcon size={14} className="mr-1" />
            <span className="capitalize">{currentView.label}</span>
            <ChevronDown size={14} className="ml-1" />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="start">
          {tabs.map((option) => {
            const view = viewOptions[option];
            const OptionIcon = view.icon;
            return (
              <DropdownMenuItem
                key={option}
                onClick={() => onTabChange(option)}
                className={cn(tab === option && "overlay-selected focus:overlay-selected")}
              >
                <OptionIcon size={14} />
                {view.label}
              </DropdownMenuItem>
            );
          })}
        </DropdownMenuContent>
      </DropdownMenu>
      {/* Content toggle (only visible in tree view) */}
      {isTreeView && (
        <Button
          variant="ghost"
          onClick={onToggleContent}
          className={cn(
            "flex h-[26px] items-center overflow-hidden rounded-l-none bg-emphasis-1 px-1.5 text-muted-foreground hover:overlay-hover active:overlay-selected",
            showContent && "text-foreground"
          )}
        >
          {showContent ? <Eye size={14} className="flex-shrink-0" /> : <EyeOff size={14} className="flex-shrink-0" />}
          <span className="ml-1 truncate">Content</span>
        </Button>
      )}
    </div>
  );
}
