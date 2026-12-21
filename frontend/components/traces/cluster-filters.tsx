import ClusterIcon from "@/components/signal/clusters-section/cluster-icon";
import { type ColumnFilter } from "@/components/ui/infinite-datatable/ui/datatable-filter/utils";
import { getClusterColorById } from "@/lib/clusters/colors";

/** Shared by the traces and sessions tables; both resolve these keys against `traces.clusters`. */
export const clusterFilters: ColumnFilter[] = [
  {
    name: "Clusters",
    key: "clusters",
    dataType: "array",
    valueIcon: (_value, id) => <ClusterIcon iconVariant="box" color={getClusterColorById(id)} size={12} />,
  },
  {
    name: "Cluster ID",
    key: "cluster_id",
    dataType: "string",
  },
];
