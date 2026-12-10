import { type ValueFormat } from "@/lib/charts/value-format";

import {
  DECIMALS,
  DURATION_INPUTS,
  DURATION_OUTPUTS,
  FORMAT_TYPES,
  INITIAL_FORMATS,
  NUMBER_STYLES,
  PERCENT_INPUTS,
} from "./constants";
import OptionSelect from "./option-select";

interface ValueFormatPickerProps {
  format?: ValueFormat;
  onChange: (format: ValueFormat | null) => void;
}

/** One column's format: its type, then the options that type takes. */
const ValueFormatPicker = ({ format, onChange }: ValueFormatPickerProps) => {
  const decimals = format && (format.type !== "duration" || (format.output ?? "auto") !== "auto") && (
    <OptionSelect
      label="Decimals"
      value={format.decimals == null ? "auto" : String(format.decimals)}
      options={DECIMALS}
      onChange={(value) => onChange({ ...format, decimals: value === "auto" ? undefined : Number(value) })}
    />
  );

  return (
    <div className="grid grid-cols-2 gap-2">
      <OptionSelect
        label="Format"
        value={format?.type ?? "default"}
        options={FORMAT_TYPES}
        onChange={(type) => onChange(type === "default" ? null : INITIAL_FORMATS[type])}
      />
      {format?.type === "duration" && (
        <>
          <OptionSelect
            label="Values are in"
            value={format.input}
            options={DURATION_INPUTS}
            onChange={(input) => onChange({ ...format, input })}
          />
          <OptionSelect
            label="Show as"
            value={format.output ?? "auto"}
            options={DURATION_OUTPUTS}
            onChange={(output) => onChange({ ...format, output })}
          />
        </>
      )}
      {format?.type === "number" && (
        <OptionSelect
          label="Style"
          value={format.compact ? "compact" : "plain"}
          options={NUMBER_STYLES}
          onChange={(style) => onChange({ ...format, compact: style === "compact" })}
        />
      )}
      {format?.type === "percent" && (
        <OptionSelect
          label="Values are"
          value={format.input}
          options={PERCENT_INPUTS}
          onChange={(input) => onChange({ ...format, input })}
        />
      )}
      {decimals}
    </div>
  );
};

export default ValueFormatPicker;
