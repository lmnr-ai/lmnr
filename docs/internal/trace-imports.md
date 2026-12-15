# Trace imports (`app-server/src/trace_imports/`)

Copies a project's existing traces out of another observability tool into Laminar, as normal traces.

## Surface

- `/api/v1/projects/{project_id}/trace-imports`, called by the Next.js app (which authorizes the project):
  - `POST /estimate`: size estimate before anything is copied.
  - `POST`: create.
  - `GET`: list, last 100.
  - `GET /{id}`: one import, with trace counts by state.
  - `POST /{id}/cancel`.
- Body: `{ source, credentials, config, startTime?, maxTraces? }`. `credentials` and `config` are the connector's to parse. `startTime` defaults to 7 days ago.
- There is no `/v1` (project API key) surface yet.

## Connector vs. shared pipeline

- A connector implements `source::TraceSource` and is registered by name in `source::build_source`:
  - `count_traces`.
  - `list_traces`: newest-first pages of root trace ids.
  - `fetch_trace(id, since)`: the trace converted to `trace::ImportedTrace`.
  - `trace_id`: a deterministic Laminar trace id.
- Everything after conversion is source-agnostic and shared by every connector. It is also meant for other trace files, such as uploaded coding-agent sessions.
  - `ImportedTrace` carries spans with the attributes an SDK would send (`lmnr.span.*`, `gen_ai.*`, `lmnr.association.properties.*`).
  - `ImportedTrace::to_proto_spans` adds `lmnr.span.path` / `ids_path` from the tree, so connectors only set parent ids.
- `sink::write_trace` publishes through `traces::producer::publish_span_messages`, the normal producer. So imported spans get the same parsing, dedup, cost and usage accounting as live traffic.
  - **Imports count toward the workspace's data usage.** The estimate endpoint exists so the UI can show the size first.
  - Spans keep the source's timestamps. A trace older than the tier's retention window is stored but not shown, which is accepted.
- **Every imported span carries `lmnr.import.id`.** It lets processing that should only react to new traffic (alerts, triggers) skip imported traces.

## Flow

1. **Create.**
   - Checks the workspace data limit (`Feature::UsageLimit`).
   - Encrypts the credentials (`data_plane::crypto`, AAD = import id).
   - Inserts `trace_imports` (status `discovering`) and publishes `Discover` on `trace_imports_queue`.
2. **Discover.**
   - Lists root ids, touching the import after every page, then shuffles them and keeps `maxTraces`: a uniform pick across the range.
   - `maxTraces` defaults to `TRACE_IMPORT_DEFAULT_TRACES` (1000). Usage doesn't limit it, since the estimate shows the size first.
   - `TRACE_IMPORT_MAX_TRACES` (100k) bounds it for resources: discovery holds every listed id in memory and records them in one insert. Listing stops at that many ids. Sources list newest first, so on a larger project the pick covers only the newest traces. Truly unbounded imports would need discovery to stream pages into `trace_import_items`.
   - Copy batches are published from a spawned task, not the handler. A consumer publishing to its own full in-memory channel (LITE) would wait on itself. A batch that fails to publish is left `pending` for the sweep.
   - Writes `trace_import_items` and moves the import to `copying` **in one transaction gated on `status = 'discovering'`**, so a redelivered `Discover` can't double the picked traces.
   - Then fans out `Copy` messages of `TRACE_IMPORT_COPY_BATCH_SIZE`.
3. **Copy.** For each item:
   1. Claim it `pending → copying` (an atomic UPDATE).
   2. Fetch and convert the trace.
   3. Mark it publishing (`start_time`; see Idempotency).
   4. Write it through the sink.
   5. Mark it `copied`, which is terminal.
4. **Sweep** (`sweep.rs`, every `TRACE_IMPORT_SWEEP_INTERVAL_SECS` on each consumer replica):
   - Fails items stuck in `copying` past `TRACE_IMPORT_STUCK_TIMEOUT_SECS`.
   - Re-publishes lost messages (below).
   - Completes imports with nothing pending or copying.
   - Credentials are dropped on completion, failure and cancel.

## Lost messages

The sweep re-publishes them (`republish_stalled`). Two cases:
- **A lost `Discover`:** a crash between creating the import and publishing, or during discovery. An import still `discovering` and untouched for the stuck timeout gets its `Discover` again.
- **Lost `Copy` batches:** a crash after `record_sample` commits. A redelivered `Discover` then sees `copying` and does nothing, so `pending` items untouched for the same timeout get their `Copy` again.

Both claims touch `updated_at`, so one replica re-publishes each per timeout. Both handlers are idempotent, so a message that was only slow (queued behind a large import) is merely repeated.

## Idempotency

- `spans` is a plain MergeTree, so publishing a trace twice duplicates its spans. Guards:
  - The per-item claim.
  - A partial unique index: `trace_import_items (project_id, trace_id) WHERE status <> 'failed' OR start_time IS NOT NULL`. A trace an earlier import holds is left out of a later import's pick and counted in `skipped_traces`. Connectors must derive `trace_id` deterministically from the source id.
- **A failed item frees its trace for a later import only if nothing could have been published.**
  - `mark_item_publishing` sets `start_time` right before the sink publishes the first span, as a claim on `status = 'copying'`.
  - So a failure while listing, fetching, or before copying (cancel) frees the trace; one during or after publishing doesn't.
  - A copy the sweep timed out before the claim finds nothing to mark and does not publish.
- A crash between publishing and marking `copied` leaves the item `copying` until the timeout fails it. Its spans may already be stored, so it keeps blocking the trace.
- Nothing uses delayed redelivery, so the in-memory queue (LITE) works unchanged.

## Known gaps

- No UI yet.
- Data Plane projects: the sink writes to the managed ingestion path.
