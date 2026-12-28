use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

/// Ser/de `Vec<Uuid>` to/from `Array(UUID)`.
///
/// `clickhouse::serde::uuid` only covers a single `Uuid`, and the crate ships no
/// array equivalent. Without this, `Uuid`'s own `Serialize` runs and RowBinary
/// writes `serialize_bytes` — a varint length plus the 16 bytes, so 17 per
/// element, in the wrong internal order — where ClickHouse expects a bare 16.
///
/// Nothing catches that: `main.rs` sets `.with_validation(false)`, so writes are
/// plain RowBinary with no names or types on the wire. The stream simply
/// desynchronises by one byte per element and the server fails several rows
/// later with `CANNOT_READ_ALL_DATA` ("Bytes read: N. Bytes expected: 8"),
/// pointing at whatever column happened to straddle the end of the buffer. An
/// EMPTY `Vec<Uuid>` serialises correctly either way, so the bug only surfaces
/// once a row actually carries ids.
pub mod uuid_vec {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use uuid::Uuid;

    pub fn serialize<S>(uuids: &[Uuid], serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        if serializer.is_human_readable() {
            uuids
                .iter()
                .map(Uuid::to_string)
                .collect::<Vec<_>>()
                .serialize(serializer)
        } else {
            uuids
                .iter()
                .map(Uuid::as_u64_pair)
                .collect::<Vec<_>>()
                .serialize(serializer)
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Vec<Uuid>, D::Error>
    where
        D: Deserializer<'de>,
    {
        if deserializer.is_human_readable() {
            let raw: Vec<String> = Deserialize::deserialize(deserializer)?;
            raw.into_iter()
                .map(|s| Uuid::parse_str(&s).map_err(serde::de::Error::custom))
                .collect()
        } else {
            let pairs: Vec<(u64, u64)> = Deserialize::deserialize(deserializer)?;
            Ok(pairs
                .into_iter()
                .map(|(hi, lo)| Uuid::from_u64_pair(hi, lo))
                .collect())
        }
    }
}

pub fn chrono_to_nanoseconds(chrono_dt: DateTime<Utc>) -> i64 {
    let timestamp = chrono_dt.timestamp(); // seconds since the Unix epoch
    let nanos = chrono_dt.timestamp_subsec_nanos(); // nanoseconds part

    // Convert to a total number of nanoseconds since the Unix epoch
    let total_nanos = (timestamp as i64) * 1_000_000_000 + (nanos as i64);

    total_nanos
}

pub fn merge_json_objects(base: Value, incoming: Value) -> Value {
    match (base, incoming) {
        (Value::Object(mut base_map), Value::Object(incoming_map)) => {
            for (k, v) in incoming_map {
                let merged = match base_map.remove(&k) {
                    Some(existing) => merge_json_objects(existing, v),
                    None => v,
                };
                base_map.insert(k, merged);
            }
            Value::Object(base_map)
        }
        (_, incoming) => incoming,
    }
}

/// The `query_id` setting for a query that reads a view (`spans_v1`, ...) of `project_id`.
/// The row policies behind the views read the tenant back as the first 36 characters of
/// `initialQueryID()`, which parallel replicas inherit; without it a view returns no rows.
/// See "Tenant row policies" in `docs/internal/sql-query-engine.md`.
pub fn tenant_query_id(project_id: Uuid) -> String {
    format!("{project_id}-{}", Uuid::new_v4())
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

    use crate::ch::{
        agent_prompts::fetch_agent_doc,
        spans::{fetch_system_prompts, query_debug_cache_spans_page},
    };

    /// `fetch_system_prompts`' first read as RowBinary: a dedup'd span whose first message
    /// is not the system one, so the function goes on to rebuild it through `spans_v1`.
    fn deduped_user_first_row(span_id: Uuid) -> Vec<u8> {
        let first_input = r#"{"role":"user","content":"hi"}"#;
        let (high, low) = span_id.as_u64_pair();
        let mut row = Vec::new();
        row.extend(high.to_le_bytes());
        row.extend(low.to_le_bytes());
        row.push(1);
        row.push(first_input.len() as u8);
        row.extend(first_input.as_bytes());
        row
    }

    #[tokio::test]
    async fn view_reads_carry_the_tenant_query_id() {
        let (project_id, trace_id, span_id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200).set_body_bytes(deduped_user_first_row(span_id)),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        let client = clickhouse::Client::default()
            .with_url(server.uri())
            .with_compression(clickhouse::Compression::None)
            .with_validation(false);

        fetch_system_prompts(&client, project_id, &[(trace_id, span_id)])
            .await
            .unwrap();
        query_debug_cache_spans_page(client.clone(), project_id, trace_id, 10, 0)
            .await
            .unwrap();
        fetch_agent_doc(&client, project_id, trace_id, span_id)
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        let view_reads: Vec<_> = requests
            .iter()
            .filter(|request| String::from_utf8_lossy(&request.body).contains("spans_v1("))
            .collect();
        assert_eq!(view_reads.len(), 3);
        for request in view_reads {
            let query_id = request
                .url
                .query_pairs()
                .find(|(name, _)| name == "query_id")
                .map(|(_, value)| value.into_owned())
                .expect("query_id is sent");
            assert_eq!(&query_id[..36], project_id.to_string());
            assert!(Uuid::parse_str(&query_id[37..]).is_ok());
        }
    }
}
