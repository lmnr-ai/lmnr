"use client";

import { usePathname } from "next/navigation";
import { useCallback, useEffect, useRef } from "react";

import { track } from "@/lib/posthog";

import { type BillInputs } from "./model";

// Events: bill_calculator:viewed (scrolled into view, once), input_changed (first
// change of each input), advanced_opened, source_clicked, cta_clicked.
export const useCalculatorTracking = (inputs: BillInputs) => {
  const path = usePathname();
  const ref = useRef<HTMLElement>(null);
  const changed = useRef(new Set<keyof BillInputs>());

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const observer = new IntersectionObserver(
      ([entry]) => {
        if (!entry.isIntersecting) return;
        track("bill_calculator", "viewed", { path });
        observer.disconnect();
      },
      { threshold: 0.3 }
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, [path]);

  const inputChanged = useCallback(
    (input: keyof BillInputs) => {
      if (changed.current.has(input)) return;
      changed.current.add(input);
      track("bill_calculator", "input_changed", { path, input });
    },
    [path]
  );

  const advancedToggled = useCallback(
    (open: boolean) => {
      if (open) track("bill_calculator", "advanced_opened", { path });
    },
    [path]
  );

  const sourceClicked = useCallback(
    (vendor: string) => track("bill_calculator", "source_clicked", { path, vendor }),
    [path]
  );

  const ctaClicked = useCallback(
    (vendor: string, plan: string) =>
      track(
        "bill_calculator",
        "cta_clicked",
        {
          path,
          cta: "book_demo",
          vendor,
          plan,
          tracesPerDay: inputs.tracesPerDay,
          turnsPerRun: inputs.turnsPerRun,
          teamSize: inputs.teamSize,
        },
        { sendInstantly: true }
      ),
    [path, inputs.tracesPerDay, inputs.turnsPerRun, inputs.teamSize]
  );

  return { ref, inputChanged, advancedToggled, sourceClicked, ctaClicked };
};
