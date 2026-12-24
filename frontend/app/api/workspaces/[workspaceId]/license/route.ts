import { z } from "zod/v4";

import { AuthorizationError, NotFoundError } from "@/lib/api/errors";
import { handlerWithAudit } from "@/lib/audit";
import { getServerSession } from "@/lib/auth-session";
import { getWorkspaceRole } from "@/lib/authorization";
import { permissionsForRole } from "@/lib/authorization/permissions";
import { Feature, isFeatureEnabled } from "@/lib/features/features";
import { saveLicenseKey } from "@/lib/license";

const SaveLicenseSchema = z.object({ key: z.string().trim().min(1) });

// The license is instance-wide, but workspace owners and admins manage it. There
// is no DELETE: the app-server only accepts a key that verifies, so a stored
// license can be replaced by another working one but never removed.
export const PUT = handlerWithAudit<{ workspaceId: string }>(
  { resource: "license", action: "update", noTarget: true },
  async (req, { params }) => {
    const { workspaceId } = await params;

    if (isFeatureEnabled(Feature.LAMINAR_CLOUD)) {
      throw new NotFoundError();
    }

    const session = await getServerSession();
    const userId = session?.user?.id;
    if (!userId) {
      throw new AuthorizationError("Unauthorized", 401);
    }
    if (!permissionsForRole(await getWorkspaceRole(workspaceId, userId)).manageLicense) {
      throw new AuthorizationError("Only workspace owners and admins can add a license key", 403);
    }

    const { key } = SaveLicenseSchema.parse(await req.json());
    return Response.json(await saveLicenseKey(key, userId));
  }
);
