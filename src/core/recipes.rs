use super::{App, Recipe, RecipePage};
use anyhow::Result;
use rusqlite::{OptionalExtension, Row, params};

fn hydrate(row: &Row<'_>) -> rusqlite::Result<Recipe> {
    let json: String = row.get(1)?;
    Ok(Recipe {
        id: row.get(0)?,
        data: serde_json::from_str(&json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                1,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        raw_toml: row.get(2)?,
    })
}

impl App {
    pub fn recipes(&self, query: &str, limit: usize, offset: usize) -> Result<Vec<Recipe>> {
        // The API searches all source TOML, including comments and instructions.
        let db = self.conn()?;
        let mut statement = db.prepare(
            "WITH page AS MATERIALIZED (
                 SELECT id,title FROM recipes WHERE ?1='' OR instr(raw_search,?1)>0
                 ORDER BY title COLLATE NOCASE,id LIMIT ?2 OFFSET ?3
             )
             SELECT r.id,r.data_json,r.raw_toml FROM page JOIN recipes r USING(id)
             ORDER BY page.title COLLATE NOCASE,page.id",
        )?;
        Ok(statement
            .query_map(
                params![query.to_lowercase(), limit.min(500), sql_offset(offset)],
                hydrate,
            )?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn recipe_page(
        &self,
        query: &str,
        category: &str,
        sort: &str,
        limit: usize,
        offset: usize,
    ) -> Result<RecipePage> {
        const MATCHES: &str = "WHERE (?1='' OR instr(title_search,?1)>0 OR instr(description_search,?1)>0)
            AND (?2='' OR EXISTS(SELECT 1 FROM recipe_categories WHERE recipe_id=r.id AND category=?2))";
        let db = self.conn()?;
        let needle = query.trim().to_lowercase();
        let total = db.query_row(
            &format!("SELECT count(*) FROM recipes r {MATCHES}"),
            params![needle, category],
            |row| row.get(0),
        )?;
        let mut statement =
            db.prepare("SELECT DISTINCT category FROM recipe_categories WHERE category<>''")?;
        let mut categories = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        categories.sort_by_cached_key(|category| (category.to_lowercase(), category.clone()));
        let order = if sort == "time" {
            "duration IS NULL,duration,title COLLATE NOCASE,id"
        } else {
            "title COLLATE NOCASE,id"
        };
        let page_order = if sort == "time" {
            "page.duration IS NULL,page.duration,page.title COLLATE NOCASE,page.id"
        } else {
            "page.title COLLATE NOCASE,page.id"
        };
        let mut statement = db.prepare(&format!(
            "WITH page AS MATERIALIZED (
                 SELECT id,title,duration FROM recipes r {MATCHES}
                 ORDER BY {order} LIMIT ?3 OFFSET ?4
             )
             SELECT page.id,r.data_json,r.raw_toml FROM page
             JOIN recipes r ON r.id=page.id ORDER BY {page_order}"
        ))?;
        let items = statement
            .query_map(
                params![needle, category, limit.min(500), sql_offset(offset)],
                hydrate,
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(RecipePage {
            items,
            total,
            categories,
        })
    }

    pub fn recipe(&self, id: i64) -> Result<Option<Recipe>> {
        Ok(self
            .conn()?
            .query_row(
                "SELECT id,data_json,raw_toml FROM recipes WHERE id=?1",
                [id],
                hydrate,
            )
            .optional()?)
    }

    pub fn export_recipes(&self) -> Result<Vec<Recipe>> {
        self.export_recipes_limited(i64::MAX)
    }

    pub(crate) fn export_recipes_limited(&self, limit: i64) -> Result<Vec<Recipe>> {
        let db = self.conn()?;
        let count: i64 = db.query_row("SELECT count(*) FROM recipes", [], |row| row.get(0))?;
        if count > limit {
            return Err(crate::exports::ExportError::CollectionLimit.into());
        }
        let mut statement = db.prepare(
            "SELECT id,data_json,raw_toml FROM recipes ORDER BY title COLLATE NOCASE,id LIMIT ?1",
        )?;
        Ok(statement
            .query_map([limit], hydrate)?
            .collect::<rusqlite::Result<_>>()?)
    }
}

fn sql_offset(offset: usize) -> i64 {
    i64::try_from(offset).unwrap_or(i64::MAX)
}
