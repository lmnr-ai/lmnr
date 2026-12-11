import { z } from "zod/v4";

import { getGroupEvaluationsInfo } from "@/lib/actions/evaluations";
import { apiHandler } from "@/lib/api/api-handler";
import { handlerNoAudit } from "@/lib/audit";
import { getEvaluationTimeProgression } from "@/lib/clickhouse/evaluation-scores";
import { type AggregationFunction } from "@/lib/clickhouse/types";

const RangeSchema = z.object({
  startTime: z.iso.datetime().nullish(),
  endTime: z.iso.datetime().nullish(),
});

export const POST = handlerNoAudit(
  "read-only progression query sent as POST",
  apiHandler<{ projectId: string; groupId: string }>(async (req, ctx) => {
    const { projectId, groupId } = await ctx.params;

    const body = (await req.json()) as { ids?: string[]; aggregate?: string; startTime?: string; endTime?: string };
    const aggregationFunction = (body.aggregate ?? "AVG") as AggregationFunction;
    const range = RangeSchema.parse(body);
    const isRanged = !!range.startTime || !!range.endTime;

    let infos;
    let progression;
    if (isRanged) {
      // The range picks the runs; an empty `ids` would mean the whole group, so bail instead.
      infos = await getGroupEvaluationsInfo(projectId, groupId, range);
      if (infos.length === 0) return Response.json([]);
      const ids = infos.map((info) => info.id);
      progression = await getEvaluationTimeProgression(projectId, groupId, aggregationFunction, ids);
    } else {
      [progression, infos] = await Promise.all([
        getEvaluationTimeProgression(projectId, groupId, aggregationFunction, body.ids ?? []),
        getGroupEvaluationsInfo(projectId, groupId),
      ]);
    }
    const infoById = new Map(infos.map((info) => [info.id, info]));

    return Response.json(
      progression.map((point) => {
        const info = infoById.get(point.evaluationId);
        return { ...point, name: info?.name, metadata: info?.metadata };
      })
    );
  })
);
