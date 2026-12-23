import { Loader2 } from "lucide-react";

import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { type AnalysisProgress } from "@/lib/sql/analysis-stream";

interface AnalysisPreviewBarProps {
  progress: AnalysisProgress;
  onCancel: () => void;
}

/**
 * Above the results for the whole of an analysis: the rows below are a preview, filling in as
 * runs finish. Answers are saved as they finish, so the analysis keeps running if the page closes.
 */
export default function AnalysisPreviewBar({ progress, onCancel }: AnalysisPreviewBarProps) {
  const finished = progress.doneRuns + progress.failedRuns;
  const percent = progress.totalRuns > 0 ? (finished / progress.totalRuns) * 100 : 0;
  return (
    <div className="flex shrink-0 items-center gap-3 border-b px-3 py-1.5 text-xs text-muted-foreground">
      <Loader2 className="size-3.5 shrink-0 animate-spin" />
      <span className="min-w-0">
        Analyzing traces with Flow: {finished} of {progress.totalRuns} runs
        {progress.failedRuns > 0 && ` (${progress.failedRuns} failed)`}
        {progress.unanswerableRuns > 0 && `, ${progress.unanswerableRuns} with nothing to analyze`}. Questions not
        answered yet show as null. The analysis continues if you leave.
      </span>
      {/* The track is tinted: the default one doesn't show on this bar, so the fill had no end to read against. */}
      <Progress value={percent} className="h-1.5 w-32 shrink-0 bg-foreground/10" />
      <span className="shrink-0 tabular-nums">{Math.floor(percent)}%</span>
      <Button variant="outline" size="sm" className="ml-auto h-6 shrink-0 px-2 text-xs" onClick={onCancel}>
        Cancel analysis
      </Button>
    </div>
  );
}
