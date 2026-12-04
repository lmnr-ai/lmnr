import { ChevronRight } from "lucide-react";
import { useFormContext } from "react-hook-form";

import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";

import AlertFiltersSection from "../alert-filters-section";
import { type AlertFormValues } from "./types";

/** Folded away unless the alert has filters, so a set filter is never hidden. */
export default function FiltersField({ schema }: { schema: unknown }) {
  const { watch, getValues } = useFormContext<AlertFormValues>();
  const count = watch("alertFilters").length;

  return (
    <Collapsible defaultOpen={getValues("alertFilters").length > 0}>
      <CollapsibleTrigger className="group flex items-center gap-1.5 text-sm text-secondary-foreground hover:text-foreground">
        <ChevronRight className="size-3.5 text-muted-foreground transition-transform group-data-[state=open]:rotate-90" />
        Output filters
        {count > 0 && <span className="text-xs text-muted-foreground">{count}</span>}
      </CollapsibleTrigger>
      <CollapsibleContent className="pt-3">
        <AlertFiltersSection schema={schema} />
      </CollapsibleContent>
    </Collapsible>
  );
}
