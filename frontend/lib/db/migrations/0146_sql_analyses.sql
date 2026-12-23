CREATE TABLE "sql_analyses" (
	"id" uuid PRIMARY KEY DEFAULT gen_random_uuid() NOT NULL,
	"project_id" uuid NOT NULL,
	"query" text NOT NULL,
	"query_hash" text NOT NULL,
	"status" text DEFAULT 'running' NOT NULL,
	"total_runs" integer DEFAULT 0 NOT NULL,
	"done_runs" integer DEFAULT 0 NOT NULL,
	"failed_runs" integer DEFAULT 0 NOT NULL,
	"unanswerable_runs" integer DEFAULT 0 NOT NULL,
	"deadline" timestamp with time zone NOT NULL,
	"created_at" timestamp with time zone DEFAULT now() NOT NULL,
	"updated_at" timestamp with time zone DEFAULT now() NOT NULL,
	"finished_at" timestamp with time zone
);
--> statement-breakpoint
CREATE TABLE "sql_analysis_runs" (
	"analysis_id" uuid NOT NULL,
	"run_id" uuid NOT NULL,
	"outcome" text NOT NULL,
	"created_at" timestamp with time zone DEFAULT now() NOT NULL,
	CONSTRAINT "sql_analysis_runs_pkey" PRIMARY KEY("analysis_id","run_id")
);
--> statement-breakpoint
ALTER TABLE "sql_analyses" ADD CONSTRAINT "sql_analyses_project_id_fkey" FOREIGN KEY ("project_id") REFERENCES "projects"("id") ON DELETE cascade ON UPDATE no action;--> statement-breakpoint
ALTER TABLE "sql_analysis_runs" ADD CONSTRAINT "sql_analysis_runs_analysis_id_fkey" FOREIGN KEY ("analysis_id") REFERENCES "sql_analyses"("id") ON DELETE cascade ON UPDATE no action;--> statement-breakpoint
CREATE INDEX "sql_analyses_project_id_query_hash_idx" ON "sql_analyses" USING btree ("project_id" uuid_ops,"query_hash" text_ops);--> statement-breakpoint
CREATE INDEX "sql_analyses_project_id_created_at_idx" ON "sql_analyses" USING btree ("project_id" uuid_ops,"created_at" timestamptz_ops);