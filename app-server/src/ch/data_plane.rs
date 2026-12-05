//! Data plane ClickHouse implementation.
//!
//! Implements ClickhouseTrait by sending requests to a remote data plane server.

use std::sync::Arc;

use anyhow::{Result, anyhow};
use async_trait::async_trait;
use serde::Serialize;
use tracing::instrument;

use crate::cache::Cache;
use crate::data_plane::client::DataPlaneClient;
use crate::db::workspaces::WorkspaceDeployment;

use super::notification_deliveries::CHNotificationDelivery;
use super::notifications::CHNotification;
use super::spans::CHSpan;
use super::spans_large_io::CHSpanLargeIo;
use super::traces_agg::CHTraceAgg;
use super::traces_static::CHTraceStatic;
use super::unique_content::CHUniqueContent;
use super::{ClickhouseInsertable, ClickhouseTrait};

/// Batched data for data plane write requests.
/// Each variant represents a batch of items to insert into a specific table.
#[derive(Serialize, Clone, Debug)]
#[serde(tag = "table", content = "data", rename_all = "snake_case")]
pub enum DataPlaneBatch<'a> {
    Spans(&'a [CHSpan]),
    TracesAgg(&'a [CHTraceAgg]),
    TracesStatic(&'a [CHTraceStatic]),
    NotificationDeliveries(&'a [CHNotificationDelivery]),
    Notifications(&'a [CHNotification]),
    UniqueContent(&'a [CHUniqueContent]),
    /// Never sent today: offloading is skipped for data-plane workspaces.
    SpansLargeIo(&'a [CHSpanLargeIo]),
}

/// Data plane ClickHouse client that sends data to a remote data plane server.
#[derive(Clone)]
pub struct DataPlaneClickhouse {
    http_client: reqwest::Client,
    cache: Arc<Cache>,
}

impl DataPlaneClickhouse {
    pub fn new(http_client: reqwest::Client, cache: Arc<Cache>) -> Self {
        Self { http_client, cache }
    }
}

#[async_trait]
impl ClickhouseTrait for DataPlaneClickhouse {
    #[instrument(
        skip(self, items, config),
        fields(table = T::TABLE.as_str(), batch_size = items.len())
    )]
    async fn insert_batch<T: ClickhouseInsertable>(
        &self,
        items: &[T],
        config: Option<&WorkspaceDeployment>,
    ) -> Result<()> {
        if items.is_empty() {
            return Ok(());
        }

        let config = config.ok_or_else(|| {
            anyhow!("WorkspaceDeployment config is required for data plane inserts")
        })?;

        let batch = T::to_data_plane_batch(items);

        let data_plane_client =
            DataPlaneClient::new(self.cache.clone(), self.http_client.clone(), config.clone());

        let response = data_plane_client.post("v1/ingest", &batch).await?;

        if !response.status().is_success() {
            return Err(anyhow!(
                "Data plane returned {}: {}",
                response.status(),
                response.text().await.unwrap_or_default()
            ));
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn insert_envelope_borrows_rows_and_preserves_wire_format() {
        let rows = [CHUniqueContent::new(
            Uuid::nil(),
            "group".to_string(),
            [1; 32],
            "content".to_string(),
        )];

        let batch = CHUniqueContent::to_data_plane_batch(&rows);
        let DataPlaneBatch::UniqueContent(borrowed) = &batch else {
            panic!("unexpected insert table");
        };
        assert!(std::ptr::eq(*borrowed, rows.as_slice()));
        assert_eq!(
            serde_json::to_value(batch).unwrap(),
            serde_json::json!({ "table": "unique_content", "data": rows })
        );
    }
}
