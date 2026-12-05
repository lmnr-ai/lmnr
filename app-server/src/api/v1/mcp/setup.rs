//! `GET /v1/mcp` from a browser: setup instructions instead of a 401.

use actix_web::{HttpRequest, HttpResponse, guard::GuardContext, http::header, web};

use crate::auth::mcp_oauth::McpOAuthConfig;

/// Browsers ask for HTML and MCP clients never do, so every other request falls through to
/// the authenticated scope and its 401, which is what starts a client's OAuth flow.
pub fn accepts_html(ctx: &GuardContext) -> bool {
    ctx.header::<header::Accept>().is_some_and(|accept| {
        accept
            .iter()
            .any(|item| item.item.essence_str() == "text/html")
    })
}

pub async fn setup_page(
    req: HttpRequest,
    oauth: web::Data<Option<McpOAuthConfig>>,
) -> HttpResponse {
    let url = match oauth.as_ref() {
        Some(oauth) => oauth.resource().to_string(),
        None => {
            let info = req.connection_info();
            format!("{}://{}{}", info.scheme(), info.host(), req.path())
        }
    };
    HttpResponse::Ok()
        .content_type("text/html; charset=utf-8")
        .body(PAGE.replace("{url}", &escape_html(&url)))
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

const PAGE: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Laminar MCP server</title>
<meta name="color-scheme" content="light dark">
<style>body { font-family: system-ui, sans-serif; line-height: 1.5; max-width: 44rem; margin: 2rem auto; padding: 0 1rem; } pre { overflow-x: auto; }</style>
</head>
<body>
<h1>Laminar MCP server</h1>
<p>Query your AI agents' traces with SQL, and manage signals, LLM profiles and trace tags, from any MCP client.</p>

<h2>Server URL</h2>
<pre><code>{url}</code></pre>
<p>It speaks Streamable HTTP. Opening it in a browser shows this page; MCP clients connect to it directly.</p>

<h2>Authentication</h2>
<p>Sign in with your Laminar account when your client asks (OAuth), or send a project API key as the <code>Authorization: Bearer &lt;PROJECT_API_KEY&gt;</code> header.</p>

<h2>Claude Code</h2>
<pre><code>claude mcp add --transport http laminar {url}</code></pre>

<h2>Cursor, VS Code and other clients</h2>
<p>Add the server to the client's MCP config:</p>
<pre><code>{
  "mcpServers": {
    "laminar": { "url": "{url}" }
  }
}</code></pre>

<h2>Claude and ChatGPT</h2>
<p>In Claude, add a custom connector with the server URL. In ChatGPT, add it as an MCP app.</p>

<p>Tools, examples and troubleshooting: <a href="https://laminar.sh/docs/platform/mcp">laminar.sh/docs/platform/mcp</a>.</p>
</body>
</html>
"#;

#[cfg(test)]
mod tests {
    use actix_web::{App, http::StatusCode, test};

    use super::*;

    /// Only a browser gets the page; every MCP request still reaches the authenticated scope.
    #[actix_web::test]
    async fn only_browsers_get_the_page() {
        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(None::<McpOAuthConfig>))
                .route(
                    "/v1/mcp",
                    web::get()
                        .guard(actix_web::guard::fn_guard(accepts_html))
                        .to(setup_page),
                )
                .service(
                    web::scope("/v1/mcp").default_service(web::to(HttpResponse::Unauthorized)),
                ),
        )
        .await;

        let page = test::TestRequest::get()
            .uri("/v1/mcp")
            .insert_header((header::ACCEPT, "text/html,application/xhtml+xml,*/*;q=0.8"))
            .insert_header((header::HOST, "<x>"))
            .to_request();
        let body = test::call_and_read_body(&app, page).await;
        assert!(String::from_utf8_lossy(&body).contains("http://&lt;x&gt;/v1/mcp"));

        for request in [
            test::TestRequest::get(),
            test::TestRequest::get().insert_header((header::ACCEPT, "text/event-stream")),
            test::TestRequest::post().insert_header((header::ACCEPT, "text/html")),
        ] {
            let response = test::call_service(&app, request.uri("/v1/mcp").to_request()).await;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }
    }
}
