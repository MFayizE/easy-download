//! SSRF-safe outbound webhook notifier (`ADR-021`, `T21`).
//!
//! - Default strictly **OFF**.
//! - Webhook URLs (and optional bearer tokens) are read strictly as
//!   `Redacted<String>` from [`SecretVault`] — never stored in SQLite or logs.
//! - Uses `dm-net` [`SecureHttpTransport::post_json`] with `allow_private_network = false`
//!   by default (blocking `127.0.0.1`, RFC 1918, link-local `169.254.169.254`).

use std::collections::BTreeMap;

use dm_net::{JsonPostRequest, SecureHttpTransport};
use dm_protocol::Redacted;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::vault::{SecretKind, SecretVault};

/// Maximum webhook response body read (`64 KiB`).
pub const MAX_WEBHOOK_RESPONSE_BYTES: usize = 64 * 1024;

/// Supported webhook payload formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebhookTemplate {
    Discord,
    Telegram,
    Ntfy,
    GenericJson,
}

/// Non-secret webhook configuration entry (secret URL & optional token live in `SecretVault`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookConfig {
    pub name: String,
    pub enabled: bool,
    pub template: WebhookTemplate,
    /// Optional vault label for an Authorization bearer token (if separate from URL secret).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_secret_label: Option<String>,
    /// Optional Telegram `chat_id` (non-secret identifier).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telegram_chat_id: Option<String>,
}

/// Non-secret event summary delivered to configured webhooks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookEventPayload {
    pub download_id: String,
    pub filename: String,
    pub total_bytes: Option<u64>,
    pub sha256: Option<String>,
    pub blake3: Option<String>,
    pub postproc_status: String,
}

/// Result of attempting to deliver a webhook notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum WebhookResult {
    Skipped,
    Delivered { http_status: u16 },
    MissingSecret,
    Failed { detail: String },
}

/// Renders the JSON payload body for the selected webhook template.
pub fn render_webhook_body(
    config: &WebhookConfig,
    event: &WebhookEventPayload,
) -> Result<String, String> {
    let summary_text = format!(
        "EASY DOWNLOAD completed: {} ({})",
        event.filename, event.postproc_status
    );
    let value = match config.template {
        WebhookTemplate::Discord => serde_json::json!({
            "content": summary_text,
        }),
        WebhookTemplate::Telegram => serde_json::json!({
            "chat_id": config.telegram_chat_id.as_deref().unwrap_or(""),
            "text": summary_text,
        }),
        WebhookTemplate::Ntfy => serde_json::json!({
            "title": "EASY DOWNLOAD",
            "message": summary_text,
        }),
        WebhookTemplate::GenericJson => serde_json::json!({
            "event": "download_completed",
            "download_id": event.download_id,
            "filename": event.filename,
            "total_bytes": event.total_bytes,
            "sha256": event.sha256,
            "blake3": event.blake3,
            "postproc_status": event.postproc_status,
        }),
    };
    serde_json::to_string(&value).map_err(|e| format!("failed to serialize webhook JSON: {e}"))
}

/// Sends a webhook notification using secrets retrieved strictly from [`SecretVault`].
pub async fn send_webhook(
    transport: &SecureHttpTransport,
    vault: &dyn SecretVault,
    config: &WebhookConfig,
    event: &WebhookEventPayload,
    allow_private_for_test: bool,
    cancel: CancellationToken,
) -> WebhookResult {
    if !config.enabled {
        return WebhookResult::Skipped;
    }
    let url_secret = match vault.get(&SecretKind::WebhookSecret(config.name.clone())) {
        Ok(Some(s)) if !s.expose_secret().trim().is_empty() => s,
        Ok(_) => return WebhookResult::MissingSecret,
        Err(e) => {
            return WebhookResult::Failed {
                detail: format!("vault error: {e}"),
            };
        }
    };

    let body_json = match render_webhook_body(config, event) {
        Ok(b) => b,
        Err(detail) => return WebhookResult::Failed { detail },
    };

    let mut headers = BTreeMap::new();
    if let Some(ref bearer_label) = config.bearer_secret_label
        && let Ok(Some(token)) = vault.get(&SecretKind::WebhookSecret(bearer_label.clone()))
        && !token.expose_secret().trim().is_empty()
    {
        headers.insert(
            "authorization".to_owned(),
            Redacted::new(format!("Bearer {}", token.expose_secret().trim())),
        );
    }

    let req = JsonPostRequest {
        url: url_secret.expose_secret().trim().to_owned(),
        body_json,
        headers,
        proxy: None,
        allow_private_network: allow_private_for_test,
        max_response_bytes: MAX_WEBHOOK_RESPONSE_BYTES,
    };

    match transport.post_json(req, cancel).await {
        Ok(resp) if (200..300).contains(&resp.status) => WebhookResult::Delivered {
            http_status: resp.status,
        },
        Ok(resp) => WebhookResult::Failed {
            detail: format!("webhook returned HTTP {}", resp.status),
        },
        Err(e) => WebhookResult::Failed {
            detail: sanitize_webhook_error(url_secret.expose_secret().trim(), &e),
        },
    }
}

/// Maps transport errors to safe strings and scrubs any embedded secret URL or token.
pub fn sanitize_webhook_error(secret_url: &str, err: &dm_core::error::NetError) -> String {
    use dm_core::error::NetError;
    let base = match err {
        NetError::SsrfBlocked(_) => "webhook blocked by SSRF policy".to_owned(),
        NetError::InvalidUrl(_) => "webhook URL rejected as invalid".to_owned(),
        NetError::InsecureDowngrade => "webhook HTTPS downgrade blocked".to_owned(),
        NetError::TooManyRedirects(_) | NetError::RedirectLoop => {
            "webhook redirect rejected".to_owned()
        }
        NetError::Tls(_) => "webhook TLS verification failed".to_owned(),
        NetError::Dns(_) => "webhook DNS lookup failed".to_owned(),
        NetError::Timeout(_) => "webhook request timed out".to_owned(),
        NetError::Cancelled => "webhook cancelled".to_owned(),
        NetError::HttpStatus { status } => format!("webhook returned HTTP {status}"),
        other => other.to_string(),
    };
    let mut scrubbed = if secret_url.is_empty() {
        base
    } else {
        base.replace(secret_url, "[REDACTED]")
    };
    if let Ok(parsed) = url::Url::parse(secret_url) {
        if let Some(q) = parsed.query()
            && !q.is_empty()
        {
            scrubbed = scrubbed.replace(q, "[REDACTED]");
        }
        if parsed.path().len() > 1 {
            scrubbed = scrubbed.replace(parsed.path(), "/[REDACTED]");
        }
    }
    scrubbed
}
