"use client";

import { ChevronDown } from "lucide-react";

import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { type Project } from "@/lib/workspaces/types";

interface TargetProjectsSelectProps {
  projects: Project[];
  excludedProjectIds: string[];
  /** null means every project in the report, including ones created later. */
  value: string[] | null;
  onChange: (value: string[] | null) => void;
}

const getLabel = (projects: Project[], value: string[] | null) => {
  if (value === null) return "All projects";
  if (value.length === 0) return "No projects";
  const selected = projects.filter((p) => value.includes(p.id));
  if (selected.length === 1) return selected[0].name;
  return `${selected.length} projects`;
};

export default function TargetProjectsSelect({
  projects,
  excludedProjectIds,
  value,
  onChange,
}: TargetProjectsSelectProps) {
  const toggle = (projectId: string, checked: boolean) => {
    const current = value ?? [];
    const next = checked ? [...current, projectId] : current.filter((id) => id !== projectId);
    // An empty selection would silence the target; fall back to every project instead.
    onChange(next.length > 0 ? next : null);
  };

  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button variant="outline" size="sm" className="h-7 max-w-48 gap-1 text-xs font-normal">
          <span className="truncate">{getLabel(projects, value)}</span>
          <ChevronDown className="size-3 shrink-0 text-muted-foreground" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="max-h-72 overflow-y-auto">
        <DropdownMenuCheckboxItem
          checked={value === null}
          onCheckedChange={() => onChange(null)}
          onSelect={(e) => e.preventDefault()}
        >
          All projects
        </DropdownMenuCheckboxItem>
        <DropdownMenuSeparator />
        {projects.map((project) => {
          const excluded = excludedProjectIds.includes(project.id);
          return (
            <DropdownMenuCheckboxItem
              key={project.id}
              checked={value?.includes(project.id) ?? false}
              disabled={excluded}
              onCheckedChange={(checked) => toggle(project.id, checked)}
              onSelect={(e) => e.preventDefault()}
            >
              <span className="truncate">{project.name}</span>
              {excluded && <span className="ml-auto pl-2 text-xs text-muted-foreground">Turned off</span>}
            </DropdownMenuCheckboxItem>
          );
        })}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
