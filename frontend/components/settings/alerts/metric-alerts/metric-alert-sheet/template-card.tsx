import { COMPARE_TO_LABELS } from "../constants";
import { formatRuleValue } from "../utils";
import { DEFAULT_FORM_VALUES, toRule } from "./form-rule";
import LevelValue from "./level-value";
import { type Suggestion } from "./suggestions";
import TemplateIcon from "./template-icon";
import { type FormTemplate } from "./templates";

interface TemplateCardProps {
  template: FormTemplate;
  /** Thresholds proposed from the project's last 7 days. */
  suggestion?: Suggestion;
  onPick: () => void;
}

export default function TemplateCard({ template, suggestion, onPick }: TemplateCardProps) {
  const rule = toRule({ ...DEFAULT_FORM_VALUES, ...template.values, ...suggestion });

  return (
    <button
      type="button"
      onClick={onPick}
      className="flex flex-col gap-2 rounded-lg p-3 text-left transition-colors overlay-hover hover:overlay-selected focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
    >
      <span className="flex items-center gap-2">
        <TemplateIcon icon={template.icon} />
        <span className="text-sm font-medium">{template.title}</span>
      </span>
      <span className="text-xs text-muted-foreground">{template.description}</span>
      {/* Pinned to the bottom, so the thresholds of cards in one row line up. */}
      <span className="mt-auto flex flex-wrap items-baseline gap-x-2 pt-1 text-xs text-secondary-foreground">
        {rule.direction === "below" && "below"}
        {rule.condition.type === "new" && "more than"}
        {rule.warning != null && <LevelValue level="warning" value={formatRuleValue(rule, rule.warning)} />}
        {rule.critical != null && <LevelValue level="critical" value={formatRuleValue(rule, rule.critical)} />}
        {rule.condition.type === "change" && <span>vs {COMPARE_TO_LABELS[rule.condition.compareTo]}</span>}
        {rule.condition.type === "new" && <span>failed spans in an hour</span>}
        {rule.condition.type === "escalating" && <span>vs its busiest hour before</span>}
        {rule.condition.type === "unusual" && <span>and unusual for the time of day</span>}
        {suggestion && <span className="text-muted-foreground">suggested from your data</span>}
      </span>
    </button>
  );
}
