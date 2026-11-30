-- Error groups: failed spans grouped by a fingerprint of their exception
-- (LAM-2610). Metric alerts read these tables to tell a new error from a
-- known one and to see when a group's volume leaves its own history.
--
-- The fingerprint is computed here, when a block of spans is inserted, and
-- only for failed spans. `spans` gets no new column and the span rollup
-- (`span_metrics_1m`) is not touched.
--
-- fingerprint = sipHash64(exception type, message template). The template is
-- the first line of the exception message with its variable parts replaced by
-- placeholders, cut at 200 characters. The span name is NOT part of it: one
-- failure is recorded on every ancestor span it propagates through, and span
-- names can be dynamic.
--
-- Like the span rollup, this holds production traffic only: spans of
-- evaluation (1) and playground (3) traces are left out.

-- One row per failed span. A Null table stores nothing: it only hands each
-- inserted block to the two views below, so the fingerprint is computed once.
CREATE TABLE IF NOT EXISTS span_error_occurrences
(
    project_id UUID,
    minute DateTime('UTC'),
    fingerprint UInt64,
    exception_type String,
    label LowCardinality(String),
    template String,
    span_name String
)
ENGINE = Null;

-- Failed spans per (project, minute, group). `minute` is the minute the span
-- ENDED, as in `span_metrics_1m`. Readers must `sum()` and `GROUP BY`.
CREATE TABLE IF NOT EXISTS span_error_groups_1m
(
    project_id UUID,
    minute DateTime('UTC'),
    fingerprint UInt64,
    errors SimpleAggregateFunction(sum, UInt64)
)
ENGINE = AggregatingMergeTree
PARTITION BY toMonday(minute)
ORDER BY (project_id, minute, fingerprint)
TTL minute + INTERVAL 45 DAY
SETTINGS ttl_only_drop_parts = 1;

-- One row per (project, group) after merges: what the group is and when it
-- was seen. Readers must aggregate and `GROUP BY`.
--
-- A row is dropped 45 days after the group was last seen, so the table holds
-- the groups of the last 45 days and a group that comes back after that is new
-- again. `label` names a well-known provider failure (billing, rate_limit,
-- auth, timeout) or is empty. `span_names` keeps up to 5 names for display.
CREATE TABLE IF NOT EXISTS span_error_groups
(
    project_id UUID,
    fingerprint UInt64,
    first_seen SimpleAggregateFunction(min, DateTime('UTC')),
    last_seen SimpleAggregateFunction(max, DateTime('UTC')),
    errors SimpleAggregateFunction(sum, UInt64),
    exception_type SimpleAggregateFunction(any, String),
    label SimpleAggregateFunction(any, String),
    template SimpleAggregateFunction(any, String),
    span_names AggregateFunction(groupUniqArray(5), String)
)
ENGINE = AggregatingMergeTree
ORDER BY (project_id, fingerprint)
TTL last_seen + INTERVAL 45 DAY;

CREATE MATERIALIZED VIEW IF NOT EXISTS span_error_groups_1m_mv TO span_error_groups_1m AS
SELECT
    project_id,
    minute,
    fingerprint,
    count() AS errors
FROM span_error_occurrences
GROUP BY project_id, minute, fingerprint;

CREATE MATERIALIZED VIEW IF NOT EXISTS span_error_groups_mv TO span_error_groups AS
SELECT
    project_id,
    fingerprint,
    min(minute) AS first_seen,
    max(minute) AS last_seen,
    count() AS errors,
    any(exception_type) AS exception_type,
    any(label) AS label,
    any(template) AS template,
    groupUniqArrayState(5)(span_name) AS span_names
FROM span_error_occurrences
GROUP BY project_id, fingerprint;

-- A span has status 'error' exactly when it carries an event named
-- 'exception' (app-server, `prepare_span_for_recording`).
--
-- The template, step by step (RE2, no lookaround):
--   line     the first line of the first 1000 bytes of the message. When that
--            line only opens a structure ("API error (503): {"), the whole
--            head with its whitespace collapsed is used instead.
--   masked   URLs, UUIDs, emails, dates, single-quoted and backtick words,
--            file paths, hex strings and ids that mix letters and digits
--            become placeholders. A quoted string with a space in it is prose
--            and stays, and so do double-quoted strings: they are what tells
--            one error body from another.
--   coded    a 3-digit number right after status / code / http / error is an
--            error code and is kept (\x01 marks it): "Code: 241" and
--            "Code: 159" are different errors.
--   template every other number becomes <n>, the marks are removed and the
--            result is cut at 200 characters.
CREATE MATERIALIZED VIEW IF NOT EXISTS span_error_occurrences_mv TO span_error_occurrences AS
SELECT
    project_id,
    toDateTime(toStartOfMinute(end_time), 'UTC') AS minute,
    sipHash64(exception_type, template) AS fingerprint,
    substringUTF8(JSONExtractString(exception, 'exception.type'), 1, 200) AS exception_type,
    multiIf(
        match(haystack, 'credit balance|no credits|credits? remaining|billing|insufficient.?(?:funds|credits?|quota)|payment required|\\b402\\b'), 'billing',
        match(haystack, 'rate.?limit|too many requests|\\b429\\b|resource.?exhausted|quota|overloaded|high demand|\\b529\\b'), 'rate_limit',
        match(haystack, 'api.?key|unauthori[sz]ed|authentication|permission.?denied|forbidden|\\b401\\b|\\b403\\b'), 'auth',
        match(haystack, 'timed? ?out|deadline.?exceeded|\\b408\\b|\\b504\\b'), 'timeout',
        ''
    ) AS label,
    trimRight(substringUTF8(replaceAll(replaceRegexpAll(coded, '(^|[^\\x010-9])[0-9]+(?:\\.[0-9]+)?', '\\1<n>'), '\x01', ''), 1, 200)) AS template,
    name AS span_name
FROM
(
    SELECT
        project_id,
        end_time,
        name,
        arrayFirst(e -> e.name = 'exception', events).attributes AS exception,
        substring(trimLeft(JSONExtractString(exception, 'exception.message')), 1, 1000) AS head,
        lower(concat(JSONExtractString(exception, 'exception.type'), ' ', head)) AS haystack,
        splitByChar('\n', head)[1] AS first_line,
        if(match(first_line, '^.{0,40}[{\\[(:,]\\s*$'), replaceRegexpAll(head, '\\s+', ' '), first_line) AS line,
        replaceRegexpAll(
            replaceRegexpAll(
                replaceRegexpAll(
                    replaceRegexpAll(
                        replaceRegexpAll(
                            replaceRegexpAll(
                                replaceRegexpAll(
                                    replaceRegexpAll(line, 'https?://[^\\s"''<>)\\]]+', '<url>'),
                                    '[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}', '<uuid>'),
                                '[\\w.+-]+@[\\w-]+\\.[\\w.-]+', '<email>'),
                            '\\d{4}-\\d{2}-\\d{2}(?:[T ]\\d{2}:\\d{2}(?::\\d{2})?(?:\\.\\d+)?(?:Z|[+-]\\d{2}:?\\d{2})?)?', '<date>'),
                        '(^|[\\s=:(\\[{,])(?:''[^''\\s]*''|`[^`\\s]*`)', '\\1<str>'),
                    '(?:[\\w.@~+-]*/){2,}[\\w.@~+-]*', '<path>'),
                '\\b0[xX][0-9a-fA-F]+\\b|\\b[0-9a-fA-F]{12,}\\b', '<hex>'),
            '\\b(?:[A-Za-z_-]+\\d|\\d+[A-Za-z_-])[A-Za-z0-9_-]{6,}\\b', '<id>') AS masked,
        replaceRegexpAll(masked, '(?i)((?:status|code|http|error)[^0-9A-Za-z]{0,3})([0-9]{3})\\b', '\\1\x01\\2\x01') AS coded
    FROM spans
    WHERE status = 'error' AND trace_type NOT IN (1, 3)
);
