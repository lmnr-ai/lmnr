-- LAM-2736: `signals.fields` is the only definition of a signal's output. On Cloud, run the
-- first statement before the deploy, so the previous build's inserts no longer need the column,
-- and the drop after it. Self-hosted instances run both at startup.
ALTER TABLE "signals" ALTER COLUMN "structured_output_schema" DROP NOT NULL;--> statement-breakpoint
ALTER TABLE "signals" DROP COLUMN "structured_output_schema";
