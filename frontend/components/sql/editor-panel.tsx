"use client";

import { AlertCircle, ChartArea, FileJson2, Loader2, TableProperties } from "lucide-react";
import { useParams } from "next/navigation";
import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { useHotkeys } from "react-hotkeys-hook";
import { useDefaultLayout } from "react-resizable-panels";

import ChartBuilder from "@/components/chart-builder";
import AnalysisConfirmDialog from "@/components/sql/analysis-confirm-dialog";
import AnalysisPreviewBar from "@/components/sql/analysis-preview-bar";
import { isParameterUnset } from "@/components/sql/parameters";
import ParametersBar from "@/components/sql/parameters-bar";
import QueryActions from "@/components/sql/query-actions";
import ResultsTable from "@/components/sql/results-table";
import { useSqlEditorStore } from "@/components/sql/sql-editor-store";
import TemplateEditor from "@/components/sql/template-editor";
import { useResumeAnalysis } from "@/components/sql/use-resume-analysis";
import ContentRenderer from "@/components/ui/content-renderer/index";
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from "@/components/ui/resizable";
import { ElevatedSurface } from "@/components/ui/surface";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { fetchApi } from "@/lib/api/fetch-api";
import { useToast } from "@/lib/hooks/use-toast";
import { track } from "@/lib/posthog";
import {
  type AnalysisProgress as Progressed,
  type AnalysisRequired,
  callsSignal,
  followAnalysis,
  isAnalysisRequired,
  isAnalysisStream,
} from "@/lib/sql/analysis-stream";

// The stream names its analysis in its first line, and a cancel is one quick update: either taking
// this long has stalled.
const CANCEL_WAIT_MS = 15_000;

interface SqlRequest {
  controller: AbortController;
  /** It may start or attach to an analysis that aborting it would leave running. */
  mayAnalyze: boolean;
  /** Cancelled before its analysis was named: it only cancels that analysis, the panel ignores it. */
  detached: boolean;
  /** The cancel a detached request sent once the stream named its analysis. */
  cancelling?: Promise<void>;
  giveUp?: ReturnType<typeof setTimeout>;
  /** Resolves once the request is over and any cancel it sent has landed. */
  settled: Promise<void>;
  settle: () => void;
}

export default function EditorPanel() {
  const { projectId } = useParams();
  const [results, setResults] = useState<Record<string, any>[] | null>(null);
  // Template and SQL that PRODUCED the current results. `results` survives a
  // template switch (no remount on /sql/[id] nav) and the editor text keeps
  // changing, so keying storage or the chart's exported query off the selected
  // template would pair one query's SQL with another's rows.
  const [resultsTemplateId, setResultsTemplateId] = useState<string | null>(null);
  const [resultsQuery, setResultsQuery] = useState("");
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Set by a placeholder click, or by a run blocked on a missing value; opens that chip's input.
  const [focusedParameter, setFocusedParameter] = useState<string | null>(null);
  // A query with `signal()` that has traces left to analyze, waiting for the user to accept the cost.
  const [pendingAnalysis, setPendingAnalysis] = useState<AnalysisRequired | null>(null);
  const [analysis, setAnalysis] = useState<Progressed | null>(null);
  // The results are a running analysis' preview: rows answered so far, the rest null.
  const previewing = isLoading && analysis !== null;
  // Set only when the editor opened it, so closing drops the caret back where the click landed.
  const returnEditorFocusRef = useRef<(() => void) | null>(null);
  // The request the panel shows; starting another, or opening another query, aborts it.
  const requestRef = useRef<SqlRequest | null>(null);
  // Settles once every detached request is over. A new request waits for it, so it never attaches
  // to an analysis that is about to be cancelled.
  const settlingRef = useRef<Promise<unknown>>(Promise.resolve());
  // `results` hold a preview's partial rows, which must never outlive their request.
  const previewShownRef = useRef(false);
  // Runs started on this page, so a resume found before one doesn't fire after it.
  const runsRef = useRef(0);
  const { toast } = useToast();

  const { template, getFormattedParameters, parameters, parameterConflicts, onChange, flushQuerySave } =
    useSqlEditorStore((state) => ({
      template: state.currentTemplate,
      getFormattedParameters: state.getFormattedParameters,
      parameters: state.parameters,
      parameterConflicts: state.parameterConflicts,
      onChange: state.setParameterValue,
      flushQuerySave: state.flushQuerySave,
    }));

  // One split for every query: the editor/results ratio is a workspace preference, not per query.
  const { defaultLayout, onLayoutChanged } = useDefaultLayout({ id: "sql-editor-layout" });

  const hasResults = results !== null && results.length > 0;

  const revealParameter = useCallback((name: string, returnFocus: () => void) => {
    returnEditorFocusRef.current = returnFocus;
    setFocusedParameter(name);
  }, []);

  const handleParameterEditClosed = useCallback(() => {
    setFocusedParameter(null);
    const returnFocus = returnEditorFocusRef.current;
    returnEditorFocusRef.current = null;
    returnFocus?.();
    return returnFocus !== null;
  }, []);

  // The stream stays open either way: it ends `cancelled`, or keeps showing a cancel that failed.
  const cancelAnalysis = useCallback(
    async (id: string) => {
      // Bounded: new runs wait for a detached request's cancel to land.
      const { error } = await fetchApi(`/api/projects/${projectId}/sql/analyses/${id}/cancel`, {
        method: "POST",
        signal: AbortSignal.timeout(CANCEL_WAIT_MS),
      });
      if (error !== null) toast({ title: "Couldn't cancel the analysis", description: error, variant: "destructive" });
    },
    [projectId, toast]
  );

  const cancelQuery = useCallback(() => {
    if (analysis) {
      void cancelAnalysis(analysis.id);
      return;
    }
    const request = requestRef.current;
    if (!request) return;
    // A `run` request starts its analysis before the stream names it, and a `plan` one may attach
    // to a running one; aborting either leaves the analysis running. Detach it instead: it cancels
    // the analysis once named, drops any other answer, and gives up if the stream stays silent.
    if (request.mayAnalyze) {
      request.detached = true;
      // Bounds how long new requests wait for the stream to name the analysis. Once the cancel is
      // sent they wait for it to land: released earlier, one could attach to what it stops.
      request.giveUp = setTimeout(() => {
        request.controller.abort();
        request.settle();
        toast({
          title: "Couldn't cancel the analysis",
          description: "The server didn't name it in time. If it started, run the query again to follow or cancel it.",
          variant: "destructive",
        });
      }, CANCEL_WAIT_MS);
      settlingRef.current = Promise.all([settlingRef.current, request.settled]);
    } else {
      request.controller.abort();
    }
    requestRef.current = null;
    setIsLoading(false);
    setAnalysis(null);
    toast({ title: "Query cancelled." });
  }, [toast, analysis, cancelAnalysis]);

  const runQuery = useCallback(
    async (mode: "plan" | "run") => {
      const query = template?.query?.trim();
      if (!query) {
        toast({
          title: "No query to execute",
          description: "Please enter a SQL query first.",
          variant: "destructive",
        });
        return;
      }

      // ClickHouse would answer `Code: 456, Substitution 'x' is not set`, naming nothing actionable.
      const unset = parameters.filter(isParameterUnset);
      if (unset.length > 0) {
        const names = unset.map((parameter) => parameter.name);
        toast({
          title: names.length === 1 ? `${names[0]} has no value` : `${names.length} parameters have no value`,
          description: `Set ${names.join(", ")} before running the query.`,
          variant: "destructive",
        });
        // The toast names all of them; open the first so there's somewhere to start typing.
        setFocusedParameter(names[0]);
        return;
      }

      // Running is an explicit checkpoint — persist whatever the debounce is still holding.
      void flushQuerySave();

      requestRef.current?.controller.abort();

      const controller = new AbortController();
      let settle = () => {};
      const settled = new Promise<void>((resolve) => (settle = resolve));
      // Until its fetch starts, a request has no analysis to leave running: Cancel just aborts it.
      const request: SqlRequest = { controller, mayAnalyze: false, detached: false, settled, settle };
      requestRef.current = request;
      // An aborted request's preview is partial: never shown as this request's result.
      if (previewShownRef.current) {
        previewShownRef.current = false;
        setResults(null);
      }
      runsRef.current += 1;
      setIsLoading(true);
      setError(null);
      setAnalysis(null);

      // Read now, with the query: the wait below must not pick up values edited after Run.
      const formattedParameters = getFormattedParameters();

      try {
        await settlingRef.current;
        if (controller.signal.aborted) return;
        request.mayAnalyze = mode === "run" || callsSignal(query);
        const response = await fetch(`/api/projects/${projectId}/sql`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ query, parameters: formattedParameters, signalAnalysis: mode }),
          signal: controller.signal,
        });

        if (!isAnalysisStream(response)) {
          // No analysis to wait for: Cancel aborts from here on.
          request.mayAnalyze = false;
          if (request.detached) {
            controller.abort();
            return;
          }
        }

        if (response.status === 409) {
          const body = await response.json().catch(() => null);
          if (isAnalysisRequired(body)) {
            setPendingAnalysis(body);
            return;
          }
          throw new Error(body?.error ?? "Failed to execute query");
        }

        if (!response.ok) {
          let error;
          try {
            const data = await response.json();
            error = data?.error;
          } catch {
            try {
              error = await response.text();
            } catch {
              error = response.statusText !== "" ? response.statusText : "Failed to execute query";
            }
          }
          throw new Error(error);
        }

        const stream = isAnalysisStream(response) ? response.body : null;
        // The previous query's rows must not show under this analysis' bar.
        if (stream && !request.detached) setResults(null);
        const data = stream
          ? await followAnalysis(stream, {
              onProgress: (progress) => {
                if (request.detached) {
                  if (!request.cancelling) {
                    clearTimeout(request.giveUp);
                    request.cancelling = cancelAnalysis(progress.id).finally(() => controller.abort());
                  }
                  return;
                }
                setAnalysis(progress);
              },
              onPreview: (rows) => {
                if (request.detached) return;
                previewShownRef.current = true;
                setResults(rows);
                setResultsTemplateId(template?.id ?? null);
                setResultsQuery(query);
              },
              onUnfinished: (status) =>
                !request.detached &&
                toast({ title: `Analysis ${status}`, description: "Questions without an answer read as null." }),
              onUnanswerable: (runs) =>
                !request.detached &&
                toast({
                  title: `${runs} ${runs === 1 ? "run" : "runs"} found nothing to analyze`,
                  description:
                    "A trace with no LLM calls can't be analyzed. Its answers read as null and are not retried.",
                }),
            })
          : await response.json();
        if (request.detached) return;

        previewShownRef.current = false;
        setResults(Array.isArray(data) ? data : []);
        setResultsTemplateId(template?.id ?? null);
        setResultsQuery(query);
        track("sql_editor", "query_executed");
      } catch (err) {
        // An aborted body read can surface as a parse error, not an `AbortError`.
        if (controller.signal.aborted) {
          return;
        }
        if (request.detached) {
          const description = err instanceof Error ? err.message : undefined;
          toast({ title: "Couldn't cancel the analysis", description, variant: "destructive" });
          return;
        }

        setError(err instanceof Error ? err.message : "An unexpected error occurred while executing the query.");
        previewShownRef.current = false;
        setResults([]);
      } finally {
        void (request.cancelling ?? Promise.resolve()).then(() => {
          clearTimeout(request.giveUp);
          request.settle();
        });
        if (requestRef.current === request) {
          requestRef.current = null;
          setIsLoading(false);
          setAnalysis(null);
        }
      }
    },
    [
      projectId,
      template?.query,
      template?.id,
      toast,
      parameters,
      getFormattedParameters,
      flushQuerySave,
      cancelAnalysis,
    ]
  );

  const executeQuery = useCallback(() => runQuery("plan"), [runQuery]);

  // The panel stays mounted across queries: a request's rows, progress and errors belong to the
  // query it ran. Declared before the resume hook, which must see the old request gone.
  const templateId = template?.id;
  useEffect(() => {
    const request = requestRef.current;
    if (!request) return;
    // Like leaving the page: an analysis it follows keeps running, and coming back resumes it.
    request.controller.abort();
    requestRef.current = null;
    if (previewShownRef.current) {
      previewShownRef.current = false;
      setResults(null);
    }
    setIsLoading(false);
    setAnalysis(null);
  }, [templateId]);

  useResumeAnalysis({
    projectId: String(projectId),
    templateId: template?.id,
    getQuery: () => template?.query,
    getParameters: getFormattedParameters,
    resume: executeQuery,
    isBusy: () => requestRef.current !== null,
    getRunCount: () => runsRef.current,
  });

  useHotkeys("meta+enter,ctrl+enter", executeQuery, {
    enableOnFormTags: ["input"],
    enableOnContentEditable: true,
  });

  const renderContent = useCallback(
    ({
      success,
      default: defaultContent,
      loadingText = "Executing query...",
    }: {
      success: ReactNode;
      default: ReactNode;
      loadingText?: string;
    }) => {
      if (previewing && results === null) {
        return (
          <div className="flex flex-1 items-center justify-center text-sm text-muted-foreground">
            The rows show here as traces are analyzed.
          </div>
        );
      }

      if (isLoading && !previewing) {
        return (
          <div className="flex flex-1 flex-col items-center justify-center gap-2 text-muted-foreground">
            <Loader2 className="size-5 animate-spin" />
            <p className="text-sm">{loadingText}</p>
          </div>
        );
      }

      if (error) {
        return (
          <div className="flex flex-1 items-start justify-center gap-2 overflow-auto p-4 text-destructive-text">
            <AlertCircle className="mt-0.5 size-4 shrink-0" />
            <div className="whitespace-pre-wrap text-sm">{error}</div>
          </div>
        );
      }

      if (hasResults) {
        return success;
      }

      if (results !== null && results.length === 0) {
        return (
          <div className="flex w-full flex-1 items-center justify-center text-sm text-muted-foreground">
            {previewing
              ? "No rows yet. The results update as traces are analyzed."
              : "Query executed successfully but returned no results"}
          </div>
        );
      }

      return defaultContent;
    },
    [isLoading, error, hasResults, results, previewing]
  );

  const emptyState = (icon: ReactNode, text: string) => (
    <div className="flex flex-1 flex-col items-center justify-center gap-2 text-muted-foreground">
      {icon}
      <p className="text-sm">{text}</p>
    </div>
  );

  return (
    <ElevatedSurface className="flex h-full min-h-0 w-full flex-col overflow-hidden rounded-xl border">
      <AnalysisConfirmDialog
        pending={pendingAnalysis}
        onCancel={() => setPendingAnalysis(null)}
        onConfirm={() => {
          setPendingAnalysis(null);
          void runQuery("run");
        }}
      />
      <ResizablePanelGroup
        id="sql-editor-panels"
        orientation="vertical"
        defaultLayout={defaultLayout}
        onLayoutChanged={onLayoutChanged}
      >
        <ResizablePanel id="sql-editor-query" className="flex min-h-0 min-w-0 flex-col" defaultSize={40} minSize={20}>
          <TemplateEditor
            onRevealParameter={revealParameter}
            actions={
              <QueryActions
                query={template?.query || ""}
                templateId={template?.id}
                // Exports to a dataset or queue write these rows, so not a preview's partial ones.
                results={previewing ? null : results}
                isLoading={isLoading}
                onRun={executeQuery}
                onCancel={cancelQuery}
              />
            }
          />
        </ResizablePanel>
        <ResizableHandle className="z-30" withHandle />
        <ResizablePanel id="sql-editor-results" className="flex min-h-0 min-w-0 flex-col" defaultSize={60} minSize={20}>
          <Tabs className="flex h-full min-h-0 flex-col gap-0" defaultValue="table">
            {/* Not flex-wrap: line breaking uses unshrunk sizes, so it would bump the whole chip group
                to a second line instead of letting it narrow and wrap its own chips. */}
            <div className="flex min-h-12 shrink-0 items-center gap-3 border-b px-2 py-1.5">
              <TabsList className="shrink-0 bg-surface-up-2">
                <TabsTrigger value="table">
                  <TableProperties />
                  <span>Table</span>
                </TabsTrigger>
                <TabsTrigger value="json">
                  <FileJson2 />
                  <span>JSON</span>
                </TabsTrigger>
                <TabsTrigger value="chart">
                  <ChartArea />
                  <span>Chart</span>
                </TabsTrigger>
              </TabsList>
              {results !== null && (!isLoading || previewing) && !error && (
                <span className="shrink-0 whitespace-nowrap text-xs text-muted-foreground">
                  {results.length} {results.length === 1 ? "row" : "rows"}
                  {previewing && " so far"}
                </span>
              )}
              {/* Right-anchored so the row count appearing after a run doesn't shift the chips. */}
              <ParametersBar
                className="ml-auto"
                parameters={parameters}
                onChange={onChange}
                conflicts={parameterConflicts}
                focusedParameter={focusedParameter}
                onFocusedParameterHandled={handleParameterEditClosed}
              />
            </div>

            {analysis && previewing && <AnalysisPreviewBar progress={analysis} onCancel={cancelQuery} />}

            <TabsContent asChild value="table">
              <div className="flex min-h-0 flex-1 overflow-hidden">
                {renderContent({
                  success: (
                    <ResultsTable
                      results={results || []}
                      storageKey={`sql-results-column-sizing-${projectId}-${resultsTemplateId ?? "draft"}`}
                    />
                  ),
                  default: emptyState(
                    <TableProperties className="size-5 opacity-60" />,
                    "Run the query to see table results"
                  ),
                })}
              </div>
            </TabsContent>

            <TabsContent asChild value="json">
              <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
                {renderContent({
                  success: (
                    <ContentRenderer
                      className="border-none"
                      readOnly
                      value={JSON.stringify(results, null, 2)}
                      defaultMode="json"
                    />
                  ),
                  loadingText: "Processing results...",
                  default: emptyState(<FileJson2 className="size-5 opacity-60" />, "Run the query to see raw JSON"),
                })}
              </div>
            </TabsContent>

            <TabsContent asChild value="chart">
              <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
                {renderContent({
                  // Not from a preview: its unanswered nulls type a bool or number column as a string,
                  // and the chart's saved axes would be replaced for good.
                  success: previewing ? (
                    emptyState(
                      <ChartArea className="size-5 opacity-60" />,
                      "The chart is drawn when the analysis finishes."
                    )
                  ) : (
                    <ChartBuilder
                      query={resultsQuery}
                      data={results || []}
                      storageKey={resultsTemplateId ?? undefined}
                    />
                  ),
                  loadingText: "Generating chart...",
                  default: emptyState(<ChartArea className="size-5 opacity-60" />, "Run the query to build a chart"),
                })}
              </div>
            </TabsContent>
          </Tabs>
        </ResizablePanel>
      </ResizablePanelGroup>
    </ElevatedSurface>
  );
}
