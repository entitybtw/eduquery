//! Пользовательские столбцы таблицы учеников: шаблоны, CRUD и значения по ученикам.

use anyhow::{bail, Result};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::db::Db;
use crate::labels;
use crate::server::AppState;

#[derive(Debug, Clone, Serialize)]
pub struct CustomColumn {
    pub id: i64,
    pub key: String,
    pub title: String,
    pub kind: String,
    pub options: Vec<String>,
    pub default_value: String,
    pub position: i64,
    pub show_in_table: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ColumnReq {
    pub title: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub options: Option<Vec<String>>,
    #[serde(default)]
    pub default_value: Option<String>,
    #[serde(default)]
    pub show_in_table: Option<bool>,
    #[serde(default)]
    pub position: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ColumnPatch {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub options: Option<Vec<String>>,
    #[serde(default)]
    pub default_value: Option<String>,
    #[serde(default)]
    pub show_in_table: Option<bool>,
    #[serde(default)]
    pub position: Option<i64>,
}

fn normalize_kind(kind: Option<&str>) -> String {
    match kind.unwrap_or("text").trim().to_lowercase().as_str() {
        "number" | "число" => "number".into(),
        "date" | "дата" => "date".into(),
        "select" | "список" | "choice" => "select".into(),
        _ => "text".into(),
    }
}

fn parse_options(raw: &str) -> Vec<String> {
    raw.split([',', ';', '\n'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn join_options(options: &[String]) -> String {
    options
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(",")
}

fn translit(s: &str) -> String {
    const MAP: &[(char, &str)] = &[
        ('а', "a"), ('б', "b"), ('в', "v"), ('г', "g"), ('д', "d"), ('е', "e"), ('ё', "e"),
        ('ж', "zh"), ('з', "z"), ('и', "i"), ('й', "y"), ('к', "k"), ('л', "l"), ('м', "m"),
        ('н', "n"), ('о', "o"), ('п', "p"), ('р', "r"), ('с', "s"), ('т', "t"), ('у', "u"),
        ('ф', "f"), ('х', "h"), ('ц', "c"), ('ч', "ch"), ('ш', "sh"), ('щ', "sch"), ('ъ', ""),
        ('ы', "y"), ('ь', ""), ('э', "e"), ('ю', "yu"), ('я', "ya"),
    ];
    let mut out = String::new();
    let mut last_us = true;
    for ch in s.trim().to_lowercase().chars() {
        if let Some((_, rep)) = MAP.iter().find(|(c, _)| *c == ch) {
            for c in rep.chars() {
                out.push(c);
                last_us = false;
            }
        } else if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_us = false;
        } else if !last_us {
            out.push('_');
            last_us = true;
        }
    }
    let key = out.trim_matches('_').to_string();
    if key.is_empty() { "col".into() } else { key }
}

fn unique_key(conn: &Connection, title: &str) -> Result<String> {
    let base = translit(title);
    let mut key = base.clone();
    let mut n = 2;
    loop {
        let exists: Option<i64> = conn
            .query_row("SELECT id FROM custom_columns WHERE key = ?1", params![key], |r| r.get(0))
            .optional()?;
        if exists.is_none() {
            return Ok(key);
        }
        key = format!("{base}_{n}");
        n += 1;
    }
}

fn row_to_column(r: &rusqlite::Row<'_>) -> rusqlite::Result<CustomColumn> {
    let options_raw: String = r.get(4)?;
    let show: i64 = r.get(7)?;
    Ok(CustomColumn {
        id: r.get(0)?,
        key: r.get(1)?,
        title: r.get(2)?,
        kind: r.get(3)?,
        options: parse_options(&options_raw),
        default_value: r.get(5)?,
        position: r.get(6)?,
        show_in_table: show != 0,
    })
}

const COL_SELECT: &str = "SELECT id, key, title, kind, options, default_value, position, show_in_table
                          FROM custom_columns";

pub fn list_columns_conn(conn: &Connection) -> Result<Vec<CustomColumn>> {
    let mut stmt = conn.prepare(&format!("{COL_SELECT} ORDER BY position ASC, id ASC"))?;
    let rows = stmt.query_map([], row_to_column)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn list_columns(db: &Db) -> Result<Vec<CustomColumn>> {
    let conn = db.conn();
    list_columns_conn(&conn)
}

pub fn create_column_conn(
    conn: &Connection,
    title: &str,
    kind: Option<&str>,
    options: Option<Vec<String>>,
    default_value: Option<&str>,
    show_in_table: Option<bool>,
    position: Option<i64>,
) -> Result<CustomColumn> {
    let title = title.trim();
    if title.is_empty() {
        bail!("название столбца не может быть пустым");
    }
    if title.chars().count() > 80 {
        bail!("название столбца слишком длинное (максимум 80 символов)");
    }
    let key = unique_key(conn, title)?;
    let kind = normalize_kind(kind);
    let options_raw = join_options(&options.unwrap_or_default());
    let default_value = default_value.unwrap_or("").trim().to_string();
    let show = show_in_table.unwrap_or(true) as i64;
    let position = match position {
        Some(p) => p,
        None => conn.query_row("SELECT COALESCE(MAX(position), 0) + 1 FROM custom_columns", [], |r| r.get(0))?,
    };
    conn.execute(
        "INSERT INTO custom_columns(key, title, kind, options, default_value, position, show_in_table)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![key, title, kind, options_raw, default_value, position, show],
    )?;
    let id = conn.last_insert_rowid();
    get_column_conn(conn, id)?.ok_or_else(|| anyhow::anyhow!("столбец не найден после создания"))
}

pub fn get_column_conn(conn: &Connection, id: i64) -> Result<Option<CustomColumn>> {
    Ok(conn
        .query_row(&format!("{COL_SELECT} WHERE id = ?1"), params![id], row_to_column)
        .optional()?)
}

pub fn update_column_conn(conn: &Connection, id: i64, patch: &ColumnPatch) -> Result<Option<CustomColumn>> {
    let Some(mut col) = get_column_conn(conn, id)? else {
        return Ok(None);
    };
    if let Some(t) = &patch.title {
        let t = t.trim();
        if t.is_empty() {
            bail!("название столбца не может быть пустым");
        }
        if t.chars().count() > 80 {
            bail!("название столбца слишком длинное (максимум 80 символов)");
        }
        col.title = t.to_string();
    }
    if let Some(k) = &patch.kind {
        col.kind = normalize_kind(Some(k));
    }
    if let Some(o) = &patch.options {
        col.options = o.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    }
    if let Some(v) = &patch.default_value {
        col.default_value = v.trim().to_string();
    }
    if let Some(s) = patch.show_in_table {
        col.show_in_table = s;
    }
    if let Some(p) = patch.position {
        col.position = p;
    }
    conn.execute(
        "UPDATE custom_columns SET title=?2, kind=?3, options=?4, default_value=?5,
                                   position=?6, show_in_table=?7 WHERE id=?1",
        params![
            id,
            col.title,
            col.kind,
            join_options(&col.options),
            col.default_value,
            col.position,
            col.show_in_table as i64
        ],
    )?;
    Ok(Some(col))
}

pub fn delete_column(db: &Db, id: i64) -> Result<bool> {
    let conn = db.conn();
    Ok(conn.execute("DELETE FROM custom_columns WHERE id = ?1", params![id])? > 0)
}

fn template_defs(id: &str) -> Option<Vec<(&'static str, &'static str, &'static [&'static str], &'static str)>> {
    match id {
        "default" => Some(vec![
            ("Классный руководитель", "text", &[], ""),
            ("Кружки и секции", "text", &[], ""),
            ("Примечание", "text", &[], ""),
        ]),
        "portfolio" => Some(vec![
            ("Грамоты и награды", "text", &[], ""),
            ("Олимпиады и конкурсы", "text", &[], ""),
            ("Проекты", "text", &[], ""),
            ("Волонтёрство", "text", &[], ""),
        ]),
        "contacts" => Some(vec![
            ("Телефон родителя", "text", &[], ""),
            ("Классный руководитель", "text", &[], ""),
            ("Дата зачисления", "date", &[], ""),
        ]),
        _ => None,
    }
}

pub fn templates() -> Value {
    let meta = [
        ("default", "Базовый шаблон для завуча"),
        ("portfolio", "Портфолио и достижения"),
        ("contacts", "Контакты и класс"),
    ];
    let mut out = Vec::new();
    for (id, name) in meta {
        let cols: Vec<Value> = template_defs(id)
            .unwrap_or_default()
            .into_iter()
            .map(|(title, kind, options, default_value)| {
                json!({
                    "title": title,
                    "kind": kind,
                    "options": options,
                    "default_value": default_value
                })
            })
            .collect();
        out.push(json!({"id": id, "name": name, "columns": cols}));
    }
    Value::Array(out)
}

fn apply_template_conn(conn: &Connection, name: &str) -> Result<Vec<CustomColumn>> {
    let defs = template_defs(name)
        .ok_or_else(|| anyhow::anyhow!("неизвестный шаблон столбцов: {name}"))?;
    let existing = list_columns_conn(conn)?;
    let mut added = Vec::new();
    for (title, kind, options, default_value) in defs {
        if existing.iter().any(|c| c.title.to_lowercase() == title.to_lowercase()) {
            continue;
        }
        let opts: Vec<String> = options.iter().map(|s| s.to_string()).collect();
        added.push(create_column_conn(conn, title, Some(kind), Some(opts), Some(default_value), Some(true), None)?);
    }
    Ok(added)
}

pub fn apply_template(db: &Db, name: &str) -> Result<Vec<CustomColumn>> {
    let conn = db.conn();
    apply_template_conn(&conn, name)
}

/// При первом запуске создаёт базовый набор столбцов, чтобы таблица сразу была полезной.
pub fn ensure_default(db: &Db) -> Result<()> {
    if db.get_setting("custom_columns_seeded").as_deref() == Some("1") {
        return Ok(());
    }
    let conn = db.conn();
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM custom_columns", [], |r| r.get(0))?;
    if count == 0 {
        apply_template_conn(&conn, "default")?;
    }
    conn.execute(
        "INSERT INTO settings(key, value) VALUES ('custom_columns_seeded', '1')
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [],
    )?;
    Ok(())
}

pub fn values_for_student_conn(conn: &Connection, student_id: i64) -> Result<BTreeMap<String, String>> {
    let mut stmt = conn.prepare(
        "SELECT c.key, v.value FROM student_custom_values v
         JOIN custom_columns c ON c.id = v.column_id
         WHERE v.student_id = ?1 AND v.value <> '' ORDER BY c.position, c.id",
    )?;
    let rows = stmt.query_map(params![student_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = BTreeMap::new();
    for row in rows {
        let (k, v) = row?;
        out.insert(k, v);
    }
    Ok(out)
}

pub fn all_values_conn(conn: &Connection) -> Result<HashMap<i64, BTreeMap<String, String>>> {
    let mut stmt = conn.prepare(
        "SELECT v.student_id, c.key, v.value FROM student_custom_values v
         JOIN custom_columns c ON c.id = v.column_id WHERE v.value <> ''",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
    let mut out: HashMap<i64, BTreeMap<String, String>> = HashMap::new();
    for row in rows {
        let (sid, key, value) = row?;
        out.entry(sid).or_default().insert(key, value);
    }
    Ok(out)
}

pub fn set_values_conn(conn: &Connection, student_id: i64, values: &HashMap<String, String>) -> Result<()> {
    let cols = list_columns_conn(conn)?;
    let by_key: HashMap<&str, i64> = cols.iter().map(|c| (c.key.as_str(), c.id)).collect();
    for (key, value) in values {
        let Some(column_id) = by_key.get(key.as_str()) else { continue };
        let value = value.trim();
        if value.is_empty() {
            conn.execute(
                "DELETE FROM student_custom_values WHERE student_id = ?1 AND column_id = ?2",
                params![student_id, column_id],
            )?;
        } else {
            conn.execute(
                "INSERT INTO student_custom_values(student_id, column_id, value, updated_at)
                 VALUES (?1, ?2, ?3, datetime('now'))
                 ON CONFLICT(student_id, column_id)
                 DO UPDATE SET value = excluded.value, updated_at = datetime('now')",
                params![student_id, column_id, value],
            )?;
        }
    }
    Ok(())
}

pub fn set_values(db: &Db, student_id: i64, values: &HashMap<String, String>) -> Result<()> {
    if values.is_empty() {
        return Ok(());
    }
    let conn = db.conn();
    set_values_conn(&conn, student_id, values)
}

pub fn apply_defaults_conn(conn: &Connection, student_id: i64) -> Result<()> {
    let cols = list_columns_conn(conn)?;
    for col in cols {
        if col.default_value.trim().is_empty() {
            continue;
        }
        conn.execute(
            "INSERT INTO student_custom_values(student_id, column_id, value)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(student_id, column_id) DO NOTHING",
            params![student_id, col.id, col.default_value.trim()],
        )?;
    }
    Ok(())
}

// ─────────────────────────────── HTTP API ───────────────────────────────

fn err(msg: impl AsRef<str>, code: StatusCode) -> Response {
    (code, Json(json!({"error": msg.as_ref()}))).into_response()
}

pub async fn list_handler(State(state): State<Arc<AppState>>) -> Response {
    match list_columns(&state.db) {
        Ok(columns) => Json(json!({"columns": columns, "templates": templates()})).into_response(),
        Err(e) => err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    }
}

pub async fn create_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ColumnReq>,
) -> Response {
    let conn = state.db.conn();
    match create_column_conn(
        &conn,
        &req.title,
        req.kind.as_deref(),
        req.options,
        req.default_value.as_deref(),
        req.show_in_table,
        req.position,
    ) {
        Ok(col) => Json(json!({"status": "ok", "column": col})).into_response(),
        Err(e) => err(e.to_string(), StatusCode::BAD_REQUEST),
    }
}

pub async fn update_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Json(patch): Json<ColumnPatch>,
) -> Response {
    let conn = state.db.conn();
    match update_column_conn(&conn, id, &patch) {
        Ok(Some(col)) => Json(json!({"status": "ok", "column": col})).into_response(),
        Ok(None) => err("столбец не найден", StatusCode::NOT_FOUND),
        Err(e) => err(e.to_string(), StatusCode::BAD_REQUEST),
    }
}

pub async fn delete_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
) -> Response {
    match delete_column(&state.db, id) {
        Ok(true) => Json(json!({"status": "ok"})).into_response(),
        Ok(false) => err("столбец не найден", StatusCode::NOT_FOUND),
        Err(e) => err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    }
}

#[derive(Deserialize)]
pub struct ApplyTemplateReq {
    #[serde(default = "default_template")]
    pub template: String,
}

fn default_template() -> String {
    "default".into()
}

pub async fn apply_template_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ApplyTemplateReq>,
) -> Response {
    match apply_template(&state.db, &req.template) {
        Ok(added) => Json(json!({"status": "ok", "added": added, "columns": list_columns(&state.db).unwrap_or_default()})).into_response(),
        Err(e) => err(e.to_string(), StatusCode::BAD_REQUEST),
    }
}

/// Заголовок колонки для CSV/импорта → ключ пользовательского столбца.
pub fn map_headers_to_keys(db: &Db, map: &serde_json::Map<String, Value>) -> Result<HashMap<String, String>> {
    let cols = list_columns(db)?;
    let mut out = HashMap::new();
    for c in cols {
        let title_norm = labels::norm_header(&c.title);
        let key_norm = labels::norm_header(&c.key);
        let val = map
            .get(&title_norm)
            .or_else(|| map.get(&key_norm))
            .and_then(value_to_string);
        if let Some(v) = val {
            if !v.trim().is_empty() {
                out.insert(c.key, v);
            }
        }
    }
    Ok(out)
}

fn value_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}
