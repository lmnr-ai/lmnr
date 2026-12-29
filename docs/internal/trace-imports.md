# Trace imports (`app-server/src/trace_imports/`)

Copies a project's existing traces out of another observability tool into Laminar, as normal traces.

## Surface

- `/api/v1/projects/{project_id}/trace-imports`, called by the Next.js app (which authorizes the project):
  - `POST /estimate`: size estimate before anything is copied.
  - `POST`: create.
  - `GET`: list, last 100.
  - `GET /{id}`: one import, with trace counts by state.
  - `POST /{id}/cancel`.
- Body: `{ source, credentials, config?, startTime?, maxTraces? }`. `credentials` and `config` are the connector's to parse; a missing or null one arrives as `{}`. `startTime` defaults to 7 days ago.
- There is no `/v1` (project API key) surface yet.
- Uploaded ATIF trajectories have their own surface, see [ATIF trajectories](#atif-trajectories-trace_importsatif).

## Connector vs. shared pipeline

- A connector implements `source::TraceSource` and is registered by name in `source::build_source`:
  - `count_traces`.
  - `list_traces`: newest-first pages of root trace ids.
  - `fetch_trace(id, since)`: the trace converted to `trace::ImportedTrace`.
  - `fetch_traces(ids, since)`: a copy batch, in order. Defaults to `fetch_trace` per id; a source whose API reads several traces per request overrides it (Braintrust allows 20 queries a minute, Langfuse Hobby 30 requests). A batch that fails as a whole reports `SourceError::duplicate` once per trace. Items stay `pending` while fetched, so a fetch that waits out a source's rate limit holds no claim and needs no heartbeat.
  - `trace_id`: a deterministic Laminar trace id.
- Everything after conversion is source-agnostic and shared by every connector. It is also meant for other trace files, such as uploaded coding-agent sessions.
  - `ImportedTrace` carries spans with the attributes an SDK would send (`lmnr.span.*`, `gen_ai.*`, `lmnr.association.properties.*`).
  - `ImportedTrace::to_proto_spans` adds `lmnr.span.path` / `ids_path` from the tree, so connectors only set parent ids.
- `sink::write_trace` publishes through `traces::producer::publish_span_messages`, the normal producer. So imported spans get the same parsing, dedup, cost and usage accounting as live traffic.
  - **Imports count toward the workspace's data usage.** The estimate endpoint exists so the UI can show the size first.
  - Spans keep the source's timestamps. A trace older than the tier's retention window is stored but not shown, which is accepted.
- **Every imported span carries `lmnr.import.id`.** It lets processing that should only react to new traffic (alerts, triggers) skip imported traces.

## Flow

Both handlers are idempotent and rely on RabbitMQ for delivery: a handler acks only after its work is recorded, and a message whose worker died is redelivered and handled again. Nothing re-publishes lost messages from Postgres.

1. **Create.**
   - Checks the workspace data limit (`Feature::UsageLimit`).
   - Encrypts the credentials (`data_plane::crypto`, AAD = import id).
   - Inserts `trace_imports` (status `discovering`) and publishes `Discover` on `trace_imports_queue`. A failed publish fails the import.
2. **Discover.**
   - Lists root ids, then dedupes them (a source may list a trace twice: Langfuse lists root observations), shuffles them and keeps `maxTraces`: a uniform pick across the range.
   - `maxTraces` defaults to `TRACE_IMPORT_DEFAULT_TRACES` (1000). Usage doesn't limit it, since the estimate shows the size first.
   - `TRACE_IMPORT_MAX_TRACES` (100k) bounds it for resources: discovery holds every listed id in memory and records them in one insert. Listing stops at that many ids. Sources list newest first, so on a larger project the pick covers only the newest traces. Truly unbounded imports would need discovery to stream pages into `trace_import_items`.
   - Writes `trace_import_items` and moves the import to `copying` **in one transaction gated on `status = 'discovering'`**, so a redelivered `Discover` can't double the picked traces.
   - Then publishes `Copy` messages of `TRACE_IMPORT_COPY_BATCH_SIZE`, inside the handler, before the ack. A `Discover` that finds the import already `copying` (redelivered after the sample was recorded) publishes `Copy` for every still-`pending` item: some batches may never have gone out, and the repeats are skipped per trace.
   - The handler publishes to its own queue, so the in-memory queue (LITE) leaves that channel unbounded (`register_unbounded_queue`): a consumer waiting on its own full channel never frees it, and concurrent imports can fill any fixed bound.
3. **Copy.** Reads which of the batch's items are still `pending` (a repeated message skips the rest), fetches them, then for each:
   1. Claim it `pending → copying`, setting `start_time`, right before publishing (see Idempotency). A trace the source failed to return, or a lost claim (another delivery, a cancel), fails or skips it without publishing.
   2. Write it through the sink.
   3. Mark it `copied`, which is terminal. Not gated on `copying`: if the sweep failed the item meanwhile (a publish slower than the stuck timeout), the spans are stored anyway, so `copied` replaces that `failed`. The mark is retried in place (`retried`, 4 tries over ~7 s): a redelivered `Copy` reads only `pending` items, so requeueing can't record a stored trace.
   4. After the batch, complete the import if nothing is `pending` or `copying`. Every handler checks after its own writes commit, so the last one to finish sees the rest.
4. **Sweep** (`sweep.rs`, every `TRACE_IMPORT_SWEEP_INTERVAL_SECS` on each consumer replica) covers only workers that died mid-publish:
   - Fails items `copying` for longer than `TRACE_IMPORT_STUCK_TIMEOUT_SECS` since their claim. A redelivered `Copy` can't take them over: they are no longer `pending`, and their spans may be partly stored.
   - Nothing refreshes a claim while its publish runs, so the sweep can't tell a dead worker from a publish blocked past the timeout (RabbitMQ blocking publishers). Accepted: that item is failed and its import may complete; when the publish finishes, the item flips to `copied`, but the import's `completed` / `finished_at` came early. No spans are lost or duplicated. A heartbeat around `write_trace` would close it.
   - Completes imports with nothing pending or copying.
- Credentials are dropped on completion, failure and cancel.

## Idempotency

- `spans` is a plain MergeTree, so publishing a trace twice duplicates its spans. Guards:
  - The per-item claim right before publishing. Two deliveries of the same batch (redelivery after a worker died) may both fetch a trace; only one publishes it.
  - A partial unique index: `trace_import_items (project_id, trace_id) WHERE status <> 'failed' OR start_time IS NOT NULL`. A trace an earlier import holds is left out of a later import's pick and counted in `skipped_traces`. Connectors must derive `trace_id` deterministically from the source id.
- **A failed item frees its trace for a later import only if nothing could have been published.**
  - `claim_item` sets `start_time`, so `start_time IS NOT NULL` means publishing started.
  - So a failure while listing, fetching, or before copying (cancel) frees the trace; one during or after publishing doesn't.
- A crash between publishing and marking `copied` leaves the item `copying` until the sweep fails it. Its spans may already be stored, so it keeps blocking the trace.
- Nothing uses delayed redelivery.

## Known gaps

- No UI yet.
- A crash between inserting the import and publishing its `Discover` leaves it `discovering` until cancelled.
- LITE: the in-memory queue never redelivers. A restart, or a transient handler error (its `reject(true)` drops the message), leaves the import `discovering` / `copying` until cancelled. Accepted: RabbitMQ is always present in production, and the sweep no longer re-publishes from Postgres.
- Data Plane projects: the sink writes to the managed ingestion path.

## LangSmith (`trace_imports/langsmith/`)

- `credentials {apiKey, workspaceId?}` (`X-Tenant-Id` for org-scoped keys) and `config {projectName | projectId, baseUrl?}` (US cloud by default; EU or self-hosted otherwise). A trailing `/api` or `/api/v1` is stripped: self-hosted endpoints are documented as the host plus `/api/v1`, and request paths start at the API root.
- Uses LangSmith's v2 API only: v1 run queries are deprecated. Endpoints:
  - `GET /api/v2/sessions?name=` resolves the project, matched exactly by name.
  - `POST /api/v1/runs/stats` (`is_root`) counts traces.
  - `POST /api/v2/runs/query` (`is_root`, `selects=[ID]`, page 1000) lists traces.
  - `GET /api/v2/traces/{id}/runs` (page 100) fetches a trace. **It searches only the last day unless given `min_start_time`**, which is why `TraceSource::fetch_trace` takes the import's `since`. It rejects `min_start_time` without `max_start_time`, so the client sends both, with a day past the fetch time as the upper bound (run times come from the traced app's clock). Pages come back in no particular order; `build_trace` sorts by `dotted_order` (a child's extends its parent's) and takes the parent from `parent_run_ids.last()`.
- Calls retry 429, 5xx and network errors with backoff, including a failure while reading a 2xx body; only a body that doesn't parse is final. A 401/403 becomes `SourceError::Unauthorized`, which the routes return as 400: it is about the source's key, not Laminar's.
- A trace over `TRACE_IMPORT_MAX_SPANS_PER_TRACE` runs fails.
- A custom `baseUrl` is checked with `data_plane::egress::check_url` (public HTTPS only) and called through `NO_REDIRECT_HTTP_CLIENT` (DNS-rebinding-safe resolver, no redirects). The key travels in `x-api-key`, and on a cross-host redirect reqwest strips only `Authorization`, `Cookie` and `Proxy-Authorization`, so following redirects would forward it. A 3xx fails the call as a 400 asking for the API's final URL; the endpoints are called at their exact OpenAPI paths, so a correct base URL doesn't redirect.
- A local E2E against an `http://127.0.0.1` mock needs a temporary bypass in `langsmith::build`.

### Translation

- Runs translate exactly as the Python SDK's LangSmith bridge records them (`lmnr-python`, `bridges/langsmith/translate.py`). So an imported trace and the same trace recorded live are indistinguishable, ids included:
  - span id = FNV-1a of the run id;
  - trace id = the LangSmith trace UUID.
- Files: `translate.rs` and `runs.rs`. `messages.rs` (`normalize_messages`), `attributes.rs` and `ids.rs` (`fnv1a_64`, and `span_id_of` / `trace_id_of`: OTel hex ids as they are, UUIDs and other ids hashed) port the bridges' `shared/` helpers and are for every connector.
- The same rules apply as in the bridge:
  - glue runs (nested `RunnableSequence` / `RunnableLambda`, `langsmith:hidden`) are skipped and their children re-parented;
  - chain-like LangChain runs keep only small state;
  - the root of a LangChain tree is `invoke_agent`.
- v2 API differences from what the SDK sends:
  - `run_type` comes uppercase.
  - Metadata is top-level; it is merged over `extra.metadata`.
  - `thread_id` is the session fallback.
  - LangSmith's top-level token counts fill in when the payload's usage has no token counts.
  - LangSmith's computed costs (top-level `*_cost`) are not selected, so Laminar prices the model. Costs the run itself reported in `usage_metadata` are kept, as the live bridge keeps them.
  - An unfinished run ends at its start, with `langsmith.run.incomplete`.
- **Parity test.** `langsmith/testdata/bridge_parity.json` is generated by `testdata/generate.py`, run in `lmnr-python` with `uv run`.
  - It reshapes the bridge's recorded fixtures (`tests/test_langsmith/fixtures/python_sdk_payloads.json`) into v2 API runs and stores the spans the bridge itself builds from them.
  - `imports_match_the_python_bridge` compares the two attribute by attribute.
  - When the bridge's translation changes, port the change and regenerate the fixture.
  - A fixture scenario can hold several traces (`wrap_anthropic_tools` does).

## Braintrust (`trace_imports/braintrust/`)

- `credentials {apiKey}` (bearer) and `config {projectName | projectId, orgName?, baseUrl?}` (US API by default; `https://api-eu.braintrust.dev` or a self-hosted data plane otherwise). `orgName` disambiguates a project name the key's user has in several orgs.
- Endpoints:
  - `GET /v1/project?project_name=` resolves the project, read page by page (`limit`, `starting_after`; up to 50 pages of 100): the list is paginated, and whether `project_name` matches exactly is undocumented. More than one exact match asks for `orgName` or `projectId`.
  - `POST /btql` with SQL (`{"query": "<sql>", "fmt": "json"}`) for everything else: `count(*) ... WHERE is_root AND created >= '<UTC>'`; root ids `ORDER BY _pagination_key DESC LIMIT 1000`; a batch's rows `WHERE root_span_id IN (...) ORDER BY _pagination_key ASC LIMIT 200`.
  - Pages: `OFFSET '<cursor>'`. The cursor comes in `x-bt-cursor`, or in the body's `cursor`; the client reads both. An empty page ends a listing even with a cursor.
- **Ids are inlined into SQL**, so only plain ids (`[A-Za-z0-9_.:-]`) are listed, fetched or accepted as trace ids; others are skipped at listing. Strings are quoted by doubling `'`, as Braintrust's own CLI does.
- `/btql` allows 20 requests a minute per org. 429s wait out `Retry-After` (capped at 60 s), 8 retries. `fetch_traces` reads a whole copy batch in one query, unless the batch passes one trace's `TRACE_IMPORT_MAX_SPANS_PER_TRACE`; then each trace is fetched alone, so the cap stays per trace.
- Called through `NO_REDIRECT_HTTP_CLIENT`, like LangSmith: the key never leaves the base URL's host.
  - Hosted `/btql` answers a result too large to return inline with a redirect to a stored copy. The rows query then asks for the same page at half the `LIMIT` (200 down to 1). A single span still redirected fails its trace, and `fetch_traces` fetches the rest of the batch trace by trace.
  - Any other 3xx (a self-hosted base URL that redirects) fails as a 400 asking for the API's final URL.
- A local E2E against an `http://127.0.0.1` mock needs a temporary bypass in `braintrust::build`.

### Translation

- Rows translate exactly as the Python SDK's Braintrust bridge records them (`bridges/braintrust/translate.py`, tree rules from `spans.py`): span id = the `span_id` when 16 hex digits, else FNV-1a; trace id = the `root_span_id` (32 hex, a UUID, else FNV-1a); parent = the first `span_parents` entry; a root's non-LLM metadata becomes trace metadata.
- Beyond the bridge: spans Braintrust's backend adds to a trace (online scorers with `span_attributes.purpose = "scorer"`, automations, facets, classifiers, preprocessors) are imported like any other span, though the live bridge never sees them. An unfinished span ends at its start, with `braintrust.span.incomplete`. Attachments stay as Braintrust's reference objects, as in the bridge.
- **Parity test.** `braintrust/testdata/bridge_parity.json` comes from `testdata/generate.py` (run in `lmnr-python` with `uv run`). It merges the bridge's recorded `/logs3` uploads (Python and JS SDK) per span into `/btql`-shaped rows, and stores the spans the bridge builds from the same uploads. `imports_match_the_python_bridge` compares them attribute by attribute. Times are compared to within 1 µs: serde_json's float parsing can differ from Python's by an ulp.
- Not yet read: the project's configured `user_id_fields` / `session_id_fields`; only the conventional metadata keys set session and user.

## Langfuse (`trace_imports/langfuse/`)

- `credentials {publicKey, secretKey}`: a project's key pair, which also names the project. `config {baseUrl?}`: a self-hosted v4 or a Cloud region's URL.
- **Without `baseUrl`, the Cloud region is detected.** A key pair works in its own region only (EU `cloud.langfuse.com`, the SDKs' default, then US, JP, HIPAA); elsewhere it gets a 401. The source asks each region's `GET /api/public/projects` in that order and uses the first that accepts the key. The result is cached per public key in the process (`CLOUD_REGION_BY_KEY`), so copy batches don't probe again. Rejected everywhere is a 400 naming `baseUrl`; a region that fails otherwise (5xx) is reported instead, since it may be the key's.
- **v2 API only.** Langfuse Cloud removed the v1 trace / observation reads on 2026-11-16. Self-hosted Langfuse before v4 has no v2 endpoints; a 404 is reported as needing Cloud or v4. There is no v1 adapter.
- Endpoints, all `GET`, basic auth:
  - `/api/public/v2/metrics` counts root observations (`isRootObservation = true`). Hobby allows it 100 calls a day, so it gets one attempt, and any failure but a rejected key leaves the count unknown.
  - `/api/public/v2/observations?isRootObservation=true&fields=core&limit=1000` lists traces. A trace can have several root observations (app roots), so ids are deduped. The upper bound (`toStartTime`) is fixed on the first page (`listed_until`) so every page reads the same range.
  - The same endpoint with `filter=[{column: traceId, operator: "any of", value: [...]}]` and every field group but `metrics` reads a whole copy batch (pages of 100: responses are capped at 5 MB; a 413 halves the page). It searches from the import's `startTime` minus an hour: observations are filtered by their own start time, the listing by the root's.
  - Pages can be empty while a cursor is present; only a missing `meta.cursor` ends a listing.
- **Metadata values are cut to 200 characters** unless named in `expandMetadata` (no wildcard). Keys whose value is 200+ characters are read again in one `fields=core,metadata` request and merged by observation id.
- Retries: 429 after `Retry-After` (capped at 60 s), 5xx (Cloudflare's 524 on slow scans) and network errors, 8 retries. 3xx fails as a 400 asking for the final URL, like the other connectors (`NO_REDIRECT_HTTP_CLIENT`).
- **Testing against a real Langfuse:** the self-hosted v4 `docker-compose.yml` from langfuse/langfuse runs in the sandbox. Remap its host ports (web 3000, ClickHouse 8123, Postgres 5432 collide with Laminar's), and run compose under `env -u DATABASE_URL -u CLICKHOUSE_URL -u CLICKHOUSE_USER -u CLICKHOUSE_PASSWORD`: the shell's Laminar values otherwise override the compose defaults. `LANGFUSE_INIT_PROJECT_PUBLIC_KEY` / `_SECRET_KEY` create a project and keys at startup. A local E2E against it needs a temporary `http://localhost` bypass in `langfuse::build`.

### What the API returns (observed on self-hosted v4)

- `input` / `output` are the raw strings the SDK sent (a string output is not JSON-quoted).
- `metadata` merges the trace's metadata into every observation's, flattens nested objects to dotted keys (`a.b: 1`) and keeps numbers and booleans. Langfuse's server adds `resourceAttributes.*` and `scope.*` (dropped), and OTel attributes it didn't map under `attributes.*` (kept).
- `sessionId` / `userId` / `tags` are the server's resolution (including the `langfuse_session_id` metadata keys), only on observations that carried them.
- `costDetails` / `usageDetails` include the server's own pricing (and a `total`), not only what the SDK reported. The import keeps Langfuse's costs, so they match what the user saw in Langfuse.
- Times are milliseconds. An OTel ERROR status becomes `level: ERROR` with the description as `statusMessage`.
- **The v2 API reads only Langfuse v4's events tables.** Data ingested before a deployment's v4 cutover reaches them only through Langfuse's historic backfill (newest first, in the background; self-hosted operators may skip it and wait out retention instead). Until then, older traces are invisible to the import and to the v2 API alike. A backfilled trace gets a virtual root `t-<traceId>` (type SPAN, the trace's name, input, output, metadata and tags, **no end time**), and its top-level observations become the root's children (`worker/src/backgroundMigrations/createRootSpansFromTraces.ts` and `backfillEventsFullFromObservations.ts` in langfuse/langfuse).
- OpenInference spans arrive as GENERATIONs with `input.value` as input; the `llm.input_messages.*` attributes are consumed. GenAI semconv spans keep `gen_ai.input.messages` (`{role, parts}`) as input.

### Translation

- Observations translate as the Python SDK's Langfuse bridge translates the exported spans (`bridges/langfuse/processor.py::_translate_langfuse`, `translate.py`): span id = the observation id, trace id = the `traceId`, both via `ids.rs`. Files: `observations.rs` (tree, ids, metadata, errors) and `translate.rs` (input / output shapes, LangChain tool definitions, additive usage details, tags).
- Types: GENERATION / EMBEDDING -> LLM, TOOL -> TOOL; the rest leave `lmnr.span.type` unset, as the bridge does.
- Root observations (`isRootObservation`, or no parent in the trace) turn their metadata into Laminar trace metadata. Elsewhere metadata stays as one `langfuse.observation.metadata` JSON attribute: the API can't tell trace metadata from an observation's own.
- Provider: `ls_provider` metadata, else an OTel instrumentation's `attributes.gen_ai.system` / `gen_ai.provider.name` / `llm.provider`.
- `{role, parts}` messages pass through unnormalized (`normalize_messages` would drop `parts`).
- A parent outside the trace (an app root under another service's span) is dropped. A backfilled trace's `t-<traceId>` root adopts any parentless observation, and ends with the trace's last span instead of being marked incomplete. An unfinished observation ends at its start, with `langfuse.observation.incomplete`.
- **Parity test.** `langfuse/testdata/generate.py` (run in `lmnr-python` with `uv run`, against a Langfuse v4) records scenarios with the Langfuse SDK (the bridge's recorded LLM payloads, decorators, metadata keys, every observation type), sends them to Langfuse and reads them back from the v2 API. It stores those observations with the spans the bridge builds from the same exported spans. `imports_match_the_python_bridge` compares Laminar's attributes (`lmnr.*`, `gen_ai.*`, `llm.*`) per span, association properties per trace, times to the millisecond, and skips costs the bridge didn't see.
- Not mapped: Langfuse scores, media references (`@@@langfuseMedia:...@@@` stay as text), and the trace name.

## ATIF trajectories (`trace_imports/atif/`)

Converts [ATIF](https://docs.harborframework.com/agents/atif) v1.x and v2.x files (Harbor's trajectory format), with Laminar's lmnr-atif fields, into traces. The caller sends the documents, so there is no `TraceSource`, `Discover` or `Copy`.

- **Surface:** `POST /v1/cli/trajectories` (CLI user token, `x-lmnr-project-id`), body `{ "trajectories": [<ATIF file>, ...] }`. An entry is a v1 document as JSON, the records of a v2 file as an array, or either file's text as a string. `file::read` tells them apart by content, as the v2 spec asks, so the request has no version field.
  - Answers 200 with `{ index, trajectoryId?, status, ... }` per root trajectory. `index` is the file's position in the request. Clients must match on it, not on order: an ATIF v2 file can hold several root trajectories, so it gives as many results. `status` is `imported` (`traceId`, `spanCount`), `already_present` (`traceId`), `in_progress` (`traceId`; another upload is storing it right now and may still fail, so ask again), `invalid` (`error`, sending it again won't help) or `failed` (`error`).
  - A trajectory that marks its turns gives a result per turn, with its `turnId`.
  - The body limit is `TRAJECTORY_PAYLOAD_LIMIT` (25 MB), not `HTTP_PAYLOAD_LIMIT`. A proxy in front has its own.
- `atif::upload::upload_trajectories` takes a project and documents and knows nothing of HTTP. Other surfaces (`/v1`, `/api/v1`) should call it.
- **A trajectory is stored once per project and never changed.**
  - Identity (`document::identity`) is `trajectory_id`, else a hash of the canonical content. **Never `session_id`**: ATIF lets continuations and sibling runs share one, and several Harbor agents write a constant (`"unknown"`, `"copilot-cli"`), so distinct runs would be dropped as copies. So a file without a `trajectory_id` that grew since its last upload becomes a second trace.
  - The trace id is a UUIDv5 of project and identity. It is never one of the file's own `trace_ids`: a live trace may hold that one, and spans would double.
  - An lmnr-atif file with `exported: true` whose trace is in the project is `already_present` with that live trace.
  - The claim is a `trace_import_items` row (`source_trace_id` = the identity) under a `trace_imports` row per request, `source = 'atif'`. It uses the same unique index as imports, and the sweep covers a replica that dies half-way. A failure before anything was published releases the claim; one after keeps it, and later uploads answer `failed`. So does a replica that dies between publishing and `mark_item_copied`, although the trace is whole.
- **Turns** (lmnr-atif §6.9, `extra.lmnr.turn_id` on a user or system step): the file is one conversation, stored as a trace per turn, all in its session. Only a file that marks turns is split; `lmnr-cli trajectory push` does so for coding agents' sessions.
  - Each turn is claimed on its own (`document::turn_identity`, `turn_trace_id`), so a session that grew adds only its new turns. A stored turn never changes, so the writer leaves out one that is still running. Turns need a `trajectory_id`: a content hash would change with every new turn.
  - The whole file is converted every time, since a call's input includes the turns before it. New turns are claimed and written in groups (`upload::GROUP_SPANS`), not one by one: each queue message repeats the history its spans refer to. A replica that dies leaves only the group in progress unstorable.
  - Embedded subagents that no step refers to are left out: which turn started them is unknown, and the last one is another each time the file grows. `final_metrics` count the whole session, so turns don't carry them.
- Spans carry `lmnr.import.id` like any import. The root's trace metadata has `atif_trajectory_id` and `atif_session_id`.

### Conversion

- `reader.rs` ports the SDKs' `trajectory/reader.py`, `convert.rs` the Harbor plugin's converter (`integrations/harbor/trajectory.py`). Nothing checks that they agree, so when the spec or the plugin changes, port the change by hand.
- Beyond the plugin: compaction steps with `context_management.boundary = "replace"` restart the history (the system prompt stays: lmnr-atif treats it as configuration; a compaction step the file starts with is history, not prompt), subagents referenced outside a tool call or not at all are kept, and each embedded trajectory converts once, so refs can't cycle.
- Steps with `is_copied_context` are part of the calls' inputs, but no spans, and not the span's own prompt, answer or times: a fork's root would show what its parent was asked otherwise.
- `step_id` is only stored (`atif.step_id`). Position in `steps` is what counts, so files numbered from 0 convert the same, though ATIF requires 1.
- Plain ATIF's `session_id` does not set the Laminar session, for the same reason it isn't the identity. lmnr-atif's does, unless it is the trace id.
- Files next to the trajectory (images, `trajectory_path` subagents, `continued_trajectory_ref`) never reach us. They are left as mentions or `atif.*` attributes.
- **LLM inputs are quadratic in the trajectory's length**, so nothing may cost per call what it can cost per message.
  - `ConvertedTrajectory` keeps each message once, normalized and hashed (`dedup::shared::SharedMessage`), and each call's input as a range over them. `spans` yields spans whose `RabbitMqSpanMessage.shared` points at that range; the producer dedups them from the stored hashes and never builds a call's full input. `span.input` is empty on them, so read the input through `shared`.
  - `sink::write_spans` cuts queue messages by their size after dedup (`SharedWireSize`): a shared content counts once per queue message, plus a hash per reference. The budget is 3/4 of `RABBITMQ_MAX_PAYLOAD`. **Do not lower it to a small constant**: every queue message carries the history its calls refer to, so a budget smaller than the history sends each late call alone with all of it, which is quadratic again. A queue message the queue still finds too large is halved.
  - There is no limit on the summed inputs. An upload is bounded by the body limit and `TRACE_IMPORT_MAX_SPANS_PER_TRACE`. What still grows quadratically is the hash lists, about 116 bytes per reference as JSON number arrays: a synthetic upload of 200 calls is one 7 MB queue message, 1,000 calls are 155 MB in 5, 2,000 calls 710 MB in 20. A compact encoding of hashes on the wire would cut that; consumers must read it before producers write it.
  - The other importers' spans own their inputs, so `sink` still counts those in full.
- **ATIF v2** (NDJSON, `trajectory.atif.jsonl`) is read into the v1 shape by `v2.rs`; everything after it is shared. `file.rs` comes before it: it detects the version, parses the lines and builds the trajectory tree (`V2File`), without saying what a record means. It is `pub`, so that code which needs ATIF for something other than spans starts from it instead of parsing files again. The v1 shape is never stored or returned. New converter code reads fields through `reader.rs`, so that the shape can change later without touching it.
  - A v2 file and the v1 file it was converted from (`atif convert`) give the same spans except for `atif.schema_version`. The converter keeps v1 fields it has no place for under `extensions["com.harborframework.v1"]`; for such a file those are put back and nothing is derived from v2's own fields.
  - In a native v2 file, what v1 has no core field for (times of calls and tools, errors, provider, finish reason) goes in the lmnr-atif fields made for it. `core_only` marks them, so that such a file isn't taken for one a Laminar SDK wrote: its `session_id` isn't a Laminar session.
  - Identity is v2's `trajectory_id`, except when the converter made it up (`omitted_trajectory_id`: it reuses a constant `session_id` such as `"unknown"`); then it is a hash of the records. So one run uploaded as v1 without a `trajectory_id` and again as v2 becomes two traces.
  - Children are embedded in their parent. Branches the run left (`retry`, `rewind`, `candidate`) become spans named `<agent> (<reason>)`, so their cost shows. One that omits its shared steps (`parent_steps_excluded`) reads its parent's history up to the fork (`INHERITS_BEFORE_STEP`, `Converter::fork_point`) without copying it.
  - A step copied from another trajectory (`original_trajectory_id`) is no model call. The exception is a winning candidate's step merged into the run when the candidate isn't in the file: it is the only record of that call.
  - Only a `replace` or `append` compaction puts its summary in later calls' inputs. The step's own answer stands in for a missing summary on `replace` alone.
  - A compaction on an agent step becomes a `system` step after it, the only kind v1 lets replace the context. On the agent step itself, the summary would count as output of its last tool. Without a summary to add, that step is there only when the compaction names its trajectory (`compaction_trajectory_id`), to place it in time; it then has no boundary and adds nothing to later inputs.
  - Event streams (`document_type: "events"`) are refused with a hint to `atif convert --to atif@2.0`.
  - A turn keeps the order the model gave its reasoning, text and tool calls (`ORDERED_CONTENT`, set only when it isn't v1's).
  - A model call a tool made itself (`Action.metrics`) becomes an LLM span under the tool span (`LLM_CALL`), with model, usage and the tool's times. v2 doesn't record what it read or answered, so it has no input or output.
  - Not carried over: what a `truncate` compaction dropped (later calls still show it) and the steps a compaction keeps, usage of model calls made by actions outside agent steps, and contents stored outside the file (blobs, truncated fields). `extensions["sh.laminar"]` stays in `atif.*` attributes until the lmnr-atif spec defines it.
