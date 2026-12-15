CREATE TABLE "trace_import_items" (
	"import_id" uuid NOT NULL,
	"project_id" uuid NOT NULL,
	"source_trace_id" text NOT NULL,
	"trace_id" uuid NOT NULL,
	"status" text DEFAULT 'pending' NOT NULL,
	"span_count" integer DEFAULT 0 NOT NULL,
	"start_time" timestamp with time zone,
	"error" text,
	"updated_at" timestamp with time zone DEFAULT now() NOT NULL,
	CONSTRAINT "trace_import_items_pkey" PRIMARY KEY("import_id","source_trace_id")
);
--> statement-breakpoint
CREATE TABLE "trace_imports" (
	"id" uuid PRIMARY KEY DEFAULT gen_random_uuid() NOT NULL,
	"project_id" uuid NOT NULL,
	"source" text NOT NULL,
	"status" text DEFAULT 'discovering' NOT NULL,
	"config" jsonb DEFAULT '{}'::jsonb NOT NULL,
	"secrets_nonce" text,
	"secrets_value" text,
	"start_time" timestamp with time zone NOT NULL,
	"max_traces" integer NOT NULL,
	"total_traces" integer DEFAULT 0 NOT NULL,
	"skipped_traces" integer DEFAULT 0 NOT NULL,
	"error" text,
	"created_at" timestamp with time zone DEFAULT now() NOT NULL,
	"updated_at" timestamp with time zone DEFAULT now() NOT NULL,
	"finished_at" timestamp with time zone
);
--> statement-breakpoint
ALTER TABLE "trace_import_items" ADD CONSTRAINT "trace_import_items_import_id_fkey" FOREIGN KEY ("import_id") REFERENCES "trace_imports"("id") ON DELETE cascade ON UPDATE no action;--> statement-breakpoint
ALTER TABLE "trace_import_items" ADD CONSTRAINT "trace_import_items_project_id_fkey" FOREIGN KEY ("project_id") REFERENCES "projects"("id") ON DELETE cascade ON UPDATE no action;--> statement-breakpoint
ALTER TABLE "trace_imports" ADD CONSTRAINT "trace_imports_project_id_fkey" FOREIGN KEY ("project_id") REFERENCES "projects"("id") ON DELETE cascade ON UPDATE no action;--> statement-breakpoint
CREATE UNIQUE INDEX "trace_import_items_project_trace_idx" ON "trace_import_items" USING btree ("project_id" uuid_ops,"trace_id" uuid_ops) WHERE status <> 'failed' OR start_time IS NOT NULL;--> statement-breakpoint
CREATE INDEX "trace_import_items_in_flight_idx" ON "trace_import_items" USING btree ("status" text_ops,"updated_at") WHERE status IN ('pending', 'copying');--> statement-breakpoint
CREATE INDEX "trace_imports_project_id_idx" ON "trace_imports" USING btree ("project_id" uuid_ops);--> statement-breakpoint
CREATE INDEX "trace_imports_active_idx" ON "trace_imports" USING btree ("status" text_ops) WHERE status IN ('discovering', 'copying');