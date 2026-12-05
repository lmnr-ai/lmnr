import { Loader2, Trash2 } from "lucide-react";
import { useState } from "react";

import { LastUsedCell } from "@/components/settings/project-api-keys/last-used-cell";
import { Button } from "@/components/ui/button";
import { DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";
import { type WorkspaceUserApiKey } from "@/lib/api-keys/types";
import { useToast } from "@/lib/hooks/use-toast";
import { track } from "@/lib/posthog";
import { type WorkspaceUser } from "@/lib/workspaces/types";

interface UserApiKeysStepProps {
  user: WorkspaceUser;
  apiKeys: WorkspaceUserApiKey[];
  onDone: () => void;
  onRevokingChange: (revoking: boolean) => void;
}

// The DELETE route answers with an empty body, so fetchApi (which parses JSON) doesn't fit.
const revokeKey = async (key: WorkspaceUserApiKey) => {
  try {
    const res = await fetch(`/api/projects/${key.projectId}/api-keys`, {
      method: "DELETE",
      body: JSON.stringify({ id: key.id }),
    });
    return res.ok;
  } catch {
    return false;
  }
};

const UserApiKeysStep = ({ user, apiKeys: initialApiKeys, onDone, onRevokingChange }: UserApiKeysStepProps) => {
  const [apiKeys, setApiKeys] = useState(initialApiKeys);
  // One revoke at a time, so `apiKeys` below is never stale.
  const [revokingIds, setRevokingIds] = useState<string[]>([]);
  const { toast } = useToast();

  const revoke = async (keys: WorkspaceUserApiKey[]) => {
    setRevokingIds(keys.map((k) => k.id));
    onRevokingChange(true);
    const results = await Promise.all(keys.map(revokeKey));
    setRevokingIds([]);
    onRevokingChange(false);

    const revokedIds = new Set(keys.filter((_, i) => results[i]).map((k) => k.id));
    const failed = keys.length - revokedIds.size;
    if (revokedIds.size > 0) {
      track("api_keys", "revoked", { source: "member_removal", count: revokedIds.size });
    }
    if (failed > 0) {
      toast({
        variant: "destructive",
        title: "Error",
        description: `Failed to revoke ${failed} API key${failed > 1 ? "s" : ""}. Please try again.`,
      });
    }

    const remaining = apiKeys.filter((k) => !revokedIds.has(k.id));
    setApiKeys(remaining);
    if (remaining.length === 0) {
      toast({ description: `Revoked all API keys created by ${user.email}.` });
      onDone();
    }
  };

  const isRevoking = revokingIds.length > 0;
  const count = apiKeys.length;

  return (
    <>
      <DialogHeader>
        <DialogTitle>Revoke API keys created by {user.name || user.email}?</DialogTitle>
        <DialogDescription>
          {user.email} no longer has access to this workspace, but{" "}
          {count > 1 ? `the ${count} API keys they created still work` : "the API key they created still works"}. A
          service still using a revoked key stops working, so check the last use before revoking.
        </DialogDescription>
      </DialogHeader>
      <div className="max-h-80 overflow-y-auto rounded-md border bg-surface-up">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead className="px-3">Name</TableHead>
              <TableHead className="px-3">Project</TableHead>
              <TableHead className="px-3">Key</TableHead>
              <TableHead className="px-3">Last used</TableHead>
              <TableHead className="px-3" />
            </TableRow>
          </TableHeader>
          <TableBody>
            {apiKeys.map((key) => (
              <TableRow className="border-b last:border-b-0 h-10" key={key.id}>
                <TableCell className="px-3 font-medium">{key.name}</TableCell>
                <TableCell className="px-3 text-muted-foreground">{key.projectName}</TableCell>
                <TableCell className="px-3 font-mono text-muted-foreground">{key.shorthand}</TableCell>
                <TableCell className="px-3 text-muted-foreground whitespace-nowrap">
                  <LastUsedCell lastUsedAt={key.lastUsedAt} />
                </TableCell>
                <TableCell className="px-3 text-right">
                  <Button
                    aria-label={`Revoke ${key.name ?? key.shorthand}`}
                    variant="ghost"
                    disabled={isRevoking}
                    onClick={() => revoke([key])}
                  >
                    {revokingIds.includes(key.id) ? (
                      <Loader2 className="animate-spin" size={14} />
                    ) : (
                      <Trash2 size={14} />
                    )}
                  </Button>
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </div>
      <DialogFooter>
        <Button variant="outline" disabled={isRevoking} onClick={onDone}>
          Keep keys
        </Button>
        <Button variant="destructive" disabled={isRevoking} onClick={() => revoke(apiKeys)}>
          {isRevoking && revokingIds.length > 1 && <Loader2 className="animate-spin h-4 w-4 mr-2" />}
          Revoke all
        </Button>
      </DialogFooter>
    </>
  );
};

export default UserApiKeysStep;
