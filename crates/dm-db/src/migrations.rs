use std::fmt::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};

use dm_core::error::DbError;
use rusqlite::{Connection, TransactionBehavior, params};
use sha2::{Digest as _, Sha256};

use crate::schema::{
    MIGRATION_V001_SQL, MIGRATION_V002_SQL, MIGRATION_V003_SQL, MIGRATION_V004_SQL,
    MIGRATION_V005_SQL, MIGRATION_V006_SQL,
};

struct Migration {
    version: i64,
    name: &'static str,
    sql: &'static str,
}

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "v001_initial",
        sql: MIGRATION_V001_SQL,
    },
    Migration {
        version: 2,
        name: "v002_phase4_postproc",
        sql: MIGRATION_V002_SQL,
    },
    Migration {
        version: 3,
        name: "v003_phase6_remote_keys",
        sql: MIGRATION_V003_SQL,
    },
    Migration {
        version: 4,
        name: "v004_phase7_stream_segments",
        sql: MIGRATION_V004_SQL,
    },
    Migration {
        version: 5,
        name: "v005_phase7_remotes",
        sql: MIGRATION_V005_SQL,
    },
    Migration {
        version: 6,
        name: "v006_phase7_signing_keys",
        sql: MIGRATION_V006_SQL,
    },
];

/// Runs all pending forward-only transactional migrations, recording each
/// migration's SHA-256 checksum inside `schema_migrations`.
pub fn run_migrations(conn: &mut Connection) -> Result<(), DbError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version     INTEGER PRIMARY KEY,
            name        TEXT NOT NULL,
            applied_at  INTEGER NOT NULL,
            checksum    TEXT NOT NULL
        );",
    )
    .map_err(|e| DbError::Backend(format!("failed to create schema_migrations: {e}")))?;

    for migration in MIGRATIONS {
        let expected_checksum = sha256_hex(migration.sql.as_bytes());
        let existing: Option<String> = conn
            .query_row(
                "SELECT checksum FROM schema_migrations WHERE version = ?1",
                params![migration.version],
                |row| row.get(0),
            )
            .ok();

        if let Some(applied_checksum) = existing {
            if applied_checksum != expected_checksum {
                return Err(DbError::Corrupted(format!(
                    "migration {} ({}) checksum mismatch: expected {expected_checksum}, found {applied_checksum}",
                    migration.version, migration.name
                )));
            }
            continue;
        }

        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| DbError::Backend(format!("failed to begin migration tx: {e}")))?;

        tx.execute_batch(migration.sql).map_err(|e| {
            DbError::Backend(format!(
                "migration {} ({}) failed: {e}",
                migration.version, migration.name
            ))
        })?;

        tx.execute(
            "INSERT INTO schema_migrations (version, name, applied_at, checksum)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                migration.version,
                migration.name,
                now_epoch_ms(),
                expected_checksum
            ],
        )
        .map_err(|e| DbError::Backend(format!("failed to record migration: {e}")))?;

        tx.commit()
            .map_err(|e| DbError::Backend(format!("failed to commit migration tx: {e}")))?;
    }

    Ok(())
}

pub(crate) fn now_epoch_ms() -> i64 {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(dur.as_millis()).unwrap_or(i64::MAX)
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
