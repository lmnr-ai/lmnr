"use client";

import { AlertTriangle, ExternalLink, Info } from "lucide-react";
import Link from "next/link";
import { useParams } from "next/navigation";
import { useEffect } from "react";
import { Controller, useFormContext } from "react-hook-form";
import useSWR from "swr";

import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  selectTriggerWithIconClassName,
  SelectValue,
} from "@/components/ui/select";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/components/ui/tooltip";
import { ProviderIcon } from "@/components/workspace/llm-profiles/provider-icon";
import { useFeatureFlags } from "@/contexts/feature-flags-context";
import { useProjectContext } from "@/contexts/project-context";
import { type LlmProfileOption } from "@/lib/actions/llm-profiles";
import { PROVIDER_LABELS } from "@/lib/actions/llm-profiles/schema";
import { swrFetcher } from "@/lib/api/fetch-api";
import { Feature } from "@/lib/features/features";
import { cn } from "@/lib/utils";

import { type ManageSignalForm } from "./types";

/**
 * Profile + model picker for self-hosted deployments. New signals must pick
 * both; an existing signal with no profile keeps running on env credentials
 * and is nudged to migrate.
 */
export default function LlmProfileSection() {
  const featureFlags = useFeatureFlags();
  if (!featureFlags[Feature.SIGNAL_LLM_PROFILES]) return null;
  return <LlmProfileFields />;
}

function LlmProfileFields() {
  const { projectId } = useParams();
  const { settingsHref } = useProjectContext();
  const { control, watch, setValue, getValues } = useFormContext<ManageSignalForm>();
  const { data: profiles, isLoading } = useSWR<LlmProfileOption[]>(
    `/api/projects/${projectId}/llm-profiles`,
    swrFetcher
  );

  const isExisting = Boolean(getValues("id"));
  const profileId = watch("llmProfileId");
  const selectedProfile = profiles?.find((p) => p.id === profileId);
  const models = selectedProfile?.models ?? [];
  const isEmpty = !isLoading && (profiles?.length ?? 0) === 0;

  // Preselect the only profile (and its first model) on a fresh form so the common case is one click fewer.
  useEffect(() => {
    if (!profiles || profiles.length !== 1 || isExisting || getValues("llmProfileId")) return;
    const [only] = profiles;
    setValue("llmProfileId", only.id, { shouldDirty: true, shouldValidate: true });
    setValue("llmModel", only.models[0] ?? null, { shouldDirty: true, shouldValidate: true });
  }, [profiles, isExisting, getValues, setValue]);

  // A selected profile always carries a model, so the form never sits in a "select a model" state.
  const firstModel = models[0];
  useEffect(() => {
    if (!selectedProfile || !firstModel || getValues("llmModel")) return;
    setValue("llmModel", firstModel, { shouldDirty: true, shouldValidate: true });
  }, [selectedProfile, firstModel, getValues, setValue]);

  const settingsLink = (
    <Link
      href={settingsHref("llm-profiles")}
      className="inline-flex items-center gap-1 text-xs text-primary-text underline-offset-2 hover:underline"
    >
      Settings
      <ExternalLink className="size-3" />
    </Link>
  );

  return (
    <div className="grid gap-3">
      <div className="flex items-start justify-between gap-4">
        <TooltipProvider delayDuration={200}>
          <div className="flex h-8 shrink-0 items-center gap-1.5">
            <Label className="text-sm font-medium">LLM</Label>
            <Tooltip>
              <TooltipTrigger asChild>
                <Info className="h-3.5 w-3.5 cursor-help text-muted-foreground" />
              </TooltipTrigger>
              <TooltipContent side="right" className="max-w-64">
                <p>
                  The model that reads each trace and decides whether to report an event. It runs on the LLM
                  profile&apos;s credentials, so usage is billed to that provider account.
                </p>
                <p className="mt-1.5">Manage profiles in {settingsLink}</p>
              </TooltipContent>
            </Tooltip>
          </div>
        </TooltipProvider>
        <div className="grid min-w-0 max-w-[400px] flex-1 grid-cols-2 gap-2">
          <Controller
            control={control}
            name="llmProfileId"
            rules={{ validate: (v) => isExisting || !!v || "Select an LLM profile" }}
            render={({ field, fieldState }) => {
              // Radix Select ignores picking the current value, so clearing is handled on the item itself.
              const clearProfile = () => {
                field.onChange(null);
                setValue("llmModel", null, { shouldDirty: true, shouldValidate: true });
              };
              return (
                <div className="min-w-0">
                  <Select
                    value={field.value ?? ""}
                    disabled={isEmpty || isLoading}
                    onValueChange={(v) => {
                      field.onChange(v);
                      const next = profiles?.find((p) => p.id === v);
                      setValue("llmModel", next?.models[0] ?? null, { shouldDirty: true, shouldValidate: true });
                    }}
                  >
                    <SelectTrigger className={cn("h-8 text-sm", selectTriggerWithIconClassName)}>
                      <SelectValue placeholder={isEmpty ? "No profiles yet" : "Profile"} />
                    </SelectTrigger>
                    <SelectContent>
                      {profiles?.map((p) => (
                        <SelectItem
                          key={p.id}
                          value={p.id}
                          onPointerUp={() => p.id === field.value && clearProfile()}
                          onKeyDown={(e) =>
                            (e.key === "Enter" || e.key === " ") && p.id === field.value && clearProfile()
                          }
                        >
                          <span className="flex min-w-0 items-center gap-2 leading-none">
                            <ProviderIcon provider={p.provider} className="shrink-0" />
                            <span className="truncate">{p.name}</span>
                            <span className="truncate text-xs text-muted-foreground">
                              {PROVIDER_LABELS[p.provider]}
                            </span>
                          </span>
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                  {fieldState.error && <p className="mt-1 text-xs text-destructive-text">{fieldState.error.message}</p>}
                </div>
              );
            }}
          />
          <Controller
            control={control}
            name="llmModel"
            rules={{ validate: (v) => (isExisting && !getValues("llmProfileId")) || !!v || "Select a model" }}
            render={({ field, fieldState }) => (
              <div className="min-w-0">
                <Select value={field.value ?? ""} disabled={!selectedProfile} onValueChange={field.onChange}>
                  <SelectTrigger className="h-8 text-sm">
                    <SelectValue placeholder="Model" />
                  </SelectTrigger>
                  <SelectContent className="max-w-md">
                    {models.map((m) => (
                      // min-w-0 lets the item text shrink, so a long model id truncates instead of clipping.
                      <SelectItem key={m} value={m} title={m} className="[&>span]:min-w-0">
                        <span className="block truncate">{m}</span>
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
                {fieldState.error && <p className="mt-1 text-xs text-destructive-text">{fieldState.error.message}</p>}
              </div>
            )}
          />
        </div>
      </div>
      {isExisting && !profileId && (
        <div className="flex items-start gap-2 rounded-md border border-yellow-500/40 bg-yellow-500/10 p-3 text-xs">
          <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-yellow-600" />
          <p>
            This signal runs on the server&apos;s <code>LLM_PROVIDER</code> environment configuration. Select an LLM
            profile and model to move it to workspace-managed credentials.
          </p>
        </div>
      )}
      {isEmpty && (
        <p className="text-xs text-muted-foreground">
          Add an LLM profile in workspace settings before creating a signal.
        </p>
      )}
    </div>
  );
}
