"use client";

import { type KeyboardEvent, useRef, useState } from "react";

import { Input } from "@/components/ui/input";

/** Enter in an option input would otherwise submit the drawer's form. */
export const blockEnter = (e: KeyboardEvent) => e.key === "Enter" && e.preventDefault();

/**
 * The empty input under a field's last option. The first character typed becomes a new option, which takes the
 * caret, so this input is always empty and always last. An IME composition stays here until it is committed:
 * moving the caret mid-composition would add its first fragment and drop the rest.
 */
export default function OptionAdder({ onAdd }: { onAdd: (text: string) => void }) {
  const composing = useRef(false);
  // The text a composition just added. Firefox follows `compositionend` with an `input` carrying it again in the
  // same task, so the guard lasts until the next one: a later paste of the same text is a new option.
  const composed = useRef<string | null>(null);
  const [draft, setDraft] = useState("");

  const commit = (text: string) => {
    setDraft("");
    if (text.trim()) onAdd(text);
  };

  return (
    <Input
      value={draft}
      onChange={(e) => {
        const text = e.target.value;
        if (composing.current) return setDraft(text);
        const repeat = text === composed.current;
        composed.current = null;
        if (repeat) return setDraft("");
        commit(text);
      }}
      onCompositionStart={() => {
        composing.current = true;
      }}
      onCompositionEnd={(e) => {
        composing.current = false;
        const text = e.currentTarget.value;
        composed.current = text;
        setTimeout(() => (composed.current = null));
        commit(text);
      }}
      onKeyDown={blockEnter}
      placeholder="Add option"
      aria-label="Add option"
      className="h-7 w-37 shrink-0 text-sm"
    />
  );
}
