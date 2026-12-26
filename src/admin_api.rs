//! API управления: пользователи, экспорт таблиц, установка движка.

use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

use crate::columns;
use crate::server::AppState;
use crate::students;
use crate::users::{self, NewUser, User, UserPatch};

fn err(msg: impl AsRef<str>, code: StatusCode) -> Response {
    (code, Json(json!({"error": msg.as_ref()}))).into_response()
}

// ─────────────────────────────── пользователи ───────────────────────────────

pub async fn list_users(State(state): State<Arc<AppState>>) -> Response {
    match users::list(&state.db) {
        Ok(list) => Json(json!({"users": list, "all_perms": users::ALL_PERMS})).into_response(),
        Err(e) => err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    }
}

#[derive(Deserialize)]
pub struct CreateUserReq {
    username: String,
    password: String,
    #[serde(default = "default_role")]
    role: String,
    #[serde(default)]
    perms: Option<Vec<String>>,
    #[serde(default)]
    daily_limit: i64,
    #[serde(default)]
    hourly_limit: i64,
}

fn default_role() -> String {
    "user".into()
}

pub async fn create_user(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CreateUserReq>,
) -> Response {
    let perms = req
        .perms
        .unwrap_or_else(|| users::DEFAULT_PERMS.iter().map(|s| s.to_string()).collect());
    let nu = NewUser {
        username: req.username,
        password: req.password,
        role: req.role,
        perms,
        daily_limit: req.daily_limit,
        hourly_limit: req.hourly_limit,
    };
    match users::create(&state.db, nu) {
        Ok(id) => Json(json!({"status": "ok", "id": id})).into_response(),
        Err(e) => err(e.to_string(), StatusCode::BAD_REQUEST),
    }
}

#[derive(Deserialize)]
pub struct UpdateUserReq {
    role: Option<String>,
    perms: Option<Vec<String>>,
    daily_limit: Option<i64>,
    hourly_limit: Option<i64>,
    active: Option<bool>,
    password: Option<String>,
}

pub async fn update_user(
    State(state): State<Arc<AppState>>,
    Extension(me): Extension<User>,
    Path(id): Path<i64>,
    Json(req): Json<UpdateUserReq>,
) -> Response {
    if id == me.id && (req.active == Some(false) || req.role.as_deref().map(|r| r != "admin").unwrap_or(false)) {
        return err("нельзя отключить или понизить самого себя", StatusCode::BAD_REQUEST);
    }
    let patch = UserPatch {
        role: req.role,
        perms: req.perms,
        daily_limit: req.daily_limit,
        hourly_limit: req.hourly_limit,
        active: req.active,
        password: req.password.filter(|p| !p.is_empty()),
    };
    match users::update(&state.db, id, patch) {
        Ok(()) => Json(json!({"status": "ok"})).into_response(),
        Err(e) => err(e.to_string(), StatusCode::BAD_REQUEST),
    }
}

pub async fn delete_user(
    State(state): State<Arc<AppState>>,
    Extension(me): Extension<User>,
    Path(id): Path<i64>,
) -> Response {
    if id == me.id {
        return err("нельзя удалить самого себя", StatusCode::BAD_REQUEST);
    }
    match users::delete(&state.db, id) {
        Ok(()) => Json(json!({"status": "ok"})).into_response(),
        Err(e) => err(e.to_string(), StatusCode::BAD_REQUEST),
    }
}

#[derive(Deserialize)]
pub struct PasswordReq {
    old_password: String,
    new_password: String,
}

pub async fn change_my_password(
    State(state): State<Arc<AppState>>,
    Extension(me): Extension<User>,
    Json(req): Json<PasswordReq>,
) -> Response {
    if me.id == 0 {
        return err("в анонимном режиме пароля нет", StatusCode::BAD_REQUEST);
    }
    match users::change_password(&state.db, &me, &req.old_password, &req.new_password) {
        Ok(()) => Json(json!({"status": "ok"})).into_response(),
        Err(e) => err(e.to_string(), StatusCode::BAD_REQUEST),
    }
}

// ─────────────────────────────── экспорт CSV ───────────────────────────────

pub(crate) fn csv_response(filename: &str, rows: Vec<Vec<String>>) -> Response {
    let mut wtr = csv::Writer::from_writer(Vec::new());
    for r in &rows {
        let _ = wtr.write_record(r);
    }
    let body = wtr.into_inner().unwrap_or_default();
    // BOM, чтобы Excel правильно открыл UTF-8.
    let mut out = vec![0xEF, 0xBB, 0xBF];
    out.extend_from_slice(&body);
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M");
    let encoded: String = format!("{filename}-{stamp}.csv")
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b == b'-' || b == b'.' { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect();
    let disp = format!("attachment; filename*=UTF-8''{encoded}");
    let mut resp = (StatusCode::OK, out).into_response();
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/csv; charset=utf-8"));
    if let Ok(v) = HeaderValue::from_str(&disp) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    resp
}

fn opt<T: ToString>(v: Option<T>) -> String {
    v.map(|x| x.to_string()).unwrap_or_default()
}

/// Число без лишних нулей: 8.5, 100.
fn num(v: Option<f64>) -> String {
    match v {
        Some(x) if (x - x.round()).abs() < 1e-9 => format!("{}", x.round() as i64),
        Some(x) => format!("{x:.2}").trim_end_matches('0').trim_end_matches('.').to_string(),
        None => String::new(),
    }
}

/// «2026-09-14 00:00:00» → «2026-09-14»; со временем — «2026-09-14 10:30».
fn date_out(s: &str) -> String {
    match s.strip_suffix(" 00:00:00") {
        Some(d) => d.to_string(),
        None => s.chars().take(16).collect(),
    }
}

fn header(cols: &[&str]) -> Vec<String> {
    cols.iter().map(|s| s.to_string()).collect()
}

#[derive(Deserialize)]
pub struct ExportQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    group: String,
    #[serde(default)]
    sort: String,
}

/// Текущая таблица учеников (с учётом поиска/фильтра/сортировки).
pub async fn export_students(
    State(state): State<Arc<AppState>>,
    Query(q): Query<ExportQuery>,
) -> Response {
    let list = match students::list_students(&state.db, &q.q, &q.group, &q.sort) {
        Ok(l) => l,
        Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    };
    let cols = columns::list_columns(&state.db).unwrap_or_default();
    let mut head: Vec<String> = header(&[
        "ID ученика", "ФИО", "Класс", "Группы по предметам", "Эл. почта", "Дата рождения", "Адрес", "Семья", "Школа",
        "Курс", "Записей", "Средний балл",
        "Успеваемость, %", "Средняя оценка", "Пропущено уроков", "Из них без уважит. причины",
        "Записей в портфолио", "Поощрений", "Замечаний и нарушений", "Питался, % дней",
        "Время, мин", "Последняя активность",
    ]);
    for c in &cols {
        head.push(c.title.clone());
    }
    let mut rows = vec![head];
    for s in list {
        let mut row = vec![
            s.external_id,
            s.full_name,
            s.group_name,
            students::format_subject_groups(&s.subject_groups),
            s.email,
            s.birth_date,
            s.address,
            s.family,
            s.school,
            opt(s.grade),
            s.activities.to_string(),
            num(s.avg_score),
            num(s.avg_ratio.map(|v| (v * 1000.0).round() / 10.0)),
            num(s.avg_grade),
            s.absences.to_string(),
            s.absences_unexcused.to_string(),
            s.portfolio.to_string(),
            s.praises.to_string(),
            s.remarks.to_string(),
            if s.meals > 0 { num(Some((s.meals_eaten as f64 / s.meals as f64 * 1000.0).round() / 10.0)) } else { String::new() },
            num(s.total_minutes.map(|v| v.round())),
            s.last_activity.map(|d| date_out(&d)).unwrap_or_default(),
        ];
        for c in &cols {
            row.push(s.custom.get(&c.key).cloned().unwrap_or_default());
        }
        rows.push(row);
    }
    csv_response("ученики", rows)
}

/// Колонки «записей» — те же, что принимает импорт, поэтому файл можно загрузить обратно.
const RECORD_COLUMNS: &[&str] = &[
    "ID ученика", "ФИО", "Класс", "Эл. почта", "Тип записи", "Предмет", "Название", "Дата",
    "Балл", "Макс. балл", "Оценка", "Статус", "Время, мин", "Пропущено уроков",
    "Причина пропуска", "Уважительная", "Категория", "Уровень / оплата", "Комментарий",
    "Группы по предметам",
];

/// Все записи (работы, оценки, пропуски, портфолио, поведение, питание).
pub async fn export_activities(
    State(state): State<Arc<AppState>>,
    Query(q): Query<ExportQuery>,
) -> Response {
    let mut sql = String::from(
        "SELECT s.external_id, s.full_name, s.group_name, s.email, a.kind, a.subject, a.title,
                a.occurred_at, a.score, a.max_score, a.grade, a.status, a.duration_min, a.amount,
                a.reason, a.category, a.level, a.comment,
                COALESCE((SELECT group_concat(sg.subject || ': ' || sg.group_name, '; ')
                          FROM student_groups sg WHERE sg.student_id = s.id), '')
         FROM activities a JOIN students s ON s.id = a.student_id WHERE 1=1",
    );
    let mut args: Vec<String> = Vec::new();
    if !q.q.is_empty() {
        sql.push_str(
            " AND (s.full_name LIKE ? OR s.external_id LIKE ? OR s.group_name LIKE ? \
               OR EXISTS (SELECT 1 FROM student_groups sg WHERE sg.student_id = s.id \
                          AND (sg.subject LIKE ? OR sg.group_name LIKE ?)))",
        );
        let like = format!("%{}%", q.q);
        args.extend([like.clone(), like.clone(), like.clone(), like.clone(), like]);
    }
    if !q.group.is_empty() {
        sql.push_str(" AND s.group_name = ?");
        args.push(q.group.clone());
    }
    sql.push_str(" ORDER BY s.id, a.occurred_at");

    let conn = state.db.conn();
    let mut stmt = match conn.prepare(&sql) {
        Ok(s) => s,
        Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    };
    let mapped = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
        let kind: String = r.get(4)?;
        let status: String = r.get(11)?;
        let is_absence = kind == "absence";
        Ok(vec![
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            crate::labels::kind_ru(&kind).to_string(),
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
            date_out(&r.get::<_, String>(7)?),
            num(r.get::<_, Option<f64>>(8)?),
            num(r.get::<_, Option<f64>>(9)?),
            opt(r.get::<_, Option<i64>>(10)?),
            if is_absence || kind == "portfolio" || kind == "behavior" || kind == "grade" && status == "done" {
                String::new()
            } else {
                crate::labels::status_ru(&status).to_string()
            },
            num(r.get::<_, Option<f64>>(12)?),
            if is_absence { num(Some(r.get::<_, f64>(13)?)) } else { String::new() },
            r.get::<_, String>(14)?,
            if is_absence { crate::labels::yes_no(status == "excused").to_string() } else { String::new() },
            r.get::<_, String>(15)?,
            r.get::<_, String>(16)?,
            r.get::<_, String>(17)?,
            r.get::<_, String>(18)?,
        ])
    });
    let mut rows = vec![header(RECORD_COLUMNS)];
    match mapped {
        Ok(it) => rows.extend(it.filter_map(|r| r.ok())),
        Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    }
    csv_response("записи", rows)
}

/// Пустой шаблон для импорта с примерами каждого типа записи.
pub async fn import_template(State(state): State<Arc<AppState>>) -> Response {
    let cols = columns::list_columns(&state.db).unwrap_or_default();
    let mut head: Vec<String> = RECORD_COLUMNS.iter().map(|s| s.to_string()).collect();
    head.push("Школа".to_string());
    for c in &cols {
        head.push(c.title.clone());
    }
    let r = |v: &[&str]| -> Vec<String> {
        let mut row: Vec<String> = v.iter().map(|s| s.to_string()).collect();
        row.push("Английский язык: Группа 1".to_string());
        row.push("МБОУ «Школа № 12 г. Примерска»".to_string());
        for _ in &cols {
            row.push(String::new());
        }
        row
    };
    let rows = vec![
        head,
        r(&["1001", "Иванов Иван", "7А", "", "Домашняя работа", "Математика", "Дроби, упр. 12", "2026-09-14", "8", "10", "", "выполнено вовремя", "35", "", "", "", "", "", ""]),
        r(&["1001", "Иванов Иван", "7А", "", "Контрольная работа", "Алгебра", "Контрольная №1", "2026-09-20", "17", "20", "", "выполнено вовремя", "40", "", "", "", "", "", ""]),
        r(&["1001", "Иванов Иван", "7А", "", "Оценка", "Математика", "", "2026-09-21", "", "", "5", "", "", "", "", "", "", "", ""]),
        r(&["1001", "Иванов Иван", "7А", "", "Пропуск", "Физика", "", "2026-09-22", "", "", "", "", "", "2", "Болезнь", "да", "", "", "Справка от врача"]),
        r(&["1001", "Иванов Иван", "7А", "", "Пропуск", "", "", "2026-09-25", "", "", "", "", "", "1", "Без уважительной причины", "нет", "", "", ""]),
        r(&["1001", "Иванов Иван", "7А", "", "Портфолио", "", "Олимпиада по математике, призёр", "2026-10-05", "", "", "", "", "", "", "", "", "Грамота", "Региональный", "2 место"]),
        r(&["1001", "Иванов Иван", "7А", "", "Поведение", "", "", "2026-10-07", "", "", "", "", "", "", "", "", "Замечание", "", "Разговаривал на уроке"]),
        r(&["1001", "Иванов Иван", "7А", "", "Поведение", "", "", "2026-10-10", "", "", "", "", "", "", "", "", "Поощрение", "", "Помог с оформлением класса"]),
        r(&["1001", "Иванов Иван", "7А", "", "Питание", "", "", "2026-10-11", "", "", "", "питался", "", "", "", "", "Обед", "Льготное", ""]),
    ];
    csv_response("шаблон-импорта", rows)
}

/// История ИИ-анализов.
pub async fn export_analyses(State(state): State<Arc<AppState>>) -> Response {
    let conn = state.db.conn();
    let mut stmt = match conn.prepare(
        "SELECT a.id, s.external_id, s.full_name, a.model_id, a.created_at, a.prompt, a.answer
         FROM analyses a JOIN students s ON s.id = a.student_id ORDER BY a.id",
    ) {
        Ok(s) => s,
        Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    };
    let mapped = stmt.query_map([], |r| {
        Ok(vec![
            r.get::<_, i64>(0)?.to_string(),
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
        ])
    });
    let mut rows = vec![header(&["№", "ID ученика", "ФИО", "Модель", "Дата", "Запрос", "Ответ ИИ"])];
    match mapped {
        Ok(it) => rows.extend(it.filter_map(|r| r.ok())),
        Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    }
    csv_response("анализы", rows)
}

// ─────────────────────────────── экспорт документов и фото ───────────────────────────────

#[derive(Deserialize)]
pub struct DocumentQuery {
    #[serde(default)]
    student_id: Option<i64>,
    #[serde(default)]
    q: String,
    #[serde(default)]
    group: String,
}

fn document_filter(dq: &DocumentQuery, sql: &mut String, args: &mut Vec<rusqlite::types::Value>) {
    if let Some(sid) = dq.student_id {
        sql.push_str(" AND s.student_id = ?");
        args.push(rusqlite::types::Value::Integer(sid));
    }
    let q = dq.q.trim();
    if !q.is_empty() {
        sql.push_str(
            " AND (st.full_name LIKE ? OR s.original_filename LIKE ? OR s.ocr_text LIKE ? OR s.fields_json LIKE ?)",
        );
        let like = format!("%{q}%");
        for _ in 0..4 {
            args.push(rusqlite::types::Value::Text(like.clone()));
        }
    }
    let group = dq.group.trim();
    if !group.is_empty() {
        sql.push_str(" AND st.group_name = ?");
        args.push(rusqlite::types::Value::Text(group.to_string()));
    }
}

/// Таблица документов, распознанных из фото (отдельно от фотографий).
pub async fn export_documents(
    State(state): State<Arc<AppState>>,
    Query(dq): Query<DocumentQuery>,
) -> Response {
    let mut sql = String::from(
        "SELECT s.id, s.created_at, s.original_filename, s.ocr_text, s.fields_json,
                s.student_id, st.full_name, st.group_name, s.applied, s.auto_applied,
                s.applied_activity_id, s.status, s.error, s.last_model_id,
                CASE WHEN s.image_path <> '' THEN 1 ELSE 0 END,
                CASE WHEN EXISTS(SELECT 1 FROM ocr_model_results r WHERE r.scan_id = s.id AND r.used_vision = 1) THEN 1 ELSE 0 END
         FROM ocr_scans s LEFT JOIN students st ON st.id = s.student_id WHERE 1=1",
    );
    let mut args: Vec<rusqlite::types::Value> = Vec::new();
    document_filter(&dq, &mut sql, &mut args);
    sql.push_str(" ORDER BY s.id");

    let conn = state.db.conn();
    let mut stmt = match conn.prepare(&sql) {
        Ok(s) => s,
        Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    };
    let mapped = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
        let ocr_text: String = r.get(3)?;
        let fields_raw: String = r.get(4)?;
        let fields: Value = serde_json::from_str(&fields_raw).unwrap_or_else(|_| json!({}));
        let text_of = |key: &str| -> String {
            fields
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let model_id: String = r.get(13)?;
        let model_name = crate::models::catalog_entry(&model_id)
            .map(|c| c.name.to_string())
            .unwrap_or_else(|| model_id.clone());
        let recognized = {
            let t = text_of("recognized_text");
            if t.is_empty() { ocr_text.clone() } else { t }
        };
        let applied: i64 = r.get(8)?;
        Ok(vec![
            r.get::<_, i64>(0)?.to_string(),
            date_out(&r.get::<_, String>(1)?),
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(6)?.unwrap_or_default(),
            opt(r.get::<_, Option<i64>>(5)?),
            r.get::<_, Option<String>>(7)?.unwrap_or_default(),
            text_of("doc_type"),
            text_of("title"),
            text_of("summary"),
            text_of("level"),
            text_of("result"),
            text_of("subject"),
            text_of("date"),
            text_of("school"),
            text_of("group_name"),
            recognized,
            ocr_text,
            model_name,
            if r.get::<_, i64>(15)? != 0 { "да" } else { "" }.to_string(),
            if applied != 0 { "да" } else { "нет" }.to_string(),
            if r.get::<_, i64>(9)? != 0 { "да" } else { "нет" }.to_string(),
            opt(r.get::<_, Option<i64>>(10)?),
            r.get::<_, String>(11)?,
            r.get::<_, String>(12)?,
            if r.get::<_, i64>(14)? != 0 { "да" } else { "" }.to_string(),
        ])
    });
    let mut rows = vec![header(&[
        "№ скана",
        "Дата",
        "Файл",
        "Ученик",
        "ID ученика",
        "Класс",
        "Тип документа",
        "Название",
        "Сводка",
        "Уровень",
        "Результат",
        "Предмет",
        "Дата документа",
        "Школа",
        "Класс из документа",
        "Распознанный текст",
        "OCR-текст",
        "Модель",
        "Vision-модель",
        "Применён",
        "Автоприменение",
        "Запись портфолио",
        "Статус",
        "Ошибка",
        "Есть фото",
    ])];
    match mapped {
        Ok(it) => rows.extend(it.filter_map(|r| r.ok())),
        Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    }
    csv_response("документы", rows)
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = if crc & 1 != 0 { 0xEDB8_8320 } else { 0 };
            crc = (crc >> 1) ^ mask;
        }
    }
    !crc
}

fn dos_datetime() -> (u16, u16) {
    use chrono::{Datelike, Timelike};
    let now = chrono::Local::now();
    let time = ((now.hour() as u16) << 11) | ((now.minute() as u16) << 5) | ((now.second() as u16) / 2);
    let year = now.year().clamp(1980, 2107) as u16;
    let date = ((year - 1980) << 9) | ((now.month() as u16) << 5) | (now.day() as u16);
    (time, date)
}

/// ZIP без сжатия (method=store) с CRC32 — достаточно для фотографий и не требует зависимостей.
pub(crate) fn build_zip_store(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    let (dos_time, dos_date) = dos_datetime();
    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let size = data.len() as u32;
        let offset = out.len() as u32;
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0x0800u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&dos_time.to_le_bytes());
        out.extend_from_slice(&dos_date.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0x0800u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&dos_time.to_le_bytes());
        central.extend_from_slice(&dos_date.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    let count = entries.len().min(u16::MAX as usize) as u16;
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn zip_file_name(scan_id: i64, original: &str, image_path: &str) -> String {
    let mut base: String = original
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    while base.starts_with('.') {
        base.remove(0);
    }
    if base.is_empty() {
        base = "document".into();
    }
    if !base.contains('.') {
        if let Some(ext) = std::path::Path::new(image_path)
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| !e.is_empty())
        {
            base.push('.');
            base.push_str(ext);
        }
    }
    format!("{scan_id:04}-{base}")
}

/// Архив фотографий документов (ZIP), с теми же фильтрами, что и таблица документов.
pub async fn export_ocr_images(
    State(state): State<Arc<AppState>>,
    Query(dq): Query<DocumentQuery>,
) -> Response {
    let mut sql = String::from(
        "SELECT s.id, s.original_filename, s.image_path, s.mime
         FROM ocr_scans s LEFT JOIN students st ON st.id = s.student_id
         WHERE s.image_path <> ''",
    );
    let mut args: Vec<rusqlite::types::Value> = Vec::new();
    document_filter(&dq, &mut sql, &mut args);
    sql.push_str(" ORDER BY s.id");

    let rows: Vec<(i64, String, String)> = {
        let conn = state.db.conn();
        let mut stmt = match conn.prepare(&sql) {
            Ok(s) => s,
            Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
        };
        let mapped = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        });
        match mapped {
            Ok(it) => it.filter_map(|r| r.ok()).collect(),
            Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
        }
    };

    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for (id, original, image_path) in rows {
        let path = if std::path::Path::new(&image_path).is_absolute() {
            std::path::PathBuf::from(&image_path)
        } else {
            state.data_dir.join(&image_path)
        };
        if let Ok(bytes) = std::fs::read(&path) {
            entries.push((zip_file_name(id, &original, &image_path), bytes));
        }
    }
    let body = build_zip_store(&entries);
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M");
    let raw = format!("фотографии-документов-{stamp}.zip");
    let encoded: String = raw
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b == b'-' || b == b'.' {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    let disp = format!("attachment; filename*=UTF-8''{encoded}");
    let mut resp = (StatusCode::OK, body).into_response();
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/zip"));
    if let Ok(v) = HeaderValue::from_str(&disp) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    resp
}

// ─────────────────────────────── статистика использования моделей ───────────────────────────────

pub async fn usage_stats(State(state): State<Arc<AppState>>) -> Response {
    let conn = state.db.conn();

    let overall = conn
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(CASE WHEN ok=1 THEN 1 ELSE 0 END),0),
                    COALESCE(SUM(CASE WHEN ok=0 THEN 1 ELSE 0 END),0),
                    COALESCE(SUM(prompt_tokens),0), COALESCE(SUM(completion_tokens),0),
                    AVG(CASE WHEN ok=1 THEN duration_ms END),
                    AVG(CASE WHEN ok=1 AND tokens_per_sec > 0 THEN tokens_per_sec END),
                    COALESCE(SUM(loop_detected),0), MAX(created_at)
             FROM usage_metrics",
            [],
            |r| {
                Ok(json!({
                    "calls": r.get::<_, i64>(0)?,
                    "ok": r.get::<_, i64>(1)?,
                    "errors": r.get::<_, i64>(2)?,
                    "prompt_tokens": r.get::<_, i64>(3)?,
                    "completion_tokens": r.get::<_, i64>(4)?,
                    "total_tokens": r.get::<_, i64>(3)? + r.get::<_, i64>(4)?,
                    "avg_duration_ms": r.get::<_, Option<f64>>(5)?,
                    "avg_tps": r.get::<_, Option<f64>>(6)?,
                    "loops": r.get::<_, i64>(7)?,
                    "last_at": r.get::<_, Option<String>>(8)?,
                }))
            },
        )
        .unwrap_or_else(|_| json!({}));

    let by_model: Vec<Value> = {
        let mut stmt = match conn.prepare(
            "SELECT model_id, COUNT(*), COALESCE(SUM(CASE WHEN ok=1 THEN 1 ELSE 0 END),0),
                    COALESCE(SUM(CASE WHEN ok=0 THEN 1 ELSE 0 END),0),
                    COALESCE(SUM(prompt_tokens),0), COALESCE(SUM(completion_tokens),0),
                    AVG(CASE WHEN ok=1 THEN duration_ms END),
                    AVG(CASE WHEN ok=1 AND tokens_per_sec > 0 THEN tokens_per_sec END),
                    COALESCE(SUM(loop_detected),0), MAX(created_at)
             FROM usage_metrics GROUP BY model_id ORDER BY COUNT(*) DESC, model_id",
        ) {
            Ok(s) => s,
            Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
        };
        let rows = stmt.query_map([], |r| {
            let model_id: String = r.get(0)?;
            let model_name = crate::models::catalog_entry(&model_id)
                .map(|c| c.name.to_string())
                .unwrap_or_else(|| model_id.clone());
            let prompt: i64 = r.get(4)?;
            let completion: i64 = r.get(5)?;
            Ok(json!({
                "model_id": model_id,
                "model_name": model_name,
                "calls": r.get::<_, i64>(1)?,
                "ok": r.get::<_, i64>(2)?,
                "errors": r.get::<_, i64>(3)?,
                "prompt_tokens": prompt,
                "completion_tokens": completion,
                "total_tokens": prompt + completion,
                "avg_duration_ms": r.get::<_, Option<f64>>(6)?,
                "avg_tps": r.get::<_, Option<f64>>(7)?,
                "loops": r.get::<_, i64>(8)?,
                "last_at": r.get::<_, Option<String>>(9)?,
            }))
        });
        match rows {
            Ok(it) => it.filter_map(|x| x.ok()).collect(),
            Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
        }
    };

    let by_source: Vec<Value> = {
        let mut stmt = match conn.prepare(
            "SELECT source, COUNT(*), COALESCE(SUM(CASE WHEN ok=1 THEN 1 ELSE 0 END),0),
                    COALESCE(SUM(CASE WHEN ok=0 THEN 1 ELSE 0 END),0),
                    COALESCE(SUM(prompt_tokens),0), COALESCE(SUM(completion_tokens),0),
                    AVG(CASE WHEN ok=1 THEN duration_ms END),
                    AVG(CASE WHEN ok=1 AND tokens_per_sec > 0 THEN tokens_per_sec END),
                    COALESCE(SUM(loop_detected),0), MAX(created_at)
             FROM usage_metrics GROUP BY source ORDER BY COUNT(*) DESC, source",
        ) {
            Ok(s) => s,
            Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
        };
        let rows = stmt.query_map([], |r| {
            let prompt: i64 = r.get(4)?;
            let completion: i64 = r.get(5)?;
            Ok(json!({
                "source": r.get::<_, String>(0)?,
                "calls": r.get::<_, i64>(1)?,
                "ok": r.get::<_, i64>(2)?,
                "errors": r.get::<_, i64>(3)?,
                "prompt_tokens": prompt,
                "completion_tokens": completion,
                "total_tokens": prompt + completion,
                "avg_duration_ms": r.get::<_, Option<f64>>(6)?,
                "avg_tps": r.get::<_, Option<f64>>(7)?,
                "loops": r.get::<_, i64>(8)?,
                "last_at": r.get::<_, Option<String>>(9)?,
            }))
        });
        match rows {
            Ok(it) => it.filter_map(|x| x.ok()).collect(),
            Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
        }
    };

    let by_pair: Vec<Value> = {
        let mut stmt = match conn.prepare(
            "SELECT model_id, source, COUNT(*), COALESCE(SUM(CASE WHEN ok=1 THEN 1 ELSE 0 END),0),
                    COALESCE(SUM(CASE WHEN ok=0 THEN 1 ELSE 0 END),0),
                    COALESCE(SUM(prompt_tokens),0), COALESCE(SUM(completion_tokens),0),
                    AVG(CASE WHEN ok=1 THEN duration_ms END),
                    AVG(CASE WHEN ok=1 AND tokens_per_sec > 0 THEN tokens_per_sec END),
                    COALESCE(SUM(loop_detected),0), MAX(created_at)
             FROM usage_metrics GROUP BY model_id, source ORDER BY COUNT(*) DESC, model_id, source",
        ) {
            Ok(s) => s,
            Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
        };
        let rows = stmt.query_map([], |r| {
            let model_id: String = r.get(0)?;
            let model_name = crate::models::catalog_entry(&model_id)
                .map(|c| c.name.to_string())
                .unwrap_or_else(|| model_id.clone());
            let prompt: i64 = r.get(5)?;
            let completion: i64 = r.get(6)?;
            Ok(json!({
                "model_id": model_id,
                "model_name": model_name,
                "source": r.get::<_, String>(1)?,
                "calls": r.get::<_, i64>(2)?,
                "ok": r.get::<_, i64>(3)?,
                "errors": r.get::<_, i64>(4)?,
                "prompt_tokens": prompt,
                "completion_tokens": completion,
                "total_tokens": prompt + completion,
                "avg_duration_ms": r.get::<_, Option<f64>>(7)?,
                "avg_tps": r.get::<_, Option<f64>>(8)?,
                "loops": r.get::<_, i64>(9)?,
                "last_at": r.get::<_, Option<String>>(10)?,
            }))
        });
        match rows {
            Ok(it) => it.filter_map(|x| x.ok()).collect(),
            Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
        }
    };

    let recent: Vec<Value> = {
        let mut stmt = match conn.prepare(
            "SELECT id, created_at, model_id, source, prompt_tokens, completion_tokens,
                    duration_ms, tokens_per_sec, loop_detected, ok, error
             FROM usage_metrics ORDER BY id DESC LIMIT 100",
        ) {
            Ok(s) => s,
            Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
        };
        let rows = stmt.query_map([], |r| {
            let model_id: String = r.get(2)?;
            let model_name = crate::models::catalog_entry(&model_id)
                .map(|c| c.name.to_string())
                .unwrap_or_else(|| model_id.clone());
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "created_at": r.get::<_, String>(1)?,
                "model_id": model_id,
                "model_name": model_name,
                "source": r.get::<_, String>(3)?,
                "prompt_tokens": r.get::<_, i64>(4)?,
                "completion_tokens": r.get::<_, i64>(5)?,
                "duration_ms": r.get::<_, i64>(6)?,
                "tokens_per_sec": r.get::<_, f64>(7)?,
                "loop_detected": r.get::<_, i64>(8)? != 0,
                "ok": r.get::<_, i64>(9)? != 0,
                "error": r.get::<_, String>(10)?,
            }))
        });
        match rows {
            Ok(it) => it.filter_map(|x| x.ok()).collect(),
            Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
        }
    };

    Json(json!({
        "overall": overall,
        "by_model": by_model,
        "by_source": by_source,
        "by_pair": by_pair,
        "recent": recent,
    }))
    .into_response()
}

// ─────────────────────────────── движок llama.cpp ───────────────────────────────

pub(crate) fn configured_variant(state: &AppState) -> (String, bool) {
    if let Some(v) = state.db.get_setting("engine_variant") {
        if !v.trim().is_empty() {
            return (
                crate::llm::normalize_engine_variant(&v),
                false,
            );
        }
    }
    (crate::llm::env_engine_variant(), true)
}

fn engine_variants() -> Value {
    json!([
        {"id": "cpu", "name": "CPU (стандартная сборка)", "hint": "только процессор, работает везде"},
        {"id": "vulkan", "name": "Vulkan (GPU)", "hint": "NVIDIA, AMD и Intel через Vulkan"},
        {"id": "cuda-12.8", "name": "CUDA 12.8 (NVIDIA)", "hint": "официальная сборка llama.cpp с CUDA 12.8"},
        {"id": "cuda-13.5", "name": "CUDA 13.5 (NVIDIA)", "hint": "официальная сборка llama.cpp с CUDA 13.5"},
        {"id": "rocm-10.0", "name": "ROCm 10.0 (AMD)", "hint": "официальная сборка llama.cpp для AMD ROCm"},
        {"id": "sycl-fp16", "name": "SYCL FP16 (Intel)", "hint": "официальная сборка llama.cpp для Intel SYCL"}
    ])
}

pub async fn engine_status(State(state): State<Arc<AppState>>) -> Response {
    let mut v = state.engine.install_status();
    let (variant, from_env) = configured_variant(&state);
    v["variant"] = json!(variant);
    v["variant_from_env"] = json!(from_env);
    v["variants"] = engine_variants();
    v["devices"] = json!(state.engine.devices());
    Json(v).into_response()
}

#[derive(Deserialize, Default)]
pub struct EngineSetVariantReq {
    variant: String,
}

pub async fn engine_set_variant(
    State(state): State<Arc<AppState>>,
    Json(req): Json<EngineSetVariantReq>,
) -> Response {
    let raw = req.variant.trim();
    if !raw.is_empty()
        && (raw.len() > 40
            || !raw
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
    {
        return err("некорректный вариант сборки движка", StatusCode::BAD_REQUEST);
    }
    let variant = crate::llm::normalize_engine_variant(raw);
    match state.db.set_setting("engine_variant", &variant) {
        Ok(()) => Json(json!({"status": "ok", "variant": variant})).into_response(),
        Err(e) => err(format!("ошибка сохранения: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    }
}

#[derive(Deserialize, Default)]
pub struct EngineInstallReq {
    #[serde(default)]
    variant: Option<String>,
    #[serde(default)]
    force: bool,
}

pub async fn engine_install(
    State(state): State<Arc<AppState>>,
    body: Bytes,
) -> Response {
    let req: EngineInstallReq = if body.is_empty() {
        EngineInstallReq::default()
    } else {
        match serde_json::from_slice(&body) {
            Ok(r) => r,
            Err(e) => return err(format!("некорректное тело запроса: {e}"), StatusCode::BAD_REQUEST),
        }
    };
    let variant = if let Some(v) = req.variant.as_deref() {
        let raw = v.trim();
        if !raw.is_empty()
            && (raw.len() > 40
                || !raw
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        {
            return err("некорректный вариант сборки движка", StatusCode::BAD_REQUEST);
        }
        let norm = crate::llm::normalize_engine_variant(raw);
        let _ = state.db.set_setting("engine_variant", &norm);
        norm
    } else {
        configured_variant(&state).0
    };
    if state.engine.installed()
        && !req.force
        && state.engine.installed_variant() == variant
    {
        return Json(json!({"status": "already_installed", "variant": variant})).into_response();
    }
    match state.engine.start_install(&variant, true) {
        Ok(()) => Json(json!({"status": "started", "variant": variant})).into_response(),
        Err(e) => err(e, StatusCode::CONFLICT),
    }
}
