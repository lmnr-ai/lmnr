import { Pencil } from "lucide-react";
import { useFormContext, useWatch } from "react-hook-form";

import { type AlertFormValues } from "./types";
import { suggestedName } from "./utils";

/** The alert's name as the sheet's title, editable in place. Follows the rule until the user types one. */
export default function NameField() {
  const { control, setValue } = useFormContext<AlertFormValues>();
  const values = useWatch({ control }) as AlertFormValues;

  return (
    <label className="group flex w-fit max-w-full cursor-text items-center gap-2 rounded-md px-2 py-1 transition-colors hover:overlay-hover focus-within:overlay-hover">
      <input
        aria-label="Alert name"
        placeholder="Name this alert"
        autoComplete="off"
        className="field-sizing-content min-w-[8ch] bg-transparent text-base font-medium outline-none placeholder:text-muted-foreground"
        value={values.autoName ? suggestedName(values) : values.name}
        onChange={(e) => {
          setValue("autoName", false);
          setValue("name", e.target.value, { shouldDirty: true });
        }}
      />
      <Pencil className="size-3 shrink-0 text-muted-foreground transition-colors group-hover:text-foreground" />
    </label>
  );
}
