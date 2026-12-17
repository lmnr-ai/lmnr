import { getDefaultSchemaFields, type SchemaField } from "@/components/signals/utils";
import { type Filter } from "@/lib/actions/common/filters";
import { Operator } from "@/lib/actions/common/operators";
import { type Signal } from "@/lib/actions/signals";
import { NEW_SIGNAL_SETTINGS } from "@/lib/signals/settings";

export type ManageSignalContentVariant = "sheet" | "panel";

export type TriggerFormItem = {
  /** Undefined for new triggers that haven't been saved yet */
  id?: string;
  /** When to evaluate. Exactly one condition — root span finished, or named spans. */
  conditions: Filter[];
  /** Whether a fired trigger actually runs. Total tokens / status. */
  filters: Filter[];
};

export type ManageSignalForm = Omit<Signal, "isSemantic" | "createdAt" | "id" | "structuredOutput"> & {
  id?: string;
  schemaFields: SchemaField[];
  testTraceId?: string;
  triggers: TriggerFormItem[];
};

const getDefaultTriggers = (): TriggerFormItem[] => [
  {
    conditions: [{ column: "root_span_finished", operator: Operator.Eq, value: "true" }],
    filters: [{ column: "total_token_count", operator: Operator.Gt, value: 1000 }],
  },
];

export const getDefaultValues = (projectId: string): ManageSignalForm => ({
  name: "",
  prompt: "",
  schemaFields: getDefaultSchemaFields(),
  projectId,
  testTraceId: "",
  triggers: getDefaultTriggers(),
  sampleRate: null,
  disabled: false,
  ...NEW_SIGNAL_SETTINGS,
  llmProfileId: null,
  llmModel: null,
});
