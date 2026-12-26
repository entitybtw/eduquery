//! Слой доступа к данным: SQLite-схема, миграции и seed-данные.

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

/// Обёртка над SQLite-соединением.
///
/// `Connection` в rusqlite не является `Sync`, поэтому держим его под
/// мьютексом — БД у нас одна, а операции быстрые.
pub struct Db {
    conn: Mutex<Connection>,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)
            .with_context(|| format!("не удалось открыть БД {}", path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let db = Self {
            conn: Mutex::new(conn),
        };
        db.migrate()?;
        Ok(db)
    }

    /// Доступ к соединению (блокировка берётся на время использования).
    pub fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn migrate(&self) -> Result<()> {
        self.conn().execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS students (
                id           INTEGER PRIMARY KEY AUTOINCREMENT,
                external_id  TEXT NOT NULL UNIQUE,
                full_name    TEXT NOT NULL,
                group_name   TEXT NOT NULL DEFAULT '',
                email        TEXT NOT NULL DEFAULT '',
                grade        INTEGER,
                birth_date   TEXT NOT NULL DEFAULT '',
                address      TEXT NOT NULL DEFAULT '',
                family       TEXT NOT NULL DEFAULT '',
                school       TEXT NOT NULL DEFAULT '',
                created_at   TEXT NOT NULL DEFAULT (datetime('now')),
                updated_at   TEXT NOT NULL DEFAULT (datetime('now'))
            );

            CREATE TABLE IF NOT EXISTS activities (
                id           INTEGER PRIMARY KEY AUTOINCREMENT,
                student_id   INTEGER NOT NULL REFERENCES students(id) ON DELETE CASCADE,
                kind         TEXT NOT NULL,           -- task | quiz | submission | attendance | grade | note
                title        TEXT NOT NULL DEFAULT '',
                subject      TEXT NOT NULL DEFAULT '',
                score        REAL,
                max_score    REAL,
                grade        INTEGER,
                status       TEXT NOT NULL DEFAULT 'done',
                duration_min REAL,
                occurred_at  TEXT NOT NULL,
                details      TEXT NOT NULL DEFAULT '{}',
                created_at   TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE INDEX IF NOT EXISTS idx_act_student ON activities(student_id);
            CREATE INDEX IF NOT EXISTS idx_act_time    ON activities(occurred_at);

            CREATE TABLE IF NOT EXISTS models (
                id           TEXT PRIMARY KEY,
                name         TEXT NOT NULL,
                file_path    TEXT NOT NULL,
                size_bytes   INTEGER NOT NULL DEFAULT 0,
                sha256       TEXT NOT NULL DEFAULT '',
                params_json  TEXT NOT NULL DEFAULT '{}',
                source       TEXT NOT NULL DEFAULT 'custom',
                created_at   TEXT NOT NULL DEFAULT (datetime('now'))
            );

            CREATE TABLE IF NOT EXISTS settings (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS analyses (
                id           INTEGER PRIMARY KEY AUTOINCREMENT,
                student_id   INTEGER NOT NULL REFERENCES students(id) ON DELETE CASCADE,
                model_id     TEXT NOT NULL DEFAULT '',
                prompt       TEXT NOT NULL DEFAULT '',
                answer       TEXT NOT NULL DEFAULT '',
                created_at   TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE INDEX IF NOT EXISTS idx_an_student ON analyses(student_id);

            CREATE TABLE IF NOT EXISTS users (
                id            INTEGER PRIMARY KEY AUTOINCREMENT,
                username      TEXT NOT NULL UNIQUE COLLATE NOCASE,
                password_hash TEXT NOT NULL,
                role          TEXT NOT NULL DEFAULT 'user',   -- admin | user
                perms         TEXT NOT NULL DEFAULT '',       -- через запятую: view,analyze,import,export,models,users
                daily_limit   INTEGER NOT NULL DEFAULT 0,     -- запросов к ИИ за 24 ч (0 = без лимита)
                hourly_limit  INTEGER NOT NULL DEFAULT 0,     -- запросов к ИИ за час (0 = без лимита)
                active        INTEGER NOT NULL DEFAULT 1,
                created_at    TEXT NOT NULL DEFAULT (datetime('now')),
                last_login    TEXT
            );

            CREATE TABLE IF NOT EXISTS usage_log (
                id       INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id  INTEGER NOT NULL,
                at       TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE INDEX IF NOT EXISTS idx_usage_user_at ON usage_log(user_id, at);

            CREATE TABLE IF NOT EXISTS sessions (
                token      TEXT PRIMARY KEY,
                username   TEXT NOT NULL,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                expires_at TEXT NOT NULL
            );

            -- Бенчмарки: один запуск сравнивает несколько моделей на одной задаче.
            CREATE TABLE IF NOT EXISTS benchmark_runs (
                id             INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at     TEXT NOT NULL DEFAULT (datetime('now')),
                finished_at    TEXT,
                status         TEXT NOT NULL DEFAULT 'running', -- running | done | error
                mode           TEXT NOT NULL DEFAULT 'custom',  -- student | characteristic | custom
                title          TEXT NOT NULL DEFAULT '',
                prompt         TEXT NOT NULL DEFAULT '',
                student_id     INTEGER,
                system_prompt  TEXT NOT NULL DEFAULT '',
                example_input  TEXT NOT NULL DEFAULT '',
                example_answer TEXT NOT NULL DEFAULT '',
                params_json    TEXT NOT NULL DEFAULT '{}',
                repeats        INTEGER NOT NULL DEFAULT 1,
                reference_facts TEXT NOT NULL DEFAULT '[]',
                error          TEXT NOT NULL DEFAULT ''
            );

            CREATE TABLE IF NOT EXISTS benchmark_results (
                id                INTEGER PRIMARY KEY AUTOINCREMENT,
                run_id            INTEGER NOT NULL REFERENCES benchmark_runs(id) ON DELETE CASCADE,
                model_id          TEXT NOT NULL,
                model_name        TEXT NOT NULL DEFAULT '',
                status            TEXT NOT NULL DEFAULT 'pending', -- pending | running | ok | error
                error             TEXT NOT NULL DEFAULT '',
                answer            TEXT NOT NULL DEFAULT '',
                prompt_tokens     INTEGER NOT NULL DEFAULT 0,
                completion_tokens INTEGER NOT NULL DEFAULT 0,
                tokens_per_sec    REAL NOT NULL DEFAULT 0,
                duration_ms       INTEGER NOT NULL DEFAULT 0,
                loop_detected     INTEGER NOT NULL DEFAULT 0,
                rating            INTEGER NOT NULL DEFAULT 0,
                regenerations     INTEGER NOT NULL DEFAULT 0,
                updated_at        TEXT NOT NULL DEFAULT '',
                runs_count        INTEGER NOT NULL DEFAULT 0,
                first_duration_ms INTEGER NOT NULL DEFAULT 0,
                peak_ram_mb       REAL NOT NULL DEFAULT 0,
                quality_pct       REAL,
                matched_facts     INTEGER NOT NULL DEFAULT 0,
                total_facts       INTEGER NOT NULL DEFAULT 0,
                quantization      TEXT NOT NULL DEFAULT '',
                model_size_bytes  INTEGER NOT NULL DEFAULT 0,
                created_at        TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE INDEX IF NOT EXISTS idx_bench_results_run   ON benchmark_results(run_id);
            CREATE INDEX IF NOT EXISTS idx_bench_results_model ON benchmark_results(model_id);

            -- Журнал реального использования: копим метрики по каждой модели.
            CREATE TABLE IF NOT EXISTS usage_metrics (
                id                INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at        TEXT NOT NULL DEFAULT (datetime('now')),
                model_id          TEXT NOT NULL,
                source            TEXT NOT NULL DEFAULT '',
                prompt_tokens     INTEGER NOT NULL DEFAULT 0,
                completion_tokens INTEGER NOT NULL DEFAULT 0,
                duration_ms       INTEGER NOT NULL DEFAULT 0,
                tokens_per_sec    REAL NOT NULL DEFAULT 0,
                loop_detected     INTEGER NOT NULL DEFAULT 0,
                ok                INTEGER NOT NULL DEFAULT 1,
                error             TEXT NOT NULL DEFAULT ''
            );
            CREATE INDEX IF NOT EXISTS idx_usage_metrics_model ON usage_metrics(model_id, created_at);

            -- Пользовательские столбцы таблицы учеников.
            CREATE TABLE IF NOT EXISTS custom_columns (
                id            INTEGER PRIMARY KEY AUTOINCREMENT,
                key           TEXT NOT NULL UNIQUE,
                title         TEXT NOT NULL,
                kind          TEXT NOT NULL DEFAULT 'text', -- text | number | date | select
                options       TEXT NOT NULL DEFAULT '',     -- варианты для select через запятую
                default_value TEXT NOT NULL DEFAULT '',
                position      INTEGER NOT NULL DEFAULT 0,
                show_in_table INTEGER NOT NULL DEFAULT 1,
                created_at    TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE TABLE IF NOT EXISTS student_custom_values (
                student_id INTEGER NOT NULL REFERENCES students(id) ON DELETE CASCADE,
                column_id  INTEGER NOT NULL REFERENCES custom_columns(id) ON DELETE CASCADE,
                value      TEXT NOT NULL DEFAULT '',
                updated_at TEXT NOT NULL DEFAULT (datetime('now')),
                PRIMARY KEY(student_id, column_id)
            );
            CREATE INDEX IF NOT EXISTS idx_scv_column ON student_custom_values(column_id);

            -- Группы ученика по отдельным предметам (например, «Английский язык — Группа 1»).
            CREATE TABLE IF NOT EXISTS student_groups (
                student_id INTEGER NOT NULL REFERENCES students(id) ON DELETE CASCADE,
                subject    TEXT NOT NULL,
                group_name TEXT NOT NULL DEFAULT '',
                position   INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                PRIMARY KEY(student_id, subject)
            );
            CREATE INDEX IF NOT EXISTS idx_student_groups_student ON student_groups(student_id);

            -- OCR-сканы документов и результаты распознавания моделью.
            CREATE TABLE IF NOT EXISTS ocr_scans (
                id                 INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at         TEXT NOT NULL DEFAULT (datetime('now')),
                updated_at         TEXT NOT NULL DEFAULT (datetime('now')),
                original_filename  TEXT NOT NULL DEFAULT '',
                image_path         TEXT NOT NULL DEFAULT '',
                mime               TEXT NOT NULL DEFAULT '',
                size_bytes         INTEGER NOT NULL DEFAULT 0,
                ocr_text           TEXT NOT NULL DEFAULT '',
                fields_json        TEXT NOT NULL DEFAULT '{}',
                parser_fields_json TEXT NOT NULL DEFAULT '{}',
                student_id         INTEGER,
                applied            INTEGER NOT NULL DEFAULT 0,
                applied_activity_id INTEGER,
                auto_applied       INTEGER NOT NULL DEFAULT 0,
                last_model_id      TEXT NOT NULL DEFAULT '',
                status             TEXT NOT NULL DEFAULT 'recognized',
                error              TEXT NOT NULL DEFAULT ''
            );
            CREATE INDEX IF NOT EXISTS idx_ocr_scans_created ON ocr_scans(created_at);
            CREATE INDEX IF NOT EXISTS idx_ocr_scans_student ON ocr_scans(student_id);

            CREATE TABLE IF NOT EXISTS ocr_model_results (
                id                INTEGER PRIMARY KEY AUTOINCREMENT,
                scan_id           INTEGER NOT NULL REFERENCES ocr_scans(id) ON DELETE CASCADE,
                created_at        TEXT NOT NULL DEFAULT (datetime('now')),
                model_id          TEXT NOT NULL,
                model_name        TEXT NOT NULL DEFAULT '',
                status            TEXT NOT NULL DEFAULT 'pending', -- pending | running | ok | error
                error             TEXT NOT NULL DEFAULT '',
                raw_answer        TEXT NOT NULL DEFAULT '',
                fields_json       TEXT NOT NULL DEFAULT '{}',
                parse_ok          INTEGER NOT NULL DEFAULT 0,
                agreement         REAL,
                prompt_tokens     INTEGER NOT NULL DEFAULT 0,
                completion_tokens INTEGER NOT NULL DEFAULT 0,
                tokens_per_sec    REAL NOT NULL DEFAULT 0,
                duration_ms       INTEGER NOT NULL DEFAULT 0,
                loop_detected     INTEGER NOT NULL DEFAULT 0,
                used              INTEGER NOT NULL DEFAULT 0,
                used_vision       INTEGER NOT NULL DEFAULT 0,
                rating            INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_ocr_results_scan  ON ocr_model_results(scan_id);
            CREATE INDEX IF NOT EXISTS idx_ocr_results_model ON ocr_model_results(model_id, created_at);
            "#,
        )?;
        self.add_columns()?;
        // Незавершённые бенчмарки после перезапуска больше не «running».
        self.conn().execute_batch(
            r#"
            UPDATE benchmark_results SET status = 'error', error = 'прервано перезапуском сервера'
             WHERE status IN ('running', 'pending')
               AND run_id IN (SELECT id FROM benchmark_runs WHERE status = 'running');
            UPDATE benchmark_runs SET status = 'error', error = 'прервано перезапуском сервера',
                                      finished_at = datetime('now')
             WHERE status = 'running';
            UPDATE ocr_model_results SET status = 'error', error = 'прервано перезапуском сервера'
             WHERE status IN ('pending', 'running');
            "#,
        )?;
        Ok(())
    }

    /// Добавить колонки, появившиеся после первых версий (миграция «на месте»).
    fn add_columns(&self) -> Result<()> {
        let conn = self.conn();
        let have: Vec<String> = {
            let mut stmt = conn.prepare("PRAGMA table_info(activities)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (name, ddl) in [
            ("reason", "TEXT NOT NULL DEFAULT ''"),   // причина пропуска
            ("category", "TEXT NOT NULL DEFAULT ''"), // портфолио: грамота/благодарность…; поведение: поощрение/замечание…
            ("level", "TEXT NOT NULL DEFAULT ''"),    // портфолио: школьный … международный
            ("comment", "TEXT NOT NULL DEFAULT ''"),  // комментарий / описание
            ("amount", "REAL NOT NULL DEFAULT 1"),    // пропуск: сколько уроков
        ] {
            if !have.iter().any(|c| c == name) {
                conn.execute(&format!("ALTER TABLE activities ADD COLUMN {name} {ddl}"), [])?;
            }
        }
        drop(have);
        let have_students: Vec<String> = {
            let mut stmt = conn.prepare("PRAGMA table_info(students)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (name, ddl) in [
            ("birth_date", "TEXT NOT NULL DEFAULT ''"),
            ("address", "TEXT NOT NULL DEFAULT ''"),
            ("family", "TEXT NOT NULL DEFAULT ''"),
            ("school", "TEXT NOT NULL DEFAULT ''"),
        ] {
            if !have_students.iter().any(|c| c == name) {
                conn.execute(&format!("ALTER TABLE students ADD COLUMN {name} {ddl}"), [])?;
            }
        }
        drop(have_students);
        let have_scans: Vec<String> = {
            let mut stmt = conn.prepare("PRAGMA table_info(ocr_scans)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (name, ddl) in [
            ("auto_applied", "INTEGER NOT NULL DEFAULT 0"),
            ("last_model_id", "TEXT NOT NULL DEFAULT ''"),
        ] {
            if !have_scans.iter().any(|c| c == name) {
                conn.execute(&format!("ALTER TABLE ocr_scans ADD COLUMN {name} {ddl}"), [])?;
            }
        }
        drop(have_scans);
        let have_results: Vec<String> = {
            let mut stmt = conn.prepare("PRAGMA table_info(ocr_model_results)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (name, ddl) in [("used_vision", "INTEGER NOT NULL DEFAULT 0")] {
            if !have_results.iter().any(|c| c == name) {
                conn.execute(&format!("ALTER TABLE ocr_model_results ADD COLUMN {name} {ddl}"), [])?;
            }
        }
        drop(have_results);
        let have_runs: Vec<String> = {
            let mut stmt = conn.prepare("PRAGMA table_info(benchmark_runs)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (name, ddl) in [
            ("repeats", "INTEGER NOT NULL DEFAULT 1"),
            ("reference_facts", "TEXT NOT NULL DEFAULT '[]'"),
        ] {
            if !have_runs.iter().any(|c| c == name) {
                conn.execute(&format!("ALTER TABLE benchmark_runs ADD COLUMN {name} {ddl}"), [])?;
            }
        }
        drop(have_runs);
        let have_bench: Vec<String> = {
            let mut stmt = conn.prepare("PRAGMA table_info(benchmark_results)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (name, ddl) in [
            ("regenerations", "INTEGER NOT NULL DEFAULT 0"),
            ("updated_at", "TEXT NOT NULL DEFAULT ''"),
            ("runs_count", "INTEGER NOT NULL DEFAULT 0"),
            ("first_duration_ms", "INTEGER NOT NULL DEFAULT 0"),
            ("peak_ram_mb", "REAL NOT NULL DEFAULT 0"),
            ("quality_pct", "REAL"),
            ("matched_facts", "INTEGER NOT NULL DEFAULT 0"),
            ("total_facts", "INTEGER NOT NULL DEFAULT 0"),
            ("quantization", "TEXT NOT NULL DEFAULT ''"),
            ("model_size_bytes", "INTEGER NOT NULL DEFAULT 0"),
        ] {
            if !have_bench.iter().any(|c| c == name) {
                conn.execute(&format!("ALTER TABLE benchmark_results ADD COLUMN {name} {ddl}"), [])?;
            }
        }
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Option<String> {
        self.conn()
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn().execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            rusqlite::params![key, value],
        )?;
        Ok(())
    }

    pub fn delete_setting(&self, key: &str) -> Result<()> {
        self.conn().execute(
            "DELETE FROM settings WHERE key = ?1",
            rusqlite::params![key],
        )?;
        Ok(())
    }
}
