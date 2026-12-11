import { Check } from "lucide-react";

import {
  DropdownMenuItem,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
} from "@/components/ui/dropdown-menu";

type Props<T extends string> = {
  label: string;
  value: T;
  options: Record<T, string>;
  onChange: (value: T) => void;
};

/** A "Label   Current value >" row whose submenu marks the current option with a check. */
const OptionSubmenu = <T extends string>({ label, value, options, onChange }: Props<T>) => (
  <DropdownMenuSub>
    {/* The trigger's chevron is also `ml-auto`; zero it so the value sits right beside it. */}
    <DropdownMenuSubTrigger className="[&>svg]:ml-0">
      <span>{label}</span>
      <span className="ml-auto text-muted-foreground">{options[value]}</span>
    </DropdownMenuSubTrigger>
    <DropdownMenuSubContent className="min-w-36">
      {(Object.keys(options) as T[]).map((key) => (
        <DropdownMenuItem key={key} onSelect={() => onChange(key)}>
          <span>{options[key]}</span>
          {key === value && <Check className="ml-auto size-3.5 text-foreground" />}
        </DropdownMenuItem>
      ))}
    </DropdownMenuSubContent>
  </DropdownMenuSub>
);

export default OptionSubmenu;
