use std::collections::BTreeSet;
use std::path::Path;

use chrono::Local;
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::domain::id::{id_to_source_name, is_local_source_id, source_to_id};
use crate::domain::models::{
    Progress, RecoverRecord, VoiceActor, WorkInfo, WorkTag, validate_recovery,
};
use crate::storage::error::{Result, StorageError};

/// Schema version stored in `PRAGMA user_version`.
///
/// Version 2 adds `asmr.total_size`, which records how many bytes a work
/// occupies on disk so the client can enforce a storage budget.
/// Version 3 adds `recovery_file.size`, so a resumed download can measure the
/// remaining bytes from local records instead of re-fetching the track listing.
pub const SCHEMA_VERSION: i64 = 3;

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS asmr (
    id             INTEGER PRIMARY KEY,
    remote_id      INTEGER UNIQUE,
    title          TEXT NOT NULL DEFAULT '',
    circle_name    TEXT NOT NULL DEFAULT '',
    nsfw           INTEGER NOT NULL DEFAULT 0,
    release_date   TEXT,
    price          INTEGER NOT NULL DEFAULT 0,
    dl_count       INTEGER NOT NULL DEFAULT 0,
    has_subtitle   INTEGER NOT NULL DEFAULT 0,
    star           INTEGER NOT NULL DEFAULT 0,
    comment        TEXT NOT NULL DEFAULT '',
    progress       TEXT,
    last_review    TEXT,
    notes          TEXT NOT NULL DEFAULT '',
    details        TEXT,
    recovery_ready INTEGER NOT NULL DEFAULT 0,
    held           INTEGER NOT NULL DEFAULT 0,
    stored         INTEGER NOT NULL DEFAULT 0,
    total_size     INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS tag (
    id      INTEGER PRIMARY KEY,
    name    TEXT NOT NULL DEFAULT '',
    jp_name TEXT,
    cn_name TEXT,
    en_name TEXT
);
CREATE TABLE IF NOT EXISTS asmrs2tags (
    asmr_id INTEGER NOT NULL REFERENCES asmr(id) ON DELETE CASCADE,
    tag_id  INTEGER NOT NULL REFERENCES tag(id) ON DELETE CASCADE,
    PRIMARY KEY (asmr_id, tag_id)
);
CREATE TABLE IF NOT EXISTS voice_actor (
    id   TEXT PRIMARY KEY,
    name TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS asmrs2vas (
    asmr_id  INTEGER NOT NULL REFERENCES asmr(id) ON DELETE CASCADE,
    actor_id TEXT NOT NULL REFERENCES voice_actor(id) ON DELETE CASCADE,
    PRIMARY KEY (asmr_id, actor_id)
);
CREATE TABLE IF NOT EXISTS playlist (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    remote_id      TEXT UNIQUE,
    remote_service TEXT,
    remote_user    TEXT,
    name           TEXT NOT NULL,
    description    TEXT NOT NULL DEFAULT '',
    privacy        INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS playlist_work (
    playlist_id INTEGER NOT NULL REFERENCES playlist(id) ON DELETE CASCADE,
    work_id     INTEGER NOT NULL REFERENCES asmr(id) ON DELETE CASCADE,
    PRIMARY KEY (playlist_id, work_id)
);
CREATE TABLE IF NOT EXISTS recovery_file (
    work_id         INTEGER NOT NULL REFERENCES asmr(id) ON DELETE CASCADE,
    path            TEXT NOT NULL,
    url             TEXT NOT NULL,
    should_download INTEGER NOT NULL,
    file_id         INTEGER,
    size            INTEGER,
    PRIMARY KEY (work_id, path)
);
CREATE TABLE IF NOT EXISTS history (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    asmr_id INTEGER REFERENCES asmr(id),
    date    TEXT,
    finish  INTEGER NOT NULL DEFAULT 0
);
"#;

/// How aggressively tags should be accepted when a work is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagStrategy {
    /// Only ordinary tags (`voteStatus == 1`).
    CommonOnly,
    /// Every tag, including low-consensus ones.
    AcceptAll,
    /// Everything except rejected tags (`voteStatus` 0 or 1).
    ExceptRejected,
}

impl TagStrategy {
    /// Every strategy name, in the order shell completion should list them.
    pub const ALL: [TagStrategy; 3] = [
        TagStrategy::CommonOnly,
        TagStrategy::AcceptAll,
        TagStrategy::ExceptRejected,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            TagStrategy::CommonOnly => "common_only",
            TagStrategy::AcceptAll => "accept_all",
            TagStrategy::ExceptRejected => "except_rejected",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "common_only" | "common" => Some(TagStrategy::CommonOnly),
            "accept_all" | "all" => Some(TagStrategy::AcceptAll),
            "except_rejected" | "rejected" => Some(TagStrategy::ExceptRejected),
            _ => None,
        }
    }

    pub fn accepts(self, tag: &WorkTag) -> bool {
        match self {
            TagStrategy::CommonOnly => tag.vote_status == 1,
            TagStrategy::AcceptAll => true,
            TagStrategy::ExceptRejected => matches!(tag.vote_status, 0 | 1),
        }
    }
}

/// Decide whether a work passes the tag filter without touching the database.
///
/// Mirrors the acceptance rule inside [`Database::upsert_work`]: tags are
/// filtered by `strategy` first, and a work is skipped when any accepted tag
/// name appears in `tag_filter`.
pub fn tag_filter_allows(
    info: &WorkInfo,
    strategy: TagStrategy,
    tag_filter: &BTreeSet<String>,
) -> bool {
    !info
        .tags
        .iter()
        .filter(|tag| tag.id != 0 && strategy.accepts(tag))
        .any(|tag| tag_filter.contains(&tag.name))
}

/// A tag as stored locally, including localized names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredTag {
    pub id: i64,
    pub name: String,
    pub jp_name: Option<String>,
    pub cn_name: Option<String>,
    pub en_name: Option<String>,
}

/// A locally stored work with its review and library state.
#[derive(Debug, Clone)]
pub struct StoredWork {
    pub id: i64,
    pub remote_id: Option<i64>,
    pub title: String,
    pub circle_name: String,
    pub nsfw: bool,
    pub release_date: Option<String>,
    pub price: i64,
    pub dl_count: i64,
    pub has_subtitle: bool,
    pub star: i64,
    pub comment: String,
    pub progress: Option<Progress>,
    pub last_review: Option<String>,
    pub notes: String,
    pub held: bool,
    pub stored: bool,
    pub recovery_ready: bool,
    /// Bytes this work occupies on disk, updated after every download.
    pub total_size: i64,
    pub tags: Vec<StoredTag>,
    pub vas: Vec<VoiceActor>,
    pub details: Option<serde_json::Value>,
}

/// The outcome of storing a work's metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpsertOutcome {
    pub local_id: i64,
    /// False when the accepted tags intersect the user's tag filter.
    pub should_download: bool,
    /// Tag names rejected by the strategy and therefore not stored.
    pub dropped_tags: Vec<String>,
    /// Accepted tag names that triggered the user's tag filter.
    pub blocked_by: Vec<String>,
}

/// A local playlist row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPlaylist {
    pub id: i64,
    pub remote_id: Option<String>,
    pub name: String,
    pub description: String,
    pub privacy: i64,
    pub works_count: i64,
}

/// A SQLite-backed repository for works, playlists, and recovery records.
pub struct Database {
    conn: Connection,
}

impl Database {
    /// Open (and migrate) the database at `path`, creating its directory.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| StorageError::Io {
                path: parent.display().to_string(),
                source,
            })?;
        }
        let conn = Connection::open(path)?;
        Self::from_connection(conn)
    }

    /// An in-memory database, used by tests.
    pub fn open_in_memory() -> Result<Self> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", true)?;
        let mut db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&mut self) -> Result<()> {
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(StorageError::Config(format!(
                "database schema version {version} is newer than supported ({SCHEMA_VERSION})"
            )));
        }
        // Every statement in `SCHEMA_SQL` is `CREATE TABLE IF NOT EXISTS`, so
        // running it unconditionally creates tables a legacy database may lack
        // while leaving existing ones untouched. The column additions below
        // then upgrade older tables in place.
        self.conn.execute_batch(SCHEMA_SQL)?;
        if version < 2 {
            // Existing version-1 databases predate `total_size`; add the
            // column in place so user data survives the upgrade.
            self.add_column_if_missing("asmr", "total_size", "INTEGER NOT NULL DEFAULT 0")?;
        }
        if version < 3 {
            // Older recovery rows carry no size; the column starts out NULL and
            // is filled the next time the work's track listing is fetched.
            self.add_column_if_missing("recovery_file", "size", "INTEGER")?;
        }
        self.conn
            .pragma_update(None, "user_version", SCHEMA_VERSION)?;
        Ok(())
    }

    /// Add a column only when the table does not already have it.
    fn add_column_if_missing(&self, table: &str, column: &str, spec: &str) -> Result<()> {
        let mut stmt = self.conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let existing: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        if existing.iter().any(|name| name == column) {
            return Ok(());
        }
        self.conn
            .execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {spec}"))?;
        Ok(())
    }

    /// Insert or merge a work's metadata, preserving user review fields.
    ///
    /// Mirrors the Python `add_info` flow: tags are filtered by `strategy`
    /// first, then the accepted names are checked against `tag_filter`.
    pub fn upsert_work(
        &mut self,
        info: &WorkInfo,
        strategy: TagStrategy,
        tag_filter: &BTreeSet<String>,
    ) -> Result<UpsertOutcome> {
        let local_id = source_to_id(&info.source_id)
            .filter(|id| is_local_source_id(*id))
            .ok_or_else(|| {
                StorageError::Config(format!("invalid source id `{}`", info.source_id))
            })?;

        let mut accepted: Vec<&WorkTag> = Vec::new();
        let mut dropped = Vec::new();
        for tag in &info.tags {
            if tag.id == 0 {
                continue;
            }
            if strategy.accepts(tag) {
                accepted.push(tag);
            } else {
                dropped.push(tag.name.clone());
            }
        }

        let details = serde_json::to_string(info)
            .map_err(|err| StorageError::Config(format!("cannot serialize work details: {err}")))?;

        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO asmr (id, remote_id, title, circle_name, nsfw, release_date, price,
                               dl_count, has_subtitle, details)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(id) DO UPDATE SET
                 remote_id = excluded.remote_id,
                 title = excluded.title,
                 circle_name = excluded.circle_name,
                 nsfw = excluded.nsfw,
                 release_date = excluded.release_date,
                 price = excluded.price,
                 dl_count = excluded.dl_count,
                 has_subtitle = excluded.has_subtitle,
                 details = excluded.details",
            params![
                local_id,
                info.id,
                info.title,
                info.name,
                info.nsfw,
                info.release,
                info.price,
                info.dl_count,
                info.has_subtitle,
                details
            ],
        )?;

        tx.execute(
            "DELETE FROM asmrs2tags WHERE asmr_id = ?1",
            params![local_id],
        )?;
        for tag in &accepted {
            tx.execute(
                "INSERT INTO tag (id, name, jp_name, cn_name, en_name)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(id) DO UPDATE SET
                     name = excluded.name,
                     jp_name = COALESCE(excluded.jp_name, tag.jp_name),
                     cn_name = COALESCE(excluded.cn_name, tag.cn_name),
                     en_name = COALESCE(excluded.en_name, tag.en_name)",
                params![
                    tag.id,
                    tag.name,
                    tag.localized_name("ja-jp"),
                    tag.localized_name("zh-cn"),
                    tag.localized_name("en-us")
                ],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO asmrs2tags (asmr_id, tag_id) VALUES (?1, ?2)",
                params![local_id, tag.id],
            )?;
        }

        tx.execute(
            "DELETE FROM asmrs2vas WHERE asmr_id = ?1",
            params![local_id],
        )?;
        for actor in &info.vas {
            if actor.id.is_empty() {
                continue;
            }
            tx.execute(
                "INSERT INTO voice_actor (id, name) VALUES (?1, ?2)
                 ON CONFLICT(id) DO UPDATE SET name = excluded.name",
                params![actor.id, actor.name],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO asmrs2vas (asmr_id, actor_id) VALUES (?1, ?2)",
                params![local_id, actor.id],
            )?;
        }
        tx.commit()?;

        let mut blocked_by = Vec::new();
        for tag in &accepted {
            if tag_filter.contains(&tag.name) {
                blocked_by.push(tag.name.clone());
            }
        }
        Ok(UpsertOutcome {
            local_id,
            should_download: blocked_by.is_empty(),
            dropped_tags: dropped,
            blocked_by,
        })
    }

    pub fn get_work(&self, local_id: i64) -> Result<Option<StoredWork>> {
        let row = self
            .conn
            .query_row(
                "SELECT id, remote_id, title, circle_name, nsfw, release_date, price, dl_count,
                        has_subtitle, star, comment, progress, last_review, notes, details,
                        recovery_ready, held, stored, total_size
                 FROM asmr WHERE id = ?1",
                params![local_id],
                map_work_row,
            )
            .optional()?;
        let Some(mut work) = row else {
            return Ok(None);
        };
        work.tags = self.load_tags(local_id)?;
        work.vas = self.load_vas(local_id)?;
        Ok(Some(work))
    }

    pub fn get_work_by_remote(&self, remote_id: i64) -> Result<Option<StoredWork>> {
        let local_id: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM asmr WHERE remote_id = ?1",
                params![remote_id],
                |row| row.get(0),
            )
            .optional()?;
        match local_id {
            Some(id) => self.get_work(id),
            None => Ok(None),
        }
    }

    /// Look up a work by either its local or remote id.
    pub fn find_work(&self, id: i64) -> Result<Option<StoredWork>> {
        if let Some(work) = self.get_work(id)? {
            return Ok(Some(work));
        }
        self.get_work_by_remote(id)
    }

    pub fn local_id_for_remote(&self, remote_id: i64) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM asmr WHERE remote_id = ?1",
                params![remote_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn remote_id_for_local(&self, local_id: i64) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT remote_id FROM asmr WHERE id = ?1",
                params![local_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    /// List works for the `query` command, newest first.
    ///
    /// `stored` and `held` are optional filters; passing neither returns all
    /// works up to `limit`.
    pub fn list_works(&self, limit: u32, stored: bool, held: bool) -> Result<Vec<StoredWork>> {
        if limit == 0 {
            return Err(StorageError::Config("query limit must be positive".into()));
        }
        let mut sql = String::from("SELECT id FROM asmr WHERE 1 = 1");
        if stored {
            sql.push_str(" AND stored = 1");
        }
        if held {
            sql.push_str(" AND held = 1");
        }
        sql.push_str(" ORDER BY id DESC LIMIT ?1");
        let mut stmt = self.conn.prepare(&sql)?;
        let ids: Vec<i64> = stmt
            .query_map(params![limit], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        let mut works = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(work) = self.get_work(id)? {
                works.push(work);
            }
        }
        Ok(works)
    }

    /// Write review fields; `progress = Some(None)` clears the listening status.
    pub fn set_review(
        &mut self,
        local_id: i64,
        star: Option<i64>,
        comment: Option<&str>,
        progress: Option<Option<Progress>>,
        update_stored: bool,
    ) -> Result<()> {
        if let Some(star) = star
            && !(0..=5).contains(&star)
        {
            return Err(StorageError::Config(format!(
                "star rating must be between 0 and 5, got {star}"
            )));
        }
        let exists: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM asmr WHERE id = ?1",
                params![local_id],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(StorageError::Config(format!(
                "work {} is not in the local database",
                display_id(local_id)
            )));
        }

        let touch_review = star.is_some() || comment.is_some();
        let tx = self.conn.transaction()?;
        if let Some(star) = star {
            tx.execute(
                "UPDATE asmr SET star = ?1 WHERE id = ?2",
                params![star, local_id],
            )?;
        }
        if let Some(comment) = comment {
            tx.execute(
                "UPDATE asmr SET comment = ?1 WHERE id = ?2",
                params![comment, local_id],
            )?;
        }
        if let Some(progress) = progress {
            tx.execute(
                "UPDATE asmr SET progress = ?1 WHERE id = ?2",
                params![progress.map(Progress::as_str), local_id],
            )?;
        }
        if touch_review {
            tx.execute(
                "UPDATE asmr SET last_review = ?1 WHERE id = ?2",
                params![today(), local_id],
            )?;
            if update_stored {
                tx.execute(
                    "UPDATE asmr SET stored = 1 WHERE id = ?1",
                    params![local_id],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_stored(&mut self, local_id: i64, stored: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE asmr SET stored = ?1 WHERE id = ?2",
            params![stored, local_id],
        )?;
        Ok(())
    }

    /// Record how many bytes a work occupies on disk.
    pub fn set_total_size(&mut self, local_id: i64, total_size: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE asmr SET total_size = ?1 WHERE id = ?2",
            params![total_size.max(0), local_id],
        )?;
        Ok(())
    }

    /// Sum of every recorded work size, used to enforce the storage budget.
    pub fn total_known_size(&self) -> Result<i64> {
        let total: i64 =
            self.conn
                .query_row("SELECT COALESCE(SUM(total_size), 0) FROM asmr", [], |row| {
                    row.get(0)
                })?;
        Ok(total)
    }

    /// Ids of works whose recorded size is still unknown.
    ///
    /// Works downloaded before schema v2 never had their size measured, so
    /// their `total_size` stays at `0` and understates the library total.
    pub fn works_with_unknown_size(&self) -> Result<Vec<i64>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM asmr WHERE total_size = 0")?;
        let ids = stmt
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        Ok(ids)
    }

    /// Mark a work as held and optionally append a dated note.
    pub fn set_held(&mut self, local_id: i64, comment: Option<&str>) -> Result<bool> {
        let current: Option<bool> = self
            .conn
            .query_row(
                "SELECT held FROM asmr WHERE id = ?1",
                params![local_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(already_held) = current else {
            return Err(StorageError::Config(format!(
                "work {} is not in the local database",
                display_id(local_id)
            )));
        };
        let tx = self.conn.transaction()?;
        tx.execute("UPDATE asmr SET held = 1 WHERE id = ?1", params![local_id])?;
        if let Some(comment) = comment {
            tx.execute(
                "UPDATE asmr SET notes = COALESCE(notes, '') || ?1 WHERE id = ?2",
                params![format!("{}: {comment}\n", today()), local_id],
            )?;
        }
        tx.commit()?;
        Ok(already_held)
    }

    pub fn append_note(&mut self, local_id: i64, note: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE asmr SET notes = COALESCE(notes, '') || ?1 WHERE id = ?2",
            params![note, local_id],
        )?;
        Ok(())
    }

    /// Clear a work's held flag and optionally append a dated note.
    ///
    /// Mirrors [`Database::set_held`], returning whether the work was held
    /// beforehand so the caller can report a no-op.
    pub fn clear_held(&mut self, local_id: i64, comment: Option<&str>) -> Result<bool> {
        let current: Option<bool> = self
            .conn
            .query_row(
                "SELECT held FROM asmr WHERE id = ?1",
                params![local_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(was_held) = current else {
            return Err(StorageError::Config(format!(
                "work {} is not in the local database",
                display_id(local_id)
            )));
        };
        let tx = self.conn.transaction()?;
        tx.execute("UPDATE asmr SET held = 0 WHERE id = ?1", params![local_id])?;
        if let Some(comment) = comment {
            tx.execute(
                "UPDATE asmr SET notes = COALESCE(notes, '') || ?1 WHERE id = ?2",
                params![format!("{}: {comment}\n", today()), local_id],
            )?;
        }
        tx.commit()?;
        Ok(was_held)
    }

    /// Forget a work entirely: metadata, tags, voice actors, recovery records,
    /// and playlist membership.
    ///
    /// Only database rows are removed; the caller decides whether to delete
    /// files from disk.
    pub fn forget_work(&mut self, local_id: i64) -> Result<bool> {
        let exists: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM asmr WHERE id = ?1",
                params![local_id],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Ok(false);
        }
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM asmrs2tags WHERE asmr_id = ?1",
            params![local_id],
        )?;
        tx.execute(
            "DELETE FROM asmrs2vas WHERE asmr_id = ?1",
            params![local_id],
        )?;
        tx.execute(
            "DELETE FROM recovery_file WHERE work_id = ?1",
            params![local_id],
        )?;
        tx.execute(
            "DELETE FROM playlist_work WHERE work_id = ?1",
            params![local_id],
        )?;
        tx.execute("DELETE FROM asmr WHERE id = ?1", params![local_id])?;
        tx.commit()?;
        Ok(true)
    }

    /// Replace a work's recovery records with a validated batch.
    pub fn save_recovery(&mut self, local_id: i64, records: Vec<RecoverRecord>) -> Result<()> {
        let records = validate_recovery(records)?;
        let exists: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM asmr WHERE id = ?1",
                params![local_id],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(StorageError::Config(format!(
                "work {} is not in the local database",
                display_id(local_id)
            )));
        }
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM recovery_file WHERE work_id = ?1",
            params![local_id],
        )?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO recovery_file (work_id, path, url, should_download, file_id, size)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for record in &records {
                stmt.execute(params![
                    local_id,
                    record.path,
                    record.url,
                    record.should_download,
                    record.file_id,
                    record.size
                ])?;
            }
        }
        tx.execute(
            "UPDATE asmr SET recovery_ready = 1 WHERE id = ?1",
            params![local_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn load_recovery(&self, local_id: i64) -> Result<Option<Vec<RecoverRecord>>> {
        let ready: Option<bool> = self
            .conn
            .query_row(
                "SELECT recovery_ready FROM asmr WHERE id = ?1",
                params![local_id],
                |row| row.get(0),
            )
            .optional()?;
        match ready {
            Some(true) => {}
            _ => return Ok(None),
        }
        let mut stmt = self.conn.prepare(
            "SELECT path, url, should_download, file_id, size FROM recovery_file
             WHERE work_id = ?1 ORDER BY path",
        )?;
        let rows = stmt.query_map(params![local_id], |row| {
            Ok(RecoverRecord {
                path: row.get(0)?,
                url: row.get(1)?,
                should_download: row.get(2)?,
                file_id: row.get(3)?,
                size: row.get(4)?,
            })
        })?;
        let mut records = Vec::new();
        for row in rows {
            records.push(row?);
        }
        Ok(Some(records))
    }

    pub fn list_playlists(&self, limit: Option<u32>) -> Result<Vec<LocalPlaylist>> {
        let sql = if limit.is_some() {
            "SELECT p.id, p.remote_id, p.name, p.description, p.privacy,
                    (SELECT COUNT(*) FROM playlist_work w WHERE w.playlist_id = p.id)
             FROM playlist p ORDER BY p.name, p.id LIMIT ?1"
        } else {
            "SELECT p.id, p.remote_id, p.name, p.description, p.privacy,
                    (SELECT COUNT(*) FROM playlist_work w WHERE w.playlist_id = p.id)
             FROM playlist p ORDER BY p.name, p.id"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let mut playlists = Vec::new();
        if let Some(limit) = limit {
            if limit == 0 {
                return Err(StorageError::Config(
                    "playlist limit must be positive".into(),
                ));
            }
            let rows = stmt.query_map(params![limit], map_playlist_row)?;
            for row in rows {
                playlists.push(row?);
            }
        } else {
            let rows = stmt.query_map([], map_playlist_row)?;
            for row in rows {
                playlists.push(row?);
            }
        }
        Ok(playlists)
    }

    pub fn create_playlist(
        &mut self,
        name: &str,
        description: &str,
        privacy: i64,
    ) -> Result<LocalPlaylist> {
        if name.trim().is_empty() {
            return Err(StorageError::Config(
                "playlist name must not be empty".into(),
            ));
        }
        if !(0..=2).contains(&privacy) {
            return Err(StorageError::Config(format!(
                "playlist privacy must be 0, 1 or 2, got {privacy}"
            )));
        }
        self.conn.execute(
            "INSERT INTO playlist (name, description, privacy) VALUES (?1, ?2, ?3)",
            params![name, description, privacy],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok(LocalPlaylist {
            id,
            remote_id: None,
            name: name.to_string(),
            description: description.to_string(),
            privacy,
            works_count: 0,
        })
    }

    /// Resolve a playlist by numeric id or by unique name.
    pub fn get_playlist(&self, identifier: &str) -> Result<LocalPlaylist> {
        let mut playlists = if let Ok(id) = identifier.parse::<i64>() {
            let mut stmt = self.conn.prepare(
                "SELECT p.id, p.remote_id, p.name, p.description, p.privacy,
                        (SELECT COUNT(*) FROM playlist_work w WHERE w.playlist_id = p.id)
                 FROM playlist p WHERE p.id = ?1",
            )?;
            let rows = stmt.query_map(params![id], map_playlist_row)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            out
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT p.id, p.remote_id, p.name, p.description, p.privacy,
                        (SELECT COUNT(*) FROM playlist_work w WHERE w.playlist_id = p.id)
                 FROM playlist p WHERE p.name = ?1",
            )?;
            let rows = stmt.query_map(params![identifier], map_playlist_row)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            out
        };
        match playlists.len() {
            1 => Ok(playlists.remove(0)),
            0 => Err(StorageError::Config(format!(
                "local playlist `{identifier}` not found"
            ))),
            _ => Err(StorageError::Config(format!(
                "multiple local playlists named `{identifier}`; use a numeric id"
            ))),
        }
    }

    pub fn add_playlist_works(&mut self, playlist_id: i64, work_ids: &[i64]) -> Result<usize> {
        self.get_playlist(&playlist_id.to_string())?;
        let tx = self.conn.transaction()?;
        let mut added = 0usize;
        for &work_id in work_ids {
            let exists: Option<i64> = tx
                .query_row(
                    "SELECT id FROM asmr WHERE id = ?1",
                    params![work_id],
                    |row| row.get(0),
                )
                .optional()?;
            if exists.is_none() {
                return Err(StorageError::Config(format!(
                    "work {} is not in the local database",
                    display_id(work_id)
                )));
            }
            added += tx.execute(
                "INSERT OR IGNORE INTO playlist_work (playlist_id, work_id) VALUES (?1, ?2)",
                params![playlist_id, work_id],
            )?;
        }
        tx.commit()?;
        Ok(added)
    }

    /// Remove works from a local playlist, returning how many rows were deleted.
    pub fn remove_playlist_works(&mut self, playlist_id: i64, work_ids: &[i64]) -> Result<usize> {
        self.get_playlist(&playlist_id.to_string())?;
        let tx = self.conn.transaction()?;
        let mut removed = 0usize;
        for &work_id in work_ids {
            removed += tx.execute(
                "DELETE FROM playlist_work WHERE playlist_id = ?1 AND work_id = ?2",
                params![playlist_id, work_id],
            )?;
        }
        tx.commit()?;
        Ok(removed)
    }

    /// List the works stored in a local playlist, newest addition first.
    pub fn playlist_works(&self, playlist_id: i64) -> Result<Vec<StoredWork>> {
        self.get_playlist(&playlist_id.to_string())?;
        let mut stmt = self.conn.prepare(
            "SELECT work_id FROM playlist_work WHERE playlist_id = ?1 ORDER BY rowid DESC",
        )?;
        let ids: Vec<i64> = stmt
            .query_map(params![playlist_id], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        let mut works = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(work) = self.get_work(id)? {
                works.push(work);
            }
        }
        Ok(works)
    }

    pub fn remove_playlists(&mut self, playlist_ids: &[i64]) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let mut removed = 0usize;
        for &id in playlist_ids {
            removed += tx.execute("DELETE FROM playlist WHERE id = ?1", params![id])?;
        }
        tx.commit()?;
        Ok(removed)
    }

    fn load_tags(&self, local_id: i64) -> Result<Vec<StoredTag>> {
        let mut stmt = self.conn.prepare(
            "SELECT t.id, t.name, t.jp_name, t.cn_name, t.en_name
             FROM tag t JOIN asmrs2tags l ON l.tag_id = t.id
             WHERE l.asmr_id = ?1 ORDER BY t.name",
        )?;
        let rows = stmt.query_map(params![local_id], |row| {
            Ok(StoredTag {
                id: row.get(0)?,
                name: row.get(1)?,
                jp_name: row.get(2)?,
                cn_name: row.get(3)?,
                en_name: row.get(4)?,
            })
        })?;
        let mut tags = Vec::new();
        for row in rows {
            tags.push(row?);
        }
        Ok(tags)
    }

    fn load_vas(&self, local_id: i64) -> Result<Vec<VoiceActor>> {
        let mut stmt = self.conn.prepare(
            "SELECT v.id, v.name FROM voice_actor v
             JOIN asmrs2vas l ON l.actor_id = v.id
             WHERE l.asmr_id = ?1 ORDER BY v.name",
        )?;
        let rows = stmt.query_map(params![local_id], |row| {
            Ok(VoiceActor {
                id: row.get(0)?,
                name: row.get(1)?,
            })
        })?;
        let mut vas = Vec::new();
        for row in rows {
            vas.push(row?);
        }
        Ok(vas)
    }
}

fn map_work_row(row: &Row<'_>) -> rusqlite::Result<StoredWork> {
    let progress: Option<String> = row.get(11)?;
    let details: Option<String> = row.get(14)?;
    Ok(StoredWork {
        id: row.get(0)?,
        remote_id: row.get(1)?,
        title: row.get(2)?,
        circle_name: row.get(3)?,
        nsfw: row.get(4)?,
        release_date: row.get(5)?,
        price: row.get(6)?,
        dl_count: row.get(7)?,
        has_subtitle: row.get(8)?,
        star: row.get(9)?,
        comment: row.get(10)?,
        progress: progress.as_deref().and_then(Progress::parse),
        last_review: row.get(12)?,
        notes: row.get(13)?,
        details: details.and_then(|text| serde_json::from_str(&text).ok()),
        recovery_ready: row.get(15)?,
        held: row.get(16)?,
        stored: row.get(17)?,
        total_size: row.get(18)?,
        tags: Vec::new(),
        vas: Vec::new(),
    })
}

fn map_playlist_row(row: &Row<'_>) -> rusqlite::Result<LocalPlaylist> {
    Ok(LocalPlaylist {
        id: row.get(0)?,
        remote_id: row.get(1)?,
        name: row.get(2)?,
        description: row.get(3)?,
        privacy: row.get(4)?,
        works_count: row.get(5)?,
    })
}

fn today() -> String {
    Local::now().date_naive().to_string()
}

/// Human-readable id for diagnostics (`RJ123456`, `VJ123456`, `BJ123456`).
///
/// Falls back to the raw number so messages never fail on an unknown range.
fn display_id(id: i64) -> String {
    id_to_source_name(id).unwrap_or_else(|_| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::WorkTag;

    fn work(source_id: &str, id: i64) -> WorkInfo {
        WorkInfo {
            id,
            source_id: source_id.to_string(),
            title: "title".into(),
            name: "circle".into(),
            nsfw: true,
            release: "2024-01-01".into(),
            price: 100,
            dl_count: 5,
            has_subtitle: true,
            vas: vec![VoiceActor {
                id: "va-1".into(),
                name: "cv".into(),
            }],
            tags: vec![
                WorkTag {
                    id: 1,
                    name: "common".into(),
                    upvote: 10,
                    downvote: 1,
                    my_vote: 0,
                    vote_rank: Some(9),
                    vote_status: 1,
                    i18n: None,
                },
                WorkTag {
                    id: 2,
                    name: "low".into(),
                    upvote: 1,
                    downvote: 5,
                    my_vote: 0,
                    vote_rank: Some(-4),
                    vote_status: 0,
                    i18n: None,
                },
            ],
            rate_average: Some(4.5),
            review_count: Some(3),
            raw: serde_json::json!({}),
        }
    }

    #[test]
    fn migrates_schema_once() {
        let db = Database::open_in_memory().expect("open");
        let version: i64 = db
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("version");
        assert_eq!(version, SCHEMA_VERSION);
    }

    #[test]
    fn upsert_filters_tags_by_strategy() {
        let mut db = Database::open_in_memory().expect("open");
        let outcome = db
            .upsert_work(
                &work("RJ100001", 1),
                TagStrategy::CommonOnly,
                &BTreeSet::new(),
            )
            .expect("upsert");
        assert!(outcome.should_download);
        assert_eq!(outcome.dropped_tags, vec!["low".to_string()]);
        let stored = db.get_work(outcome.local_id).expect("get").expect("some");
        assert_eq!(stored.tags.len(), 1);
        assert_eq!(stored.tags[0].name, "common");
        assert_eq!(stored.vas.len(), 1);
    }

    #[test]
    fn tag_filter_blocks_download() {
        let mut db = Database::open_in_memory().expect("open");
        let mut filter = BTreeSet::new();
        filter.insert("common".to_string());
        let outcome = db
            .upsert_work(&work("RJ100002", 2), TagStrategy::AcceptAll, &filter)
            .expect("upsert");
        assert!(!outcome.should_download);
        assert_eq!(outcome.blocked_by, vec!["common".to_string()]);
    }

    #[test]
    fn upsert_preserves_review_fields() {
        let mut db = Database::open_in_memory().expect("open");
        let outcome = db
            .upsert_work(
                &work("RJ100003", 3),
                TagStrategy::CommonOnly,
                &BTreeSet::new(),
            )
            .expect("upsert");
        db.set_review(
            outcome.local_id,
            Some(5),
            Some("great"),
            Some(Some(Progress::Listening)),
            true,
        )
        .expect("review");
        db.upsert_work(
            &work("RJ100003", 3),
            TagStrategy::CommonOnly,
            &BTreeSet::new(),
        )
        .expect("re-upsert");
        let stored = db.get_work(outcome.local_id).expect("get").expect("some");
        assert_eq!(stored.star, 5);
        assert_eq!(stored.comment, "great");
        assert_eq!(stored.progress, Some(Progress::Listening));
        assert!(stored.stored);
        assert!(stored.last_review.is_some());
    }

    #[test]
    fn rejects_invalid_star() {
        let mut db = Database::open_in_memory().expect("open");
        let outcome = db
            .upsert_work(
                &work("RJ100004", 4),
                TagStrategy::CommonOnly,
                &BTreeSet::new(),
            )
            .expect("upsert");
        assert!(
            db.set_review(outcome.local_id, Some(6), None, None, false)
                .is_err()
        );
    }

    #[test]
    fn recovery_round_trip() {
        let mut db = Database::open_in_memory().expect("open");
        let outcome = db
            .upsert_work(
                &work("RJ100005", 5),
                TagStrategy::CommonOnly,
                &BTreeSet::new(),
            )
            .expect("upsert");
        let records = vec![RecoverRecord {
            path: "a.mp3".into(),
            url: "https://example.com/a".into(),
            should_download: true,
            file_id: Some(9),
            size: Some(2048),
        }];
        db.save_recovery(outcome.local_id, records.clone())
            .expect("save");
        let loaded = db
            .load_recovery(outcome.local_id)
            .expect("load")
            .expect("some");
        assert_eq!(loaded, records);
    }

    #[test]
    fn id_mapping_both_ways() {
        let mut db = Database::open_in_memory().expect("open");
        let outcome = db
            .upsert_work(
                &work("RJ100006", 6),
                TagStrategy::CommonOnly,
                &BTreeSet::new(),
            )
            .expect("upsert");
        assert_eq!(
            db.local_id_for_remote(6).expect("local"),
            Some(outcome.local_id)
        );
        assert_eq!(
            db.remote_id_for_local(outcome.local_id).expect("remote"),
            Some(6)
        );
        let found = db.find_work(6).expect("find").expect("some");
        assert_eq!(found.id, outcome.local_id);
    }

    #[test]
    fn tracks_total_size_and_sums_it() {
        let mut db = Database::open_in_memory().expect("open");
        let first = db
            .upsert_work(
                &work("RJ100010", 10),
                TagStrategy::CommonOnly,
                &BTreeSet::new(),
            )
            .expect("upsert");
        let second = db
            .upsert_work(
                &work("RJ100011", 11),
                TagStrategy::CommonOnly,
                &BTreeSet::new(),
            )
            .expect("upsert");
        assert_eq!(db.total_known_size().expect("sum"), 0);
        db.set_total_size(first.local_id, 1024).expect("size");
        db.set_total_size(second.local_id, 2048).expect("size");
        let stored = db.get_work(first.local_id).expect("get").expect("some");
        assert_eq!(stored.total_size, 1024);
        assert_eq!(db.total_known_size().expect("sum"), 3072);
    }

    #[test]
    fn lists_works_with_unknown_size() {
        let mut db = Database::open_in_memory().expect("open");
        let measured = db
            .upsert_work(
                &work("RJ100012", 12),
                TagStrategy::CommonOnly,
                &BTreeSet::new(),
            )
            .expect("upsert");
        let legacy = db
            .upsert_work(
                &work("RJ100013", 13),
                TagStrategy::CommonOnly,
                &BTreeSet::new(),
            )
            .expect("upsert");
        assert_eq!(
            db.works_with_unknown_size().expect("list").len(),
            2,
            "freshly inserted works start without a size"
        );
        db.set_total_size(measured.local_id, 4096).expect("size");
        assert_eq!(
            db.works_with_unknown_size().expect("list"),
            vec![legacy.local_id],
            "only the work still at zero should be reported"
        );
    }

    #[test]
    fn upgrade_adds_total_size_column() {
        let conn = Connection::open_in_memory().expect("open");
        conn.execute_batch(
            "CREATE TABLE asmr (
                id INTEGER PRIMARY KEY,
                remote_id INTEGER UNIQUE,
                title TEXT NOT NULL DEFAULT '',
                circle_name TEXT NOT NULL DEFAULT '',
                nsfw INTEGER NOT NULL DEFAULT 0,
                release_date TEXT,
                price INTEGER NOT NULL DEFAULT 0,
                dl_count INTEGER NOT NULL DEFAULT 0,
                has_subtitle INTEGER NOT NULL DEFAULT 0,
                star INTEGER NOT NULL DEFAULT 0,
                comment TEXT NOT NULL DEFAULT '',
                progress TEXT,
                last_review TEXT,
                notes TEXT NOT NULL DEFAULT '',
                details TEXT,
                recovery_ready INTEGER NOT NULL DEFAULT 0,
                held INTEGER NOT NULL DEFAULT 0,
                stored INTEGER NOT NULL DEFAULT 0
            );
            PRAGMA user_version = 1;",
        )
        .expect("legacy schema");
        let mut db = Database::from_connection(conn).expect("migrate");
        let version: i64 = db
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("version");
        assert_eq!(version, SCHEMA_VERSION);
        db.set_total_size(123_456, 42).expect("column exists");
    }

    #[test]
    fn upgrade_adds_recovery_size_column() {
        let conn = Connection::open_in_memory().expect("open");
        conn.execute_batch(
            "CREATE TABLE asmr (
                id INTEGER PRIMARY KEY,
                remote_id INTEGER UNIQUE,
                title TEXT NOT NULL DEFAULT '',
                circle_name TEXT NOT NULL DEFAULT '',
                nsfw INTEGER NOT NULL DEFAULT 0,
                release_date TEXT,
                price INTEGER NOT NULL DEFAULT 0,
                dl_count INTEGER NOT NULL DEFAULT 0,
                has_subtitle INTEGER NOT NULL DEFAULT 0,
                star INTEGER NOT NULL DEFAULT 0,
                comment TEXT NOT NULL DEFAULT '',
                progress TEXT,
                last_review TEXT,
                notes TEXT NOT NULL DEFAULT '',
                details TEXT,
                recovery_ready INTEGER NOT NULL DEFAULT 0,
                held INTEGER NOT NULL DEFAULT 0,
                stored INTEGER NOT NULL DEFAULT 0,
                total_size INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE recovery_file (
                work_id INTEGER NOT NULL REFERENCES asmr(id) ON DELETE CASCADE,
                path TEXT NOT NULL,
                url TEXT NOT NULL,
                should_download INTEGER NOT NULL,
                file_id INTEGER,
                PRIMARY KEY (work_id, path)
            );
            INSERT INTO asmr (id, remote_id, recovery_ready)
                VALUES (77, 77, 1);
            INSERT INTO recovery_file (work_id, path, url, should_download, file_id)
                VALUES (77, 'a.mp3', 'https://example.com/a', 1, 5);
            PRAGMA user_version = 2;",
        )
        .expect("legacy schema");
        let db = Database::from_connection(conn).expect("migrate");
        let version: i64 = db
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("version");
        assert_eq!(version, SCHEMA_VERSION);
        let records = db.load_recovery(77).expect("load").expect("some");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].size, None);
    }

    #[test]
    fn playlist_crud() {
        let mut db = Database::open_in_memory().expect("open");
        let outcome = db
            .upsert_work(
                &work("RJ100007", 7),
                TagStrategy::CommonOnly,
                &BTreeSet::new(),
            )
            .expect("upsert");
        let playlist = db.create_playlist("favorites", "mine", 0).expect("create");
        let added = db
            .add_playlist_works(playlist.id, &[outcome.local_id])
            .expect("add");
        assert_eq!(added, 1);
        let listed = db.list_playlists(None).expect("list");
        assert_eq!(listed[0].works_count, 1);
        let by_name = db.get_playlist("favorites").expect("by name");
        assert_eq!(by_name.id, playlist.id);
        let removed = db.remove_playlists(&[playlist.id]).expect("remove");
        assert_eq!(removed, 1);
        assert!(db.get_playlist("favorites").is_err());
    }

    #[test]
    fn held_and_notes() {
        let mut db = Database::open_in_memory().expect("open");
        let outcome = db
            .upsert_work(
                &work("RJ100008", 8),
                TagStrategy::CommonOnly,
                &BTreeSet::new(),
            )
            .expect("upsert");
        assert!(
            !db.set_held(outcome.local_id, Some("check later"))
                .expect("hold")
        );
        assert!(db.set_held(outcome.local_id, None).expect("hold again"));
        let stored = db.get_work(outcome.local_id).expect("get").expect("some");
        assert!(stored.held);
        assert!(stored.notes.contains("check later"));
        assert!(db.clear_held(outcome.local_id, None).expect("clear"));
        assert!(!db.clear_held(outcome.local_id, None).expect("clear again"));
        let stored = db.get_work(outcome.local_id).expect("get").expect("some");
        assert!(!stored.held);
    }

    #[test]
    fn forget_removes_every_reference() {
        let mut db = Database::open_in_memory().expect("open");
        let outcome = db
            .upsert_work(
                &work("RJ100009", 9),
                TagStrategy::CommonOnly,
                &BTreeSet::new(),
            )
            .expect("upsert");
        let playlist = db.create_playlist("tmp", "", 0).expect("create");
        db.add_playlist_works(playlist.id, &[outcome.local_id])
            .expect("add");
        assert!(db.forget_work(outcome.local_id).expect("forget"));
        assert!(db.get_work(outcome.local_id).expect("get").is_none());
        assert!(db.playlist_works(playlist.id).expect("works").is_empty());
        assert!(!db.forget_work(outcome.local_id).expect("forget again"));
    }
}
