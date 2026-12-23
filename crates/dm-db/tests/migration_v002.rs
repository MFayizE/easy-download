use std::fmt::Write as _;

use dm_db::schema::MIGRATION_V001_SQL;
use dm_db::{DbConfig, SqliteStore};
use rusqlite::Connection;
use sha2::{Digest as _, Sha256};

#[tokio::test]
async fn upgrades_v001_db_to_v002_preserving_rows_and_fts5() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("easy-download.db");

    // Seed a real v001 schema DB with 1 download row and FTS5 entry.
    {
        let conn = Connection::open(&db_path).expect("open v001");
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                applied_at INTEGER NOT NULL,
                checksum TEXT NOT NULL
            );",
        )
        .expect("create schema_migrations");
        conn.execute_batch(MIGRATION_V001_SQL).expect("apply v001");
        let digest = Sha256::digest(MIGRATION_V001_SQL.as_bytes());
        let mut hex = String::with_capacity(64);
        for b in digest {
            let _ = write!(&mut hex, "{b:02x}");
        }
        conn.execute(
            "INSERT INTO schema_migrations (version, name, applied_at, checksum)
             VALUES (1, 'v001_initial', 1700000000000, ?1)",
            rusqlite::params![hex],
        )
        .expect("record v001");
        conn.execute(
            "INSERT INTO downloads (
                id, state, scheme, original_url, filename, dest_dir,
                created_at, updated_at
             ) VALUES (
                '01JOLDROW', 'Completed', 'https', 'https://example.com/archive.zip',
                'archive.zip', '/tmp', 1700000000000, 1700000000000
             )",
            [],
        )
        .expect("insert v001 row");
    }

    // Open with SqliteStore — triggers v002_phase4_postproc automatically!
    let (store, _report) =
        SqliteStore::open(DbConfig::new(db_path.clone())).expect("open & migrate");
    store
        .update_postproc_result(
            "01JOLDROW",
            Some("ok".to_owned()),
            Some("clean".to_owned()),
            Some("{\"malicious\":0}".to_owned()),
            Some("/tmp/extracted".to_owned()),
        )
        .await
        .expect("update v002 columns");
    store.fts_integrity_check().await.expect("fts intact");
    store.shutdown().await.expect("shutdown");

    let check = Connection::open(&db_path).expect("reopen");
    let ver: i64 = check
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
            r.get(0)
        })
        .expect("max version");
    // Later migrations (v003 to v005) are applied on top of the v001 -> v002 upgrade under test.
    assert_eq!(ver, 5);

    let (fname, pp_status, av, vt, ext_to): (String, String, String, String, String) = check
        .query_row(
            "SELECT filename, postproc_status, av_verdict, vt_summary_json, extracted_to
             FROM downloads WHERE id = '01JOLDROW'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .expect("read upgraded row");
    assert_eq!(fname, "archive.zip");
    assert_eq!(pp_status, "ok");
    assert_eq!(av, "clean");
    assert_eq!(vt, "{\"malicious\":0}");
    assert_eq!(ext_to, "/tmp/extracted");
}
