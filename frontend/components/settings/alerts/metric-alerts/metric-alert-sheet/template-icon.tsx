import { type LucideIcon } from "lucide-react";

export default function TemplateIcon({ icon: Icon }: { icon: LucideIcon }) {
  return <Icon className="size-4 shrink-0 text-muted-foreground" />;
}
