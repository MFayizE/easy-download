//! `downdeck remotes list|add|remove` and `downdeck handoff`: saved remote daemons, managed by the local
//! daemon. An API key is read from an environment variable or standard input, never from the
//! command line, where other programs and the shell history could see it.

use std::io::Read as _;

use clap::Subcommand;
use dm_cli::tui::sanitize::sanitize_terminal_text as clean;
use dm_ipc::IpcClient;
use dm_protocol::Redacted;
use dm_protocol::v1::{HandoffRequest, SavedRemoteCreateRequest, SavedRemoteView};

use crate::print_json;

/// Shown when someone passes the key itself.
const KEY_NOT_AS_ARGUMENT: &str = "an API key must not be on the command line, because other \
     programs and the shell history can see it; use --key-env <ENV_NAME> or --key-stdin";

const KEY_MISSING: &str = "give the API key with --key-env <ENV_NAME> or --key-stdin";

const MAX_KEY_BYTES: u64 = 4096;

#[derive(Debug, Subcommand)]
pub enum RemotesAction {
    /// List the saved remotes. Keys are never shown.
    List,
    /// Save a remote daemon and its API key. The key goes to this system's credential store.
    Add {
        /// Your name for it, for example `nas`.
        label: String,
        /// `https://host[:port]`, followed by the daemon's `--base-path` if it has one.
        url: String,
        /// SHA-256 of the remote's certificate, for a self-signed one. Without it the operating
        /// system decides whether to trust the remote.
        #[arg(long, value_name = "HEX")]
        cert_sha256: Option<String>,
        /// Name of the environment variable that holds the API key.
        #[arg(long, value_name = "ENV_NAME", conflicts_with = "key_stdin")]
        key_env: Option<String>,
        /// Read the API key from standard input.
        #[arg(long)]
        key_stdin: bool,
        /// Refused; it exists to explain why.
        #[arg(long, hide = true, value_name = "KEY")]
        api_key: Option<String>,
    },
    /// Forget a saved remote and delete its API key. Downloads there are not touched.
    Remove {
        /// Its label or id.
        remote: String,
    },
}

impl RemotesAction {
    /// Why the way in which the key is given cannot be accepted.
    pub const fn key_problem(&self) -> Option<&'static str> {
        match self {
            Self::Add {
                api_key: Some(_), ..
            } => Some(KEY_NOT_AS_ARGUMENT),
            Self::Add {
                key_env: None,
                key_stdin: false,
                ..
            } => Some(KEY_MISSING),
            _ => None,
        }
    }
}

fn read_key(env: Option<&str>, stdin: bool) -> Result<Redacted<String>, String> {
    let raw = match env {
        // The name is not repeated: a key could have been pasted there by mistake.
        Some(name) => std::env::var(name)
            .map_err(|_| "the environment variable of --key-env is not set".to_owned())?,
        None if stdin => {
            let mut text = String::new();
            std::io::stdin()
                .take(MAX_KEY_BYTES)
                .read_to_string(&mut text)
                .map_err(|_| "could not read the API key from standard input".to_owned())?;
            text
        }
        None => return Err(KEY_MISSING.to_owned()),
    };
    let key = raw.trim();
    if key.is_empty() {
        return Err("the API key is empty".to_owned());
    }
    Ok(Redacted::new(key.to_owned()))
}

/// Finds a saved remote by id, or by label in any case. Labels are unique.
async fn find(client: &IpcClient, wanted: &str) -> Result<SavedRemoteView, String> {
    let list = client.list_remotes().await.map_err(|e| e.to_string())?;
    list.items
        .into_iter()
        .find(|r| r.id == wanted || r.label.to_lowercase() == wanted.to_lowercase())
        .ok_or_else(|| format!("no saved remote `{wanted}`; see `downdeck remotes list`"))
}

pub async fn run(client: &IpcClient, action: RemotesAction, json: bool) -> Result<(), String> {
    match action {
        RemotesAction::List => {
            let list = client.list_remotes().await.map_err(|e| e.to_string())?;
            if json {
                return print_json(&list);
            }
            if list.items.is_empty() {
                println!("no saved remotes");
            }
            for r in &list.items {
                let trust = if r.pin_sha256.is_some() {
                    "pinned certificate"
                } else {
                    "system trust store"
                };
                println!(
                    "{}  {}  {}  ({trust})",
                    r.id,
                    clean(&r.label),
                    clean(&r.url)
                );
            }
            Ok(())
        }
        RemotesAction::Add {
            label,
            url,
            cert_sha256,
            key_env,
            key_stdin,
            api_key: _,
        } => {
            let saved = client
                .add_remote(&SavedRemoteCreateRequest {
                    label,
                    url,
                    pin_sha256: cert_sha256,
                    api_key: read_key(key_env.as_deref(), key_stdin)?,
                })
                .await
                .map_err(|e| e.to_string())?;
            if json {
                return print_json(&saved);
            }
            println!("saved `{}` ({})", clean(&saved.label), saved.id);
            Ok(())
        }
        RemotesAction::Remove { remote } => {
            let found = find(client, &remote).await?;
            client
                .delete_remote(&found.id)
                .await
                .map_err(|e| e.to_string())?;
            println!("removed `{}` and its API key", clean(&found.label));
            Ok(())
        }
    }
}

pub async fn handoff(
    client: &IpcClient,
    id: &str,
    remote: &str,
    send_headers: bool,
    json: bool,
) -> Result<(), String> {
    let remote = find(client, remote).await?;
    let done = client
        .handoff(
            id,
            &HandoffRequest {
                remote_id: remote.id,
                send_headers,
            },
        )
        .await
        .map_err(|e| e.to_string())?;
    if json {
        return print_json(&done);
    }
    println!(
        "`{}` accepted the download as {}",
        clean(&done.handoff.remote_label),
        clean(&done.handoff.remote_download_id)
    );
    if !done.withheld_headers.is_empty() {
        eprintln!(
            "note: these request headers were not sent: {}. If the site needs them, the download \
             will fail there; `--send-headers` sends them to that daemon.",
            clean(&done.withheld_headers.join(", "))
        );
    }
    Ok(())
}
