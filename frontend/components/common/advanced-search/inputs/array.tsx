"use client";

import { type Ref, useCallback } from "react";

import TagInput from "@/components/common/advanced-search/components/tag-input";

import { useAdvancedSearchContext } from "../store";
import { type ColumnFilter, type FocusableRef, type FocusMode } from "../types";
import { autocompleteIdKey } from "../utils";
import { useValueInput } from "./use-value-input";

interface ArrayValueInputProps {
  tagId: string;
  columnFilter: ColumnFilter;
  suggestions: string[];
  focused: boolean;
  mode: FocusMode;
  ref?: Ref<FocusableRef>;
}

const ArrayValueInput = ({ tagId, columnFilter, suggestions, focused, mode, ref }: ArrayValueInputProps) => {
  const { tag, setValue, complete, commitOnBlur, navigateLeft, navigateRight } = useValueInput(tagId, mode);
  const autocompleteIds = useAdvancedSearchContext((state) => state.autocompleteIds);
  const valueIcon = "valueIcon" in columnFilter ? columnFilter.valueIcon : undefined;
  const renderIcon = useCallback(
    (value: string) => valueIcon?.(value, autocompleteIds.get(autocompleteIdKey(columnFilter.key, value))),
    [valueIcon, autocompleteIds, columnFilter.key]
  );
  if (!tag) return null;

  return (
    <TagInput
      ref={ref}
      values={Array.isArray(tag.value) ? tag.value : []}
      onChange={setValue}
      onBlur={commitOnBlur}
      onComplete={complete}
      suggestions={suggestions}
      renderIcon={valueIcon ? renderIcon : undefined}
      open={mode === "edit" && focused}
      onNavigateLeft={navigateLeft}
      onNavigateRight={navigateRight}
      placeholder="..."
    />
  );
};

export default ArrayValueInput;
