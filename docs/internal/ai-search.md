# AI search (trace embeddings, SQL `ask()`)

<!-- Detailed working notes for coding agents and developers. -->
<!-- Referenced from the index in the repo-root CLAUDE.md; read when working in this area. -->
<!-- Sibling files in docs/internal/ may be cross-referenced by section name. -->

## What it is (LAM-2669, POC)

- Every finished trace carries one embedding in `trace_embeddings` (ClickHouse migration 92): its `trajectory_content` messages compressed to a token budget. A question is answered by embedding it and scoring the project's traces by `dotProduct` (vectors are L2-normalized in `embeddings.rs`, so it is cosine).
- Migration 92 also drops `trajectory_content.embedding` (migration 91): the earlier per-step vectors are gone.
- Two surfaces share `ai_search::search::search`: the traces / sessions "AI search" suggestion (`POST /api/v1/projects/{id}/ai-search`, `routes/ai_search.rs`) and SQL `ask()` (`query_engine/ask.rs`). Both use the same confidence, so `ask(...) > 0.5` is the UI's bar (`AI_SEARCH_MIN_CONFIDENCE` in `frontend/lib/actions/traces/ai-search.ts`).
- Code: `app-server/src/ai_search/` (`trigger.rs` when a trace is embedded, `trace_text.rs` what gets embedded, `worker.rs` queue consumer, `embeddings.rs` OpenAI-compatible client, `search.rs` scoring + calibration, `backfill.rs`), env in `src/env/ai_search.rs`.

## When a trace is embedded (trace end trigger)

- `projects.settings.traceEndTrigger`, edited in Settings → General ("Trace end"). Same shape as a signal's trigger (`signals::service::Trigger`): `{"type":"rootSpanFinished"}` (default) or `{"type":"spanName","spanNames":[…]}`. Rust reads it from the cached `ProjectWithWorkspaceBillingInfo`; the settings route invalidates that cache.
- `process_span_messages` calls `trigger::publish_finished_traces` after the span tables are written (the worker reads `trajectory_content` back). Root span: fires for the batch whose aggregation has `top_span_id`. Span name: fires for every batch carrying a span with one of the names, so the trace is re-embedded each time and the latest vector wins (`ReplacingMergeTree(embedded_at)`).
- Only when `TRAJECTORY_EMBEDDINGS_ENABLED` and `TRAJECTORY_EMBEDDINGS_API_KEY` are both set. Best effort: a failed lookup or publish is logged and never fails the span batch. Cloud only: data planes have no `trajectory_content`.
- **Spans after the trigger are not embedded.** The trace health check `spans-after-trace-end` (`lib/actions/trace-health/index.ts`) counts, over the recent sample, traces where the trigger never fired or a span ended after the last span it fires on (`end_time` comparison, a proxy for arrival order: spans are exported when they end). It links to the trace end setting.

## What gets embedded (`trace_text.rs`)

- The trace's `trajectory_content` rows (`FINAL`, ordered by span start, input before output, position). These are only the messages the trace introduced, since dedup is per session: a later turn's trace does not repeat the conversation so far.
- Each message is split into items: user messages, agent replies, agent tool calls (`name(args)`), tool results (including `tool_result` parts inside user messages), system prompts. Tool definitions are skipped. Ids, part types, signatures and base64 are left out.
- **Budget fill**: user messages first, then replies, tool calls, tool results, system prompts, each kind in trajectory order. The item that crosses the budget is trimmed to what is left (marked ` …`) and everything after it is dropped. Kept items are rendered back in trajectory order with `User:` / `Assistant:` / `Tool call` / `Tool result:` / `System:` labels.
- Tokens are estimated, not counted: 1 token per 3 ASCII characters plus 1 per other character, which runs above OpenAI's BPE count. `TRAJECTORY_EMBEDDINGS_TRACE_TOKEN_BUDGET` (default 8000) therefore stays under the 8,191-token input limit of `text-embedding-3-*`.
- The compressed text is stored (`trace_embeddings.text`, `estimated_tokens`). The UI preview of a match is its first `User:` line (`trace_text::preview`), withheld under a PII-masking policy like full-text snippets.

## Worker and backfill

- Queue `trace_embeddings_queue` carries `{project_id, trace_id}` batches of up to 16; the worker reads the messages, compresses, embeds all traces of a message in one request and inserts.
- Embedding failures: 429 / 5xx / network → transient (2 s sleep, then requeue; the LITE in-memory queue ignores nacks, so locally the message is simply lost); other 4xx → permanent (dropped).
- **Backfill**: `POST /api/v1/projects/{id}/ai-search/backfill` queues every trace with `trajectory_content` rows and no vector of the configured length, whatever its trigger. 503 unless `TRAJECTORY_EMBEDDINGS_ENABLED` is on as well as the API key. Run it after turning embeddings on, or after changing the model or `TRAJECTORY_EMBEDDINGS_DIMENSIONS`.

## Confidence (the threshold)

- `confidence = sigmoid((sim − w·mean − midpoint) / scale)`, where `mean` is the question's mean similarity over all of the project's embedded traces (a second query run in parallel). `AI_SEARCH_CONFIDENCE_*`.
- **Cosine scales are model-specific and level-specific**: refit the three constants when changing the model, the dimensions, or what gets embedded. See the calibration below.

- **Not refit for traces.** The defaults (`w = 0.5`, `midpoint = 0.33`, `scale = 0.02`) were fitted on step vectors. On the local agent-replay project (604 traces, 11 checks with labeled truth), the best wrong trace outscored the best right trace in 7 of 11 checks, so no threshold separates them and a refit would not help.
- Same project, step vectors vs trace vectors (average over the 11 checks): average precision 0.47 → 0.36, AUC 0.88 → 0.80. Topic questions hold ("the user wants their most expensive traces" 0.95 → 0.87, "restyle a dashboard with KPI tiles" 0.30 → 0.27); questions about one tool call drop ("ran a bash command" 1.00 → 0.40, "pushed code changes" 0.77 → 0.47): one call is a few tokens out of up to 8,000.
- 303 of 604 traces filled the budget (mean 5,609 tokens). Of the tokens kept on average: tool results 3,287, system prompts 1,021, user messages 674, tool calls 513, replies 272.

## SQL `ask()`

- `ask('question')` / `ask("question")` / `ask('question', <trace id expr>)`: the confidence that the trace matches. Without the second argument the key is `id` when the call's own SELECT reads `traces` (alias-qualified), else `trace_id`.
- ClickHouse never sees `ask`. `QueryEngine::validate_query` collects the questions (`ask::collect_questions`), resolves each with `search` (all traces of the project, up to `AI_SEARCH_ASK_MAX_TRACES`, those ≥ 0.001), then `validate_and_secure_query_with_asks` replaces each call by `transform(toString(<key>), ['<id>', …], [<conf>, …], 0.)` **before** any validator check runs. Only literals and the caller's own expression are inserted, so the validator treats the result like hand-written SQL, and rows still come from the policy-scoped views: the scores cannot widen what a caller sees. No hits → `toFloat64(0)`.
- Without an embedding API key the engine has no `AiSearch` and the rewrite rejects `ask()` with "not configured". The resolution runs in `QueryEngine`, so every SQL surface (UI editor, `/v1/sql`, CLI, MCP, Laminar Agent `query_sql`) gets it with no per-route code.
- The literal list caps `ask()` at `AI_SEARCH_ASK_MAX_TRACES` traces per question (~45 bytes each, so 2000 is ~90 KB of the 256 KiB `max_query_size`).

## Frontend

- `AdvancedSearchValue.searchMode?: "ai"`; `allowAiSearch` on `AdvancedSearch` adds an `ai_search` suggestion after full-text search (traces and sessions only). URL / saved views carry `searchMode=ai`.
- `resolveTraceSearch` (`lib/actions/traces/ai-search.ts`) branches in one place for traces rows / count / stats and sessions. AI results attach `TraceRow.aiMatch {confidence, preview}`, rendered by `AiMatchPreview`. An AI search error is thrown (toast) rather than turned into "no results".

## Known gaps (POC)

- One vector per trace blurs specific events inside long traces (a single bash call among 100 steps). The budget keeps user messages and replies first, so questions about what the user asked or what the agent concluded do best; questions about one tool call in a long run do worst.
- A trace in a session only embeds its own new messages, so a follow-up turn ("ok, now push it") has little context.
- Brute-force scan of the project's traces per question (two scans: top-k + background mean).
- Scores can leak whether masked content matched for a PII-masked caller (previews are withheld, scores are not).
