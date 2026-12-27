import { and, desc, eq } from "drizzle-orm";

import { db } from "@/lib/db/drizzle";
import { evaluations } from "@/lib/db/migrations/schema";

// The selectors and score history need every run, but not each run's metadata.
export const getEvaluationGroupRuns = (projectId: string, groupId: string) =>
  db.query.evaluations.findMany({
    columns: { id: true, name: true, createdAt: true, groupId: true },
    where: and(eq(evaluations.projectId, projectId), eq(evaluations.groupId, groupId)),
    orderBy: desc(evaluations.createdAt),
  });
