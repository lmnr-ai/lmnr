/** The cluster report page. `clusterId` can also be a route segment such as "unclustered". */
export const clusterPath = (projectId: string, signalId: string, clusterId: string) =>
  `/project/${projectId}/signals/${signalId}/clusters/${clusterId}`;
