//! `downdeck signing-key list|add|remove`: the minisign keys that the user trusts.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use clap::{ArgGroup, Subcommand};
use dm_cli::tui::sanitize::sanitize_terminal_text as clean;
use dm_ipc::IpcClient;
use dm_protocol::v1::{SignatureStatus, SignatureView, SigningKeyCreateRequest};

use crate::print_json;

/// A minisign public key file has two short lines.
const MAX_KEY_FILE_BYTES: u64 = 8 * 1024;

#[derive(Debug, Subcommand)]
pub enum SigningKeyAction {
    /// List the approved keys.
    List,
    /// Approve a minisign public key. Compare it with a source you trust first: a file that this
    /// key signed is then shown as verified.
    #[command(group = ArgGroup::new("source").required(true).args(["key", "file"]))]
    Add {
        /// Your name for it, for example the publisher.
        name: String,
        /// The key text (`RW...`).
        key: Option<String>,
        /// Read the key from a minisign `.pub` file.
        #[arg(long, value_name = "PATH")]
        file: Option<PathBuf>,
    },
    /// Withdraw an approval.
    Remove {
        /// Key ID, 16 hexadecimal digits.
        id: String,
    },
}

fn read_key_file(path: &Path) -> Result<String, String> {
    let failed = |e: std::io::Error| format!("cannot read the key file: {e}");
    let mut text = String::new();
    std::fs::File::open(path)
        .map_err(failed)?
        .take(MAX_KEY_FILE_BYTES)
        .read_to_string(&mut text)
        .map_err(failed)?;
    Ok(text)
}

pub async fn run(client: &IpcClient, action: SigningKeyAction, json: bool) -> Result<(), String> {
    match action {
        SigningKeyAction::List => {
            let list = client
                .list_signing_keys()
                .await
                .map_err(|e| e.to_string())?;
            if json {
                return print_json(&list);
            }
            if list.items.is_empty() {
                println!("no approved keys");
            }
            for key in &list.items {
                println!(
                    "{}  {}  {}",
                    clean(&key.id),
                    clean(&key.name),
                    clean(&key.public_key)
                );
            }
        }
        SigningKeyAction::Add { name, key, file } => {
            let public_key = match (key, file) {
                (Some(key), _) => key,
                (None, Some(path)) => read_key_file(&path)?,
                (None, None) => return Err("give the key text or --file <PATH>".to_owned()),
            };
            let key = client
                .add_signing_key(&SigningKeyCreateRequest { name, public_key })
                .await
                .map_err(|e| e.to_string())?;
            if json {
                return print_json(&key);
            }
            println!("approved `{}` ({})", clean(&key.name), clean(&key.id));
        }
        SigningKeyAction::Remove { id } => {
            client
                .delete_signing_key(&id)
                .await
                .map_err(|e| e.to_string())?;
            if !json {
                println!("removed {}", clean(&id));
            }
        }
    }
    Ok(())
}

/// One line about a signature result.
pub fn describe(view: &SignatureView) -> String {
    let key = clean(view.key_id.as_deref().unwrap_or("unknown"));
    match view.status {
        SignatureStatus::None => "no signature found".to_owned(),
        SignatureStatus::Verified => format!(
            "verified with the approved key `{}` ({key}); trusted comment: {}",
            clean(view.key_name.as_deref().unwrap_or("")),
            clean(view.trusted_comment.as_deref().unwrap_or(""))
        ),
        SignatureStatus::NotVerified => {
            format!("present, not verified: key {key} is not approved")
        }
        SignatureStatus::Unsupported => {
            "present, not verified: this signature format is not supported".to_owned()
        }
        SignatureStatus::Failed => {
            "FAILED: the file, its trusted comment or its signature was changed".to_owned()
        }
    }
}
