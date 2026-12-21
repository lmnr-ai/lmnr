"use client";

import { useRef } from "react";

import { type FieldOption } from "@/components/signals/utils";
import { Input } from "@/components/ui/input";

import { blockEnter } from "./option-adder";
import { useFocusAtEnd } from "./use-focus-at-end";

/** An enum option: its value under the field's name, then what it means. */
export default function EnumOptionInputs({
  option,
  autoFocus,
  onChange,
}: {
  option: FieldOption;
  /** Set on the option the "Add option" input just created, so typing carries on in it. */
  autoFocus?: boolean;
  onChange: (patch: Partial<FieldOption>) => void;
}) {
  const ref = useRef<HTMLInputElement>(null);
  useFocusAtEnd(ref, autoFocus);

  return (
    <>
      <Input
        ref={ref}
        value={option.value}
        onChange={(e) => onChange({ value: e.target.value })}
        onKeyDown={blockEnter}
        aria-label="Option"
        className="h-7 w-37 shrink-0 text-sm"
      />
      <Input
        value={option.description}
        onChange={(e) => onChange({ description: e.target.value })}
        onKeyDown={blockEnter}
        placeholder="description"
        aria-label={`What ${option.value || "this option"} means`}
        className="h-7 min-w-0 flex-1 text-xs"
      />
    </>
  );
}
