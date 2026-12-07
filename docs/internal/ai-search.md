# AI search (step embeddings, SQL `ask()`)

<!-- Detailed working notes for coding agents and developers. -->
<!-- Referenced from the index in the repo-root CLAUDE.md; read when working in this area. -->
<!-- Sibling files in docs/internal/ may be cross-referenced by section name. -->

## What it is (LAM-2669, POC)

- Every agent step in `trajectory_content` (user, assistant and tool messages and outputs; never system prompts or tool definitions, `step_text::is_step`) carries an embedding in `trajectory_content.embedding Array(Float32)` (ClickHouse migration 91). A question is answered by embedding it and scoring the project's steps by `dotProduct` (vectors are L2-normalized in `embeddings.rs`, so it is cosine). A trace matches with the confidence of its best step.
- Two surfaces share `ai_search::search::search`: the traces / sessions "AI search" suggestion (`POST /api/v1/projects/{id}/ai-search`, `routes/ai_search.rs`) and SQL `ask()` (`query_engine/ask.rs`). Both use the same confidence, so `ask(...) > 0.5` is the UI's bar (`AI_SEARCH_MIN_CONFIDENCE` in `frontend/lib/actions/traces/ai-search.ts`).
- Code: `app-server/src/ai_search/` (`embeddings.rs` OpenAI-compatible client, `step_text.rs` what gets embedded, `worker.rs` queue consumer, `search.rs` scoring + calibration, `backfill.rs`), env in `src/env/ai_search.rs`.

## Writing embeddings

- `process_span_messages` publishes the step rows of every written `trajectory_content` batch to `trajectory_embeddings_queue` after the span tables are written, only when `TRAJECTORY_EMBEDDINGS_ENABLED` and `TRAJECTORY_EMBEDDINGS_API_KEY` are both set (`ai_search::EMBEDDINGS_ENABLED`). Best effort: a failed publish is logged and never fails the span batch; those steps stay unsearchable until a backfill. Needs `TRAJECTORY_CONTENT_WRITE_ENABLED`, or there is nothing to embed.
- **The worker re-inserts the whole row with its vector** (`CHTrajectoryContentEmbedded`, `insert_embedded`). Same key and `start_time`, so the same `ver`: ReplacingMergeTree keeps the later insert on merge. Until then both copies exist. That is why messages carry full rows (content included) rather than keys. Search reads with `FINAL` too: without it a step that a newer version (a tombstone, or a redelivered unembedded copy) has superseded would still match. It costs ~40 ms on 15k steps.
- **Re-inserting can resurrect deleted content.** A row purged (`ALTER … DELETE`, a tombstone) while its message was queued would come back with the embedded copy, because the mutation only touches parts that existed when it ran. So the worker re-reads the keys with `FINAL` right before `insert_embedded` and only writes rows that are still their key's winner, with the same `start_time` and no vector yet. The check runs after the embedding call on purpose: that call can wait out rate limits, and a check before it left that whole wait as the race window (reproduced locally by holding the embeddings API while a session was purged). What remains is the gap between the check and the insert.
- `CHTrajectoryContent` (the ingest INSERT) deliberately does not name `embedding`: the spans path keeps working whether or not migration 91 has run. Only the worker's separate row type does.
- Embedding failures: 429 / 5xx / network → transient (2 s sleep, then requeue; the LITE in-memory queue ignores nacks, so locally the message is simply lost); other 4xx → permanent (dropped). Inputs are the rendered step text (`step_text::render`: prose, `Tool call name(args)`, tool results, minus ids / part types / signatures / base64), truncated to `TRAJECTORY_EMBEDDINGS_MAX_INPUT_CHARS`. One vector per step: the tail of a long tool output is not searchable.
- **Backfill**: `POST /api/v1/projects/{id}/ai-search/backfill` queues every step row of the project whose winning (`FINAL`) row has no vector of the configured length. It answers 503 unless `TRAJECTORY_EMBEDDINGS_ENABLED` is on as well as the API key: search works with the key alone, but only the flag starts the workers, and without them the queue fills with rows nobody consumes. Run it after turning embeddings on, or after changing the model or `TRAJECTORY_EMBEDDINGS_DIMENSIONS` (rows of another length are skipped by search). In the backfill SQL `toInt8(role) AS role` shadows the column inside `WHERE` (ClickHouse resolves aliases there), so compare it as a number.
- Throughput seen locally: ~21k steps embedded in ~40 s with 2 workers (`text-embedding-3-small`, 512 dims, batches of 256).

## Confidence (the threshold)

- `confidence = sigmoid((sim − w·mean − midpoint) / scale)`, where `mean` is the question's mean similarity over all of the project's embedded steps (computed in a second query run in parallel). Defaults `w = 0.5`, `midpoint = 0.33`, `scale = 0.02` (`AI_SEARCH_CONFIDENCE_*`).
- Fitted on t2-bench (14.6k steps) and Terminal-Bench 2.1 (6.5k steps) with 13 questions whose topic exists in the project and 10 whose topic does not. With these defaults the best step of every present topic scored ≥ 0.79, and every absent topic ≤ 0.15.
  - Raw similarity: present ≥ 0.44, absent ≤ 0.37. It separates, but rates generic questions too high ("the agent called a tool" scores ~0.5 against every tool call).
  - `sim − mean`: present ≥ 0.247, absent ≤ 0.226. Too narrow a gap.
  - A z-score was rejected: absent topics reach z ≈ 4.5, the same as real matches, because the top of thousands of scores is always several deviations out.
- **Cosine scales are model-specific**: refit the three constants when changing `TRAJECTORY_EMBEDDINGS_MODEL` or the dimensions.
- What it cannot do: questions about relations between steps ("a message contradicts what a tool returned") or counts ("the same tool with the same arguments 3+ times"). They score low or surface generic steps. Use SQL over `spans` for counts, Signals for relational checks. An LLM judge over the top ~40 candidates separated present from absent topics cleanly in a probe (0/40 matches for nonsense, 17/40 for a real topic), but took 4.6–10.5 s with `gpt-4.1-mini`, so it is not in the request path.

## SQL `ask()`

- `ask('question')` / `ask("question")` (double quotes accepted: the issue writes it that way) / `ask('question', <trace id expr>)`. Without the second argument the key is `id` when the call's own SELECT reads `traces` (alias-qualified), else `trace_id`.
- ClickHouse never sees `ask`. `QueryEngine::validate_query` collects the questions (`ask::collect_questions`), resolves each with `search` (all traces of the project, up to `AI_SEARCH_ASK_MAX_TRACES`, those ≥ 0.001), then `validate_and_secure_query_with_asks` replaces each call by `transform(toString(<key>), ['<id>', …], [<conf>, …], 0.)` **before** any validator check runs. Only literals and the caller's own expression are inserted, so the validator treats the result like hand-written SQL, and rows still come from the policy-scoped views: the scores cannot widen what a caller sees. No hits → `toFloat64(0)` (an empty `transform` array has no type).
- Without an embedding API key the engine has no `AiSearch` and the rewrite rejects `ask()` with "not configured". The resolution runs in `QueryEngine`, so every SQL surface (UI editor, `/v1/sql`, CLI, MCP, Laminar Agent `query_sql`) gets it with no per-route code.
- The literal list caps `ask()` at `AI_SEARCH_ASK_MAX_TRACES` traces per question (~45 bytes each, so 2000 is ~90 KB of the 256 KiB `max_query_size`).
- LLM-facing docs: the `traces` table description in `query_engine/schema.rs` (feeds the Laminar Agent's table index, MCP `get_sql_schema`, CLI schema), an MCP example in `MCP_SQL_EXTRAS`, and the SQL editor's `queryMode` in `frontend/lib/actions/sql/prompts.ts`.

## Frontend

- `AdvancedSearchValue.searchMode?: "ai"` (absent for full text, so old values keep their shape and equality). `allowAiSearch` on `AdvancedSearch` adds an `ai_search` suggestion after full-text search (traces and sessions only). The mode is sticky in the store until the other suggestion is picked or the bar is cleared, and rides undo/redo and recent searches.
- URL / saved views: `searchMode=ai` next to `search` (`ViewParams.searchMode`, `use-table-view.tsx`, `views/params.ts`, `normalize.ts`, the view zod schema in `lib/actions/view`).
- Server actions branch in one place, `resolveTraceSearch` (`lib/actions/traces/ai-search.ts`), used by traces rows / count / stats and `resolveSessionSearch`. AI results attach `TraceRow.aiMatch {confidence, step}`, rendered by `AiMatchPreview` in the Preview column. Unlike full-text search, an AI search error is thrown (toast) rather than turned into "no results".
- Step text is withheld under a PII-masking policy (as with full-text snippets); the trace list itself still comes through the policy-scoped SQL.

## Known gaps (POC)

- Per-process caches (question vectors 1 h, results 60 s, keyed by window to the second) only save repeat work; the traces page asks for rows, count and stats of one search.
- Brute-force scan of the project's key range per question (two scans: best steps + background mean). Fine at POC scale (40–400 ms for 15k steps, mostly the embedding call); a project with millions of steps needs sampling for the mean and an ANN index for the top-k.
- Scores can leak whether masked content matched for a PII-masked caller (snippets are withheld, scores are not).
- Data Plane: never written (`trajectory_content` is cloud-only), so `ask()` scores 0 and AI search finds nothing there.
