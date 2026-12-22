import { clamp, has } from "lodash";
import { createContext, useContext } from "react";
import { type StoreApi } from "zustand";
import { useStoreWithEqualityFn } from "zustand/traditional";

import { SPAN_KEYS } from "@/lib/lang-graph/types";
import { type SpanType } from "@/lib/traces/types";

import type { TraceViewSpan, TranscriptListEntry } from "./types";
import {
  buildTranscriptListEntries,
  computePathInfoMap,
  computeSubagentGroups,
  type CondensedSubagentGroup,
  type CondensedTimelineData,
  transformSpansToCondensedTimeline,
  transformSpansToTree,
  type TreeSpan,
} from "./utils";

export const MAX_ZOOM = 25;
export const MIN_ZOOM = 1;
export const ZOOM_INCREMENT = 0.5;

export type {
  TraceViewListSpan,
  TraceViewSpan,
  TranscriptGroupInput,
  TranscriptGroupSpan,
  TranscriptListGroup,
} from "./types";

export type TraceViewTrace = {
  id: string;
  startTime: string;
  endTime: string;
  inputTokens: number;
  outputTokens: number;
  totalTokens: number;
  cacheReadInputTokens?: number;
  cacheCreationInputTokens?: number;
  reasoningTokens?: number;
  inputCost: number;
  outputCost: number;
  totalCost: number;
  metadata: string;
  status: string;
  traceType: string;
  topSpanName?: string | null;
  topSpanType?: SpanType | null;
  visibility: "public" | "private";
  hasBrowserSession: boolean;
  sessionId?: string;
  userId?: string;
  // Ingestion-time-extracted agent task (traces_v0.agent_input).
  agentInput?: string | null;
};

export type TraceSignalClusterNode = {
  id: string;
  name: string;
  level: number;
};

// Client-safe mirror of the server-only TraceSignalEvent in lib/actions/signals/trace.ts;
// kept in sync manually since that module can't be imported into client code.
export type TraceSignalEvent = {
  id: string;
  signalId: string;
  traceId: string;
  payload: string;
  severity: number;
  leafClusters: TraceSignalClusterNode[];
};

export type TraceSignal = {
  signalId: string;
  signalName: string;
  prompt: string;
  schemaFields: Array<{ name: string; type: string; description?: string }>;
  events: TraceSignalEvent[];
};

interface BaseTraceViewState {
  trace?: TraceViewTrace;
  isTraceLoading: boolean;
  traceError?: string;
  spans: TraceViewSpan[];
  isSpansLoading: boolean;
  spansError?: string;
  selectedSpan?: TraceViewSpan;
  browserSession: boolean;
  langGraph: boolean;
  sessionTime?: number;
  sessionStartTime?: number;
  tab: "tree" | "transcript" | "trajectory" | "custom";
  hasBrowserSession: boolean;
  showTreeContent: boolean;
  condensedTimelineEnabled: boolean;
  condensedTimelineVisibleSpanIds: Set<string>;
  condensedTimelineZoom: number;
  isCostHeatmapVisible: boolean;

  // Absolute ms time range covered by rows currently visible in the active
  // transcript/tree virtualizer. Drives the scroll indicator in the condensed
  // timeline. Undefined when no view is reporting.
  scrollStartTime?: number;
  scrollEndTime?: number;

  // Panel visibility
  spanPanelOpen: boolean;
  signalsPanelOpen: boolean;

  // True while a react-resizable-panels handle is being dragged. The custom-view
  // iframe reads this to go pointer-transparent so it can't swallow the drag's
  // pointer events (the library listens on document and has no drag-state hook).
  isResizing: boolean;

  // Signal data for the signal events panel
  traceSignals: TraceSignal[];
  isTraceSignalsLoading: boolean;
  activeSignalTabId: string | null;

  // Which fetch's findings the panel has already offered itself for, so a
  // revalidation doesn't reopen a panel the user closed. Keyed rather than
  // derived from `traceSignals` being empty: an unkeyed `TraceView` keeps one
  // store across a trace swap (only `TraceViewSidePanel` keys by trace id), and
  // a warm SWR cache hands over the next trace's list without ever passing
  // through empty.
  signalsOfferedFor: string | null;

  // Set once at store creation. When signal data arrives via fetch, the Header
  // checks this value to pick the correct default tab.
  initialSignalId?: string;

  initialSearch: string;

  // Layout options
  isAlwaysSelectSpan: boolean;
  /** The page reopens this trace and its span from the URL, so views keep tabs and message links there. */
  urlState: boolean;

  // Transcript mode: IDs of groups the user has expanded
  transcriptExpandedGroups: Set<string>;
  /** Rows open in the trajectory. Its list unmounts them as they scroll away, so they cannot keep this themselves. */
  trajectoryOpenRows: Set<string>;

  /** One-shot scroll request: timeline click → transcript scrolls to group header. */
  scrollToGroupId: string | null;

  /** Keys the span view: bumped after a view writes a message link (`#input-N`), so it remounts and lands there. */
  messageLinkNonce: number;
}

interface BaseTraceViewActions {
  setTrace: (trace?: TraceViewTrace | ((prevTrace?: TraceViewTrace) => TraceViewTrace | undefined)) => void;
  setTraceError: (error?: string) => void;
  setSpans: (spans: TraceViewSpan[] | ((prevSpans: TraceViewSpan[]) => TraceViewSpan[])) => void;
  setSpansError: (error?: string) => void;
  setIsTraceLoading: (isTraceLoading: boolean) => void;
  setIsSpansLoading: (isSpansLoading: boolean) => void;
  setSelectedSpan: (span?: TraceViewSpan) => void;
  selectSpanById: (spanId: string) => void;
  setBrowserSession: (browserSession: boolean) => void;
  setLangGraph: (langGraph: boolean) => void;
  setSessionTime: (time?: number) => void;
  setSessionStartTime: (time?: number) => void;
  setTab: (tab: BaseTraceViewState["tab"]) => void;
  setHasBrowserSession: (hasBrowserSession: boolean) => void;
  toggleCollapse: (spanId: string) => void;
  updateTraceVisibility: (visibility: "private" | "public") => void;
  setShowTreeContent: (show: boolean) => void;
  incrementSessionTime: (increment: number, maxTime: number) => boolean;

  setCondensedTimelineEnabled: (enabled: boolean) => void;
  setCondensedTimelineVisibleSpanIds: (ids: Set<string>) => void;
  clearCondensedTimelineSelection: () => void;
  setCondensedTimelineZoom: (zoom: number) => void;
  setIsCostHeatmapVisible: (visible: boolean) => void;
  selectMaxSpanCost: () => number;
  setScrollTimeRange: (start?: number, end?: number) => void;

  // Panel visibility actions
  setSpanPanelOpen: (open: boolean) => void;
  setSignalsPanelOpen: (open: boolean) => void;
  setIsResizing: (isResizing: boolean) => void;

  // Signal data actions
  setTraceSignals: (signals: TraceSignal[], sourceKey: string, preferredSignalId?: string) => void;
  setIsTraceSignalsLoading: (loading: boolean) => void;
  setActiveSignalTabId: (id: string | null) => void;

  toggleTranscriptGroup: (groupId: string) => void;
  toggleTrajectoryRow: (key: string) => void;
  requestScrollToGroup: (groupId: string) => void;
  consumeScrollToGroup: () => void;
  bumpMessageLink: () => void;

  getTreeSpans: () => TreeSpan[];
  getCondensedTimelineData: () => CondensedTimelineData;
  getCondensedSubagentGroups: () => CondensedSubagentGroup[];
  getTranscriptListData: () => TranscriptListEntry[];
  getHasLangGraph: () => boolean;
}

export type BaseTraceViewStore = BaseTraceViewState & BaseTraceViewActions;

export function createBaseTraceViewSlice<T extends BaseTraceViewStore>(
  set: (partial: T | Partial<T> | ((state: T) => T | Partial<T>)) => void,
  get: () => T,
  options?: {
    initialTrace?: TraceViewTrace;
    initialSpans?: TraceViewSpan[];
    isAlwaysSelectSpan?: boolean;
    initialSignalId?: string;
    initialSearch?: string;
    urlState?: boolean;
  }
): BaseTraceViewStore {
  return {
    trace: options?.initialTrace,
    isTraceLoading: false,
    traceError: undefined,
    spans: (options?.initialSpans ?? []).map((span) => ({ ...span, collapsed: false })),
    isSpansLoading: false,
    spansError: undefined,
    selectedSpan: undefined,
    browserSession: options?.initialTrace?.hasBrowserSession || false,
    sessionTime: undefined,
    sessionStartTime: undefined,
    tab: "trajectory",
    langGraph: false,
    hasBrowserSession: options?.initialTrace?.hasBrowserSession || false,
    showTreeContent: true,
    condensedTimelineEnabled: true,
    condensedTimelineVisibleSpanIds: new Set(),
    condensedTimelineZoom: 1,
    isCostHeatmapVisible: false,
    scrollStartTime: undefined,
    scrollEndTime: undefined,

    // Panel visibility defaults
    // spanPanelOpen is intentionally false — in the dynamic (drawer) layout we keep the
    // span panel closed until the user selects a span. In the full-width trace page the
    // panel is driven by isAlwaysSelectSpan instead.
    spanPanelOpen: false,
    signalsPanelOpen: false,
    isResizing: false,

    // Signal data defaults
    traceSignals: [],
    isTraceSignalsLoading: false,
    activeSignalTabId: null,
    signalsOfferedFor: null,
    initialSignalId: options?.initialSignalId,
    initialSearch: options?.initialSearch ?? "",

    // Layout options
    isAlwaysSelectSpan: options?.isAlwaysSelectSpan ?? false,
    urlState: options?.urlState ?? false,

    // Transcript mode: IDs of groups the user has expanded (all collapsed by default)
    transcriptExpandedGroups: new Set<string>(),
    trajectoryOpenRows: new Set<string>(),
    scrollToGroupId: null,
    messageLinkNonce: 0,

    setHasBrowserSession: (hasBrowserSession: boolean) => set({ hasBrowserSession } as Partial<T>),
    setIsResizing: (isResizing: boolean) => set({ isResizing } as Partial<T>),
    setTrace: (trace) => {
      if (typeof trace === "function") {
        const prevTrace = get().trace;
        const newTrace = trace(prevTrace);
        set({ trace: newTrace } as Partial<T>);
      } else {
        set({ trace } as Partial<T>);
      }
    },
    setTraceError: (traceError) => set({ traceError } as Partial<T>),
    setSpansError: (spansError) => set({ spansError } as Partial<T>),
    updateTraceVisibility: (visibility) => {
      get().setTrace((trace) => {
        if (trace) {
          return { ...trace, visibility };
        }
        return trace;
      });
    },
    setSpans: (spans) => {
      if (typeof spans === "function") {
        const prevSpans = get().spans;
        const newSpans = spans(prevSpans);
        set({ spans: newSpans } as Partial<T>);
      } else {
        set({ spans: spans.map((s) => ({ ...s, collapsed: false })) } as Partial<T>);
      }
    },
    getTreeSpans: () => {
      const { spans, condensedTimelineVisibleSpanIds } = get();

      const filteredSpans =
        condensedTimelineVisibleSpanIds.size === 0
          ? spans
          : spans.filter((s) => condensedTimelineVisibleSpanIds.has(s.spanId));

      const pathInfoMap = computePathInfoMap(filteredSpans);
      return transformSpansToTree(filteredSpans, pathInfoMap);
    },
    getTranscriptListData: () => {
      const { spans, condensedTimelineVisibleSpanIds } = get();
      return buildTranscriptListEntries(spans, condensedTimelineVisibleSpanIds);
    },
    getCondensedSubagentGroups: () => computeSubagentGroups(get().spans),

    toggleTranscriptGroup: (groupId: string) => {
      const prev = get().transcriptExpandedGroups;
      const next = new Set(prev);
      if (next.has(groupId)) {
        next.delete(groupId);
      } else {
        next.add(groupId);
      }
      set({ transcriptExpandedGroups: next } as Partial<T>);
    },

    toggleTrajectoryRow: (key: string) => {
      const next = new Set(get().trajectoryOpenRows);
      if (!next.delete(key)) next.add(key);
      set({ trajectoryOpenRows: next } as Partial<T>);
    },

    requestScrollToGroup: (groupId: string) => set({ scrollToGroupId: groupId } as Partial<T>),
    bumpMessageLink: () => set({ messageLinkNonce: get().messageLinkNonce + 1 } as Partial<T>),
    consumeScrollToGroup: () => {
      if (get().scrollToGroupId !== null) set({ scrollToGroupId: null } as Partial<T>);
    },

    setSelectedSpan: (span) => set({ selectedSpan: span, spanPanelOpen: !!span } as Partial<T>),
    selectSpanById: (spanId: string) => {
      const span = get().spans.find((s) => s.spanId === spanId);
      if (span && !span.pending) {
        const spanMap = new Map(get().spans.map((s) => [s.spanId, s]));
        const ancestorIds = new Set<string>();
        let currentId = span.parentSpanId;
        while (currentId) {
          ancestorIds.add(currentId);
          const parent = spanMap.get(currentId);
          currentId = parent?.parentSpanId;
        }

        if (ancestorIds.size > 0) {
          get().setSpans((prevSpans) =>
            prevSpans.map((s) => (ancestorIds.has(s.spanId) && s.collapsed ? { ...s, collapsed: false } : s))
          );
        }

        get().setSelectedSpan(span);
      }
    },
    setSessionTime: (sessionTime) => set({ sessionTime } as Partial<T>),
    setSessionStartTime: (sessionStartTime) => set({ sessionStartTime } as Partial<T>),
    setIsTraceLoading: (isTraceLoading) => set({ isTraceLoading } as Partial<T>),
    setIsSpansLoading: (isSpansLoading) => set({ isSpansLoading } as Partial<T>),
    setLangGraph: (langGraph: boolean) => set({ langGraph } as Partial<T>),
    setTab: (tab) => set({ tab } as Partial<T>),
    incrementSessionTime: (increment: number, maxTime: number) => {
      const currentTime = get().sessionTime || 0;
      const newTime = Math.min(currentTime + increment, maxTime);
      set({ sessionTime: newTime } as Partial<T>);
      return newTime >= maxTime;
    },
    setShowTreeContent: (showTreeContent: boolean) => set({ showTreeContent } as Partial<T>),
    setCondensedTimelineEnabled: (enabled: boolean) => set({ condensedTimelineEnabled: enabled } as Partial<T>),
    setCondensedTimelineVisibleSpanIds: (ids: Set<string>) =>
      set({ condensedTimelineVisibleSpanIds: ids } as Partial<T>),
    clearCondensedTimelineSelection: () => set({ condensedTimelineVisibleSpanIds: new Set() } as Partial<T>),
    setCondensedTimelineZoom: (zoom) => {
      set({ condensedTimelineZoom: clamp(zoom, MIN_ZOOM, MAX_ZOOM) } as Partial<T>);
    },
    setIsCostHeatmapVisible: (visible: boolean) => set({ isCostHeatmapVisible: visible } as Partial<T>),
    setScrollTimeRange: (start, end) => set({ scrollStartTime: start, scrollEndTime: end } as Partial<T>),
    selectMaxSpanCost: () => {
      const spans = get().spans;
      let max = 0;
      for (const span of spans) {
        if (span.totalCost > max) {
          max = span.totalCost;
        }
      }
      return max;
    },
    getCondensedTimelineData: () => transformSpansToCondensedTimeline(get().spans),
    setBrowserSession: (browserSession: boolean) => set({ browserSession } as Partial<T>),
    toggleCollapse: (spanId: string) => {
      get().setSpans((spans) =>
        spans.map((span) => (span.spanId === spanId ? { ...span, collapsed: !span.collapsed } : span))
      );
    },
    getHasLangGraph: () =>
      !!get().spans.find(
        (s) => s.attributes && has(s.attributes, SPAN_KEYS.NODES) && has(s.attributes, SPAN_KEYS.EDGES)
      ),

    // Panel visibility actions
    setSpanPanelOpen: (open: boolean) => set({ spanPanelOpen: open } as Partial<T>),
    setSignalsPanelOpen: (open: boolean) => set({ signalsPanelOpen: open } as Partial<T>),

    // Signal data actions
    // Findings offer the panel once per `sourceKey` (one fetch, so one trace), on
    // the tab the caller prefers. After that the open state and the active tab are
    // the user's: the fetch revalidates, and returning the same findings must not
    // reopen a panel they closed. Keying on the fetch rather than on the list
    // having been empty is what gives the NEXT trace its own first look — a store
    // outlives a trace swap under an unkeyed `TraceView`, and a warm SWR cache
    // replaces the list without it ever passing through empty.
    // An empty result offers nothing and leaves the key alone, so the panel still
    // gets its look when that trace's findings arrive.
    setTraceSignals: (signals: TraceSignal[], sourceKey: string, preferredSignalId?: string) =>
      set((state) => {
        const isFirstLook = signals.length > 0 && state.signalsOfferedFor !== sourceKey;
        if (!isFirstLook) return { traceSignals: signals } as Partial<T>;
        return {
          traceSignals: signals,
          signalsOfferedFor: sourceKey,
          signalsPanelOpen: true,
          activeSignalTabId: preferredSignalId ?? signals[0].signalId,
        } as Partial<T>;
      }),
    setIsTraceSignalsLoading: (loading: boolean) => set({ isTraceSignalsLoading: loading } as Partial<T>),
    setActiveSignalTabId: (id: string | null) => set({ activeSignalTabId: id } as Partial<T>),
  };
}

export const TraceViewContext = createContext<StoreApi<BaseTraceViewStore> | undefined>(undefined);

/** Off outside a trace view (e.g. the session view's span panel). Set once per store, so no subscription. */
export const useUrlState = () => useContext(TraceViewContext)?.getState().urlState ?? false;

export const useTraceViewBaseStore = <T>(
  selector: (store: BaseTraceViewStore) => T,
  equalityFn?: (a: T, b: T) => boolean
): T => {
  const store = useContext(TraceViewContext);
  if (!store) {
    throw new Error("useTraceViewContext must be used within a TraceViewContext provider");
  }
  return useStoreWithEqualityFn(store, selector, equalityFn);
};
