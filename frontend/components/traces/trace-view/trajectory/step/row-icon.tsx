import SpanTypeIcon from "@/components/traces/span-type-icon";
import { type SpanType } from "@/lib/traces/types";

export default function RowIcon({ type, status }: { type: SpanType; status?: string }) {
  return (
    <SpanTypeIcon
      spanType={type}
      status={status}
      containerWidth={20}
      containerHeight={20}
      size={12}
      className="rounded-md"
    />
  );
}
