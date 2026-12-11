import { useFormContext } from "react-hook-form";

import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { type SignalRow } from "@/lib/actions/signals";

import Field from "./field";
import { type AlertFormValues } from "./types";

export type SignalOption = Pick<SignalRow, "id" | "name" | "prompt">;

export default function SignalField({ signals }: { signals: SignalOption[] }) {
  const { watch, setValue } = useFormContext<AlertFormValues>();

  const change = (name: string) => {
    setValue("signalName", name, { shouldDirty: true });
    // Filters are built on one signal's output fields, so they do not carry over.
    setValue("alertFilters", [], { shouldDirty: true });
  };

  return (
    <Field label="Signal">
      <Select value={watch("signalName")} onValueChange={change}>
        <SelectTrigger>
          <SelectValue placeholder="Select a signal" />
        </SelectTrigger>
        <SelectContent className="max-w-[var(--radix-select-trigger-width)]">
          {signals.map((s) => (
            <SelectItem key={s.id} value={s.name} description={s.prompt}>
              {s.name}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    </Field>
  );
}
