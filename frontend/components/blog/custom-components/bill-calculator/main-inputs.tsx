"use client";

import Cell from "@/components/landing/pricing/volume-inputs/cell";

import { type BillInputs } from "./model";
import { RETENTION_DAYS_STEPS, stepIndex, TEAM_SIZE_STEPS, TRACES_PER_DAY_STEPS, TURNS_PER_RUN_STEPS } from "./steps";

type MainInput = "tracesPerDay" | "turnsPerRun" | "teamSize" | "retentionDays";

interface Props {
  inputs: BillInputs;
  onChange: (input: MainInput, value: number) => void;
}

const FIELDS: { input: MainInput; label: string; help: string; steps: number[] }[] = [
  {
    input: "tracesPerDay",
    label: "Traces per day",
    help: "One trace per agent run or request.",
    steps: TRACES_PER_DAY_STEPS,
  },
  {
    input: "turnsPerRun",
    label: "Turns per run",
    help: "LLM calls in one run. Each call re-sends the conversation so far.",
    steps: TURNS_PER_RUN_STEPS,
  },
  {
    input: "teamSize",
    label: "Team size",
    help: "People who need a seat on the platform.",
    steps: TEAM_SIZE_STEPS,
  },
  {
    input: "retentionDays",
    label: "Retention (days)",
    help: "How long full traces must stay searchable. Plans that keep data for less don't count.",
    steps: RETENTION_DAYS_STEPS,
  },
];

const MainInputs = ({ inputs, onChange }: Props) => (
  <div className="grid gap-6 sm:grid-cols-2 sm:gap-8">
    {FIELDS.map(({ input, label, help, steps }) => (
      <Cell
        key={input}
        label={label}
        labelHelp={help}
        value={inputs[input].toLocaleString("en-US")}
        slider={{
          value: stepIndex(steps, inputs[input]),
          max: steps.length - 1,
          onChange: (i) => onChange(input, steps[i]),
        }}
      />
    ))}
  </div>
);

export default MainInputs;
