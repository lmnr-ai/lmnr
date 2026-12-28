import { type Filter } from "@/lib/actions/common/filter-schemas";
import { type SignalField } from "@/lib/signals/fields";

/**
 * Why alert filter groups can never match the signal's payload, or `null`. Each column must be
 * an output field; an enum's value must be one of its options, and a number or score's value a
 * number, since the payload holds nothing else.
 */
export const alertFilterProblem = (groups: Filter[][], fields: SignalField[]): string | null => {
  const byName = new Map(fields.map((field) => [field.name, field]));
  const names = fields.map((field) => field.name).sort();
  for (const [i, group] of groups.entries()) {
    if (group.length === 0) return `filters[${i}] must have at least one condition`;
    for (const filter of group) {
      const field = byName.get(filter.column);
      if (!field) {
        return `filters[${i}]: column "${filter.column}" is not a field of the signal's output; fields: ${names.join(", ")}`;
      }
      const value = String(filter.value);
      if (field.type === "enum" && !field.options.some((option) => option.value === value)) {
        const options = field.options.map((option) => option.value).join(", ");
        return `filters[${i}]: "${value}" is not an option of "${field.name}"; options: ${options}`;
      }
      if ((field.type === "number" || field.type === "score") && (value.trim() === "" || isNaN(Number(value)))) {
        return `filters[${i}]: "${field.name}" is a ${field.type}, so its value must be a number`;
      }
    }
  }
  return null;
};
