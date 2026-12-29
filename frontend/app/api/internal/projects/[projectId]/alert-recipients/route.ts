import { alertCaller, resolveAlertRecipients } from "@/lib/actions/alerts/recipients";
import { internalApiHandler } from "@/lib/api/internal";
import { handlerNoAudit } from "@/lib/audit";

export const POST = handlerNoAudit(
  "Read-only: validates the recipients of a signal app-server is about to create and audit",
  internalApiHandler<{ projectId: string }>(async (request, { params, claims }) =>
    Response.json(await resolveAlertRecipients(params.projectId, await alertCaller(claims), await request.json()))
  )
);
