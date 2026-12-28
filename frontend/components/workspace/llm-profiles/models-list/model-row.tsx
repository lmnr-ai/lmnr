"use client";

import { X } from "lucide-react";

import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";

import { StatusIcon } from "./status-icon";
import { type ModelTestStatus, STATUS_ICON_SIZE } from "./types";

export function ModelRow({
  model,
  status,
  usage,
  onRemove,
}: {
  model: string;
  status: ModelTestStatus;
  /** Set when a signal or feature route pins this model; removing it would fail at save. */
  usage: string | null;
  onRemove: () => void;
}) {
  const removeButton = (
    <button
      type="button"
      aria-label={`Remove ${model}`}
      onClick={onRemove}
      disabled={status.state === "testing" || usage !== null}
      className="text-muted-foreground enabled:hover:text-destructive-text transition-colors disabled:opacity-40"
    >
      <X size={STATUS_ICON_SIZE} />
    </button>
  );

  return (
    <li className="flex items-center gap-2 min-h-8 px-2 text-xs border-b last:border-b-0">
      <span className="flex-1 min-w-0 truncate" title={model}>
        {model}
      </span>
      {usage ? <span className="shrink-0 text-muted-foreground">{usage}</span> : null}
      <StatusIcon status={status} />
      {usage ? (
        <Tooltip>
          <TooltipTrigger asChild>
            {/* A disabled button gets no pointer events, so the wrapper carries the tooltip. */}
            <span tabIndex={0} className="flex">
              {removeButton}
            </span>
          </TooltipTrigger>
          <TooltipContent side="left" className="max-w-xs">
            {usage}. Move them to another model before removing this one.
          </TooltipContent>
        </Tooltip>
      ) : (
        removeButton
      )}
    </li>
  );
}
