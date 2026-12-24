import { and, eq } from "drizzle-orm";

import { NotFoundError } from "@/lib/api/errors";
import { db } from "@/lib/db/drizzle";
import { datasets } from "@/lib/db/migrations/schema";

/** Routes authorize `projectId` only, so a dataset id from the request must be checked against it before a write. */
export const assertDatasetInProject = async (projectId: string, datasetId: string): Promise<void> => {
  const dataset = await db.query.datasets.findFirst({
    where: and(eq(datasets.id, datasetId), eq(datasets.projectId, projectId)),
    columns: { id: true },
  });
  if (!dataset) throw new NotFoundError("Dataset not found");
};
