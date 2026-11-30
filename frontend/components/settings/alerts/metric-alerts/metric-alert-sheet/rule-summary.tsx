import { type PropsWithChildren } from "react";

import { type MetricRuleInput } from "@/lib/actions/alerts/metric-rule";

import { COMPARE_TO_LABELS, METRIC_META, WINDOW_LABELS } from "../constants";
import { formatRuleValue, isPerError, lowerFirst } from "../utils";
import LevelValue from "./level-value";

const Term = ({ children }: PropsWithChildren) => <span className="font-medium text-foreground">{children}</span>;

/** The rule read as a sentence, with the parts that differ between rules stressed. */
export default function RuleSummary({ rule }: { rule: MetricRuleInput }) {
  const { warning, critical } = rule;
  const window = WINDOW_LABELS[String(rule.window.minutes)] ?? `${rule.window.minutes} minutes`;

  if (isPerError(rule.condition.type)) {
    const isNew = rule.condition.type === "new";
    return (
      <p className="text-sm leading-6 text-secondary-foreground">
        Alerts when <Term>{isNew ? "a new error" : "a known error"}</Term> fails {isNew ? "more than" : "above"}{" "}
        {warning != null && <LevelValue level="warning" value={formatRuleValue(rule, warning)} />}
        {warning != null && critical != null && " or "}
        {critical != null && <LevelValue level="critical" value={formatRuleValue(rule, critical)} />}
        {warning == null && critical == null && <span className="text-muted-foreground">a threshold you set</span>}
        {isNew ? " spans" : " of the spans it failed in its busiest window of the week before"} over the last{" "}
        <Term>{window}</Term>. Each error is checked on its own.
      </p>
    );
  }

  return (
    <p className="text-sm leading-6 text-secondary-foreground">
      Alerts when <Term>{lowerFirst(METRIC_META[rule.metric].label)}</Term>
      {rule.groupBy === "model" && " of any model"} over the last <Term>{window}</Term> goes {rule.direction ?? "above"}{" "}
      {warning != null && <LevelValue level="warning" value={formatRuleValue(rule, warning)} />}
      {warning != null && critical != null && " or "}
      {critical != null && <LevelValue level="critical" value={formatRuleValue(rule, critical)} />}
      {warning == null && critical == null && <span className="text-muted-foreground">a threshold you set</span>}
      {rule.condition.type === "change" && (
        <>
          {" "}
          of <Term>the same window {COMPARE_TO_LABELS[rule.condition.compareTo]}</Term>
        </>
      )}
      {rule.condition.type === "unusual" && (
        <>
          {" "}
          and is <Term>outside what is usual at this time of day</Term>
        </>
      )}
      .
    </p>
  );
}
