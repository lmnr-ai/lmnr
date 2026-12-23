import { type SignalField } from "@/lib/signals/fields";
import { NEW_SIGNAL_SETTINGS, type SignalSettings } from "@/lib/signals/settings";

export type EventTemplate = SignalSettings & {
  name: string;
  icon: "alert-circle" | "frown" | "target";
  prompt: string;
  fields: SignalField[];
};

const templates: EventTemplate[] = [
  {
    // Keep in sync with DEFAULT_SIGNAL in lib/db/default-signals.ts.
    name: "Issues",
    icon: "alert-circle",
    ...NEW_SIGNAL_SETTINGS,
    prompt: `Find the mistakes in this run that the user or the developer would want fixed: the user was given something wrong, incomplete or unsupported (including saying work was done that the trace shows was not, and conclusions stated as settled that the agent's own work left open); an explicit requirement of the request or instructions was left undone; the agent took an action on the user's data, accounts, files or systems that nobody asked for or its instructions prohibited, or an irreversible one without checking; or much of the run went into a dead end or the same failing call. A rule broken with no effect, a slip the agent fixed, and work that could have been better when nothing shows the result is wrong are not mistakes. Judge the run as far as it got, and hold the agent only to what it could do with its own tools: when the run ends while the agent is waiting on the user, what it has not done yet is not a mistake. Decide each candidate once, from evidence you can point to, and report every mistake you find, the most consequential first.`,
    fields: [
      {
        name: "description",
        type: "string",
        description: "What went wrong, the decisive evidence with span references, and the impact on the run's outcome",
      },
    ],
  },
  {
    name: "Intent",
    icon: "target",
    // Intent clusters are intents, not problems: nothing to report on or resolve.
    reportsEnabled: false,
    autoResolveEnabled: false,
    prompt: `What was the user trying to accomplish in this session?
Classify the primary intent.`,
    fields: [
      { name: "intent", type: "string", description: "The user's primary intent" },
      {
        name: "complexity",
        type: "enum",
        description: "Complexity of the user's request",
        options: [{ value: "simple" }, { value: "moderate" }, { value: "complex" }],
      },
    ],
  },
  {
    name: "Friction",
    icon: "frown",
    ...NEW_SIGNAL_SETTINGS,
    prompt: `Analyze this session for signs of user frustration or friction.
Look for confusion, repeated attempts, or poor user experience.`,
    fields: [
      { name: "description", type: "string", description: "Description of the friction or frustration observed" },
      {
        name: "severity",
        type: "enum",
        description: "Severity of the user friction",
        options: [{ value: "low" }, { value: "medium" }, { value: "high" }],
      },
    ],
  },
];

export default templates;
