# Per-trace tables (`trace_spans`, `trace_content`)

<!-- Detailed working notes for coding agents and developers. -->
<!-- Referenced from the index in the repo-root CLAUDE.md; read when working in this area. -->
<!-- Sibling files in docs/internal/ may be cross-referenced by section name. -->

Design and rollout plan: Linear document "Trace storage for Signals reads: design and rollout plan" (LAM-2614 / LAM-2620). Code: `app-server/src/ch/trace_tables/` (writer, reader), row types `ch/trace_spans.rs`, `ch/trace_content.rs`, CH migration `90_trace_tables.sql`.

## Why

- A trace-scoped read of `spans` / `unique_content` selected one granule in every part: trace ids are random, so the sparse primary index cannot prove a trace is absent from a part. The new tables are keyed `(project_id, trace_id, …)`, partitioned by month on `start_time`, and carry `bloom_filter GRANULARITY 1` (default false-positive rate) on `trace_id`; a read bounded by the trace's window touches only the parts holding the trace (verified locally under `FINAL`: 1 of 3 parts selected).
- Content is stored once per **owner trace** (the trace that first wrote it). A later trace of the same session references it through `trace_spans.foreign_refs` (`Map(FixedString(32), UUID)`, hash → owner trace) instead of copying it.

## Write path (phase 1, behind `TRACE_TABLES_WRITE_ENABLED`, default off)

- **Producer**: a third Redis axis `co:{project}:{group}:{hash} → owner trace id` (`dedup::content_owner`), checked per message next to `s2:` / `tn:`. Unknown (miss, Redis error, unparsable) → ship the content, this trace owns it (`MessageDedup.owner_miss_indices`, `ToolDedup.owner_miss`); owner = this trace → hash only; owner = another trace → `foreign_owners` / `foreign_owner`. `MessageDedup.contents` then also covers owner-miss positions that are `s2:` hits, and `ToolDedup.content` can be `Some` with `storage_hit = true`.
- **Billing must not see that extra content**: `legacy_shipped_bytes` only counts trace-new + storage-miss positions, `tool_bytes` ignores `storage_hit` content, and `resolve_tool_dedup` only inserts into `unique_content` on a storage miss. The pipeline test `per_trace_tables_are_written_beside_the_legacy_tables` runs the same flushes with the flag off and on and asserts every legacy row (sizes included) is identical; keep it that way while both writes run.
- **`input_message_roles`** (`spans` and `trace_spans`, migration 90): an `Enum8` role per `input_message_hashes` entry, from `prompt_hash::message_role` in `build_message_dedup` (pushed before the repeat / `u16` `continue`s so it stays aligned). Role-name aliases are case-insensitive (Cohere `CHATBOT`, LangChain `ai`, Gemini `model`, `function` / `ipython` = tool); a roleless OpenAI Responses item is classified by `type` (`reasoning` / `function_call` / … = assistant, `*_output` = tool). User-task extraction keeps the role-only `normalize_role`, because its "last turn" starts after the latest assistant message and Responses `function_call` items would end it. Written only when it aligns with the hashes, else empty (older producer): readers then use the whole input. Not in the views or the SQL allowlist yet. Unlike `*_new_message_indices` it is a pure function of the span's own input, so it is the basis for read-time slicing (conversation key, system prompt, the step since the last assistant).
- Span times are stored as sent, never clamped: a span stamped in the future lands in a future partition, and readers still find it because the window comes from `traces_agg`.
- **Flag flips**: verdicts carry `owners_checked` (`MessageDedup` / `ToolDedup`), set when the producer ran the `co:` axis. The consumer writes none of the per-trace tables for a span whose verdicts lack it (in-flight messages or producers that have not picked up the flag yet): its hashes would reference `trace_content` rows nobody writes. Those spans exist only in `spans`, one more reason the read cutover must trail full write coverage.
- **Consumer order**: `unique_content` → `spans_large_io` → `trace_content` → `trace_spans` → `spans` → Redis stamps. The new tables deduplicate by key (ReplacingMergeTree), so a failure in them fails the batch before the plain-MergeTree `spans` insert. `co:` stamps are written with the other seen-marks, only after every insert succeeds, with TTL `TRACE_CONTENT_OWNER_TTL_SECS` (default 3600; a storage knob, never correctness).
- **PII**: `trace_content` rows copy the redacted bytes/masks of the `unique_content` row for the same `(project, group, hash)` when the flush has one (`SharedContentBatch::position`), and the remaining rows go through one extra `redact_spans_in_place` call with only shared rows. A failed redaction leaves the row unchecked and unstamped, like `unique_content`.
- Data-plane workspaces write none of these tables (known gap; the `DataPlaneBatch` variants exist only to satisfy `ClickhouseInsertable`). Within one consumer batch, two traces of a session both own their copies: the producer checked Redis before either was stamped.

## Read path (`trace_tables::reader`)

- One resolver: `TraceReader` (window from `traces_agg`, padded 1 min; unbounded when the trace has no row) with query A `spans()` (no payloads, no `attributes`; `events` only when `has_exception`), B `payloads()`, C `content()` (owners' windows come from `traces_agg` too, since a referenced row's `start_time` is the owner span's), and `large_payloads()` for `spans_large_io`. `TraceContent::rebuild` is byte-identical to the `spans_v0` reconstruction (`'[' + join(',') + ']'`, `null` for a missing row).
- Every query uses `FINAL` and sends `use_skip_indexes_if_final = 1` + `use_skip_indexes_if_final_exact_mode = 0` (gated by `SQL_QUERY_SKIP_INDEXES_IF_FINAL`). Cloud's compatibility level turns skip indexes off under `FINAL`; non-exact mode is sound because `trace_id` is identical across row versions.
- No access policy is applied: rows come back as stored. Only system readers (signals evaluation) may use it until a masking reader exists.
- **No first-input table.** The design doc's `trace_first_inputs` was dropped: query A already returns every span's hash lists, `input_message_roles` and `prompt_hash`, so a reader finds each conversation's first LLM span in memory (a call continues a conversation when an earlier call's input is a prefix of its input), and the opening prompt across many traces comes from ingestion-time trace input extraction (`traces_static.input`, `ingestion.md`). Don't reintroduce a write-time "earliest span" table: it needs a Redis claim to be right under out-of-order batches, and read time is right by construction.
- `trace_content` is not in the SQL allowlist; the SQL views reach these tables only through migration 91 (below).

## SQL views (`91_spans_views_trace_tables.sql`)

- `spans_v0` / `spans_v1` are thin `UNION ALL`s of two parameterized inner views, split by span `start_time` at `trace_tables_cutover()` (a zero-arg SQL UDF reading the `trace_tables_cutover` table; latest `set_at` wins; empty = far future = today's views): `spans_legacy_v0` / `spans_legacy_v1` (migration 88's bodies over `spans`, verbatim) and `trace_spans_v0` / `trace_spans_v1`. Both writes run, so the complementary `<` / `>=` predicates are what keep a span from appearing twice; `UNION ALL` itself never deduplicates. Each inner pair must keep the same column list and types (positional `SELECT *`): the new side casts token counts to `Int64`, joins `path` with `.`, maps PIPELINE to `UNKNOWN`, `toString`s the enums.
- `trace_spans_v*` resolve each hash with ONE `trace_content_dict` lookup (`COMPLEX_KEY_DIRECT`, `instrumentation.ts`) keyed `(project, owner, hash)`, owner = `foreign_refs[h]` when present, else the row's `trace_id`. No `dedup_group`, no `deduped_content_dict` fallback.
- The cutover's scalar subquery is folded into a constant, and pushed through the nested views, so the unreachable branch prunes to 0 parts and the outer `trace_id` filter reaches `idx_trace` (verify with `EXPLAIN indexes=1` through the view).
- Never set the cutover before every writer had `TRACE_TABLES_WRITE_ENABLED` on (plus queue lag): `trace_spans` has no rows before that, so those spans would vanish. Roll back by inserting a far-future row.
- Checked locally: all 32 local spans read byte-identical through `spans_v0`, `spans_v1` and masked `spans_v1` (with masks applied to every content table) with the cutover before and after them.
- Adding a `spans` column now also means adding it to `trace_spans` and to all four inner views (the outer ones are `SELECT *`).

## Deletes

- Project deletion lists both tables. Trace and span deletes also delete from `trace_spans` but leave `trace_content`: later traces of the session may reference it. Session deletes resolve the session's trace ids from `trace_spans` first, then delete their `trace_content` rows (no subquery mutation).

## Testing

- `traces::processor_tests::per_trace_tables_are_written_beside_the_legacy_tables` covers the write path end to end with the in-memory doubles. `trace_tables::force_writes_in_this_thread(true)` turns the flag on for one `#[tokio::test]` (thread-local) without touching the process env other tests share.
- `hash_uuid_map` / `uuid_vec` (`ch/utils.rs`) branch on `is_human_readable`: the recording ClickHouse double and the data-plane batch go through JSON, RowBinary needs the `(u64, u64)` UUID form.
