//! `downdeck receipt export|verify`. A receipt shows that a file or its record changed after the
//! export. It does not show who made the file.

use std::fmt::Write as _;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use clap::Subcommand;
use dm_cli::tui::sanitize::sanitize_terminal_text as clean;
use dm_ipc::IpcClient;
use dm_platform::AppDirs;
use dm_protocol::receipt::{Receipt, file_matches, installation_key, read_verified};
use serde_json::json;

use crate::print_json;

#[derive(Debug, Subcommand)]
pub enum ReceiptAction {
    /// Write a signed receipt of a completed download. An existing file is never replaced.
    Export {
        /// Download ID.
        id: String,
        /// New file, for example `setup.exe.downdeck-receipt.json`.
        out_path: PathBuf,
    },
    /// Check a receipt, and the downloaded file if you give it. Needs no daemon.
    ///
    /// Exit code 0 means: the receipt is unchanged, its signer is this installation or the one
    /// named with `--signer`, and the file, if given, matches.
    Verify {
        /// The `.downdeck-receipt.json` file.
        receipt_path: PathBuf,
        /// The downloaded file to compare with the receipt.
        #[arg(long, value_name = "PATH")]
        file: Option<PathBuf>,
        /// Fingerprint of the installation that made the receipt, if it was not this one.
        #[arg(long, value_name = "HEX")]
        signer: Option<String>,
    },
}

pub async fn export(client: &IpcClient, id: &str, out: &Path, json: bool) -> Result<(), String> {
    let receipt = client
        .download_receipt(id)
        .await
        .map_err(|e| e.to_string())?;
    let mut text = serde_json::to_string_pretty(&receipt).map_err(|e| e.to_string())?;
    text.push('\n');
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out)
        .map_err(|e| match e.kind() {
            ErrorKind::AlreadyExists => {
                "the output file already exists and was not changed; choose another name".to_owned()
            }
            _ => format!("cannot create the output file: {e}"),
        })?;
    if let Err(e) = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
    {
        drop(file);
        // This run created the file, and half a receipt is of no use.
        let _ = std::fs::remove_file(out);
        return Err(format!("cannot write the output file: {e}"));
    }
    if json {
        return print_json(&receipt);
    }
    println!("receipt written; it detects later changes and is not proof of origin");
    println!("signer: {}", fingerprint(&receipt));
    Ok(())
}

/// SHA-256 of the signer's public key, in hexadecimal digits.
fn fingerprint(receipt: &Receipt) -> String {
    let key = receipt.signer_key().unwrap_or_default();
    digest(&SHA256, &key)
        .as_ref()
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

pub fn verify(
    dirs: &AppDirs,
    path: &Path,
    file: Option<&Path>,
    signer: Option<&str>,
    json: bool,
) -> Result<(), String> {
    let receipt = read_verified(path, |key, message, signature| {
        UnparsedPublicKey::new(&ED25519, key)
            .verify(message, signature)
            .is_ok()
    })
    .map_err(|e| e.to_string())?;
    let fingerprint = fingerprint(&receipt);
    let own = installation_key(&dirs.root_dir).is_some_and(|k| Some(k) == receipt.signer_key());
    let named = signer.map(|wanted| {
        wanted
            .replace(':', "")
            .trim()
            .eq_ignore_ascii_case(&fingerprint)
    });
    let known = named.unwrap_or(own);
    let matches = file
        .map(|path| {
            file_matches(&receipt, path, |reader| {
                let mut hasher = blake3::Hasher::new();
                hasher.update_reader(reader)?;
                Ok(hasher.finalize().to_hex().to_string())
            })
        })
        .transpose()
        .map_err(|e| e.to_string())?;

    if json {
        print_json(&json!({
            "receipt": "unchanged",
            "signer": if !known { "unknown" } else if own { "this_installation" } else { "named" },
            "signer_fingerprint": fingerprint,
            "file_matches": matches,
            "contents": receipt,
        }))?;
    } else {
        println!("receipt: unchanged since the export");
        println!("file:    {}", clean(&receipt.filename));
        println!("source:  {}", clean(&receipt.source_url));
        println!("blake3:  {}", clean(&receipt.blake3));
        let who = if !known {
            "unknown"
        } else if own {
            "this installation"
        } else {
            "the installation you named"
        };
        println!("signer:  {who} ({fingerprint})");
        if matches == Some(true) {
            println!("The file has the size and the hash of the receipt.");
        }
        println!("This detects later changes; it does not prove where the file came from.");
    }
    if matches == Some(false) {
        return Err("the file does not match the receipt".to_owned());
    }
    if named == Some(false) {
        return Err(format!(
            "another installation signed this receipt, not the one you named. \
             Key fingerprint: {fingerprint}"
        ));
    }
    if !known {
        return Err(format!(
            "the signer is unknown: anybody could have made this receipt. If you got the \
             fingerprint from a source you trust, compare it with --signer. \
             Key fingerprint: {fingerprint}"
        ));
    }
    Ok(())
}
