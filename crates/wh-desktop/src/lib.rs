//! What the two desktop shells share: one call that carries a page's request
//! to the local daemon. The page never gets network access of its own.

use serde_json::Value;
use wh_client::Client;

/// Forward a request from the page to the daemon, as the human.
pub async fn daemon(method: String, path: String, body: Option<Value>) -> Result<Value, String> {
    if !path.starts_with("/v1/") {
        return Err("not a daemon path".into());
    }
    let c = Client::local();
    let out = match method.as_str() {
        "GET" => c.get(&path).await,
        "POST" => c.post(&path, &body.unwrap_or(Value::Null)).await,
        "DELETE" => c.delete(&path).await,
        other => return Err(format!("unsupported method {other}")),
    };
    out.map_err(|e| e.to_string())
}
