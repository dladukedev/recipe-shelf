use super::App;
use anyhow::{Context, Result, anyhow};
use rusqlite::Connection;
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

impl App {
    pub fn open(path: &Path) -> Result<Self> {
        let mut db = Connection::open(path).context("opening database")?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL;
          CREATE TABLE IF NOT EXISTS users(id INTEGER PRIMARY KEY, username TEXT NOT NULL UNIQUE COLLATE NOCASE, password_hash TEXT NOT NULL, is_admin INTEGER NOT NULL);
          CREATE TABLE IF NOT EXISTS sessions(token_hash TEXT PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE, expires_at INTEGER NOT NULL);
          CREATE TABLE IF NOT EXISTS folders(id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE);
          CREATE TABLE IF NOT EXISTS folder_sync(folder_id INTEGER PRIMARY KEY REFERENCES folders(id) ON DELETE CASCADE, report_json TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS export_templates(format TEXT PRIMARY KEY, source TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS recipes(id INTEGER PRIMARY KEY AUTOINCREMENT, folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE, path TEXT NOT NULL UNIQUE, title TEXT NOT NULL, raw_toml TEXT NOT NULL, data_json TEXT NOT NULL);
          CREATE INDEX IF NOT EXISTS recipes_title ON recipes(title COLLATE NOCASE, id);")?;
        migrate_recipes(&mut db)?;
        crate::sso::initialize(&db)?;
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
            sync_lock: Arc::new(Mutex::new(())),
        })
    }
    pub(crate) fn conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.db
            .lock()
            .map_err(|_| anyhow!("database lock poisoned"))
    }
}

pub(super) fn now() -> Result<i64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64)
}

fn migrate_recipes(db: &mut Connection) -> Result<()> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let migrated: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('recipes') WHERE name='path_key')",
        [],
        |row| row.get(0),
    )?;
    if !migrated {
        // Legacy UTF-8 paths keep their IDs. Earlier lossy names cannot be reliably
        // inferred and will be reindexed with their own native keys at the next sync.
        tx.execute_batch("
          ALTER TABLE recipes RENAME TO legacy_recipes;
          DROP INDEX recipes_title;
          CREATE TABLE recipes(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
            path TEXT NOT NULL,
            path_key BLOB NOT NULL UNIQUE,
            title TEXT NOT NULL,
            title_search TEXT NOT NULL,
            description_search TEXT NOT NULL,
            duration BLOB,
            fingerprint BLOB NOT NULL,
            raw_toml TEXT NOT NULL,
            data_json TEXT NOT NULL,
            raw_search TEXT NOT NULL
          );
          CREATE INDEX recipes_title ON recipes(title COLLATE NOCASE, id);
          CREATE INDEX recipes_folder ON recipes(folder_id);
          CREATE INDEX recipes_duration ON recipes((duration IS NULL),duration,title COLLATE NOCASE,id);
          CREATE TABLE recipe_categories(
            recipe_id INTEGER NOT NULL REFERENCES recipes(id) ON DELETE CASCADE,
            category TEXT NOT NULL,
            PRIMARY KEY(recipe_id,category)
          );
          CREATE INDEX recipe_category ON recipe_categories(category,recipe_id);
        ")?;
        use rusqlite::params;
        use sha2::{Digest, Sha256};
        {
            let mut statement = tx
                .prepare("SELECT id,folder_id,path,title,raw_toml,data_json FROM legacy_recipes")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let id: i64 = row.get(0)?;
                let folder_id: i64 = row.get(1)?;
                let path: String = row.get(2)?;
                let title: String = row.get(3)?;
                let raw: String = row.get(4)?;
                let json: String = row.get(5)?;
                let data: super::RecipeData = serde_json::from_str(&json)?;
                tx.execute(
                    "INSERT INTO recipes(id,folder_id,path,path_key,title,raw_toml,data_json,fingerprint,title_search,description_search,raw_search,duration)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
                    params![id, folder_id, path, path.as_bytes(), title, raw, json,
                        &Sha256::digest(raw.as_bytes())[..], data.title.to_lowercase(),
                        data.description.to_lowercase(), raw.to_lowercase(),
                        data.total_time.map(u64::to_be_bytes)],
                )?;
                for category in data.categories {
                    tx.execute(
                        "INSERT OR IGNORE INTO recipe_categories(recipe_id,category) VALUES(?1,?2)",
                        params![id, category],
                    )?;
                }
            }
        }
        // A previously deleted high ID must remain retired after migration.
        tx.execute_batch(
            "
          INSERT INTO sqlite_sequence(name,seq)
            SELECT 'recipes',seq FROM sqlite_sequence WHERE name='legacy_recipes'
              AND NOT EXISTS(SELECT 1 FROM sqlite_sequence WHERE name='recipes');
          UPDATE sqlite_sequence SET seq=max(seq,coalesce(
            (SELECT seq FROM sqlite_sequence WHERE name='legacy_recipes'), 0
          )) WHERE name='recipes';
          DROP TABLE legacy_recipes;
        ",
        )?;
    }
    tx.commit()?;
    Ok(())
}
