"use client";

import { type KeyboardEvent, type Ref, useCallback, useImperativeHandle, useMemo, useRef } from "react";

import { useSizeInput } from "@/hooks/use-size-input.tsx";
import { cn } from "@/lib/utils";

import { type FocusableRef, type FocusMode } from "../types";
import { isCaretAtEnd, isCaretAtStart, splitJsonTagValue } from "../utils";
import { useValueInput } from "./use-value-input";

interface JsonValueInputProps {
  tagId: string;
  /// The tag stores `key=value`; each half is its own input, with the operator between them.
  part: "key" | "value";
  mode: FocusMode;
  ref?: Ref<FocusableRef>;
}

const inputClassName = cn(
  "h-5.5 px-2 py-0 text-xs bg-transparent text-primary-text outline-none",
  "placeholder:text-primary-text font-medium text-ellipsis"
);

const JsonValueInput = ({ tagId, part, mode, ref }: JsonValueInputProps) => {
  const { tag, setValue, complete, commitOnBlur, navigateLeft, navigateRight } = useValueInput(tagId, mode);

  const inputRef = useRef<HTMLInputElement>(null);
  useImperativeHandle(ref, () => ({ focus: () => inputRef.current?.focus() }));

  const [jsonKey, jsonValue] = useMemo(() => splitJsonTagValue(tag?.value ?? ""), [tag?.value]);
  const text = part === "key" ? jsonKey : jsonValue;

  const autosizeRef = useSizeInput(text);
  const combinedRef = useCallback(
    (node: HTMLInputElement | null) => {
      inputRef.current = node;
      autosizeRef(node);
    },
    [autosizeRef]
  );

  const handleChange = useCallback(
    (next: string) => setValue(part === "key" ? `${next}=${jsonValue}` : `${jsonKey}=${next}`),
    [part, jsonKey, jsonValue, setValue]
  );

  const handleKeyDown = useCallback(
    (e: KeyboardEvent<HTMLInputElement>) => {
      if (mode !== "edit") return;
      if ((e.metaKey || e.ctrlKey) && e.key === "a") {
        e.stopPropagation();
      } else if (e.key === "Enter") {
        e.preventDefault();
        complete();
      } else if (e.key === "ArrowLeft" && isCaretAtStart(e.currentTarget)) {
        e.preventDefault();
        navigateLeft();
      } else if (e.key === "ArrowRight" && isCaretAtEnd(e.currentTarget)) {
        e.preventDefault();
        navigateRight();
      }
    },
    [mode, complete, navigateLeft, navigateRight]
  );

  if (!tag) return null;

  return (
    <input
      ref={combinedRef}
      type="text"
      value={text}
      onChange={(e) => handleChange(e.target.value)}
      onKeyDown={handleKeyDown}
      onBlur={commitOnBlur}
      placeholder={part}
      title={text}
      style={{ minWidth: "40px", maxWidth: "128px" }}
      className={inputClassName}
      tabIndex={mode === "edit" ? 0 : -1}
    />
  );
};

export default JsonValueInput;
