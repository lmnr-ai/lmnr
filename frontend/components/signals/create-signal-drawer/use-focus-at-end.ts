import { type RefObject, useEffect } from "react";

/**
 * Focuses `ref` with the caret after its text when `when` turns true. Not the `autoFocus` attribute: that leaves the
 * caret before the character the "Add option" input just handed over.
 */
export function useFocusAtEnd(
  ref: RefObject<HTMLInputElement | HTMLTextAreaElement | null>,
  when: boolean | undefined
) {
  useEffect(() => {
    const el = ref.current;
    if (!when || !el) return;
    el.focus();
    el.setSelectionRange(el.value.length, el.value.length);
  }, [ref, when]);
}
