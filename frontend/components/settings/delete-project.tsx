"use client";

import { Loader2 } from "lucide-react";
import { useParams, useRouter } from "next/navigation";
import { useCallback, useState } from "react";

import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle, DialogTrigger } from "@/components/ui/dialog";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/components/ui/tooltip";
import { useProjectContext } from "@/contexts/project-context";
import { fetchApi } from "@/lib/api/fetch-api";
import { useToast } from "@/lib/hooks/use-toast";
import { track } from "@/lib/posthog";
import { cn } from "@/lib/utils";
import { type WorkspaceRole } from "@/lib/workspaces/types";

import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Label } from "../ui/label";
import { SettingsSection, SettingsSectionHeader } from "./settings-section";

export default function DeleteProject({ currentUserRole }: { currentUserRole: WorkspaceRole }) {
  const { project, projects } = useProjectContext();
  const { projectId } = useParams();
  const router = useRouter();
  const { toast } = useToast();

  // The API enforces both gates too.
  const canDelete = currentUserRole === "owner" || currentUserRole === "admin";
  // A workspace must keep at least one project — deleting the last one would strand the user with
  // no project to anchor the sidebar/settings.
  const isOnlyProject = projects.length <= 1;
  const isDisabled = !canDelete || isOnlyProject;

  const [inputProjectName, setInputProjectName] = useState<string>("");
  const [isDialogOpen, setIsDialogOpen] = useState(false);
  const [isLoading, setIsLoading] = useState<boolean>(false);

  const deleteProject = useCallback(async () => {
    if (isDisabled) {
      return;
    }

    if (inputProjectName !== project?.name) {
      toast({
        variant: "destructive",
        title: "Error",
        description: "Project name does not match",
      });
      return;
    }

    try {
      setIsLoading(true);

      const { error } = await fetchApi(`/api/projects/${projectId}`, {
        method: "DELETE",
      });

      if (error !== null) {
        toast({
          variant: "destructive",
          title: "Error",
          description: error,
        });
        return;
      }

      toast({
        title: "Project deleted successfully",
        description: "Redirecting to projects page...",
      });
      track("project", "deleted");

      router.push("/projects");
    } catch (error) {
      console.error(error);
      toast({
        variant: "destructive",
        title: "Error",
        description: error instanceof Error ? error.message : "Failed to delete the project. Please try again.",
      });
    } finally {
      setIsLoading(false);
    }
  }, [isDisabled, inputProjectName, project?.name, toast, projectId, router]);

  const resetAndClose = useCallback((open: boolean) => {
    setIsDialogOpen(open);
    setInputProjectName("");
  }, []);

  const isDeleteEnabled = inputProjectName === project?.name && !isLoading;

  return (
    <SettingsSection>
      <SettingsSectionHeader
        size="sm"
        title="Delete project"
        description="Permanently delete this project and all of its data. This action cannot be undone."
      />
      <Dialog open={isDialogOpen} onOpenChange={resetAndClose}>
        <DialogTrigger asChild>
          <TooltipProvider delayDuration={0}>
            <Tooltip>
              <TooltipTrigger asChild>
                {/* Span wrapper so the tooltip still receives pointer events when the button is disabled. */}
                <span className="w-fit">
                  <Button
                    icon="trash"
                    onClick={() => setIsDialogOpen(true)}
                    variant="outline"
                    disabled={isDisabled}
                    className="w-fit text-destructive-text border-destructive-border"
                  >
                    Delete project
                  </Button>
                </span>
              </TooltipTrigger>
              {isDisabled && (
                <TooltipContent>
                  {canDelete ? (
                    <>
                      This is the only project in the workspace.
                      <br />
                      Create another project before deleting this one.
                    </>
                  ) : (
                    "Only workspace owners and admins can delete projects."
                  )}
                </TooltipContent>
              )}
            </Tooltip>
          </TooltipProvider>
        </DialogTrigger>

        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle className="text-destructive-text">Delete project</DialogTitle>
          </DialogHeader>
          <div className="space-y-4">
            <p className="text-sm text-muted-foreground">
              This will permanently delete <span className="font-medium text-foreground">{project?.name}</span> and all
              of its data. This action cannot be undone.
            </p>

            <div className="flex flex-col gap-2">
              <Label htmlFor="project-name-input" className="text-secondary-foreground">
                Type <span className="font-medium text-foreground">{project?.name}</span> to confirm
              </Label>
              <Input
                id="project-name-input"
                autoFocus
                placeholder={project?.name}
                value={inputProjectName}
                onChange={(e) => setInputProjectName(e.target.value)}
                className={cn(
                  inputProjectName &&
                    inputProjectName !== project?.name &&
                    "border-destructive-border focus-visible:ring-destructive-border"
                )}
              />
              {inputProjectName && inputProjectName !== project?.name && (
                <p className="text-xs text-destructive-text">Project name does not match</p>
              )}
            </div>
          </div>

          <DialogFooter>
            <Button variant="outline" onClick={() => resetAndClose(false)} disabled={isLoading}>
              Cancel
            </Button>
            <Button variant="destructive" disabled={!isDeleteEnabled} onClick={deleteProject}>
              <Loader2 data-icon="inline-start" className={cn("mr-2 h-4 w-4", isLoading ? "animate-spin" : "hidden")} />
              Delete
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </SettingsSection>
  );
}
