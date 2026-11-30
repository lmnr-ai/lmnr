import { Fragment, type PropsWithChildren } from "react";

import { ALERT_TYPE, SEVERITY_LEVEL } from "@/lib/actions/alerts/types";

import SeverityValue from "./severity-value";
import { type AlertFormValues } from "./types";
import { coversEverySeverity, sortSeverities } from "./utils";

const Term = ({ children }: PropsWithChildren) => <span className="font-medium text-foreground">{children}</span>;

type RuleSummaryProps = Pick<AlertFormValues, "type" | "signalName" | "severities" | "skipSimilar" | "alertFilters">;

/** The rule read as a sentence, with the parts that differ between alerts stressed. */
export default function RuleSummary({ type, signalName, severities, skipSimilar, alertFilters }: RuleSummaryProps) {
  const signal = signalName ? (
    <>
      the <Term>{signalName}</Term> signal
    </>
  ) : (
    <span className="text-muted-foreground">a signal you pick</span>
  );

  if (type === ALERT_TYPE.NEW_CLUSTER) {
    return (
      <p className="text-sm leading-6 text-secondary-foreground">
        Alerts when events of {signal} form a <Term>new cluster</Term>, a sign of a new failure pattern.
      </p>
    );
  }

  const sorted = sortSeverities(severities);
  const filterCount = alertFilters.filter((g) => g.filters.length > 0).length;

  return (
    <p className="text-sm leading-6 text-secondary-foreground">
      Alerts when {signal} detects{" "}
      {sorted.length === 0 ? (
        <span className="text-muted-foreground">an event of a severity you pick</span>
      ) : coversEverySeverity(sorted) ? (
        <>
          an event of <Term>any severity</Term>
        </>
      ) : (
        <>
          {sorted[0] === SEVERITY_LEVEL.INFO ? "an" : "a"}{" "}
          {sorted.map((s, i) => (
            <Fragment key={s}>
              {i > 0 && " or "}
              <SeverityValue severity={s} />
            </Fragment>
          ))}{" "}
          event
        </>
      )}
      {filterCount > 0 && (
        <>
          {" "}
          that matches <Term>{filterCount === 1 ? "your output filter" : `one of ${filterCount} output filters`}</Term>
        </>
      )}
      .{skipSimilar && " Similar events alert only once."}
    </p>
  );
}
