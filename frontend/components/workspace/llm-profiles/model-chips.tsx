import { Badge } from "@/components/ui/badge";
import { Tooltip, TooltipContent, TooltipPortal, TooltipTrigger } from "@/components/ui/tooltip";

const CHIP = "h-5 max-w-full min-w-0 px-1.5 text-xs font-normal";

const chip = (model: string) => (
  <Badge key={model} variant="outline" className={CHIP} title={model}>
    <span className="truncate">{model}</span>
  </Badge>
);

/** Two models as chips, the rest in a "+N more" chip that lists them on hover. */
export function ModelChips({ models }: { models: string[] }) {
  const [first, second, ...hidden] = models;
  return (
    <div className="flex flex-wrap gap-1 py-2">
      {first && chip(first)}
      {/* The second chip shares a line with "+N more" and truncates first, so the cell stays within two lines. */}
      {second && (
        <div className="flex max-w-full min-w-0 gap-1">
          {chip(second)}
          {hidden.length > 0 && (
            <Tooltip>
              <TooltipTrigger asChild>
                <Badge variant="outline" className={`${CHIP} shrink-0 text-muted-foreground`}>
                  +{hidden.length} more
                </Badge>
              </TooltipTrigger>
              <TooltipPortal>
                {/* React events bubble through the portal to the row's onClick; stop them so the ids can be selected. */}
                <TooltipContent
                  side="bottom"
                  align="start"
                  className="max-h-80 max-w-md overflow-y-auto"
                  onClick={(e) => e.stopPropagation()}
                >
                  <ul className="flex list-disc flex-col gap-1 pl-4 marker:text-muted-foreground">
                    {hidden.map((model) => (
                      <li key={model} className="break-all">
                        {model}
                      </li>
                    ))}
                  </ul>
                </TooltipContent>
              </TooltipPortal>
            </Tooltip>
          )}
        </div>
      )}
    </div>
  );
}
