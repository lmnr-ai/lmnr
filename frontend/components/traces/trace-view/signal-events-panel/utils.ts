import { type TraceSignal } from "@/components/traces/trace-view/store/base";

/** The worst event's severity. With several events (a per-span signal) the header
 *  speaks for the whole card, and the card is as bad as its worst event. */
export const worstSeverity = (signal: TraceSignal) =>
  signal.events.reduce((worst, e) => Math.max(worst, e.severity), 0);
