"use client";

import { Edit, Loader2, Trash2 } from "lucide-react";
import { useRouter } from "next/navigation";
import { useCallback, useState } from "react";
import { Controller, useForm } from "react-hook-form";
import { useSWRConfig } from "swr";

import RoleLocked from "@/components/settings/role-lock";
import { SettingsSection, SettingsSectionHeader } from "@/components/settings/settings-section";
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle, DialogTrigger } from "@/components/ui/dialog";
import PrivacyMode from "@/components/workspace/privacy-mode";
import { useFeatureFlags } from "@/contexts/feature-flags-context";
import { Feature } from "@/lib/features/features";
import { useToast } from "@/lib/hooks/use-toast";
import { track } from "@/lib/posthog";
import { cn } from "@/lib/utils";
import {
  SSO_MANAGED_WORKSPACE_DELETION_MESSAGE,
  SSO_MANAGED_WORKSPACE_NAME_MESSAGE,
  type Workspace,
  type WorkspaceWithProjects,
} from "@/lib/workspaces/types";

import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Label } from "../ui/label";

interface RenameWorkspaceForm {
  name: string;
}

interface DeleteWorkspaceForm {
  confirmationName: string;
}

interface WorkspaceSettingsProps {
  workspace: Workspace;
  isOwner: boolean;
}

export default function WorkspaceSettings({ workspace, isOwner }: WorkspaceSettingsProps) {
  const router = useRouter();
  const { toast } = useToast();
  const { mutate } = useSWRConfig();
  const ssoManaged = !!useFeatureFlags()[Feature.SSO_MANAGED_MEMBERSHIP];

  const [isRenameDialogOpen, setIsRenameDialogOpen] = useState(false);
  const [isDeleteDialogOpen, setIsDeleteDialogOpen] = useState(false);

  const renameForm = useForm<RenameWorkspaceForm>({
    defaultValues: {
      name: "",
    },
    mode: "onChange",
  });

  const deleteForm = useForm<DeleteWorkspaceForm>({
    defaultValues: {
      confirmationName: "",
    },
    mode: "onChange",
  });

  const renameWorkspace = renameForm.handleSubmit(async (data) => {
    try {
      const res = await fetch(`/api/workspaces/${workspace.id}`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
        },
        body: JSON.stringify({
          name: data.name,
        }),
      });

      if (res.ok) {
        await mutate<WorkspaceWithProjects[]>(
          "/api/workspaces",
          (currentData) => currentData?.map((ws) => (ws.id === workspace.id ? { ...ws, name: data.name } : ws)),
          { revalidate: false, populateCache: true, rollbackOnError: true }
        );

        track("workspace", "renamed");
        toast({
          title: "Workspace Renamed",
          description: "Workspace renamed successfully!",
        });
        router.refresh();
        setIsRenameDialogOpen(false);
        renameForm.reset();
      } else {
        const errorData = await res.json();
        toast({
          variant: "destructive",
          title: "Error",
          description: errorData.error || "Something went wrong. Please try again later.",
        });
      }
    } catch (error) {
      toast({
        variant: "destructive",
        title: "Error",
        description: "Something went wrong. Please try again later.",
      });
    }
  });

  const deleteWorkspace = deleteForm.handleSubmit(async (data) => {
    try {
      const res = await fetch(`/api/workspaces/${workspace.id}`, {
        method: "DELETE",
      });

      if (!res.ok) {
        const errorData = await res.json();
        toast({
          variant: "destructive",
          title: "Error",
          description: errorData.error || "Failed to delete the workspace",
        });
        return;
      }

      await mutate<WorkspaceWithProjects[]>(
        "/api/workspaces",
        (currentData) => currentData?.filter((ws) => ws.id !== workspace.id),
        { revalidate: false, populateCache: true, rollbackOnError: true }
      );

      track("workspace", "deleted");
      toast({
        title: "Workspace deleted successfully",
        description: "Redirecting to workspaces page...",
      });

      router.push("/projects");
    } catch (error) {
      console.error(error);
      toast({
        variant: "destructive",
        title: "Error",
        description: error instanceof Error ? error.message : "Failed to delete the workspace. Please try again.",
      });
    }
  });

  const resetAndCloseDeleteDialog = useCallback(
    (open: boolean) => {
      setIsDeleteDialogOpen(open);
      if (!open) {
        deleteForm.reset();
      }
    },
    [deleteForm]
  );

  const resetAndCloseRenameDialog = useCallback(
    (open: boolean) => {
      setIsRenameDialogOpen(open);
      if (!open) {
        renameForm.reset();
      }
    },
    [renameForm]
  );

  const isDeleteEnabled = deleteForm.formState.isValid && !deleteForm.formState.isSubmitting;

  // Non-owners see the settings read-only; the server allows only owners to change them.
  const ownerLock = !isOwner && !ssoManaged ? "owner" : null;

  return (
    <>
      <SettingsSectionHeader title="General" description="Manage your workspace settings and preferences" />
      <SettingsSection>
        <SettingsSectionHeader
          size="sm"
          title="Rename workspace"
          description={
            ssoManaged
              ? SSO_MANAGED_WORKSPACE_NAME_MESSAGE
              : "Update the name of your workspace. Changes will take effect immediately."
          }
        />
        <Dialog open={isRenameDialogOpen} onOpenChange={resetAndCloseRenameDialog}>
          <RoleLocked lock={ownerLock} className="w-fit">
            <DialogTrigger asChild>
              <Button
                disabled={!isOwner || ssoManaged}
                onClick={() => setIsRenameDialogOpen(true)}
                variant="outline"
                className="w-fit"
              >
                <Edit data-icon="inline-start" className="w-4 h-4 mr-2" />
                Rename
              </Button>
            </DialogTrigger>
          </RoleLocked>
          <DialogContent className="sm:max-w-[425px]">
            <DialogHeader>
              <DialogTitle>Rename workspace</DialogTitle>
            </DialogHeader>
            <form onSubmit={renameWorkspace}>
              <div className="grid gap-2">
                <Label>Name</Label>
                <Controller
                  name="name"
                  control={renameForm.control}
                  rules={{
                    required: "Workspace name is required",
                    validate: (value) => value.trim().length > 0 || "Workspace name cannot be empty",
                  }}
                  render={({ field, fieldState }) => (
                    <div className="space-y-1">
                      <Input
                        {...field}
                        autoFocus
                        placeholder={workspace.name}
                        className={cn(
                          fieldState.error && "border-destructive-border focus-visible:ring-destructive-border"
                        )}
                      />
                      {fieldState.error && <p className="text-xs text-destructive-text">{fieldState.error.message}</p>}
                    </div>
                  )}
                />
              </div>
              <DialogFooter className="mt-4">
                <Button type="submit" disabled={!renameForm.formState.isValid || renameForm.formState.isSubmitting}>
                  <Loader2
                    data-icon="inline-start"
                    className={cn("mr-2 h-4 w-4", renameForm.formState.isSubmitting ? "animate-spin" : "hidden")}
                  />
                  Rename
                </Button>
              </DialogFooter>
            </form>
          </DialogContent>
        </Dialog>
      </SettingsSection>

      <PrivacyMode workspace={workspace} isOwner={isOwner} />

      <SettingsSection>
        <SettingsSectionHeader
          size="sm"
          title="Delete workspace"
          description={
            ssoManaged
              ? SSO_MANAGED_WORKSPACE_DELETION_MESSAGE
              : "Permanently delete this workspace and all of its data, including all projects. This action cannot be undone."
          }
        />
        <Dialog open={isDeleteDialogOpen} onOpenChange={resetAndCloseDeleteDialog}>
          <RoleLocked lock={ownerLock} className="w-fit">
            <DialogTrigger asChild>
              <Button
                disabled={!isOwner || ssoManaged}
                onClick={() => setIsDeleteDialogOpen(true)}
                variant="outline"
                className="w-fit text-destructive-text border-destructive-border"
              >
                <Trash2 data-icon="inline-start" className="w-4 h-4 mr-2" />
                Delete
              </Button>
            </DialogTrigger>
          </RoleLocked>

          <DialogContent className="sm:max-w-md">
            <DialogHeader>
              <DialogTitle className="text-destructive-text">Delete workspace</DialogTitle>
            </DialogHeader>
            <form onSubmit={deleteWorkspace} className="space-y-4">
              <div className="space-y-4">
                <p className="text-sm text-muted-foreground">
                  This will permanently delete <span className="font-medium text-foreground">{workspace.name}</span> and
                  all of its data, including all projects and their associated traces, evaluations, and datasets. This
                  action cannot be undone.
                </p>

                <div className="flex flex-col gap-2">
                  <Label htmlFor="workspace-name-input" className="text-secondary-foreground">
                    Type <span className="font-medium text-foreground">{workspace.name}</span> to confirm
                  </Label>
                  <Controller
                    name="confirmationName"
                    control={deleteForm.control}
                    rules={{
                      required: "Please enter the workspace name to confirm",
                      validate: (value) => value === workspace.name || "Workspace name does not match",
                    }}
                    render={({ field, fieldState }) => (
                      <div className="space-y-1">
                        <Input
                          {...field}
                          id="workspace-name-input"
                          autoFocus
                          placeholder={workspace.name}
                          className={cn(
                            fieldState.error && "border-destructive-border focus-visible:ring-destructive-border"
                          )}
                        />
                        {fieldState.error && (
                          <p className="text-xs text-destructive-text">{fieldState.error.message}</p>
                        )}
                      </div>
                    )}
                  />
                </div>
              </div>

              <DialogFooter>
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => resetAndCloseDeleteDialog(false)}
                  disabled={deleteForm.formState.isSubmitting}
                >
                  Cancel
                </Button>
                <Button type="submit" variant="destructive" disabled={!isDeleteEnabled}>
                  <Loader2
                    data-icon="inline-start"
                    className={cn("mr-2 h-4 w-4", deleteForm.formState.isSubmitting ? "animate-spin" : "hidden")}
                  />
                  Delete
                </Button>
              </DialogFooter>
            </form>
          </DialogContent>
        </Dialog>
      </SettingsSection>
    </>
  );
}
