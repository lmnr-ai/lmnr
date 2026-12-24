export type EvalRow = Record<string, unknown>;

export type Evaluation = {
  id: string;
  createdAt: string;
  groupId: string;
  name: string;
  projectId: string;
  metadata: Record<string, unknown> | null;
  /** Set for evaluations from a remote run (`lmnr-cli eval run --remote`), whose evals folder can be browsed. */
  hostedMetadata?: { uploadId: string; suitePath: string; runnerModules?: string[] } | null;
  /** The eval dataset (`lmnr-cli eval dataset`) the run used, by name; its trials carry `taskVersionHash`. */
  datasetV2Id?: string | null;
  /** Whether `datasetV2Id` names a pushed dataset (runs can name one that was never pushed). */
  datasetExists?: boolean;
};

export type EvaluationGroupDay = {
  /** `YYYY-MM-DD` in the browser's time zone (the day's start instant on the wire), or `OLDER_SECTION`. */
  day: string;
  lastEvaluationCreatedAt: string;
  firstEvaluationCreatedAt: string;
  runCount: number;
};

export type EvaluationGroup = {
  groupId: string;
  lastEvaluationCreatedAt: string;
  firstEvaluationCreatedAt: string;
  runCount: number;
  /** Days with at least one run, latest first (`OLDER_SECTION` last). */
  days: EvaluationGroupDay[];
};

/** A dataset an evaluation's Trials are linked to. */
export type LinkedDataset = {
  id: string;
  name: string;
};

export type EvaluationScoreStatistics = {
  averageValue: number;
  // Exact aggregates over the raw per-Trial values so the shield respects
  // the aggregation picker. Absent when there were no scores.
  min?: number;
  max?: number;
  sum?: number;
  median?: number;
  p90?: number;
  p95?: number;
  p99?: number;
};

export type EvaluationScoreDistributionBucket = {
  lowerBound: number;
  upperBound: number;
  heights: number[];
};

export type EvaluationResultsInfo = {
  evaluation: Evaluation;
  results: Record<string, unknown>[];
  allStatistics?: Record<string, EvaluationScoreStatistics>;
  allDistributions?: Record<string, EvaluationScoreDistributionBucket[]>;
};

export type EvaluationTimeProgression = {
  timestamp: string;
  evaluationId: string;
  names: string[];
  values: string[];
  name?: string;
  metadata?: Record<string, unknown> | null;
};
