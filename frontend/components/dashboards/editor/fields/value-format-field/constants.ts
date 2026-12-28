import { DollarSign, HardDrive, Hash, type LucideIcon, Percent, Timer } from "lucide-react";

import { type ValueFormatType } from "@/lib/charts/value-format";

export const FORMATS: Record<ValueFormatType, { label: string; title: string; icon: LucideIcon }> = {
  number: { label: "Number", title: "Number: 1,234.5, or 2.5M from a million", icon: Hash },
  duration: { label: "Duration", title: "Duration in seconds: 850ms, 4m 12s, 1h 3m", icon: Timer },
  percent: { label: "Percent", title: "Percent from a 0–1 ratio: 0.123 shows as 12.3%", icon: Percent },
  currency: { label: "Currency", title: "US dollars: $3.50, $0.0012", icon: DollarSign },
  bytes: { label: "Bytes", title: "Bytes: 512 B, 1.5 KB, 5 GB", icon: HardDrive },
};
