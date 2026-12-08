"use client";

import { useState } from "react";

import { useProjectContext } from "@/contexts/project-context";
import { DEFAULT_TRACE_END_TRIGGER, type TraceEndTrigger as Trigger } from "@/lib/actions/project/types";
import { fetchApi } from "@/lib/api/fetch-api";
import { useToast } from "@/lib/hooks/use-toast";

import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "../ui/select";
import { SettingsSection, SettingsSectionHeader } from "./settings-section";

type TriggerType = Trigger["type"];

const TYPE_LABELS: Record<TriggerType, string> = {
  rootSpanFinished: "Root span finished",
  spanName: "A span with one of these names finished",
};

const parseNames = (text: string) =>
  text
    .split(",")
    .map((n) => n.trim())
    .filter(Boolean);

// When a trace counts as finished, so AI search embeds it. Same choices as a signal's trigger.
export default function TraceEndTrigger() {
  const { project, mutateProject } = useProjectContext();
  const { toast } = useToast();
  const stored: Trigger = project?.settings.traceEndTrigger ?? DEFAULT_TRACE_END_TRIGGER;

  const [type, setType] = useState<TriggerType>(stored.type);
  const [names, setNames] = useState(stored.type === "spanName" ? stored.spanNames.join(", ") : "");
  const [isSaving, setIsSaving] = useState(false);

  const draft: Trigger | null =
    type === "rootSpanFinished"
      ? { type }
      : parseNames(names).length > 0
        ? { type, spanNames: parseNames(names) }
        : null;
  const isDirty = draft !== null && JSON.stringify(draft) !== JSON.stringify(stored);

  const save = async () => {
    if (!project || !draft) return;
    setIsSaving(true);
    const { error } = await fetchApi(`/api/projects/${project.id}/settings`, {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ settings: { traceEndTrigger: draft } }),
    });
    setIsSaving(false);
    if (error) {
      toast({ variant: "destructive", title: error });
      return;
    }
    mutateProject((cur) => (cur ? { ...cur, settings: { ...cur.settings, traceEndTrigger: draft } } : cur), {
      revalidate: false,
    });
    toast({ title: "Trace end trigger saved" });
  };

  return (
    <SettingsSection>
      <SettingsSectionHeader
        size="sm"
        title="Trace end"
        description="When a trace counts as finished. AI search embeds a trace at that point, so spans that end later are not searchable. The trace health check reports traces that get spans after it."
      />
      <div className="flex flex-col gap-2 max-w-xl">
        <Select value={type} onValueChange={(v) => setType(v as TriggerType)}>
          <SelectTrigger className="w-80">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {(Object.keys(TYPE_LABELS) as TriggerType[]).map((t) => (
              <SelectItem key={t} value={t}>
                {TYPE_LABELS[t]}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        {type === "spanName" && (
          <Input
            placeholder="Span names, separated by commas"
            value={names}
            onChange={(e) => setNames(e.target.value)}
          />
        )}
        <div>
          <Button size="sm" onClick={save} disabled={!isDirty || isSaving}>
            Save
          </Button>
        </div>
      </div>
    </SettingsSection>
  );
}
