"use client";

import { useRef } from "react";

import { Textarea } from "@/components/ui/textarea";

import { useFocusAtEnd } from "./use-focus-at-end";

/** A score level: its number in the indent, then what it means. */
export default function ScoreLevelInput({
  level,
  text,
  autoFocus,
  onChange,
}: {
  level: string;
  text: string;
  /** Set on the level the "Add option" input just created, so typing carries on in it. */
  autoFocus?: boolean;
  onChange: (text: string) => void;
}) {
  const ref = useRef<HTMLTextAreaElement>(null);

  useFocusAtEnd(ref, autoFocus);

  return (
    <>
      <span className="w-[50px] shrink-0 pr-1 text-right font-mono text-xs text-secondary-foreground">{level}</span>
      <Textarea
        ref={ref}
        value={text}
        onChange={(e) => onChange(e.target.value)}
        placeholder={`What a ${level} means`}
        rows={0}
        className="min-h-7! min-w-0 flex-1 py-1.25 text-xs!"
      />
    </>
  );
}
