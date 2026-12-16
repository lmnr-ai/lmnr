"use client";

import { ChevronRight } from "lucide-react";

import { Input } from "@/components/ui/input";

import { type BillInputs } from "./model";

type AdvancedInput = Exclude<keyof BillInputs, "tracesPerDay" | "turnsPerRun" | "teamSize">;

interface Field {
  input: AdvancedInput;
  label: string;
  help: string;
  min: number;
  max: number;
  step: number;
}

const FIELDS: Field[] = [
  {
    input: "systemPromptTokens",
    label: "System prompt tokens",
    help: "Instructions and tool definitions sent on every call.",
    min: 0,
    max: 200_000,
    step: 100,
  },
  {
    input: "newTokensPerTurn",
    label: "New tokens per turn",
    help: "Model reply plus tool results added to the history each turn.",
    min: 0,
    max: 200_000,
    step: 50,
  },
  { input: "toolCallsPerTurn", label: "Tool calls per turn", help: "Each is its own span.", min: 0, max: 50, step: 1 },
  {
    input: "bytesPerToken",
    label: "Logged bytes per token",
    help: "Payload size a span logger writes per token, before deduplication.",
    min: 0.5,
    max: 20,
    step: 0.1,
  },
  {
    input: "scoresPerTrace",
    label: "Eval scores per trace",
    help: "Scores attached to each trace (Langfuse units, Braintrust scores).",
    min: 0,
    max: 100,
    step: 1,
  },
  {
    input: "signalCoveragePct",
    label: "Traces analyzed by Signals (%)",
    help: "Laminar only. Off by default so the comparison is storage against storage.",
    min: 0,
    max: 100,
    step: 5,
  },
  {
    input: "signalsPerTrace",
    label: "Signals per analyzed trace",
    help: "Each Signal on a trace is a separate Signal run.",
    min: 1,
    max: 20,
    step: 1,
  },
];

interface Props {
  inputs: BillInputs;
  onChange: (input: AdvancedInput, value: number) => void;
  onToggle: (open: boolean) => void;
}

// A native <details> stays usable, and collapsed, without JavaScript.
const AdvancedSettings = ({ inputs, onChange, onToggle }: Props) => (
  <details className="group" onToggle={(e) => onToggle(e.currentTarget.open)}>
    <summary className="flex cursor-pointer list-none items-center gap-1 text-sm text-foreground-300 hover:text-white [&::-webkit-details-marker]:hidden">
      <ChevronRight className="size-4 transition-transform group-open:rotate-90" />
      Advanced settings
    </summary>
    <div className="mt-4 grid gap-4 sm:grid-cols-2">
      {FIELDS.map(({ input, label, help, min, max, step }) => (
        <label key={input} className="flex flex-col gap-1">
          <span className="text-sm text-white">{label}</span>
          <Input
            type="number"
            inputMode="decimal"
            size="md"
            min={min}
            max={max}
            step={step}
            // Uncontrolled so the field can be emptied mid-edit; blur shows the value in use.
            defaultValue={inputs[input]}
            onChange={(e) => {
              const value = e.currentTarget.valueAsNumber;
              if (Number.isFinite(value)) onChange(input, Math.min(max, Math.max(min, value)));
            }}
            onBlur={(e) => {
              e.currentTarget.value = String(inputs[input]);
            }}
          />
          <span className="text-xs text-foreground-400">{help}</span>
        </label>
      ))}
    </div>
  </details>
);

export default AdvancedSettings;
