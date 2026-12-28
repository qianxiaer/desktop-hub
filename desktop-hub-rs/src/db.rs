use rusqlite::{params, Connection, OptionalExtension, Result};
use std::cell::RefCell;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct Category {
    pub id: i64,
    pub name: String,
    pub icon: String,
    #[allow(dead_code)]
    pub sort_order: i64,
    pub active_count: i64,
}

#[derive(Debug, Clone)]
pub struct ItemRecord {
    pub id: i64,
    pub category_id: i64,
    pub category_name: String,
    pub name: String,
    pub original_name: String,
    pub item_type: String,
    pub original_desktop_path: String,
    pub current_storage_path: String,
    pub target_exec_path: String,
    pub click_count: i64,
    #[allow(dead_code)]
    pub sort_order: i64,
    pub status: i64,
}

pub struct Database {
    conn: RefCell<Connection>,
}

impl Database {
    pub fn open_default() -> Result<Self> {
        let doc_dir = crate::win_sys::get_app_data_dir();
        std::fs::create_dir_all(&doc_dir).ok();
        let db_path = doc_dir.join("desktophub.db");
        Self::open_at(db_path)
    }

    pub fn open_at<P: AsRef<Path>>(path: P) -> Result<Self> {
        let db_path = path.as_ref().to_path_buf();
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let conn = Connection::open(&db_path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "busy_timeout", 3000)?;
        let db = Self {
            conn: RefCell::new(conn),
        };
        db.init_db()?;
        Ok(db)
    }

    fn init_db(&self) -> Result<()> {
        let mut conn = self.conn.borrow_mut();
        let tx = conn.transaction()?;

        tx.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS categories (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL UNIQUE,
                icon TEXT DEFAULT '📁',
                sort_order INTEGER DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS items (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                category_id INTEGER NOT NULL,
                name TEXT NOT NULL,
                original_name TEXT NOT NULL,
                item_type TEXT NOT NULL,
                original_desktop_path TEXT NOT NULL,
                current_storage_path TEXT NOT NULL,
                target_exec_path TEXT,
                click_count INTEGER DEFAULT 0,
                sort_order INTEGER DEFAULT 0,
                status INTEGER DEFAULT 1,
                created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
                updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
                FOREIGN KEY (category_id) REFERENCES categories (id)
            );
            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_items_cat_status_sort ON items(category_id, status, sort_order);
            CREATE INDEX IF NOT EXISTS idx_items_status_click ON items(status, click_count DESC);
            ",
        )?;

        Self::ensure_item_sort_order(&tx)?;

        let initialized: Option<String> = tx
            .query_row(
                "SELECT value FROM settings WHERE key = 'initialized_defaults'",
                [],
                |row| row.get(0),
            )
            .optional()?;

        if initialized.is_none() {
            let cat_count: i64 =
                tx.query_row("SELECT COUNT(*) FROM categories", [], |row| row.get(0))?;
            if cat_count == 0 {
                let defaults = [
                    ("开发工具", "🛠️", 1_i64),
                    ("办公通讯", "💬", 2),
                    ("系统网络", "🌐", 3),
                    ("常用目录", "📂", 4),
                    ("业务文档", "📄", 5),
                    ("安装包与资源", "📦", 6),
                ];
                for (name, icon, order) in defaults {
                    tx.execute(
                        "INSERT OR IGNORE INTO categories (name, icon, sort_order) VALUES (?1, ?2, ?3)",
                        params![name, icon, order],
                    )?;
                }
            }
            tx.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('initialized_defaults', '1')",
                [],
            )?;
        }

        tx.commit()?;
        Ok(())
    }

    fn ensure_item_sort_order(conn: &Connection) -> Result<()> {
        let mut stmt = conn.prepare("PRAGMA table_info(items)")?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(Result::ok)
            .collect();
        if !cols.iter().any(|c| c == "sort_order") {
            conn.execute(
                "ALTER TABLE items ADD COLUMN sort_order INTEGER DEFAULT 0",
                [],
            )?;
            let mut id_stmt =
                conn.prepare("SELECT id FROM items ORDER BY click_count DESC, id DESC")?;
            let ids: Vec<i64> = id_stmt
                .query_map([], |row| row.get(0))?
                .filter_map(Result::ok)
                .collect();
            for (idx, item_id) in ids.into_iter().enumerate() {
                conn.execute(
                    "UPDATE items SET sort_order = ?1 WHERE id = ?2",
                    params![idx as i64, item_id],
                )?;
            }
        }
        Ok(())
    }

    pub fn get_categories(&self) -> Result<Vec<Category>> {
        let conn = self.conn.borrow();
        let mut stmt = conn.prepare(
            "SELECT c.id, c.name, COALESCE(c.icon, '📁'), COALESCE(c.sort_order, 0),
                    COUNT(CASE WHEN i.status = 1 THEN i.id END) as active_count
             FROM categories c
             LEFT JOIN items i ON c.id = i.category_id
             GROUP BY c.id
             ORDER BY c.sort_order ASC, c.id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Category {
                id: row.get(0)?,
                name: row.get(1)?,
                icon: row.get(2)?,
                sort_order: row.get(3)?,
                active_count: row.get(4)?,
            })
        })?;
        rows.collect()
    }

    pub fn add_category(&self, name: &str, icon: &str) -> Result<i64> {
        let conn = self.conn.borrow();
        let max_order: i64 = conn.query_row(
            "SELECT COALESCE(MAX(sort_order), 0) FROM categories",
            [],
            |row| row.get(0),
        )?;
        conn.execute(
            "INSERT INTO categories (name, icon, sort_order) VALUES (?1, ?2, ?3)",
            params![name, icon, max_order + 1],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn update_category(&self, category_id: i64, name: &str, icon: Option<&str>) -> Result<()> {
        let conn = self.conn.borrow();
        if let Some(ic) = icon {
            conn.execute(
                "UPDATE categories SET name = ?1, icon = ?2 WHERE id = ?3",
                params![name, ic, category_id],
            )?;
        } else {
            conn.execute(
                "UPDATE categories SET name = ?1 WHERE id = ?2",
                params![name, category_id],
            )?;
        }
        Ok(())
    }

    pub fn update_category_icon(&self, category_id: i64, icon: &str) -> Result<()> {
        let conn = self.conn.borrow();
        conn.execute(
            "UPDATE categories SET icon = ?1 WHERE id = ?2",
            params![icon, category_id],
        )?;
        Ok(())
    }

    pub fn delete_category(&self, category_id: i64) -> Result<Option<i64>> {
        let mut conn = self.conn.borrow_mut();
        let tx = conn.transaction()?;
        let fallback: Option<i64> = tx
            .query_row(
                "SELECT id FROM categories WHERE id != ?1 ORDER BY sort_order ASC, id ASC LIMIT 1",
                params![category_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(fb) = fallback {
            tx.execute(
                "UPDATE items SET category_id = ?1 WHERE category_id = ?2",
                params![fb, category_id],
            )?;
        }
        tx.execute("DELETE FROM categories WHERE id = ?1", params![category_id])?;
        tx.commit()?;
        Ok(fallback)
    }

    pub fn swap_category_order(&self, cat_id_1: i64, cat_id_2: i64) -> Result<()> {
        let mut conn = self.conn.borrow_mut();
        let tx = conn.transaction()?;
        let mut stmt =
            tx.prepare("SELECT id, sort_order FROM categories WHERE id IN (?1, ?2)")?;
        let rows: Vec<(i64, i64)> = stmt
            .query_map(params![cat_id_1, cat_id_2], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .filter_map(Result::ok)
            .collect();
        drop(stmt);
        if rows.len() == 2 {
            tx.execute(
                "UPDATE categories SET sort_order = ?1 WHERE id = ?2",
                params![rows[1].1, rows[0].0],
            )?;
            tx.execute(
                "UPDATE categories SET sort_order = ?1 WHERE id = ?2",
                params![rows[0].1, rows[1].0],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn reorder_categories(&self, category_ids: &[i64]) -> Result<()> {
        let mut conn = self.conn.borrow_mut();
        let tx = conn.transaction()?;
        for (idx, cat_id) in category_ids.iter().enumerate() {
            tx.execute(
                "UPDATE categories SET sort_order = ?1 WHERE id = ?2",
                params![(idx + 1) as i64, cat_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn reorder_items(&self, item_ids: &[i64]) -> Result<()> {
        if item_ids.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn.borrow_mut();
        let tx = conn.transaction()?;
        for (idx, item_id) in item_ids.iter().enumerate() {
            tx.execute(
                "UPDATE items SET sort_order = ?1, updated_at = CURRENT_TIMESTAMP WHERE id = ?2",
                params![(idx + 1) as i64, item_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    fn map_item_row(row: &rusqlite::Row<'_>) -> Result<ItemRecord> {
        Ok(ItemRecord {
            id: row.get(0)?,
            category_id: row.get(1)?,
            name: row.get(2)?,
            original_name: row.get(3)?,
            item_type: row.get(4)?,
            original_desktop_path: row.get(5)?,
            current_storage_path: row.get(6)?,
            target_exec_path: row.get::<_, Option<String>>(7)?.unwrap_or_default(),
            click_count: row.get(8)?,
            sort_order: row.get(9)?,
            status: row.get(10)?,
            category_name: row.get(11)?,
        })
    }

    pub fn count_items(&self, status: i64) -> Result<i64> {
        let conn = self.conn.borrow();
        conn.query_row(
            "SELECT COUNT(*) FROM items WHERE status = ?1",
            params![status],
            |row| row.get(0),
        )
    }

    pub fn get_items_by_category(&self, category_id: Option<i64>, status: i64) -> Result<Vec<ItemRecord>> {
        let conn = self.conn.borrow();
        if let Some(cat_id) = category_id {
            let mut stmt = conn.prepare(
                "SELECT i.id, i.category_id, i.name, i.original_name, i.item_type,
                        i.original_desktop_path, i.current_storage_path, i.target_exec_path,
                        i.click_count, i.sort_order, i.status, c.name
                 FROM items i
                 JOIN categories c ON i.category_id = c.id
                 WHERE i.category_id = ?1 AND i.status = ?2
                 ORDER BY i.sort_order ASC, i.id ASC",
            )?;
            let rows = stmt.query_map(params![cat_id, status], Self::map_item_row)?;
            rows.collect()
        } else {
            let mut stmt = conn.prepare(
                "SELECT i.id, i.category_id, i.name, i.original_name, i.item_type,
                        i.original_desktop_path, i.current_storage_path, i.target_exec_path,
                        i.click_count, i.sort_order, i.status, c.name
                 FROM items i
                 JOIN categories c ON i.category_id = c.id
                 WHERE i.status = ?1
                 ORDER BY i.click_count DESC, i.sort_order ASC, i.id ASC",
            )?;
            let rows = stmt.query_map(params![status], Self::map_item_row)?;
            rows.collect()
        }
    }

    pub fn search_items(&self, keyword: &str, status: i64) -> Result<Vec<ItemRecord>> {
        let mut terms: Vec<String> = Vec::new();
        for tok in keyword.split_whitespace() {
            if !terms.iter().any(|t| t.eq_ignore_ascii_case(tok)) {
                terms.push(tok.to_string());
                if terms.len() >= 8 {
                    break;
                }
            }
        }
        if terms.is_empty() {
            return self.get_items_by_category(None, status);
        }

        fn escape_like(s: &str) -> String {
            let mut out = String::with_capacity(s.len());
            for ch in s.chars() {
                if matches!(ch, '\\' | '%' | '_') {
                    out.push('\\');
                }
                out.push(ch);
            }
            out
        }

        let mut sql = String::from(
            "SELECT i.id, i.category_id, i.name, i.original_name, i.item_type,
                    i.original_desktop_path, i.current_storage_path, i.target_exec_path,
                    i.click_count, i.sort_order, i.status, c.name
             FROM items i
             JOIN categories c ON i.category_id = c.id
             WHERE i.status = ?1",
        );
        let mut values: Vec<rusqlite::types::Value> = vec![rusqlite::types::Value::Integer(status)];
        for (idx, term) in terms.iter().enumerate() {
            let p = idx + 2;
            sql.push_str(&format!(
                " AND (i.name LIKE ?{p} ESCAPE '\\' OR i.original_name LIKE ?{p} ESCAPE '\\' OR COALESCE(i.target_exec_path, '') LIKE ?{p} ESCAPE '\\')"
            ));
            values.push(rusqlite::types::Value::Text(format!("%{}%", escape_like(term))));
        }
        sql.push_str(" ORDER BY i.click_count DESC, i.sort_order ASC, i.id ASC");

        let conn = self.conn.borrow();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values.iter()), Self::map_item_row)?;
        rows.collect()
    }

    pub fn add_item(
        &self,
        category_id: i64,
        name: &str,
        original_name: &str,
        item_type: &str,
        original_desktop_path: &str,
        current_storage_path: &str,
        target_exec_path: &str,
    ) -> Result<i64> {
        let conn = self.conn.borrow();
        let max_order: i64 = conn.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) FROM items",
            [],
            |row| row.get(0),
        )?;
        conn.execute(
            "INSERT INTO items (
                category_id, name, original_name, item_type,
                original_desktop_path, current_storage_path, target_exec_path,
                sort_order, status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            params![
                category_id,
                name,
                original_name,
                item_type,
                original_desktop_path,
                current_storage_path,
                target_exec_path,
                max_order + 1
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn update_item_status(&self, item_id: i64, status: i64, current_storage_path: Option<&str>) -> Result<()> {
        let conn = self.conn.borrow();
        if let Some(p) = current_storage_path {
            conn.execute(
                "UPDATE items SET status = ?1, current_storage_path = ?2, updated_at = CURRENT_TIMESTAMP WHERE id = ?3",
                params![status, p, item_id],
            )?;
        } else {
            conn.execute(
                "UPDATE items SET status = ?1, updated_at = CURRENT_TIMESTAMP WHERE id = ?2",
                params![status, item_id],
            )?;
        }
        Ok(())
    }

    pub fn update_item_name(&self, item_id: i64, name: &str) -> Result<()> {
        let conn = self.conn.borrow();
        conn.execute(
            "UPDATE items SET name = ?1, updated_at = CURRENT_TIMESTAMP WHERE id = ?2",
            params![name, item_id],
        )?;
        Ok(())
    }

    pub fn update_item_category(&self, item_id: i64, category_id: i64) -> Result<()> {
        let conn = self.conn.borrow();
        let max_order: i64 = conn.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) FROM items",
            [],
            |row| row.get(0),
        )?;
        conn.execute(
            "UPDATE items SET category_id = ?1, sort_order = ?2, updated_at = CURRENT_TIMESTAMP WHERE id = ?3",
            params![category_id, max_order + 1, item_id],
        )?;
        Ok(())
    }

    pub fn increment_click_count(&self, item_id: i64) -> Result<()> {
        let conn = self.conn.borrow();
        conn.execute(
            "UPDATE items SET click_count = click_count + 1 WHERE id = ?1",
            params![item_id],
        )?;
        Ok(())
    }

    pub fn delete_item(&self, item_id: i64) -> Result<()> {
        let conn = self.conn.borrow();
        conn.execute("DELETE FROM items WHERE id = ?1", params![item_id])?;
        Ok(())
    }

    pub fn delete_items_batch(&self, item_ids: &[i64]) -> Result<usize> {
        if item_ids.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.borrow_mut();
        let tx = conn.transaction()?;
        let mut count = 0usize;
        for id in item_ids {
            count += tx.execute("DELETE FROM items WHERE id = ?1", params![id])?;
        }
        tx.commit()?;
        Ok(count)
    }

    pub fn get_active_shortcuts(&self) -> Result<Vec<ItemRecord>> {
        let conn = self.conn.borrow();
        let mut stmt = conn.prepare(
            "SELECT i.id, i.category_id, i.name, i.original_name, i.item_type,
                    i.original_desktop_path, i.current_storage_path, i.target_exec_path,
                    i.click_count, i.sort_order, i.status, c.name
             FROM items i
             JOIN categories c ON i.category_id = c.id
             WHERE i.status = 1 AND i.item_type = 'shortcut'
             ORDER BY i.id ASC",
        )?;
        let rows = stmt.query_map([], Self::map_item_row)?;
        rows.collect()
    }

    pub fn get_setting(&self, key: &str, default: &str) -> String {
        let conn = self.conn.borrow();
        conn.query_row(
            "SELECT value FROM settings WHERE key = ?1",
            params![key],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()
        .unwrap_or_else(|| default.to_string())
    }

    pub fn set_setting(&self, key: &str, value: &str) {
        let conn = self.conn.borrow();
        let _ = conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            params![key, value],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wal_and_crud_flow() {
        let tmp = std::env::temp_dir().join(format!(
            "desktophub_test_{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&tmp);

        let db = Database::open_at(&tmp).unwrap();
        let cats = db.get_categories().unwrap();
        assert_eq!(cats.len(), 6);

        let mode: String = db
            .conn
            .borrow()
            .query_row("PRAGMA journal_mode;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode.to_lowercase(), "wal");

        let custom_id = db.add_category("测试分类", "🚀").unwrap();
        let item_id = db
            .add_item(
                custom_id,
                "App",
                "App.lnk",
                "shortcut",
                r"C:\Desktop\App.lnk",
                r"C:\Storage\App.lnk",
                r"C:\App\app.exe",
            )
            .unwrap();
        assert!(item_id > 0);

        let searched = db.search_items("App", 1).unwrap();
        assert_eq!(searched.len(), 1);

        db.update_item_name(item_id, "App Renamed").unwrap();
        let renamed = db.search_items("app.exe Renamed", 1).unwrap();
        assert_eq!(renamed.len(), 1);
        assert_eq!(renamed[0].name, "App Renamed");
        assert_eq!(renamed[0].original_name, "App.lnk");

        let fallback = db.delete_category(custom_id).unwrap();
        assert!(fallback.is_some());
        let migrated = db.get_items_by_category(fallback, 1).unwrap();
        assert_eq!(migrated.len(), 1);

        assert_eq!(db.delete_items_batch(&[item_id]).unwrap(), 1);
        assert!(db.search_items("Renamed", 1).unwrap().is_empty());

        drop(db);
        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::remove_file(tmp.with_extension("db-wal"));
        let _ = std::fs::remove_file(tmp.with_extension("db-shm"));
    }
}
