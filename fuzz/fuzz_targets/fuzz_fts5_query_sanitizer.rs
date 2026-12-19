#![no_main]

use std::sync::OnceLock;

use dm_db::fts::sanitize_fts5_query;
use libfuzzer_sys::fuzz_target;
use rusqlite::{Connection, params};

fn test_conn() -> &'static std::sync::Mutex<Connection> {
    static CONN: OnceLock<std::sync::Mutex<Connection>> = OnceLock::new();
    CONN.get_or_init(|| {
        let conn = Connection::open_in_memory().expect("in-memory sqlite");
        conn.execute_batch(
            "CREATE VIRTUAL TABLE history_fts USING fts5(filename, original_url, tags, notes);
             INSERT INTO history_fts VALUES ('archive-2026.tar.gz', 'https://example.com/a', 'os', 'note');",
        )
        .expect("fts5 schema");
        std::sync::Mutex::new(conn)
    })
}

fuzz_target!(|data: &[u8]| {
    let Ok(s) = std::str::from_utf8(data) else {
        return;
    };
    if let Some(sanitized) = sanitize_fts5_query(s) {
        let conn = test_conn().lock().expect("sqlite mutex");
        let mut stmt = conn
            .prepare_cached("SELECT rowid FROM history_fts WHERE history_fts MATCH ?1 LIMIT 5")
            .expect("prepare fts5");
        let res = stmt.query_map(params![sanitized], |row| row.get::<_, i64>(0));
        assert!(
            res.is_ok(),
            "sanitized FTS5 query must never trigger SQLITE_ERROR syntax failure: {sanitized:?}"
        );
        if let Ok(rows) = res {
            for _ in rows {}
        }
    }
});
