import { get } from "lodash";
import { MessageCircle } from "lucide-react";

interface ModelIndicatorProps {
  attributes: Record<string, any>;
}

const getSpanModel = (attributes?: Record<string, any>): string =>
  get(attributes, "gen_ai.response.model") || get(attributes, "gen_ai.request.model") || "";

// Put the label in a `truncate` span: long fine-tuned or gateway model ids must cut off, not wrap out of the pill.
export const MODEL_PILL_CLS =
  "h-6 w-fit max-w-full min-w-0 flex items-center gap-1 rounded-md px-2 text-xs font-mono bg-llm-foreground/15 text-llm-foreground";

export const ModelIndicator = ({ attributes }: ModelIndicatorProps) => {
  const model = getSpanModel(attributes);

  if (!model) return null;

  return (
    <span className={MODEL_PILL_CLS} title={model}>
      <MessageCircle size={12} className="min-w-3 shrink-0" />
      <span className="truncate">{model}</span>
    </span>
  );
};
