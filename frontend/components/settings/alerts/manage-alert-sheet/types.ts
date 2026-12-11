import { ALERT_TYPE, type AlertType, SEVERITY_LEVEL, type SeverityLevel } from "@/lib/actions/alerts/types";

import { type AlertFilterFormItem } from "../alert-filters-section";
import { type SlackChannelSelection } from "../slack-channel-picker";

export interface AlertFormValues {
  type: AlertType;
  name: string;
  /** True until the user types a name; the name then follows the rule. */
  autoName: boolean;
  signalName: string;
  slackChannels: SlackChannelSelection[];
  emailEnabled: boolean;
  severities: SeverityLevel[];
  skipSimilar: boolean;
  disabled: boolean;
  alertFilters: AlertFilterFormItem[];
}

export const CHART_FIELDS = ["count"] as const;

export const SEVERITY_OPTIONS = [SEVERITY_LEVEL.INFO, SEVERITY_LEVEL.WARNING, SEVERITY_LEVEL.CRITICAL] as const;

/** The preview chart's ranges, in hours. */
export const PREVIEW_RANGES = { "24h": 24, "7d": 168, "30d": 720 } as const;
export type PreviewRange = keyof typeof PREVIEW_RANGES;
export const PREVIEW_RANGE_KEYS = Object.keys(PREVIEW_RANGES) as PreviewRange[];

/** More messages a day than this, each sent on its own, are likely to be ignored. */
export const NOISY_EVENTS_PER_DAY = 5;

export const DEFAULT_VALUES: AlertFormValues = {
  type: ALERT_TYPE.SIGNAL_EVENT,
  name: "",
  autoName: true,
  signalName: "",
  slackChannels: [],
  emailEnabled: false,
  severities: [SEVERITY_LEVEL.CRITICAL],
  skipSimilar: true,
  disabled: false,
  alertFilters: [],
};
