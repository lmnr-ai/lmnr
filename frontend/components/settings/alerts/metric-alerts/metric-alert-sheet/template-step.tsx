import { Plus } from "lucide-react";

import { TEMPLATE_CATEGORIES } from "@/lib/actions/alerts/metric-templates";

import { type Suggestion } from "./suggestions";
import TemplateCard from "./template-card";
import TemplateIcon from "./template-icon";
import { BLANK_TEMPLATE, type FormTemplate, TEMPLATES } from "./templates";

interface TemplateStepProps {
  /** By template id. Empty until the project's data has been read. */
  suggestions: Record<string, Suggestion>;
  onPick: (template: FormTemplate) => void;
}

export default function TemplateStep({ suggestions, onPick }: TemplateStepProps) {
  return (
    <div className="flex flex-col gap-6">
      <p className="text-sm text-muted-foreground">Start from a common alert. You can change every number after.</p>
      {TEMPLATE_CATEGORIES.map((category) => (
        <section key={category} className="flex flex-col gap-2">
          <h3 className="text-xs font-medium text-muted-foreground">{category}</h3>
          <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
            {TEMPLATES.filter((template) => template.category === category).map((template) => (
              <TemplateCard
                key={template.id}
                template={template}
                suggestion={suggestions[template.id]}
                onPick={() => onPick(template)}
              />
            ))}
          </div>
        </section>
      ))}
      <button
        type="button"
        onClick={() => onPick(BLANK_TEMPLATE)}
        className="flex items-center gap-2 rounded-lg p-3 text-left transition-colors hover:overlay-hover focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        <TemplateIcon icon={Plus} />
        <span className="text-sm font-medium">{BLANK_TEMPLATE.title}</span>
        <span className="text-xs text-muted-foreground">{BLANK_TEMPLATE.description}</span>
      </button>
    </div>
  );
}
