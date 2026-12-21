"use client";

import { useState } from "react";
import { useController, useFormContext, useWatch } from "react-hook-form";

import {
  type FieldOption,
  hasOptions,
  maxOptions,
  MIN_SCORE_OPTIONS,
  newOption,
  optionLabels,
  optionsProblem,
} from "@/components/signals/utils";
import { Input } from "@/components/ui/input";

import EnumOptionInputs from "./enum-option-inputs";
import OptionAdder, { blockEnter } from "./option-adder";
import ScoreLevelInput from "./score-level-input";
import { type ManageSignalForm } from "./types";
import ValueRow from "./value-row";

const BOOLEAN_LABELS: Record<string, string> = { true: "True", false: "False" };

/**
 * A row per boolean answer, enum option or score level. A boolean's two rows only take what each answer means. Enum
 * options and score levels are edited in place: typing into the trailing "Add option" input adds a row
 * (the caret follows it), and each row's X removes it.
 */
export default function ValueOptionsRows({ index }: { index: number }) {
  const { control } = useFormContext<ManageSignalForm>();
  const type = useWatch({ control, name: `schemaFields.${index}.type` });
  // Registered with its rules so an unsaveable option set keeps the form invalid.
  const {
    field: { value, onChange },
  } = useController({
    control,
    name: `schemaFields.${index}.options`,
    rules: { validate: (options, form) => optionsProblem({ type: form.schemaFields[index]?.type, options }) },
  });
  // The row the adder just created, which takes the caret.
  const [focusRow, setFocusRow] = useState<number | null>(null);
  const field = { type, options: value };
  if (!hasOptions(field)) return null;

  const options = value ?? [];
  const labels = optionLabels(field);
  const canAdd = options.length < maxOptions(field.type);
  const update = (i: number, patch: Partial<FieldOption>) =>
    onChange(options.map((o, j) => (j === i ? { ...o, ...patch } : o)));
  const removeAt = (i: number) => onChange(options.filter((_, j) => j !== i));
  const add = (text: string) => {
    const i = options.length;
    onChange([...options, field.type === "score" ? newOption("score", "", text) : newOption(field.type, text)]);
    setFocusRow(i);
  };

  if (field.type === "boolean") {
    return (
      <div className="flex flex-col gap-2">
        {options.map((option, i) => (
          <ValueRow key={option.value}>
            <span className="w-37 shrink-0 px-2 text-sm">{BOOLEAN_LABELS[option.value]}</span>
            <Input
              value={option.description}
              onChange={(e) => update(i, { description: e.target.value })}
              onKeyDown={blockEnter}
              placeholder="description"
              aria-label={`What ${option.value} means`}
              className="h-7 min-w-0 flex-1 text-xs"
            />
          </ValueRow>
        ))}
      </div>
    );
  }

  if (field.type === "enum") {
    return (
      <div className="flex flex-col gap-2">
        {options.map((option, i) => (
          <ValueRow key={i} removeLabel={`Remove option ${option.value}`} onRemove={() => removeAt(i)}>
            <EnumOptionInputs option={option} autoFocus={focusRow === i} onChange={(patch) => update(i, patch)} />
          </ValueRow>
        ))}
        {canAdd && (
          <ValueRow>
            <OptionAdder onAdd={add} />
          </ValueRow>
        )}
      </div>
    );
  }

  const canRemoveLevel = options.length > MIN_SCORE_OPTIONS;
  return (
    <div className="flex flex-col gap-2">
      {options.map((option, i) => (
        <ValueRow
          key={i}
          indent={false}
          removeLabel={`Remove level ${labels[i]}`}
          onRemove={canRemoveLevel ? () => removeAt(i) : undefined}
        >
          <ScoreLevelInput
            level={labels[i]}
            text={option.description}
            autoFocus={focusRow === i}
            onChange={(description) => update(i, { description })}
          />
        </ValueRow>
      ))}
      {canAdd && (
        <ValueRow>
          <OptionAdder onAdd={add} />
        </ValueRow>
      )}
    </div>
  );
}
