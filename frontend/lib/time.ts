import { parseISO } from "date-fns";
import { z } from "zod/v4";

import { GroupByInterval } from "@/lib/clickhouse/modifiers";

const RelativeTimeInputSchema = z.object({
  pastHours: z
    .union([z.string(), z.number()])
    .transform(Number)
    .refine((hours) => Number.isFinite(hours) && hours > 0, {
      message: "pastHours must be a positive number",
    }),
});

const AbsoluteTimeInputSchema = z
  .object({
    startTime: z.string(),
    endTime: z.string(),
  })
  .refine(
    (data) => {
      const start = new Date(data.startTime);
      const end = new Date(data.endTime);

      if (isNaN(start.getTime()) || isNaN(end.getTime())) {
        return false;
      }

      return start < end;
    },
    {
      message: "Invalid date format or start date must be before end date",
    }
  );

const TimeInputSchema = z.union([RelativeTimeInputSchema, AbsoluteTimeInputSchema]);

const TimeParametersSchema = z.object({
  start_time: z.string(),
  end_time: z.string(),
  interval_unit: z.string(),
});

export type TimeInput = z.input<typeof TimeInputSchema>;
export type TimeParameters = z.infer<typeof TimeParametersSchema>;

const inferGroupByInterval = (startTime: Date, endTime: Date): GroupByInterval => {
  const diffInHours = (endTime.getTime() - startTime.getTime()) / 3_600_000;

  if (diffInHours <= 1) {
    return GroupByInterval.Minute;
  } else if (diffInHours <= 24 * 7) {
    return GroupByInterval.Hour;
  } else {
    return GroupByInterval.Day;
  }
};

export const convertToTimeParameters = (input: TimeInput, groupByInterval?: GroupByInterval): TimeParameters => {
  const validatedInput = TimeInputSchema.parse(input);

  if ("startTime" in validatedInput && "endTime" in validatedInput) {
    const start = parseISO(validatedInput.startTime);
    const end = parseISO(validatedInput.endTime);

    const interval = groupByInterval || inferGroupByInterval(start, end);

    return TimeParametersSchema.parse({
      start_time: start.toISOString().replace("T", " ").replace("Z", ""),
      end_time: end.toISOString().replace("T", " ").replace("Z", ""),
      interval_unit: interval.toUpperCase(),
    });
  }

  const now = new Date();
  const start = new Date(now.getTime() - validatedInput.pastHours * 3_600_000);

  const interval = groupByInterval || inferGroupByInterval(start, now);

  return TimeParametersSchema.parse({
    start_time: start.toISOString().replace("T", " ").replace("Z", ""),
    end_time: now.toISOString().replace("T", " ").replace("Z", ""),
    interval_unit: interval.toUpperCase(),
  });
};
