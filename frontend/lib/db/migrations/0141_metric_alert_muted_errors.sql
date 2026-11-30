CREATE TABLE "metric_alert_muted_errors" (
	"project_id" uuid NOT NULL,
	"fingerprint" text NOT NULL,
	"created_at" timestamp with time zone DEFAULT now() NOT NULL,
	CONSTRAINT "metric_alert_muted_errors_pkey" PRIMARY KEY("project_id","fingerprint")
);
--> statement-breakpoint
ALTER TABLE "metric_alert_muted_errors" ADD CONSTRAINT "metric_alert_muted_errors_project_id_fkey" FOREIGN KEY ("project_id") REFERENCES "projects"("id") ON DELETE cascade ON UPDATE no action;