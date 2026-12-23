import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { type AnalysisRequired } from "@/lib/sql/analysis-stream";

interface AnalysisConfirmDialogProps {
  pending: AnalysisRequired | null;
  onCancel: () => void;
  onConfirm: () => void;
}

/** Asks before a query's `signal()` questions are analyzed: the trace count, then a short hint. */
export default function AnalysisConfirmDialog({ pending, onCancel, onConfirm }: AnalysisConfirmDialogProps) {
  const traces = pending?.tracesToAnalyze ?? 0;
  return (
    <AlertDialog open={pending !== null} onOpenChange={(open) => !open && onCancel()}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle className="text-xl">
            {traces} {traces === 1 ? "trace" : "traces"} will be analyzed with Flow
          </AlertDialogTitle>
          <AlertDialogDescription className="text-xs">
            Billed per trace. Only traces without a saved answer are analyzed, so running this query again is instant.
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>Cancel</AlertDialogCancel>
          <AlertDialogAction onClick={onConfirm}>Analyze</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
