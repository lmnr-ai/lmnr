import { type Metric } from "@/lib/actions/alerts/metric-rule";

import { METRIC_META, UNIT_SUFFIX } from "../constants";
import { type ConditionType } from "./types";

/** Change thresholds are a percent of a baseline; value thresholds are in the metric's unit. */
export const thresholdUnit = (metric: Metric, condition: ConditionType) =>
  condition === "change" ? "%" : UNIT_SUFFIX[METRIC_META[metric].unit];
