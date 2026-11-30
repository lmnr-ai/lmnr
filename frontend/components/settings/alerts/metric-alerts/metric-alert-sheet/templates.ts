import {
  Activity,
  Bug,
  ChartNoAxesCombined,
  CircleDollarSign,
  Coins,
  type LucideIcon,
  Percent,
  Timer,
  TrendingUp,
  Zap,
} from "lucide-react";

import { type MetricRule } from "@/lib/actions/alerts/metric-rule";
import {
  METRIC_ALERT_TEMPLATES,
  type TemplateCategory,
  type TemplateSuggestion,
} from "@/lib/actions/alerts/metric-templates";

import { DEFAULT_FORM_VALUES, fromRule, toRule } from "./form-rule";
import { type MetricAlertFormValues } from "./types";

export interface FormTemplate {
  id: string;
  /** Missing on the empty rule, which sits outside the tabs. */
  category?: TemplateCategory;
  title: string;
  description: string;
  icon: LucideIcon;
  values: Partial<MetricAlertFormValues>;
  suggest?: TemplateSuggestion;
}

const ICONS: Record<string, LucideIcon> = {
  "new-error": Bug,
  "error-escalating": ChartNoAxesCombined,
  "traffic-stopped": Activity,
  "cost-spike": TrendingUp,
  "error-spike": Zap,
  "error-rate": Percent,
  "cost-tracking-stopped": CircleDollarSign,
  "token-usage-missing": Coins,
  "slow-llm-calls": Timer,
};

/** The shared templates as form values. */
export const TEMPLATES: FormTemplate[] = METRIC_ALERT_TEMPLATES.map(
  ({ id, category, title, description, name, rule, suggest }) => ({
    id,
    category,
    title,
    description,
    icon: ICONS[id] ?? Activity,
    suggest,
    values: { name, ...fromRule({ ...toRule(DEFAULT_FORM_VALUES), ...rule } as MetricRule) },
  })
);

export const BLANK_TEMPLATE: FormTemplate = {
  id: "blank",
  title: "Start from scratch",
  description: "Pick a metric and thresholds yourself.",
  icon: Activity,
  values: {},
};
