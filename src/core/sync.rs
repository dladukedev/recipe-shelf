use super::{
    App, Folder, FolderSync, SyncReport, User,
    parsing::{parse_recipe, read_recipe},
    storage::now,
};
use crate::domain_error::DomainError;
use anyhow::{Result, anyhow};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

impl App {
    pub fn folders(&self, actor: &User) -> Result<Vec<Folder>> {
        self.require_admin(actor)?;
        let db = self.conn()?;
        let mut st = db.prepare("SELECT f.id,f.path,(SELECT count(*) FROM recipes r WHERE r.folder_id=f.id),s.report_json FROM folders f LEFT JOIN folder_sync s ON s.folder_id=f.id ORDER BY f.path")?;
        Ok(st
            .query_map([], |r| {
                Ok(Folder {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    recipe_count: r.get(2)?,
                    last_sync: r
                        .get::<_, Option<String>>(3)?
                        .map(|json| serde_json::from_str(&json))
                        .transpose()
                        .map_err(|e| {
                            rusqlite::Error::FromSqlConversionFailure(
                                3,
                                rusqlite::types::Type::Text,
                                Box::new(e),
                            )
                        })?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn add_folder(&self, actor: &User, path: &str) -> Result<Folder> {
        self.require_admin(actor)?;
        let canonical = Path::new(path)
            .canonicalize()
            .map_err(|_| DomainError::InvalidInput("folder must be an existing directory"))?;
        if !canonical.is_dir() {
            return Err(DomainError::InvalidInput("folder must be a directory").into());
        };
        let stored = canonical
            .to_str()
            .ok_or(DomainError::InvalidInput("folder must have a UTF-8 path"))?
            .to_owned();
        let db = self.conn()?;
        let mut st = db.prepare("SELECT path FROM folders")?;
        let paths = st
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for p in paths {
            let old = PathBuf::from(p);
            if canonical.starts_with(&old) || old.starts_with(&canonical) {
                return Err(DomainError::Conflict("folder overlaps an existing folder").into());
            }
        }
        db.execute("INSERT INTO folders(path) VALUES(?1)", [&stored])?;
        Ok(Folder {
            id: db.last_insert_rowid(),
            path: stored,
            recipe_count: 0,
            last_sync: None,
        })
    }
    pub fn remove_folder(&self, actor: &User, id: i64) -> Result<()> {
        self.require_admin(actor)?;
        let _sync = self
            .sync_lock
            .lock()
            .map_err(|_| anyhow!("sync lock poisoned"))?;
        if self
            .conn()?
            .execute("DELETE FROM folders WHERE id=?1", [id])?
            != 1
        {
            return Err(DomainError::NotFound("folder not found").into());
        }
        Ok(())
    }
    fn record_folder_sync(&self, id: i64, report: &FolderSync) -> Result<()> {
        self.conn()?.execute("INSERT INTO folder_sync(folder_id,report_json) VALUES(?1,?2) ON CONFLICT(folder_id) DO UPDATE SET report_json=excluded.report_json", params![id,serde_json::to_string(report)?])?;
        Ok(())
    }
    pub fn sync(&self, actor: &User) -> Result<SyncReport> {
        self.require_admin(actor)?;
        let _sync = self
            .sync_lock
            .lock()
            .map_err(|_| anyhow!("sync lock poisoned"))?;
        let folders = {
            let db = self.conn()?;
            let mut st = db.prepare("SELECT id,path FROM folders ORDER BY id")?;
            st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut report = SyncReport {
            added: 0,
            updated: 0,
            removed: 0,
            errors: vec![],
        };
        for (folder_id, root_s) in folders {
            let before = (
                report.added,
                report.updated,
                report.removed,
                report.errors.len(),
            );
            let root = PathBuf::from(&root_s);
            if std::fs::symlink_metadata(&root)
                .map(|md| md.file_type().is_symlink() || !md.is_dir())
                .unwrap_or(true)
            {
                report.errors.push(format!(
                    "{}: folder unavailable or symlinked",
                    root.display()
                ));
                self.record_folder_sync(
                    folder_id,
                    &FolderSync {
                        completed_at: now()?,
                        added: 0,
                        updated: 0,
                        removed: 0,
                        errors: report.errors[before.3..].to_vec(),
                    },
                )?;
                continue;
            }
            let staging = tempfile::tempdir()?;
            let staged_path = staging.path().join("sync.sqlite");
            let mut staged = Connection::open(&staged_path)?;
            staged.execute_batch(
                "
                CREATE TABLE incoming(
                    path_key BLOB PRIMARY KEY, path TEXT, title TEXT, raw_toml TEXT,
                    data_json TEXT, fingerprint BLOB, title_search TEXT,
                    description_search TEXT, raw_search TEXT, duration BLOB
                ) WITHOUT ROWID;
                CREATE TABLE incoming_categories(
                    path_key BLOB NOT NULL, category TEXT NOT NULL,
                    PRIMARY KEY(path_key, category)
                ) WITHOUT ROWID;
            ",
            )?;
            let staging_tx = staged.transaction()?;
            let mut complete = true;
            for ent in WalkDir::new(&root).follow_links(false) {
                let ent = match ent {
                    Ok(e) => e,
                    Err(e) => {
                        complete = false;
                        report.errors.push(format!("{}: {e}", root.display()));
                        continue;
                    }
                };
                if !ent.file_type().is_file()
                    || !ent
                        .path()
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
                {
                    continue;
                }
                let path = ent.path();
                let key = native_path_key(path);
                let display = path.to_string_lossy();
                staging_tx
                    .prepare_cached("INSERT INTO incoming(path_key) VALUES(?1)")?
                    .execute([key.as_ref()])?;
                let raw = match read_recipe(path) {
                    Ok(raw) => raw,
                    Err(error) => {
                        if path.to_str().is_none() {
                            // The legacy display path may be the only cached copy.
                            complete = false;
                        }
                        report.errors.push(format!("{path:?}: {error}"));
                        continue;
                    }
                };
                let fingerprint = Sha256::digest(raw.as_bytes());
                let unchanged = self
                    .conn()?
                    .prepare_cached("SELECT fingerprint=?2 FROM recipes WHERE path_key=?1")?
                    .query_row(params![key.as_ref(), &fingerprint[..]], |row| {
                        row.get::<_, bool>(0)
                    })
                    .optional()?
                    .unwrap_or(false);
                if unchanged {
                    continue;
                }
                let data = match parse_recipe(&raw) {
                    Ok(data) => data,
                    Err(error) => {
                        if path.to_str().is_none() {
                            // The legacy display path may be the only cached copy.
                            complete = false;
                        }
                        report.errors.push(format!("{path:?}: {error}"));
                        continue;
                    }
                };
                staging_tx
                    .prepare_cached(
                        "UPDATE incoming SET path=?2,title=?3,raw_toml=?4,data_json=?5,
                     fingerprint=?6,title_search=?7,description_search=?8,raw_search=?9,duration=?10
                     WHERE path_key=?1",
                    )?
                    .execute(params![
                        key,
                        display,
                        data.title,
                        raw,
                        serde_json::to_string(&data)?,
                        &fingerprint[..],
                        data.title.to_lowercase(),
                        data.description.to_lowercase(),
                        raw.to_lowercase(),
                        data.total_time.map(u64::to_be_bytes)
                    ])?;
                for category in data.categories {
                    staging_tx
                        .prepare_cached("INSERT OR IGNORE INTO incoming_categories VALUES(?1,?2)")?
                        .execute(params![key.as_ref(), category])?;
                }
            }
            staging_tx.commit()?;
            drop(staged);

            let (added, updated, removed) =
                self.merge_recipes(folder_id, &staged_path, complete)?;
            report.added += added;
            report.updated += updated;
            report.removed += removed;
            self.record_folder_sync(
                folder_id,
                &FolderSync {
                    completed_at: now()?,
                    added: report.added - before.0,
                    updated: report.updated - before.1,
                    removed: report.removed - before.2,
                    errors: report.errors[before.3..].to_vec(),
                },
            )?;
        }
        Ok(report)
    }
    fn merge_recipes(
        &self,
        folder_id: i64,
        stage: &Path,
        complete: bool,
    ) -> Result<(usize, usize, usize)> {
        let mut db = self.conn()?;
        let stage = stage
            .to_str()
            .ok_or_else(|| anyhow!("sync staging path is not UTF-8"))?;
        db.execute("ATTACH DATABASE ?1 AS recipe_stage", [stage])?;
        let merged = (|| -> Result<_> {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let updated = tx.query_row(
                "SELECT count(*) FROM recipe_stage.incoming s JOIN recipes r USING(path_key)
                 WHERE s.fingerprint IS NOT NULL",
                [],
                |row| row.get::<_, usize>(0),
            )?;
            let changed = tx.execute(
                "INSERT INTO recipes(folder_id,path_key,path,title,raw_toml,data_json,fingerprint,
                                     title_search,description_search,raw_search,duration)
                 SELECT ?1,path_key,path,title,raw_toml,data_json,fingerprint,title_search,
                        description_search,raw_search,duration
                 FROM recipe_stage.incoming WHERE fingerprint IS NOT NULL
                 ON CONFLICT(path_key) DO UPDATE SET
                     folder_id=excluded.folder_id,path=excluded.path,title=excluded.title,
                     raw_toml=excluded.raw_toml,data_json=excluded.data_json,
                     fingerprint=excluded.fingerprint,title_search=excluded.title_search,
                     description_search=excluded.description_search,raw_search=excluded.raw_search,
                     duration=excluded.duration",
                [folder_id],
            )?;
            tx.execute(
                "DELETE FROM recipe_categories WHERE recipe_id IN (
                    SELECT r.id FROM recipes r JOIN recipe_stage.incoming s USING(path_key)
                    WHERE s.fingerprint IS NOT NULL
                )",
                [],
            )?;
            tx.execute(
                "INSERT INTO recipe_categories(recipe_id,category)
                 SELECT r.id,s.category FROM recipe_stage.incoming_categories s JOIN recipes r USING(path_key)",
                [],
            )?;
            let removed = if complete {
                tx.execute(
                    "DELETE FROM recipes WHERE folder_id=?1 AND NOT EXISTS(
                        SELECT 1 FROM recipe_stage.incoming s WHERE s.path_key=recipes.path_key
                    )",
                    [folder_id],
                )?
            } else {
                0
            };
            tx.commit()?;
            Ok((changed - updated, updated, removed))
        })();
        let detached = db.execute_batch("DETACH DATABASE recipe_stage");
        let counts = merged?;
        detached?;
        Ok(counts)
    }
}

#[cfg(unix)]
fn native_path_key(path: &Path) -> Cow<'_, [u8]> {
    use std::os::unix::ffi::OsStrExt;
    Cow::Borrowed(path.as_os_str().as_bytes())
}

#[cfg(windows)]
fn native_path_key(path: &Path) -> Cow<'_, [u8]> {
    use std::os::windows::ffi::OsStrExt;
    if let Some(path) = path.to_str() {
        return Cow::Borrowed(path.as_bytes());
    }
    // UTF-8 path keys can never contain NUL. Mark the lossless wide keys
    // separately to preserve compatibility with UTF-8 keys from earlier versions.
    Cow::Owned(
        std::iter::once(0)
            .chain(path.as_os_str().encode_wide().flat_map(u16::to_le_bytes))
            .collect(),
    )
}

#[cfg(not(any(unix, windows)))]
fn native_path_key(path: &Path) -> Cow<'_, [u8]> {
    Cow::Borrowed(path.as_os_str().as_encoded_bytes())
}
