"use client";

import ClustersCell from "./index";
import { useTraceClusters } from "./use-trace-clusters";

export default function TraceClustersCell({ traceId }: { traceId: string }) {
  const { data } = useTraceClusters(traceId);
  return <ClustersCell clusters={data} />;
}
