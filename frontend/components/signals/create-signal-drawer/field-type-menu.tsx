"use client";

import { ArrowDown01, Hash, ListTodo, type LucideIcon, ToggleRight, Type } from "lucide-react";
import { type ReactNode } from "react";

import { SCHEMA_FIELD_TYPES, type SchemaFieldType } from "@/components/signals/utils";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { cn } from "@/lib/utils";

/** A switch for yes/no, a checklist for picking one option, a 0→1 sort for a ranked scale, and the usual text and number glyphs. */
export const FIELD_TYPE_ICONS: Record<SchemaFieldType, LucideIcon> = {
  boolean: ToggleRight,
  enum: ListTodo,
  score: ArrowDown01,
  string: Type,
  number: Hash,
};

const HINTS: Record<SchemaFieldType, string> = {
  boolean: "Yes or no",
  enum: "One of a list",
  score: "A level on a scale",
  string: "Free text",
  number: "Any number",
};

/** The field types as a menu: the "Add Field" button opens it, and so does each field's type picker. */
export default function FieldTypeMenu({
  trigger,
  value,
  onSelect,
  align = "start",
}: {
  trigger: ReactNode;
  value?: SchemaFieldType;
  onSelect: (type: SchemaFieldType) => void;
  align?: "start" | "end";
}) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>{trigger}</DropdownMenuTrigger>
      <DropdownMenuContent align={align} className="w-52">
        {SCHEMA_FIELD_TYPES.map(({ value: type, label }) => {
          const Icon = FIELD_TYPE_ICONS[type];
          return (
            <DropdownMenuItem
              key={type}
              onSelect={() => onSelect(type)}
              className={cn("gap-2", type === value && "overlay-selected")}
            >
              <Icon className="size-4 shrink-0 text-secondary-foreground" />
              <span className="text-sm">{label}</span>
              <span className="ml-auto text-xs text-muted-foreground">{HINTS[type]}</span>
            </DropdownMenuItem>
          );
        })}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
