import { useMemo } from "react";
import { useFormContext, useWatch } from "react-hook-form";

import { jsonSchemaToSchemaFields } from "@/components/signals/utils";
import { ALERT_TYPE } from "@/lib/actions/alerts/types";
import { type FilterDataType } from "@/lib/actions/common/filters";

import { type AlertFormValues } from "./types";

/** The stats query for the rule: its severities, and its output filter when there is just one. */
export const usePreviewParams = (schema: unknown) => {
  const { control } = useFormContext<AlertFormValues>();
  const [type, severities] = useWatch({ control, name: ["type", "severities"] });
  // Deep edits inside the filter rows also drive the preview.
  const alertFilters = useWatch({ control, name: "alertFilters" });
  const isEvent = type === ALERT_TYPE.SIGNAL_EVENT;

  const fieldTypes = useMemo(() => {
    const map = new Map<string, FilterDataType>();
    for (const f of jsonSchemaToSchemaFields(schema)) {
      map.set(f.name, f.type === "number" ? "number" : f.type === "boolean" ? "boolean" : "string");
    }
    return map;
  }, [schema]);

  const groups = useMemo(() => (alertFilters ?? []).filter((g) => g.filters.length > 0), [alertFilters]);
  // The stats endpoint ANDs its filters, so it can stand in for one filter group but not several (OR).
  const filters = useMemo(
    () =>
      isEvent && groups.length === 1
        ? groups[0].filters
            .filter((f) => String(f.value ?? "").trim() !== "")
            .map((f) => JSON.stringify({ ...f, dataType: fieldTypes.get(f.column) ?? "string" }))
        : [],
    [isEvent, groups, fieldTypes]
  );
  const additionalParams = useMemo(
    () => (isEvent && severities.length > 0 ? { severities: severities.map(String) } : undefined),
    [isEvent, severities]
  );

  return { filters, additionalParams, severityOnly: isEvent && groups.length > 1 };
};
