"use client";

import { Search, Sparkles, X } from "lucide-react";
import React, {
  type ChangeEvent,
  type FocusEvent,
  type KeyboardEvent,
  memo,
  useCallback,
  useRef,
  useMemo,
} from "react";
import { useHotkeys } from "react-hotkeys-hook";

import { Button } from "@/components/ui/button.tsx";
import { cn } from "@/lib/utils";

import {
  useAdvancedSearchContext,
  useAdvancedSearchNavigation,
  useAdvancedSearchRefsContext,
  useSuggestions,
} from "../store";
import { type AdvancedSearchResource } from "../types";
import { useTagOverflow } from "../use-tag-overflow";
import HiddenFiltersChip from "./hidden-filters-chip";
import FilterSuggestions from "./suggestions";
import FilterTag from "./tag";

interface FilterSearchInputProps {
  placeholder?: string;
  className?: string;
  resource?: AdvancedSearchResource;
  disableHotKey?: boolean;
  disabled?: boolean;
}

const FilterSearchInput = ({
  placeholder = "Search...",
  className,
  resource = "traces",
  disableHotKey,
  disabled,
}: FilterSearchInputProps) => {
  const tags = useAdvancedSearchContext((state) => state.tags);
  const inputValue = useAdvancedSearchContext((state) => state.inputValue);
  const isOpen = useAdvancedSearchContext((state) => state.isOpen);
  const activeIndex = useAdvancedSearchContext((state) => state.activeIndex);
  const activeRecentIndex = useAdvancedSearchContext((state) => state.activeRecentIndex);
  const selectedTagIds = useAdvancedSearchContext((state) => state.selectedTagIds);
  const hasFocusedTag = useAdvancedSearchContext((state) => state.focus !== null);
  const recentSearches = useAdvancedSearchContext((state) => state.recentSearches);
  const allowFreeTextSearch = useAdvancedSearchContext((state) => state.allowFreeTextSearch);
  const isAiSearch = useAdvancedSearchContext((state) => state.searchMode === "ai" && state.inputValue.trim() !== "");

  const {
    setInputValue,
    setIsOpen,
    setActiveIndex,
    setActiveRecentIndex,
    applySuggestion,
    removeTag,
    selectAllTags,
    clearSelection,
    removeSelectedTags,
    submit,
    clearAll,
    applyRecentSearch,
    undo,
    redo,
  } = useAdvancedSearchContext((state) => ({
    setInputValue: state.setInputValue,
    setIsOpen: state.setIsOpen,
    setActiveIndex: state.setActiveIndex,
    setActiveRecentIndex: state.setActiveRecentIndex,
    applySuggestion: state.applySuggestion,
    removeTag: state.removeTag,
    selectAllTags: state.selectAllTags,
    clearSelection: state.clearSelection,
    removeSelectedTags: state.removeSelectedTags,
    submit: state.submit,
    clearAll: state.clearAll,
    applyRecentSearch: state.applyRecentSearch,
    undo: state.undo,
    redo: state.redo,
  }));

  const suggestions = useSuggestions();
  const { mainInputRef } = useAdvancedSearchRefsContext();
  const { navigateToTag } = useAdvancedSearchNavigation();
  const containerRef = useRef<HTMLDivElement>(null);
  const rowRef = useRef<HTMLDivElement>(null);
  const { hiddenCount, measureRef } = useTagOverflow(tags, rowRef);
  const hiddenTags = useMemo(() => tags.slice(0, hiddenCount), [tags, hiddenCount]);
  const visibleTags = useMemo(() => tags.slice(hiddenCount), [tags, hiddenCount]);

  const handleInputChange = useCallback(
    (e: ChangeEvent<HTMLInputElement>) => {
      if (selectedTagIds.size > 0) {
        removeSelectedTags();
      }
      setInputValue(e.target.value);
      setIsOpen(true);
    },
    [setInputValue, setIsOpen, selectedTagIds.size, removeSelectedTags]
  );

  const handleInputFocus = useCallback(
    (e: FocusEvent<HTMLInputElement>) => {
      const cameFromInside = containerRef.current?.contains(e.relatedTarget as Node);
      if (!cameFromInside) {
        setIsOpen(true);
      }
    },
    [setIsOpen]
  );

  const handleInputBlur = useCallback(() => {
    if (hasFocusedTag) return;
    setIsOpen(false);
    submit();
  }, [hasFocusedTag, setIsOpen, submit]);

  const handleRecentSelect = useCallback(
    (index: number) => {
      const rs = recentSearches[index];
      if (!rs) return;
      applyRecentSearch(rs);
    },
    [recentSearches, applyRecentSearch]
  );

  const handleKeyDown = useCallback(
    (e: KeyboardEvent<HTMLInputElement>) => {
      const input = mainInputRef.current;
      const count = suggestions.length;
      const showRecent = !inputValue.trim() && tags.length === 0 && recentSearches.length > 0;

      if ((e.metaKey || e.ctrlKey) && e.key === "z") {
        e.preventDefault();
        if (e.shiftKey) {
          redo();
        } else {
          undo();
        }
        return;
      }

      if ((e.metaKey || e.ctrlKey) && e.key === "y") {
        e.preventDefault();
        redo();
        return;
      }

      if ((e.metaKey || e.ctrlKey) && e.key === "a") {
        if (tags.length > 0) {
          e.preventDefault();
          selectAllTags();
          input?.select();
        }
        return;
      }

      // Handle selection mode
      if (selectedTagIds.size > 0) {
        if (e.key === "Backspace" || e.key === "Delete") {
          e.preventDefault();
          if (inputValue) setInputValue("");
          removeSelectedTags();
          return;
        }
        if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
          clearSelection();
          return;
        }
      }

      // In recent row: left/right navigates chips, enter selects, down goes to suggestions, up goes to input
      if (activeRecentIndex >= 0 && showRecent) {
        if (e.key === "ArrowRight") {
          e.preventDefault();
          setActiveRecentIndex(Math.min(activeRecentIndex + 1, recentSearches.length - 1));
          return;
        }
        if (e.key === "ArrowLeft") {
          e.preventDefault();
          setActiveRecentIndex(Math.max(activeRecentIndex - 1, 0));
          return;
        }
        if (e.key === "ArrowDown") {
          e.preventDefault();
          if (count > 0) {
            setActiveIndex(0);
          }
          return;
        }
        if (e.key === "ArrowUp") {
          e.preventDefault();
          setActiveRecentIndex(-1);
          return;
        }
        if (e.key === "Enter") {
          e.preventDefault();
          handleRecentSelect(activeRecentIndex);
          return;
        }
        if (e.key === "Escape") {
          e.preventDefault();
          setActiveRecentIndex(-1);
          setIsOpen(false);
          input?.blur();
          return;
        }
        return;
      }

      // Arrow down
      if (e.key === "ArrowDown") {
        if (isOpen) {
          e.preventDefault();
          if (activeIndex === -1 && showRecent) {
            setActiveRecentIndex(0);
          } else if (count > 0) {
            setActiveIndex(Math.min(activeIndex + 1, count - 1));
          }
        }
        return;
      }

      // Arrow up
      if (e.key === "ArrowUp") {
        if (isOpen) {
          e.preventDefault();
          if (activeIndex === 0 && showRecent) {
            setActiveRecentIndex(0);
          } else if (activeIndex > 0) {
            setActiveIndex(activeIndex - 1);
          }
        }
        return;
      }

      // Enter
      if (e.key === "Enter") {
        e.preventDefault();
        const suggestion = isOpen ? suggestions[activeIndex] : undefined;
        if (suggestion) {
          applySuggestion(suggestion);
        } else {
          setIsOpen(false);
          submit();
        }
        return;
      }

      // Escape
      if (e.key === "Escape") {
        if (selectedTagIds.size > 0) {
          clearSelection();
        } else {
          setIsOpen(false);
          input?.blur();
        }
        return;
      }

      // Arrow left
      if (e.key === "ArrowLeft") {
        if (input?.selectionStart === 0 && tags.length > 0) {
          e.preventDefault();
          const lastTag = tags[tags.length - 1];
          navigateToTag(lastTag.id, "remove");
        }
        return;
      }

      // Backspace
      if (e.key === "Backspace" && inputValue === "" && tags.length > 0 && selectedTagIds.size === 0) {
        e.preventDefault();
        removeTag(tags[tags.length - 1].id);
        return;
      }
    },
    [
      mainInputRef,
      suggestions,
      inputValue,
      tags,
      selectedTagIds.size,
      isOpen,
      activeIndex,
      activeRecentIndex,
      recentSearches,
      setInputValue,
      setIsOpen,
      setActiveIndex,
      setActiveRecentIndex,
      selectAllTags,
      clearSelection,
      removeSelectedTags,
      removeTag,
      applySuggestion,
      undo,
      redo,
      submit,
      handleRecentSelect,
      navigateToTag,
    ]
  );

  useHotkeys(
    "meta+k",
    (keyboardEvent: KeyboardEvent) => {
      keyboardEvent.preventDefault();
      mainInputRef.current?.focus();
    },
    { enabled: !disableHotKey }
  );

  const handleContainerBlur = useCallback(
    (e: FocusEvent<HTMLDivElement>) => {
      if (!e.currentTarget.contains(e.relatedTarget) && selectedTagIds.size > 0) {
        clearSelection();
      }
    },
    [selectedTagIds.size, clearSelection]
  );

  const hasContent = tags.length > 0 || inputValue.length > 0;

  return (
    <div
      ref={containerRef}
      className={cn(
        "flex items-start gap-2 px-1 rounded-md border relative",
        "bg-emphasis-2 dark:bg-emphasis-1 transition duration-250 py-0.75",
        disabled && "opacity-50 pointer-events-none",
        className
      )}
      onClick={() => mainInputRef.current?.focus()}
      onBlur={handleContainerBlur}
    >
      {allowFreeTextSearch && (
        <span className="py-1 pl-1" title={isAiSearch ? "AI search" : undefined}>
          {isAiSearch ? (
            <Sparkles className="text-primary size-3.5 mt-0.25 shrink-0" />
          ) : (
            <Search className="text-secondary-foreground size-3.5 mt-0.25 shrink-0" />
          )}
        </span>
      )}
      <div
        ref={rowRef}
        className={cn("flex items-center gap-1 flex-nowrap flex-1 min-w-0", !allowFreeTextSearch && "pl-1")}
      >
        {hiddenCount > 0 && (
          <HiddenFiltersChip hiddenTags={hiddenTags} selectedTagIds={selectedTagIds} resource={resource} />
        )}
        {visibleTags.map((tag) => (
          <div key={tag.id} ref={measureRef(tag.id)} className="shrink-0">
            <FilterTag tag={tag} resource={resource} isSelected={selectedTagIds.has(tag.id)} />
          </div>
        ))}

        <input
          ref={mainInputRef}
          type="text"
          value={inputValue}
          onChange={handleInputChange}
          onFocus={handleInputFocus}
          onClick={() => setIsOpen(true)}
          onBlur={handleInputBlur}
          onKeyDown={handleKeyDown}
          disabled={disabled}
          placeholder={tags.length === 0 ? placeholder : ""}
          className={cn(
            "flex-1 min-w-[100px] h-6 bg-transparent text-xs outline-none",
            "placeholder:text-muted-foreground"
          )}
        />
      </div>
      {hasContent && (
        <Button
          type="button"
          variant="ghost"
          onClick={() => clearAll()}
          className="text-secondary-foreground h-6 px-1 py-1 w-fit hover:overlay-hover"
          aria-label="Clear all filters"
        >
          <X className="size-4" />
        </Button>
      )}
      {!disableHotKey && (
        <kbd className="text-secondary-foreground pointer-events-none inline-flex h-6 w-6 items-center justify-center rounded-sm px-1 font-sans text-xs font-medium select-none">
          ⌘K
        </kbd>
      )}
      <FilterSuggestions />
    </div>
  );
};

FilterSearchInput.displayName = "FilterSearchInput";

export default memo(FilterSearchInput);
