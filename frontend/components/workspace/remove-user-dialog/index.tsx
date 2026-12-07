import { Loader2 } from "lucide-react";
import { useRouter } from "next/navigation";
import { useState } from "react";

import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { type WorkspaceUserApiKey } from "@/lib/api-keys/types";
import { fetchApi } from "@/lib/api/fetch-api";
import { useToast } from "@/lib/hooks/use-toast";
import { track } from "@/lib/posthog";
import { type Workspace, type WorkspaceUser } from "@/lib/workspaces/types";

import UserApiKeysStep from "./user-api-keys-step";

interface RemoveUserDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  workspace: Workspace;
  user?: WorkspaceUser;
  onRemoved?: () => void;
}

const RemoveUserDialog = ({ open, onOpenChange, workspace, user, onRemoved }: RemoveUserDialogProps) => {
  const [isLoading, setIsLoading] = useState(false);
  const [isRevoking, setIsRevoking] = useState(false);
  // Set after a successful removal when the user created keys that still work.
  const [leftoverKeys, setLeftoverKeys] = useState<{ user: WorkspaceUser; apiKeys: WorkspaceUserApiKey[] } | null>(
    null
  );
  const { toast } = useToast();
  const router = useRouter();

  const handleOpenChange = (open: boolean) => {
    if (!open) setLeftoverKeys(null);
    onOpenChange(open);
  };

  const handleRemoveUser = async () => {
    if (user) {
      setIsLoading(true);
      try {
        const res = await fetch(`/api/workspaces/${workspace.id}/remove-user?id=${user.id}`, {
          method: "DELETE",
        });

        if (!res.ok) {
          toast({
            title: "Error",
            variant: "destructive",
            description: "Failed to remove user. Please try again.",
          });
        } else {
          track("team", "user_removed");
          toast({ variant: "default", description: "User removed successfully." });
          onRemoved?.();
          router.refresh();

          // Best-effort: if the lookup fails, the removal still stands and the dialog just closes.
          const { data: apiKeys } = await fetchApi<WorkspaceUserApiKey[]>(
            `/api/workspaces/${workspace.id}/users/${user.id}/api-keys`
          );
          if (apiKeys && apiKeys.length > 0) {
            setLeftoverKeys({ user, apiKeys });
          } else {
            handleOpenChange(false);
          }
        }
      } catch {
        toast({ variant: "destructive", title: "Error", description: "Failed to remove user. Please try again." });
      } finally {
        setIsLoading(false);
      }
    }
  };

  return (
    // No dismissing mid-request: the in-flight result would land on a closed (or reopened) dialog.
    <Dialog open={open} onOpenChange={(open) => !isLoading && !isRevoking && handleOpenChange(open)}>
      <DialogContent className={leftoverKeys ? "sm:max-w-2xl" : undefined}>
        {leftoverKeys ? (
          <UserApiKeysStep
            user={leftoverKeys.user}
            apiKeys={leftoverKeys.apiKeys}
            onDone={() => handleOpenChange(false)}
            onRevokingChange={setIsRevoking}
          />
        ) : (
          <>
            <DialogHeader>
              <DialogTitle title="Remove User">Remove user</DialogTitle>
              <DialogDescription>
                Are you sure you want to remove {user?.name} ({user?.email}) from workspace?
              </DialogDescription>
            </DialogHeader>
            <DialogFooter>
              <Button variant="outline" disabled={isLoading} onClick={() => handleOpenChange(false)}>
                Cancel
              </Button>
              <Button disabled={isLoading} variant="destructive" onClick={handleRemoveUser}>
                {isLoading && <Loader2 className="animate-spin h-4 w-4 mr-2" />}
                Remove
              </Button>
            </DialogFooter>
          </>
        )}
      </DialogContent>
    </Dialog>
  );
};

export default RemoveUserDialog;
