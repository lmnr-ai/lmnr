CREATE TABLE "report_target_projects" (
	"target_id" uuid NOT NULL,
	"project_id" uuid NOT NULL,
	"created_at" timestamp with time zone DEFAULT now() NOT NULL,
	CONSTRAINT "report_target_projects_pkey" PRIMARY KEY("target_id","project_id")
);
--> statement-breakpoint
ALTER TABLE "report_targets" ADD COLUMN "all_projects" boolean DEFAULT true NOT NULL;--> statement-breakpoint
ALTER TABLE "report_target_projects" ADD CONSTRAINT "report_target_projects_target_id_fkey" FOREIGN KEY ("target_id") REFERENCES "report_targets"("id") ON DELETE cascade ON UPDATE no action;--> statement-breakpoint
ALTER TABLE "report_target_projects" ADD CONSTRAINT "report_target_projects_project_id_fkey" FOREIGN KEY ("project_id") REFERENCES "projects"("id") ON DELETE cascade ON UPDATE no action;--> statement-breakpoint
CREATE INDEX "report_target_projects_project_id_idx" ON "report_target_projects" USING btree ("project_id" uuid_ops);