import { type Metric } from "@/lib/actions/alerts/metric-rule";

import { METRIC_META, UNIT_SUFFIX } from "../constants";
import { type ConditionType } from "./types";

/** Change and escalating thresholds are a percent of a baseline; the others are in the metric's unit. */
export const thresholdUnit = (metric: Metric, condition: ConditionType) =>
  condition === "change" || condition === "escalating" ? "%" : UNIT_SUFFIX[METRIC_META[metric].unit];
