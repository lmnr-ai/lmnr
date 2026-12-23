"use client";

import { ChevronDown, Info } from "lucide-react";
import { Fragment } from "react";
import { useFieldArray, useFormContext } from "react-hook-form";

import { newSchemaField } from "@/components/signals/utils";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/components/ui/tooltip";

import FieldTypeMenu from "./field-type-menu";
import SchemaFieldRow from "./schema-field-row";
import { type ManageSignalForm } from "./types";

export default function SchemaFieldsBuilder() {
  const { control } = useFormContext<ManageSignalForm>();
  const { fields, append, remove } = useFieldArray({
    control,
    name: "schemaFields",
  });

  return (
    <TooltipProvider delayDuration={200}>
      <div className="grid gap-2">
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-1.5">
            <Label className="text-sm font-medium">Output Schema</Label>
            <Tooltip>
              <TooltipTrigger asChild>
                <Info className="w-3.5 h-3.5 text-muted-foreground cursor-help" />
              </TooltipTrigger>
              <TooltipContent side="right" className="max-w-48">
                <p>Define what gets extracted from each trace.</p>
              </TooltipContent>
            </Tooltip>
          </div>
          <FieldTypeMenu
            align="end"
            onSelect={(type) => append(newSchemaField(type))}
            trigger={
              <Button type="button" variant="outline" className="gap-1">
                Add Field
                <ChevronDown className="size-4 opacity-60" />
              </Button>
            }
          />
        </div>
        <div className="flex flex-col gap-2 rounded-md p-3 ring-1 ring-border bg-muted/30">
          {fields.length === 0 && (
            <div className="text-sm text-muted-foreground text-center py-4 border border-dashed rounded-md">
              No fields defined. Click &quot;Add Field&quot; to add one.
            </div>
          )}
          {fields.map((field, index) => (
            <Fragment key={field.id}>
              {index > 0 && <div role="separator" className="my-2 border-t" />}
              <SchemaFieldRow index={index} onRemove={() => remove(index)} canRemove={fields.length > 1} />
            </Fragment>
          ))}
        </div>
      </div>
    </TooltipProvider>
  );
}
