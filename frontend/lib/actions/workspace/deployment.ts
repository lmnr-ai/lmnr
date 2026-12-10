import { eq } from "drizzle-orm";
import _sodium from "libsodium-wrappers";
import { z } from "zod/v4";

import { checkUserWorkspaceRole } from "@/lib/actions/workspace/utils.ts";
import { ApiError } from "@/lib/api/errors";
import { cache, WORKSPACE_DEPLOYMENTS_BY_WORKSPACE_CACHE_KEY, WORKSPACE_DEPLOYMENTS_CACHE_KEY } from "@/lib/cache.ts";
import { decryptValue, encryptValue, generateKeyPair } from "@/lib/crypto.ts";
import { db } from "@/lib/db/drizzle.ts";
import { projects, workspaceDeployments } from "@/lib/db/migrations/schema.ts";
import { assertPublicHttpsUrl, postJsonToPublicHttps } from "@/lib/net/public-https";
import { DeploymentType } from "@/lib/workspaces/types.ts";

const GenerateDeploymentKeysSchema = z.object({
  workspaceId: z.guid(),
});

const VerifyDeploymentSchema = z.object({
  workspaceId: z.guid(),
  dataPlaneUrl: z.string(),
});

const UpdateDeploymentSchema = z.object({
  workspaceId: z.guid(),
  dataPlaneUrl: z.string().optional(),
  mode: z.enum(DeploymentType),
});

export const generateDeploymentKeys = async (input: z.infer<typeof GenerateDeploymentKeysSchema>) => {
  const { workspaceId } = GenerateDeploymentKeysSchema.parse(input);

  await checkUserWorkspaceRole({ workspaceId, roles: ["owner", "admin"] });

  const { publicKey, privateKey } = await generateKeyPair();

  const { value: encryptedPrivateKey, nonce: privateKeyNonce } = await encryptValue(workspaceId, privateKey);

  const existingDeployment = await db.query.workspaceDeployments.findFirst({
    where: eq(workspaceDeployments.workspaceId, workspaceId),
  });

  if (existingDeployment) {
    await db
      .update(workspaceDeployments)
      .set({
        publicKey,
        privateKey: encryptedPrivateKey,
        privateKeyNonce,
      })
      .where(eq(workspaceDeployments.workspaceId, workspaceId));
  } else {
    await db.insert(workspaceDeployments).values({
      workspaceId,
      publicKey,
      privateKey: encryptedPrivateKey,
      privateKeyNonce,
    });
  }

  return { publicKey };
};

export const getDeployment = async (input: z.infer<typeof GenerateDeploymentKeysSchema>) => {
  const { workspaceId } = GenerateDeploymentKeysSchema.parse(input);

  await checkUserWorkspaceRole({ workspaceId, roles: ["member", "admin", "owner"] });

  const result = await db.query.workspaceDeployments.findFirst({
    where: eq(workspaceDeployments.workspaceId, workspaceId),
  });

  if (!result) {
    return {
      workspaceId,
      mode: DeploymentType.CLOUD,
      publicKey: null,
      dataPlaneUrl: null,
    };
  }

  const decodeDataPlaneUrl = async () => {
    if (!result.dataPlaneUrl || !result.dataPlaneUrlNonce) {
      return result.dataPlaneUrl;
    }
    try {
      return await decryptValue(workspaceId, result.dataPlaneUrlNonce, result.dataPlaneUrl);
    } catch (error) {
      console.error("Failed to decode data plane URL", error);
      return result.dataPlaneUrl;
    }
  };

  return {
    workspaceId: result.workspaceId,
    mode: result.mode,
    publicKey: result.publicKey,
    dataPlaneUrl: await decodeDataPlaneUrl(),
  };
};

export const updateDeployment = async (input: z.infer<typeof UpdateDeploymentSchema>) => {
  const { dataPlaneUrl, mode, workspaceId } = UpdateDeploymentSchema.parse(input);

  await checkUserWorkspaceRole({ workspaceId, roles: ["owner", "admin"] });

  const updateData: {
    mode: string;
    dataPlaneUrl?: string;
    dataPlaneUrlNonce?: string;
  } = { mode };

  if (dataPlaneUrl) {
    await assertPublicHttpsUrl(dataPlaneUrl);
    const { value: encryptedDataPlaneUrl, nonce: dataPlaneUrlNonce } = await encryptValue(workspaceId, dataPlaneUrl);
    updateData.dataPlaneUrl = encryptedDataPlaneUrl;
    updateData.dataPlaneUrlNonce = dataPlaneUrlNonce;
  }

  const existingDeployment = await db.query.workspaceDeployments.findFirst({
    where: eq(workspaceDeployments.workspaceId, workspaceId),
  });

  if (existingDeployment) {
    await db.update(workspaceDeployments).set(updateData).where(eq(workspaceDeployments.workspaceId, workspaceId));
  } else {
    await db.insert(workspaceDeployments).values({
      workspaceId,
      ...updateData,
    });
  }

  const projs = await db.query.projects.findMany({
    where: eq(projects.workspaceId, workspaceId),
    columns: {
      id: true,
    },
  });

  for (const project of projs) {
    await cache.remove(`${WORKSPACE_DEPLOYMENTS_CACHE_KEY}:${project.id}`);
  }

  await cache.remove(`${WORKSPACE_DEPLOYMENTS_BY_WORKSPACE_CACHE_KEY}:${workspaceId}`);
};

export const verifyDeployment = async (input: z.infer<typeof VerifyDeploymentSchema>) => {
  const { workspaceId, dataPlaneUrl } = VerifyDeploymentSchema.parse(input);

  await checkUserWorkspaceRole({ workspaceId, roles: ["owner", "admin"] });

  // Fetch workspace deployment info
  const deployment = await db.query.workspaceDeployments.findFirst({
    where: eq(workspaceDeployments.workspaceId, workspaceId),
  });

  if (!deployment) {
    throw new Error("No workspace deployment found.");
  }

  if (!deployment.privateKey || !deployment.privateKeyNonce) {
    throw new Error("Private key not configured.");
  }

  // Decrypt private key
  const privateKeyBase64 = await decryptValue(workspaceId, deployment.privateKeyNonce, deployment.privateKey);

  // Generate auth token
  await _sodium.ready;
  const privateKeyBytes = Buffer.from(privateKeyBase64, "base64");

  // Token expiration: 15 minutes (900 seconds)
  const TOKEN_EXPIRATION_SECS = 900;
  const now = Math.floor(Date.now() / 1000);
  const expiresAt = now + TOKEN_EXPIRATION_SECS;

  // Create payload: workspace_id:issued_at:expires_at
  const payload = `${workspaceId}:${now}:${expiresAt}`;
  const payloadBytes = new TextEncoder().encode(payload);

  // Sign the payload with Ed25519
  const signature = _sodium.crypto_sign_detached(payloadBytes, privateKeyBytes);

  // Encode as base64url (URL_SAFE_NO_PAD): payload.signature
  const payloadBase64 = Buffer.from(payloadBytes).toString("base64url");
  const signatureBase64 = Buffer.from(signature).toString("base64url");
  const token = `${payloadBase64}.${signatureBase64}`;

  // The data plane's answer is never relayed: the URL is user-supplied, so only the status is.
  let status: number;
  try {
    status = await postJsonToPublicHttps(
      `${dataPlaneUrl}/v1/query`,
      { Authorization: `Bearer ${token}` },
      { query: "SELECT COUNT(1) FROM spans LIMIT 10", parameters: {} }
    );
  } catch (error) {
    if (error instanceof ApiError) {
      throw error;
    }
    console.error("Failed to reach data plane", error);
    throw new ApiError("Failed to verify data plane: could not connect.", 400);
  }

  if (status >= 200 && status < 300) {
    return true;
  }
  throw new ApiError(`Failed to verify data plane: it responded with status ${status}.`, 400);
};
