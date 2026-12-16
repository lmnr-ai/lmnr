import { type Filter } from "@/lib/actions/common/filters";
import { Operator } from "@/lib/actions/common/operators";
import { type ColumnFilterProcessor, type QueryParams } from "@/lib/actions/common/query-builder";

/** A per-trace test on the `traces.clusters` column, and whether the filter negates it. */
interface TraceClusterMatch {
  condition: string;
  negate: boolean;
  params: QueryParams;
}

// `clusters` carries L1 + ancestors, so a parent cluster also matches its children's traces.
const matchTraceClusters = (filter: Filter, paramKey: string): TraceClusterMatch | null => {
  if (filter.column === "cluster_id") {
    const id = String(filter.value).trim().toLowerCase();
    if (!id) return null;
    return {
      condition: `has(arrayMap(c -> toString(c.id), clusters), {${paramKey}:String})`,
      negate: filter.operator === Operator.Ne,
      params: { [paramKey]: id },
    };
  }
  const names = (Array.isArray(filter.value) ? filter.value : [filter.value]).map(String).filter(Boolean);
  if (names.length === 0) return null;
  return {
    condition: `hasAny(arrayMap(c -> c.name, clusters), {${paramKey}:Array(String)})`,
    negate: filter.operator === Operator.NotIncludes,
    params: { [paramKey]: names },
  };
};

/** WHERE on traces: the trace itself has (or lacks) the cluster. */
export const traceClusterFilter: ColumnFilterProcessor = (filter, paramKey) => {
  const match = matchTraceClusters(filter, paramKey);
  if (!match) return { condition: null, params: {} };
  return { condition: match.negate ? `NOT ${match.condition}` : match.condition, params: match.params };
};

/**
 * HAVING on sessions: some trace in the session has the cluster (or none does). A WHERE would drop the session's
 * other traces and skew its counts and costs.
 */
export const sessionClusterFilter: ColumnFilterProcessor = (filter, paramKey) => {
  const match = matchTraceClusters(filter, paramKey);
  if (!match) return { condition: null, params: {} };
  return { condition: `countIf(${match.condition}) ${match.negate ? "= 0" : "> 0"}`, params: match.params };
};
