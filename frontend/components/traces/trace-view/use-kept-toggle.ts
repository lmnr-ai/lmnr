import { createContext, useCallback, useContext, useState } from "react";

/** What is open in a virtual list, by key. Its rows unmount as they scroll away, and forget their own state. */
export const KeptTogglesContext = createContext<Map<string, boolean> | null>(null);

/** An open/closed state that survives its row unmounting, given a key and a list that provides the context. */
export const useKeptToggle = (key?: string) => {
  const kept = useContext(KeptTogglesContext);
  const [open, setOpen] = useState(() => (key !== undefined && kept?.get(key)) || false);
  const toggle = useCallback(() => {
    if (key !== undefined) kept?.set(key, !open);
    setOpen(!open);
  }, [key, kept, open]);
  return [open, toggle] as const;
};
