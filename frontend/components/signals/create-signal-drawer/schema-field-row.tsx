"use client";

import { ChevronDown, X } from "lucide-react";
import { useCallback } from "react";
import { Controller, useFormContext, useWatch } from "react-hook-form";

import { defaultOptions, SCHEMA_FIELD_TYPES, type SchemaFieldType } from "@/components/signals/utils";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { FIELD_NAME_PATTERN, isReservedFieldName, RESERVED_NAME_MESSAGE } from "@/lib/signals/fields";

import FieldTypeMenu, { FIELD_TYPE_ICONS } from "./field-type-menu";
import { type ManageSignalForm } from "./types";
import ValueOptionsRows from "./value-options-rows";

// setValue, unlike Controller's field.onChange, leaves the form clean unless asked.
const DIRTY = { shouldDirty: true, shouldValidate: true } as const;

export default function SchemaFieldRow({
  index,
  onRemove,
  canRemove,
}: {
  index: number;
  onRemove: () => void;
  canRemove: boolean;
}) {
  const {
    control,
    setValue,
    formState: { errors, defaultValues },
  } = useFormContext<ManageSignalForm>();
  const type = useWatch({ control, name: `schemaFields.${index}.type` });
  // A saved signal's fields keep names stored before they were reserved.
  const storedNames = defaultValues?.id ? (defaultValues.schemaFields ?? []).map((field) => field?.name) : [];

  const fieldErrors = errors.schemaFields?.[index];

  // Enum and score options mean different things, so a type change starts them over.
  const handleTypeChange = useCallback(
    (newType: SchemaFieldType) => {
      if (newType === type) return;
      setValue(`schemaFields.${index}.type`, newType, DIRTY);
      setValue(`schemaFields.${index}.options`, defaultOptions(newType), DIRTY);
    },
    [setValue, index, type]
  );

  const Icon = FIELD_TYPE_ICONS[type];
  const label = SCHEMA_FIELD_TYPES.find((t) => t.value === type)?.label ?? type;

  return (
    <div className="flex flex-col gap-2">
      <div className="flex gap-2 items-start">
        <FieldTypeMenu
          value={type}
          onSelect={handleTypeChange}
          trigger={
            <Button
              type="button"
              variant="outline"
              aria-label={`Type: ${label}`}
              title={label}
              className="w-[54px] shrink-0 gap-1 px-1.5 bg-transparent data-[state=open]:overlay-hover"
            >
              <Icon className="size-4 text-secondary-foreground" />
              <ChevronDown className="size-3.5 opacity-60" />
            </Button>
          }
        />
        <Controller
          name={`schemaFields.${index}.name`}
          control={control}
          rules={{
            required: "Name is required",
            pattern: {
              value: FIELD_NAME_PATTERN,
              message: "Name must be an identifier, or identifiers joined by dots",
            },
            validate: (name) => !isReservedFieldName(name) || storedNames.includes(name) || RESERVED_NAME_MESSAGE,
          }}
          render={({ field }) => <Input {...field} placeholder="field_name" className="w-37 shrink-0 text-sm" />}
        />
        <Controller
          name={`schemaFields.${index}.description`}
          control={control}
          render={({ field }) => (
            <Textarea
              {...field}
              placeholder="What should this field capture?"
              rows={0}
              className="flex-1 text-xs! py-1.25 min-h-7!"
            />
          )}
        />
        <Button
          aria-label="Remove field"
          type="button"
          variant="ghost"
          onClick={onRemove}
          disabled={!canRemove}
          className="py-[7px] shrink-0"
        >
          <X className="w-3.5 h-3.5" />
        </Button>
      </div>
      <ValueOptionsRows index={index} />
      {fieldErrors && (
        <p className="text-destructive-text text-xs">
          {fieldErrors.name?.message ||
            fieldErrors.description?.message ||
            fieldErrors.type?.message ||
            fieldErrors.options?.message}
        </p>
      )}
    </div>
  );
}
