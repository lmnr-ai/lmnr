"use client";

import { Info } from "lucide-react";

import { Label } from "@/components/ui/label";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/components/ui/tooltip";

import SamplingSection from "../sampling-section";
import ConditionSummary from "./condition-summary";
import FiltersField from "./filters-field";
import TriggerPicker from "./trigger-picker";

export default function TriggersSection() {
  return (
    <div className="grid gap-2">
      <TooltipProvider delayDuration={200}>
        <div className="flex items-center gap-1.5">
          <Label className="text-sm font-medium">Trigger</Label>
          <Tooltip>
            <TooltipTrigger asChild>
              <Info className="w-3.5 h-3.5 text-muted-foreground cursor-help" />
            </TooltipTrigger>
            <TooltipContent side="right" className="max-w-64">
              <p>When should this Signal run?</p>
            </TooltipContent>
          </Tooltip>
        </div>
      </TooltipProvider>
      <div className="grid gap-6 rounded-lg ring-1 ring-border bg-surface-up p-4">
        <TriggerPicker />

        <div className="grid gap-2">
          <TooltipProvider delayDuration={200}>
            <div className="flex items-center gap-1.5">
              <Label className="text-sm font-medium">Filters</Label>
              <Tooltip>
                <TooltipTrigger asChild>
                  <Info className="w-3.5 h-3.5 text-muted-foreground cursor-help" />
                </TooltipTrigger>
                <TooltipContent side="right" className="max-w-64">
                  <p>Checked against the trace at the moment of the trigger. Every filter must match (AND).</p>
                </TooltipContent>
              </Tooltip>
            </div>
          </TooltipProvider>
          <FiltersField />
        </div>

        <SamplingSection />

        <ConditionSummary />
      </div>
    </div>
  );
}
