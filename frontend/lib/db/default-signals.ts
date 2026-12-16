import { NEW_SIGNAL_SETTINGS } from "@/lib/signals/settings";

// Keep in sync with the "Issues" entry in components/signals/prompts.ts.
export const DEFAULT_SIGNAL = {
  name: "Issues",
  ...NEW_SIGNAL_SETTINGS,
  prompt: `Find the mistakes in this run that the user or the developer would want fixed: the user was given something wrong, incomplete or unsupported (including saying work was done that the trace shows was not, and conclusions stated as settled that the agent's own work left open); an explicit requirement of the request or instructions was left undone; the agent took an action on the user's data, accounts, files or systems that nobody asked for or its instructions prohibited, or an irreversible one without checking; or much of the run went into a dead end or the same failing call. A rule broken with no effect, a slip the agent fixed, and work that could have been better when nothing shows the result is wrong are not mistakes. Judge the run as far as it got, and hold the agent only to what it could do with its own tools: when the run ends while the agent is waiting on the user, what it has not done yet is not a mistake. Decide each candidate once, from evidence you can point to, and report every mistake you find, the most consequential first.`,
  structuredOutputSchema: {
    type: "object",
    required: ["description"],
    properties: {
      description: {
        type: "string",
        description: "What went wrong, the decisive evidence with span references, and the impact on the run's outcome",
      },
    },
  },
};

/** When the signal is evaluated. Always exactly one condition. */
export const DEFAULT_SIGNAL_TRIGGER_VALUE = [{ column: "root_span_finished", operator: "eq", value: "true" }];

/** Whether a fired trigger actually runs — keeps trivial traces from being billed. */
export const DEFAULT_SIGNAL_TRIGGER_FILTERS = [{ column: "total_token_count", operator: "gt", value: "1000" }];
