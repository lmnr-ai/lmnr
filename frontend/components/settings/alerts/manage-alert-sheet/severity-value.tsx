import { SeverityIcon } from "@/components/notifications/notification-panel/severity-icon";
import { SEVERITY_LABELS, type SeverityLevel } from "@/lib/actions/alerts/types";

/** A severity as it reads inside the rule sentence and on template cards. */
export default function SeverityValue({ severity }: { severity: SeverityLevel }) {
  return (
    <span className="inline-flex items-baseline gap-1 font-medium text-foreground">
      <SeverityIcon severity={severity} className="size-3 translate-y-0.5" />
      {SEVERITY_LABELS[severity].toLowerCase()}
    </span>
  );
}
