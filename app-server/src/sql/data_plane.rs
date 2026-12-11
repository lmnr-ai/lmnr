use std::{collections::HashMap, sync::Arc};

use bytes::Bytes;
use opentelemetry::{
    global,
    trace::{Span, Tracer},
};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::{
    cache::Cache,
    data_plane::client::DataPlaneClient,
    db::workspaces::WorkspaceDeployment,
    sql::{SqlQueryError, query_span_attribute},
};

#[derive(Serialize, Debug)]
struct DataPlaneReadRequest {
    query: String,
    project_id: Uuid,
    parameters: HashMap<String, Value>,
}

/// HYBRID deployments (mostly deprecated) receive the already-validated SQL,
/// so the access policy travels inside the `_v1` view arguments; the data
/// plane's ClickHouse must carry migration 66 for those views to resolve.
pub async fn query(
    cache: Arc<Cache>,
    deployment_config: WorkspaceDeployment,
    project_id: Uuid,
    query: String,
    parameters: HashMap<String, Value>,
) -> Result<Bytes, SqlQueryError> {
    let tracer = global::tracer("app-server");
    let mut span = tracer.start("execute_data_plane_sql_query");
    if let Some(attribute) = query_span_attribute(&query) {
        span.set_attribute(attribute);
    }

    let request = DataPlaneReadRequest {
        query,
        project_id,
        parameters,
    };

    let client = DataPlaneClient::new(cache, deployment_config);

    let response = client.post("v1/query", &request).await.map_err(|e| {
        span.record_error(&*e);
        span.end();
        SqlQueryError::InternalError(format!("Failed to send request to data plane: {}", e))
    })?;

    let status = response.status();
    if !status.is_success() {
        let error_body = response
            .text()
            .await
            .unwrap_or_else(|_| "Failed to read error response body".to_string());

        // Only a well-formed `SqlQueryError` reaches the caller; any other body stays in logs.
        let error: SqlQueryError = serde_json::from_str(&error_body).unwrap_or_else(|e| {
            log::warn!(
                "Unparseable data plane error response (project {project_id}, status {status}): {e}. Body: {}",
                error_body.chars().take(1000).collect::<String>()
            );
            SqlQueryError::InternalError(format!(
                "Data plane returned an unexpected error response (status {status})"
            ))
        });
        span.record_error(&std::io::Error::new(
            std::io::ErrorKind::Other,
            error.to_string(),
        ));
        span.end();
        return Err(error);
    }

    span.end();
    response
        .bytes()
        .await
        .map_err(|e| SqlQueryError::InternalError(e.to_string()))
}
