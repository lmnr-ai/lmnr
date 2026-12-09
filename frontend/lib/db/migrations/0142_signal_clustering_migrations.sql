CREATE TABLE IF NOT EXISTS "signal_clustering_migrations" (
	"signal_id" uuid PRIMARY KEY NOT NULL,
	"project_id" uuid NOT NULL,
	"created_at" timestamp with time zone DEFAULT now() NOT NULL,
	"dissolved_at" timestamp with time zone,
	"republished_until" timestamp with time zone
);
--> statement-breakpoint
ALTER TABLE "signal_clustering_migrations" ADD CONSTRAINT "signal_clustering_migrations_project_id_fkey" FOREIGN KEY ("project_id") REFERENCES "projects"("id") ON DELETE cascade ON UPDATE no action;--> statement-breakpoint
ALTER TABLE "signal_clustering_migrations" ADD CONSTRAINT "signal_clustering_migrations_signal_id_fkey" FOREIGN KEY ("signal_id") REFERENCES "signals"("id") ON DELETE cascade ON UPDATE no action;--> statement-breakpoint
-- Every signal that exists now was clustered by the organic clusterer; the app-server switches
-- each one to the LLM clusterer and deletes its row (LAM-2609, `clustering/private/migration.rs`).
INSERT INTO "signal_clustering_migrations" ("signal_id", "project_id")
SELECT "id", "project_id" FROM "signals"
ON CONFLICT DO NOTHING;
