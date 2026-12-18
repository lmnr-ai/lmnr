"use client";

import { isEmpty } from "lodash";
import { ArrowLeftRight } from "lucide-react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useCallback, useEffect, useState } from "react";
import useSWR from "swr";

import RoleLocked from "@/components/settings/role-lock";
import { SettingsSection, SettingsSectionHeader } from "@/components/settings/settings-section";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Skeleton } from "@/components/ui/skeleton.tsx";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/components/ui/tooltip";
import AddUserDialog from "@/components/workspace/add-user-dialog";
import InvitationsTable from "@/components/workspace/invitations-table";
import LeaveWorkspaceDialog from "@/components/workspace/leave-workspace-dialog";
import RemoveUserDialog from "@/components/workspace/remove-user-dialog";
import TransferOwnershipDialog from "@/components/workspace/transfer-ownership-dialog.tsx";
import { useFeatureFlags } from "@/contexts/feature-flags-context";
import { useProjectContext } from "@/contexts/project-context";
import { useUserContext } from "@/contexts/user-context";
import { swrFetcher } from "@/lib/api/fetch-api";
import { Feature } from "@/lib/features/features";
import { useToast } from "@/lib/hooks/use-toast";
import { track } from "@/lib/posthog";
import { formatTimestamp } from "@/lib/utils";
import {
  SSO_MANAGED_MEMBERSHIP_MESSAGE,
  type WorkspaceInvitation,
  type WorkspaceRole,
  WorkspaceTier,
  type WorkspaceUser,
  type WorkspaceWithOptionalUsers,
} from "@/lib/workspaces/types";

import { Button } from "../ui/button";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "../ui/table";

interface WorkspaceUsersProps {
  invitations: WorkspaceInvitation[];
  workspace: WorkspaceWithOptionalUsers;
  isOwner: boolean;
  currentUserRole: WorkspaceRole;
}

type DialogState = {
  type: "none" | "addUser" | "removeUser" | "leaveWorkspace" | "transferOwnership";
  targetUser?: WorkspaceUser;
};

export default function WorkspaceUsers({ invitations, workspace, isOwner, currentUserRole }: WorkspaceUsersProps) {
  const user = useUserContext();
  const { toast } = useToast();
  const router = useRouter();
  const { settingsHref } = useProjectContext();
  const featureFlags = useFeatureFlags();

  const {
    data: users = [],
    mutate,
    isLoading,
  } = useSWR<WorkspaceUser[]>(`/api/workspaces/${workspace.id}/users`, swrFetcher);

  const [dialogState, setDialogState] = useState<DialogState>({ type: "none" });
  const [updatingRoleUserId, setUpdatingRoleUserId] = useState<string | null>(null);

  useEffect(() => {
    track("team", "page_viewed");
  }, []);

  const ssoManaged = !!featureFlags[Feature.SSO_MANAGED_MEMBERSHIP];
  const canManageUsers = currentUserRole === "owner" || currentUserRole === "admin";
  const canEditMembers = canManageUsers && !ssoManaged;
  const isFreeTier = workspace.tierName === WorkspaceTier.FREE;

  const isCurrentUser = useCallback((u: WorkspaceUser) => u.email === user.email, [user.email]);
  const openDialog = useCallback((type: DialogState["type"], targetUser?: WorkspaceUser) => {
    setDialogState({ type, targetUser });
  }, []);

  const closeDialog = useCallback(() => {
    setDialogState({ type: "none" });
  }, []);

  const handleRoleChange = useCallback(
    async (userId: string, role: WorkspaceRole) => {
      setUpdatingRoleUserId(userId);
      try {
        const response = await fetch(`/api/workspaces/${workspace.id}/update-user-role`, {
          method: "PATCH",
          headers: {
            "Content-Type": "application/json",
          },
          body: JSON.stringify({ userId, role }),
        });

        if (!response.ok) {
          const error = await response.json();
          throw new Error(error.error || "Failed to update role");
        }

        toast({
          title: "Role updated successfully",
        });
        mutate();
        router.refresh();
      } catch (error) {
        toast({
          title: error instanceof Error ? error.message : "Failed to update role",
          variant: "destructive",
        });
      } finally {
        setUpdatingRoleUserId(null);
      }
    },
    [workspace.id, toast, mutate, router]
  );

  const renderRoleCell = useCallback(
    (user: WorkspaceUser) => {
      if (canEditMembers && user.role !== "owner" && !isCurrentUser(user)) {
        return (
          <Select
            value={user.role}
            onValueChange={(newRole: WorkspaceRole) => handleRoleChange(user.id, newRole)}
            disabled={updatingRoleUserId === user.id}
          >
            <SelectTrigger className="w-24">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="member">member</SelectItem>
              <SelectItem value="admin">admin</SelectItem>
            </SelectContent>
          </Select>
        );
      }

      return <span className="text-sm">{user.role}</span>;
    },
    [canEditMembers, handleRoleChange, isCurrentUser, updatingRoleUserId]
  );

  const renderActionCell = useCallback(
    (user: WorkspaceUser) => {
      if (ssoManaged) {
        return <TableCell />;
      }

      if (isOwner && !isCurrentUser(user)) {
        return (
          <TableCell>
            <Button onClick={() => openDialog("removeUser", user)} variant="outline">
              Remove
            </Button>
          </TableCell>
        );
      }

      if (currentUserRole === "admin" && user.role === "member") {
        return (
          <TableCell>
            <Button onClick={() => openDialog("removeUser", user)} variant="outline">
              Remove
            </Button>
          </TableCell>
        );
      }

      if (!isOwner && isCurrentUser(user)) {
        return (
          <TableCell>
            <Button onClick={() => openDialog("leaveWorkspace")} variant="outline">
              Leave workspace
            </Button>
          </TableCell>
        );
      }

      // Nobody can remove the owner; an admin can't remove another admin.
      if (user.role !== "owner") {
        return (
          <TableCell>
            <RoleLocked lock={user.role === "admin" ? "owner" : "admin"}>
              <Button variant="outline" disabled>
                Remove
              </Button>
            </RoleLocked>
          </TableCell>
        );
      }

      return <TableCell />;
    },
    [currentUserRole, isCurrentUser, isOwner, openDialog, ssoManaged]
  );
  if (isLoading) {
    return (
      <>
        <SettingsSectionHeader title="Members" description="Manage workspace members and their roles" />
        <SettingsSection>
          <div className="flex flex-col gap-4">
            <div className="flex items-center justify-between gap-2">
              <Skeleton className="h-8 w-40" />
              <Skeleton className="h-8 w-20" />
            </div>
            <div className="flex flex-col gap-2">
              <Skeleton className="h-8 w-full" />
              <Skeleton className="h-8 w-full" />
              <Skeleton className="h-8 w-full" />
            </div>
          </div>
        </SettingsSection>
      </>
    );
  }

  return (
    <>
      <SettingsSectionHeader title="Members" description="Manage workspace members and their roles" />
      <SettingsSection>
        <div className="flex items-center justify-between">
          <SettingsSectionHeader
            size="sm"
            title="Workspace members"
            description={`${users.length} member${users.length > 1 ? "s" : ""} in this workspace`}
          />
          {!canManageUsers ? (
            <RoleLocked lock="admin">
              <Button icon="plus" variant="outline" disabled>
                Invite member
              </Button>
            </RoleLocked>
          ) : ssoManaged ? (
            <TooltipProvider delayDuration={0}>
              <Tooltip>
                <TooltipTrigger asChild>
                  <span tabIndex={0}>
                    <Button icon="plus" variant="outline" disabled>
                      Invite member
                    </Button>
                  </span>
                </TooltipTrigger>
                <TooltipContent side="bottom" className="p-2">
                  <p className="text-xs">{SSO_MANAGED_MEMBERSHIP_MESSAGE}</p>
                </TooltipContent>
              </Tooltip>
            </TooltipProvider>
          ) : featureFlags[Feature.SUBSCRIPTION] && isFreeTier ? (
            <TooltipProvider delayDuration={0}>
              <Tooltip>
                <TooltipTrigger asChild>
                  <span tabIndex={0}>
                    <Button icon="plus" variant="outline" disabled>
                      Invite member
                    </Button>
                  </span>
                </TooltipTrigger>
                <TooltipContent side="bottom" className="flex flex-col gap-1 p-2">
                  <p className="text-xs">Inviting members is not available on the Free plan.</p>
                  <Link href={settingsHref("billing")} className="text-xs text-primary-text hover:underline">
                    Upgrade to invite team members
                  </Link>
                </TooltipContent>
              </Tooltip>
            </TooltipProvider>
          ) : (
            <AddUserDialog
              open={dialogState.type === "addUser"}
              onOpenChange={(open) => (open ? openDialog("addUser") : closeDialog())}
              workspace={workspace}
            />
          )}
          {!isOwner && (
            <LeaveWorkspaceDialog
              user={users?.find(isCurrentUser)}
              workspace={workspace}
              open={dialogState.type === "leaveWorkspace"}
              onOpenChange={(open) => (open ? openDialog("leaveWorkspace") : closeDialog())}
            />
          )}
        </div>

        <div className="rounded-md border bg-surface-up">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead className="px-3">Email</TableHead>
                <TableHead className="px-3">Role</TableHead>
                <TableHead className="px-3">Added</TableHead>
                <TableHead className="px-3">Actions</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {users.map((user) => (
                <TableRow className="border-b last:border-b-0 h-12" key={user.id}>
                  <TableCell className="font-medium px-3">{user.email}</TableCell>
                  <TableCell className="px-3">{renderRoleCell(user)}</TableCell>
                  <TableCell className="text-muted-foreground px-3">{formatTimestamp(user.createdAt)}</TableCell>
                  {renderActionCell(user)}
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
      </SettingsSection>
      {!ssoManaged && (
        <SettingsSection>
          <div className={"flex items-center justify-end"}>
            {isOwner ? (
              <TransferOwnershipDialog
                open={dialogState.type === "transferOwnership"}
                onOpenChange={(open) =>
                  open ? openDialog("transferOwnership", dialogState.targetUser) : closeDialog()
                }
                workspace={workspace}
                workspaceUsers={users.filter((u) => u.role !== "owner" && u.role === "admin")}
              />
            ) : (
              <RoleLocked lock="owner" side="top">
                <Button variant="warningOutline" disabled>
                  <ArrowLeftRight className="w-4 h-4 mr-2" />
                  Transfer ownership
                </Button>
              </RoleLocked>
            )}
          </div>
        </SettingsSection>
      )}

      {canManageUsers && !isEmpty(invitations) && (
        <SettingsSection>
          <SettingsSectionHeader
            size="sm"
            title="Pending invitations"
            description={`${invitations.length} pending invitation${invitations.length > 1 ? "s" : ""}`}
          />
          <InvitationsTable workspaceId={workspace.id} invitations={invitations} />
        </SettingsSection>
      )}
      <RemoveUserDialog
        workspace={workspace}
        open={dialogState.type === "removeUser"}
        onOpenChange={(open) => (open ? openDialog("removeUser", dialogState.targetUser) : closeDialog())}
        user={dialogState.targetUser}
        onRemoved={() => mutate()}
      />
    </>
  );
}
