//! OCR-сканирование грамот и документов: tesseract, эвристический разбор полей,
//! сохранение сканов и сравнение LLM-моделей на одном документе.

use axum::{
    extract::{Multipart, Path, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::process::Command;
use uuid::Uuid;

use crate::columns;
use crate::llm::{ChatMessage, GenParams};
use crate::server::{self, AppState};
use crate::students;

const MAX_IMAGE_BYTES: usize = 25 * 1024 * 1024;

/// Структурированные поля документа, которые извлекаются из OCR-текста.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OcrFields {
    #[serde(default)]
    pub doc_type: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub student_name: String,
    #[serde(default)]
    pub school: String,
    #[serde(default)]
    pub group_name: String,
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub result: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub category: String,
}

fn err(msg: impl AsRef<str>, code: StatusCode) -> Response {
    (code, Json(json!({"error": msg.as_ref()}))).into_response()
}

// ─────────────────────────────── Проверка tesseract ───────────────────────────────

async fn tesseract_version(bin: &str) -> Result<String, String> {
    let out = tokio::time::timeout(
        Duration::from_secs(5),
        Command::new(bin).arg("--version").kill_on_drop(true).output(),
    )
    .await;
    match out {
        Ok(Ok(o)) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout);
            Ok(text.lines().next().unwrap_or("tesseract").trim().to_string())
        }
        Ok(Ok(o)) => Err(format!(
            "tesseract завершился с ошибкой: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        )),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => Err(format!(
            "tesseract не установлен (не найден «{bin}»). Установите пакет tesseract-ocr и tesseract-ocr-rus или укажите путь в EDUQUERY_TESSERACT."
        )),
        Ok(Err(e)) => Err(format!("не удалось запустить tesseract: {e}")),
        Err(_) => Err("tesseract не ответил за 5 секунд".to_string()),
    }
}

pub async fn status_handler(State(state): State<Arc<AppState>>) -> Response {
    match tesseract_version(&state.tesseract_bin).await {
        Ok(version) => Json(json!({
            "available": true,
            "binary": state.tesseract_bin,
            "lang": state.tesseract_lang,
            "version": version,
        }))
        .into_response(),
        Err(message) => Json(json!({
            "available": false,
            "binary": state.tesseract_bin,
            "lang": state.tesseract_lang,
            "message": message,
        }))
        .into_response(),
    }
}

// ─────────────────────────────── Определение типа файла ───────────────────────────────

fn image_kind(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some(("jpg", "image/jpeg"));
    }
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        return Some(("png", "image/png"));
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("webp", "image/webp"));
    }
    if bytes.len() >= 2 && &bytes[..2] == b"BM" {
        return Some(("bmp", "image/bmp"));
    }
    if bytes.len() >= 4 && (&bytes[..4] == b"II*\0" || &bytes[..4] == b"MM\0*") {
        return Some(("tiff", "image/tiff"));
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Some(("gif", "image/gif"));
    }
    None
}

// ─────────────────────────────── Эвристический парсер ───────────────────────────────

fn clean_text(s: &str) -> String {
    s.replace('\r', "\n")
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn norm_compare(s: &str) -> String {
    s.to_lowercase()
        .replace('ё', "е")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c.is_alphabetic() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn has_cyr_upper_start(w: &str) -> bool {
    let mut chars = w.chars();
    match chars.next() {
        Some(c) if c.is_uppercase() && c.is_alphabetic() => {
            w.chars().all(|x| x.is_alphabetic() || x == '-' || x == '\'')
        }
        _ => false,
    }
}

fn strip_token(w: &str) -> &str {
    w.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '.' && c != '/')
}

fn month_num(s: &str) -> Option<u32> {
    let w = s.to_lowercase();
    for (num, prefix) in [
        (1, "янв"),
        (2, "фев"),
        (3, "мар"),
        (4, "апр"),
        (5, "ма"),
        (6, "июн"),
        (7, "июл"),
        (8, "авг"),
        (9, "сен"),
        (10, "окт"),
        (11, "ноя"),
        (12, "дек"),
    ] {
        if num == 5 {
            if w == "май" || w == "мая" || w.starts_with("ма") && w.len() <= 4 {
                return Some(num);
            }
        } else if w.starts_with(prefix) {
            return Some(num);
        }
    }
    None
}

fn make_iso_date(day: u32, month: u32, year: i32) -> Option<String> {
    if !(1..=31).contains(&day) || !(1..=12).contains(&month) {
        return None;
    }
    if year < 1990 || year > 2100 {
        return None;
    }
    Some(format!("{year:04}-{month:02}-{day:02}"))
}

fn extract_date(text: &str) -> String {
    let raw_tokens: Vec<&str> = text.split_whitespace().collect();
    let tokens: Vec<String> = raw_tokens
        .iter()
        .map(|t| strip_token(t).to_string())
        .filter(|t| !t.is_empty())
        .collect();

    for tok in &tokens {
        let parts: Vec<&str> = tok.split(['.', '/', '-']).collect();
        if parts.len() == 3 {
            if parts[0].len() == 4 && parts[0].chars().all(|c| c.is_ascii_digit()) {
                if let (Ok(y), Ok(m), Ok(d)) = (parts[0].parse::<i32>(), parts[1].parse::<u32>(), parts[2].parse::<u32>()) {
                    if let Some(iso) = make_iso_date(d, m, y) {
                        return iso;
                    }
                }
            } else if parts[2].len() >= 2 && parts[2].chars().all(|c| c.is_ascii_digit()) {
                if let (Ok(d), Ok(m), Ok(y0)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>(), parts[2].parse::<i32>()) {
                    let y = if parts[2].len() == 2 { 2000 + y0 } else { y0 };
                    if let Some(iso) = make_iso_date(d, m, y) {
                        return iso;
                    }
                }
            }
        }
    }

    for w in tokens.windows(3) {
        if let (Ok(d), Some(m), Ok(y0)) = (
            w[0].parse::<u32>(),
            month_num(&w[1]),
            w[2].trim_matches(|c: char| !c.is_ascii_digit()).parse::<i32>(),
        ) {
            let y = if y0 < 100 { 2000 + y0 } else { y0 };
            if let Some(iso) = make_iso_date(d, m, y) {
                return iso;
            }
        }
    }
    String::new()
}

fn detect_level(lower: &str) -> String {
    if lower.contains("международ") {
        "Международный".into()
    } else if lower.contains("всероссийск") {
        "Всероссийский".into()
    } else if lower.contains("региональн") || lower.contains("областн") || lower.contains("краев") {
        "Региональный".into()
    } else if lower.contains("муниципальн") || lower.contains("городск") || lower.contains("районн") {
        "Муниципальный".into()
    } else if lower.contains("школьн") || lower.contains("общешкольн") {
        "Школьный".into()
    } else {
        String::new()
    }
}

fn detect_doc_type(lower: &str) -> (String, String) {
    if lower.contains("благодар") {
        ("Благодарность".into(), "Благодарность".into())
    } else if lower.contains("сертификат") {
        ("Сертификат".into(), "Сертификат".into())
    } else if lower.contains("диплом") {
        ("Диплом".into(), "Диплом".into())
    } else if lower.contains("грамот") {
        ("Грамота".into(), "Грамота".into())
    } else if lower.contains("медал") {
        ("Медаль".into(), "Достижение".into())
    } else {
        ("Достижение".into(), "Достижение".into())
    }
}

const SUBJECTS: &[&str] = &[
    "Математика",
    "Алгебра",
    "Геометрия",
    "Физика",
    "Информатика",
    "Программирование",
    "Русский язык",
    "Литература",
    "Химия",
    "Биология",
    "История",
    "Обществознание",
    "География",
    "Английский язык",
    "Немецкий язык",
    "Французский язык",
    "Технология",
    "Физическая культура",
    "ОБЖ",
    "Музыка",
    "Изобразительное искусство",
    "Астрономия",
    "Экология",
    "Экономика",
    "Право",
    "Робототехника",
];

fn detect_subject(lower: &str) -> String {
    let aliases: &[(&str, &str)] = &[
        ("математик", "Математика"),
        ("алгебр", "Алгебра"),
        ("геометр", "Геометрия"),
        ("физик", "Физика"),
        ("информатик", "Информатика"),
        ("программирован", "Программирование"),
        ("русск", "Русский язык"),
        ("литератур", "Литература"),
        ("хими", "Химия"),
        ("биолог", "Биология"),
        ("истори", "История"),
        ("обществознан", "Обществознание"),
        ("географ", "География"),
        ("английск", "Английский язык"),
        ("немецк", "Немецкий язык"),
        ("французск", "Французский язык"),
        ("технолог", "Технология"),
        ("физкультур", "Физическая культура"),
        ("физкульт", "Физическая культура"),
        ("обж", "ОБЖ"),
        ("музык", "Музыка"),
        ("изобразительн", "Изобразительное искусство"),
        ("астроном", "Астрономия"),
        ("эколог", "Экология"),
        ("эконом", "Экономика"),
        ("прав", "Право"),
        ("робототехн", "Робототехника"),
    ];
    for (needle, canonical) in aliases {
        if lower.contains(needle) {
            return canonical.to_string();
        }
    }
    let _ = SUBJECTS;
    String::new()
}

fn detect_result(lower: &str) -> String {
    let place_checks: &[(&[&str], &str)] = &[
        (&["1 место", "1-е место", "i место", "первое место"], "1 место"),
        (&["2 место", "2-е место", "ii место", "второе место"], "2 место"),
        (&["3 место", "3-е место", "iii место", "третье место"], "3 место"),
    ];
    for (needles, label) in place_checks {
        if needles.iter().any(|n| lower.contains(n)) {
            return (*label).to_string();
        }
    }
    if lower.contains("победител") {
        return "Победитель".into();
    }
    if lower.contains("призёр") || lower.contains("призер") {
        return "Призёр".into();
    }
    if lower.contains("лауреат") {
        return "Лауреат".into();
    }
    if lower.contains("дипломант") {
        return "Дипломант".into();
    }
    if lower.contains("диплом i степени") || lower.contains("диплом 1 степени") || lower.contains("диплом первой степени") {
        return "Диплом I степени".into();
    }
    if lower.contains("диплом ii степени") || lower.contains("диплом 2 степени") || lower.contains("диплом второй степени") {
        return "Диплом II степени".into();
    }
    if lower.contains("диплом iii степени") || lower.contains("диплом 3 степени") || lower.contains("диплом третьей степени") {
        return "Диплом III степени".into();
    }
    if lower.contains("участник") {
        return "Участник".into();
    }
    String::new()
}

fn detect_group(text: &str) -> String {
    let lower = text.to_lowercase();
    for marker in ["класс", "группа", "группы"] {
        if let Some(pos) = lower.find(marker) {
            let tail = &text[pos + marker.len()..];
            for tok in tail.split_whitespace().take(3) {
                let t = strip_token(tok);
                if t.is_empty() {
                    continue;
                }
                if is_group_token(t) {
                    return t.to_string();
                }
            }
        }
    }
    for tok in text.split_whitespace() {
        let t = strip_token(tok);
        if is_group_token(t) {
            return t.to_string();
        }
    }
    String::new()
}

fn is_group_token(t: &str) -> bool {
    if t.len() > 12 || t.chars().count() < 2 {
        return false;
    }
    if let Some((a, b)) = t.split_once('-') {
        let left_ok = !a.is_empty() && a.len() <= 5 && a.chars().all(|c| c.is_alphabetic());
        let right_ok = b.len() >= 1 && b.len() <= 4 && b.chars().all(|c| c.is_ascii_digit());
        return left_ok && right_ok;
    }
    let chars: Vec<char> = t.chars().collect();
    if chars.len() >= 2 && chars.len() <= 4 {
        let digits = chars.iter().take_while(|c| c.is_ascii_digit()).count();
        if (1..=2).contains(&digits) && digits < chars.len() {
            let rest: String = chars[digits..].iter().collect();
            if rest.chars().all(|c| c.is_alphabetic()) && rest.chars().count() == 1 {
                return true;
            }
        }
    }
    false
}

fn detect_title(text: &str, doc_type: &str) -> String {
    let keywords = [
        "олимпиад",
        "конкурс",
        "соревнован",
        "турнир",
        "фестивал",
        "выставк",
        "чемпионат",
        "марафон",
        "проект",
        "смотр",
        "акци",
    ];
    for line in text.lines() {
        let low = line.to_lowercase();
        if let Some(kw) = keywords.iter().find(|k| low.contains(**k)) {
            let _ = kw;
            let cleaned = line
                .trim_matches(|c: char| c.is_whitespace() || matches!(c, ':' | ';' | ',' | '.' | '-' | '—'))
                .to_string();
            if cleaned.chars().count() >= 4 && !cleaned.eq_ignore_ascii_case(doc_type) {
                return cleaned.chars().take(180).collect();
            }
        }
    }
    if !doc_type.is_empty() {
        doc_type.to_string()
    } else {
        String::new()
    }
}

const PERSON_STOP: &[&str] = &[
    "грамота", "грамотой", "диплом", "дипломом", "благодарность", "благодарственное",
    "письмо", "сертификат", "награждается", "награжден", "награждена", "награждены",
    "присуждается", "вручается", "выдан", "выдана", "настоящая", "настоящее", "ученик",
    "ученица", "ученики", "обучающийся", "обучающаяся", "фио", "министерство",
    "образования", "просвещения", "российской", "федерации", "россии", "школа", "гимназия",
    "лицей", "класс", "группа", "город", "область", "край", "район", "олимпиада",
    "конкурс", "соревнование", "турнир", "фестиваль", "проект", "место", "степень",
    "за", "участие", "активное", "победитель", "призёр", "призер", "лауреат", "участник",
    "директор", "дата", "год", "номер", "приказ", "основании", "решение", "жюри",
    "муниципальное", "бюджетное", "общеобразовательное", "учреждение", "средняя",
    "общеобразовательная", "полное", "наименование", "учреждения", "регион", "международный",
    "всероссийский", "региональный", "муниципальный", "школьный",
];

fn person_words(s: &str) -> Vec<String> {
    s.split_whitespace()
        .map(|w| strip_token(w).trim_matches(|c: char| c == '.' || c == ',').to_string())
        .filter(|w| {
            w.chars().count() >= 2
                && has_cyr_upper_start(w)
                && !PERSON_STOP.contains(&w.to_lowercase().as_str())
        })
        .collect()
}

fn extract_person_name(text: &str) -> String {
    let markers = [
        "награждается",
        "награждён",
        "награжден",
        "награждена",
        "присуждается",
        "вручается",
        "выдан",
        "выдана",
        "ученик",
        "ученица",
        "обучающийся",
        "обучающаяся",
        "фио:",
        "фио ",
    ];
    let lines: Vec<&str> = text.lines().collect();
    for (idx, line) in lines.iter().enumerate() {
        let low = line.to_lowercase().replace('ё', "е");
        if let Some((pos, len)) = markers
            .iter()
            .filter_map(|m| low.find(m).map(|p| (p, m.len())))
            .min_by_key(|(p, _)| *p)
        {
            let start = if pos + len <= line.len() { pos + len } else { line.len() };
            let tail = &line[start..];
            let words = person_words(tail);
            if words.len() >= 2 {
                return words.into_iter().take(3).collect::<Vec<_>>().join(" ");
            }
            if let Some(next) = lines.get(idx + 1) {
                let words = person_words(next);
                if words.len() >= 2 {
                    return words.into_iter().take(3).collect::<Vec<_>>().join(" ");
                }
            }
        }
    }
    for line in &lines {
        let words = person_words(line);
        if words.len() >= 2 {
            return words.into_iter().take(3).collect::<Vec<_>>().join(" ");
        }
    }
    String::new()
}

fn extract_school(text: &str) -> String {
    let markers = ["мбОУ", "мбдоу", "гбоу", "сош", "школ", "гимнази", "лице"];
    for line in text.lines() {
        let low = line.to_lowercase();
        if markers.iter().any(|m| low.contains(&m.to_lowercase())) {
            if low.contains("олимпиад") && !low.contains("школ") {
                continue;
            }
            let cleaned = line
                .trim_matches(|c: char| c.is_whitespace() || matches!(c, ':' | ';' | ',' | '.' | '-' | '—'))
                .to_string();
            if cleaned.chars().count() >= 3 {
                return cleaned.chars().take(180).collect();
            }
        }
    }
    String::new()
}

/// Разобрать поля документа из сырого OCR-текста.
pub fn parse_fields(text: &str) -> OcrFields {
    let cleaned = clean_text(text);
    let lower = cleaned.to_lowercase().replace('ё', "е");
    let (doc_type, category) = detect_doc_type(&lower);
    let title = detect_title(&cleaned, &doc_type);
    let student_name = extract_person_name(&cleaned);
    let school = extract_school(&cleaned);
    let group_name = detect_group(&cleaned);
    let level = detect_level(&lower);
    let result = detect_result(&lower);
    let subject = detect_subject(&lower);
    let date = extract_date(&cleaned);
    OcrFields {
        doc_type,
        title,
        student_name,
        school,
        group_name,
        level,
        result,
        subject,
        date,
        comment: String::new(),
        category,
    }
}

// ─────────────────────────────── Сопоставление ученика ───────────────────────────────

#[derive(Debug, Clone, Serialize)]
struct StudentMatch {
    student_id: i64,
    full_name: String,
    group_name: String,
    school: String,
    confidence: f64,
}

fn token_set(s: &str) -> HashSet<String> {
    norm_compare(s).split_whitespace().map(|x| x.to_string()).collect()
}

fn match_student_conn(conn: &rusqlite::Connection, fields: &OcrFields, text: &str) -> Option<StudentMatch> {
    let mut stmt = conn
        .prepare("SELECT id, full_name, group_name, school FROM students ORDER BY id")
        .ok()?;
    let rows: Vec<(i64, String, String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .ok()?
        .filter_map(|r| r.ok())
        .collect();
    if rows.is_empty() {
        return None;
    }

    let hay = norm_compare(&format!("{}\n{}", fields.student_name, text));
    let hay_tokens = token_set(&hay);
    let school_norm = norm_compare(&fields.school);
    let group_low = fields.group_name.trim().to_lowercase();

    let mut best: Option<(f64, &(i64, String, String, String))> = None;
    for row in &rows {
        let name_norm = norm_compare(&row.1);
        let name_tokens: Vec<&str> = name_norm.split_whitespace().collect();
        if name_tokens.is_empty() {
            continue;
        }
        let mut score = if !name_norm.is_empty() && hay.contains(&name_norm) {
            1.0
        } else {
            let present = name_tokens.iter().filter(|t| hay_tokens.contains(**t)).count();
            let ratio = present as f64 / name_tokens.len() as f64;
            if present < 2 && name_tokens.len() >= 2 {
                continue;
            }
            if ratio < 0.6 {
                continue;
            }
            ratio * 0.9
        };
        if score <= 0.0 {
            continue;
        }
        let row_school = norm_compare(&row.3);
        if !school_norm.is_empty() && !row_school.is_empty() {
            if school_norm.contains(&row_school) || row_school.contains(&school_norm) {
                score += 0.15;
            } else {
                score -= 0.05;
            }
        }
        if !group_low.is_empty() && row.2.trim().to_lowercase() == group_low {
            score += 0.1;
        }
        if best.as_ref().map(|(b, _)| score > *b).unwrap_or(true) {
            best = Some((score, row));
        }
    }

    if let Some((score, row)) = best {
        if score >= 0.55 {
            return Some(StudentMatch {
                student_id: row.0,
                full_name: row.1.clone(),
                group_name: row.2.clone(),
                school: row.3.clone(),
                confidence: (score.min(1.0) * 100.0).round() / 100.0,
            });
        }
    }

    // Если ФИО не распознано, но класс/группа однозначно указывает на одного ученика.
    if !group_low.is_empty() {
        let candidates: Vec<&(i64, String, String, String)> = rows
            .iter()
            .filter(|r| r.2.trim().to_lowercase() == group_low)
            .filter(|r| {
                if school_norm.is_empty() || r.3.trim().is_empty() {
                    true
                } else {
                    let rs = norm_compare(&r.3);
                    school_norm.contains(&rs) || rs.contains(&school_norm)
                }
            })
            .collect();
        if candidates.len() == 1 {
            let row = candidates[0];
            return Some(StudentMatch {
                student_id: row.0,
                full_name: row.1.clone(),
                group_name: row.2.clone(),
                school: row.3.clone(),
                confidence: 0.5,
            });
        }
    }
    None
}

// ─────────────────────────────── HTTP: распознавание ───────────────────────────────

fn fields_summary(f: &OcrFields) -> Value {
    json!({
        "doc_type": f.doc_type,
        "title": f.title,
        "student_name": f.student_name,
        "school": f.school,
        "group_name": f.group_name,
        "level": f.level,
        "result": f.result,
        "subject": f.subject,
        "date": f.date,
        "comment": f.comment,
        "category": f.category,
    })
}

async fn run_tesseract(state: &AppState, path: &std::path::Path) -> Result<String, String> {
    let out = tokio::time::timeout(
        Duration::from_secs(90),
        Command::new(&state.tesseract_bin)
            .arg(path)
            .arg("stdout")
            .arg("-l")
            .arg(&state.tesseract_lang)
            .arg("--psm")
            .arg("6")
            .kill_on_drop(true)
            .output(),
    )
    .await;
    match out {
        Ok(Ok(o)) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).to_string()),
        Ok(Ok(o)) => Err(format!(
            "tesseract не смог распознать изображение: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        )),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => Err(format!(
            "tesseract не установлен (не найден «{}»). Установите tesseract-ocr и tesseract-ocr-rus или укажите путь в EDUQUERY_TESSERACT.",
            state.tesseract_bin
        )),
        Ok(Err(e)) => Err(format!("не удалось запустить tesseract: {e}")),
        Err(_) => Err("tesseract не завершился за 90 секунд".to_string()),
    }
}

pub async fn recognize_handler(
    State(state): State<Arc<AppState>>,
    mut multipart: Multipart,
) -> Response {
    let mut uploaded: Option<(String, Vec<u8>)> = None;
    loop {
        match multipart.next_field().await {
            Ok(Some(field)) => {
                let name = field.name().unwrap_or("").to_string();
                let file_name = field.file_name().map(|s| s.to_string());
                let is_file = file_name.is_some() || name == "file" || name == "image";
                if is_file {
                    let fname = file_name.unwrap_or_else(|| "image".into());
                    match field.bytes().await {
                        Ok(b) => uploaded = Some((fname, b.to_vec())),
                        Err(e) => {
                            return err(format!("не удалось прочитать файл: {e}"), StatusCode::BAD_REQUEST)
                        }
                    }
                    break;
                }
                let _ = field.bytes().await;
            }
            Ok(None) => break,
            Err(e) => return err(format!("некорректная загрузка: {e}"), StatusCode::BAD_REQUEST),
        }
    }
    let Some((original_name, bytes)) = uploaded else {
        return err("не выбран файл изображения", StatusCode::BAD_REQUEST);
    };
    if bytes.is_empty() {
        return err("пустой файл", StatusCode::BAD_REQUEST);
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return err("файл слишком большой (максимум 25 МБ)", StatusCode::PAYLOAD_TOO_LARGE);
    }
    let Some((ext, mime)) = image_kind(&bytes) else {
        return err(
            "формат не поддерживается: нужен JPG, PNG, WEBP, BMP, TIFF или GIF",
            StatusCode::BAD_REQUEST,
        );
    };

    let dir = state.data_dir.join("uploads").join("ocr");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return err(format!("не удалось создать каталог загрузок: {e}"), StatusCode::INTERNAL_SERVER_ERROR);
    }
    let file_name = format!("{}.{}", Uuid::new_v4(), ext);
    let full_path = dir.join(&file_name);
    if let Err(e) = std::fs::write(&full_path, &bytes) {
        return err(format!("не удалось сохранить изображение: {e}"), StatusCode::INTERNAL_SERVER_ERROR);
    }

    let text = match run_tesseract(&state, &full_path).await {
        Ok(t) => t,
        Err(msg) => {
            let _ = std::fs::remove_file(&full_path);
            return err(msg, StatusCode::SERVICE_UNAVAILABLE);
        }
    };

    let fields = parse_fields(&text);
    let relative = format!("uploads/ocr/{file_name}");
    let (scan_id, matched) = {
        let conn = state.db.conn();
        let matched = match_student_conn(&conn, &fields, &text);
        let fields_json = serde_json::to_string(&fields).unwrap_or_else(|_| "{}".into());
        let student_id = matched.as_ref().map(|m| m.student_id);
        let inserted = conn.execute(
            "INSERT INTO ocr_scans(original_filename, image_path, mime, size_bytes, ocr_text,
                                   fields_json, parser_fields_json, student_id, status)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'recognized')",
            params![
                original_name.chars().take(180).collect::<String>(),
                relative,
                mime,
                bytes.len() as i64,
                text,
                fields_json,
                fields_json,
                student_id
            ],
        );
        if let Err(e) = inserted {
            return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR);
        }
        (conn.last_insert_rowid(), matched)
    };

    Json(json!({
        "status": "ok",
        "scan_id": scan_id,
        "text": text,
        "fields": fields_summary(&fields),
        "parser_fields": fields_summary(&fields),
        "match": matched,
        "image_url": format!("/api/v1/ocr/scans/{scan_id}/image"),
    }))
    .into_response()
}

#[derive(Deserialize)]
pub struct ParseReq {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub scan_id: Option<i64>,
}

/// Разобрать поля из текста, введённого или исправленного вручную.
pub async fn parse_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ParseReq>,
) -> Response {
    let text = req.text.trim().to_string();
    if text.is_empty() {
        return err("текст документа пуст", StatusCode::BAD_REQUEST);
    }
    let fields = parse_fields(&text);
    let matched = {
        let conn = state.db.conn();
        let matched = match_student_conn(&conn, &fields, &text);
        if let Some(scan_id) = req.scan_id {
            let exists: Option<i64> = conn
                .query_row("SELECT id FROM ocr_scans WHERE id = ?1", params![scan_id], |r| r.get(0))
                .optional()
                .unwrap_or(None);
            if exists.is_none() {
                return err("скан не найден", StatusCode::NOT_FOUND);
            }
            let fields_json = serde_json::to_string(&fields).unwrap_or_else(|_| "{}".into());
            let _ = conn.execute(
                "UPDATE ocr_scans SET ocr_text = ?1, fields_json = ?2, parser_fields_json = ?2,
                                       student_id = COALESCE(?3, student_id), updated_at = datetime('now')
                 WHERE id = ?4",
                params![text, fields_json, matched.as_ref().map(|m| m.student_id), scan_id],
            );
        }
        matched
    };
    Json(json!({
        "status": "ok",
        "scan_id": req.scan_id,
        "fields": fields_summary(&fields),
        "parser_fields": fields_summary(&fields),
        "match": matched,
    }))
    .into_response()
}

// ─────────────────────────────── HTTP: применение ───────────────────────────────

#[derive(Deserialize)]
pub struct ApplyReq {
    #[serde(default)]
    pub scan_id: Option<i64>,
    pub student_id: i64,
    #[serde(default)]
    pub fields: OcrFields,
    #[serde(default)]
    pub update_school: bool,
    #[serde(default)]
    pub custom: HashMap<String, String>,
    #[serde(default)]
    pub used_result_id: Option<i64>,
}

fn normalize_date_input(s: &str) -> String {
    let raw = s.trim();
    if raw.is_empty() {
        return chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
    }
    if raw.len() >= 10 && raw.chars().take(4).all(|c| c.is_ascii_digit()) {
        return format!("{} 00:00:00", &raw[..10]);
    }
    let iso = extract_date(raw);
    if !iso.is_empty() {
        return format!("{iso} 00:00:00");
    }
    chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

pub async fn apply_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ApplyReq>,
) -> Response {
    let scan: Option<(String, String, String)> = if let Some(scan_id) = req.scan_id {
        let conn = state.db.conn();
        match conn
            .query_row(
                "SELECT ocr_text, original_filename, image_path FROM ocr_scans WHERE id = ?1",
                params![scan_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
        {
            Ok(v) => v,
            Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
        }
    } else {
        None
    };
    if req.scan_id.is_some() && scan.is_none() {
        return err("скан не найден", StatusCode::NOT_FOUND);
    }

    let existing_student: Option<String> = match state
        .db
        .conn()
        .query_row("SELECT full_name FROM students WHERE id = ?1", params![req.student_id], |r| r.get(0))
        .optional()
    {
        Ok(v) => v,
        Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    };
    let Some(student_name) = existing_student else {
        return err("ученик не найден", StatusCode::NOT_FOUND);
    };

    let f = &req.fields;
    let doc_type = f.doc_type.trim();
    let title = if !f.title.trim().is_empty() {
        f.title.trim().to_string()
    } else if !doc_type.is_empty() {
        doc_type.to_string()
    } else {
        "Достижение".to_string()
    };
    let category = if !f.category.trim().is_empty() {
        f.category.trim().to_string()
    } else if !doc_type.is_empty() {
        doc_type.to_string()
    } else {
        "Достижение".to_string()
    };
    let mut comment_parts: Vec<String> = Vec::new();
    if !f.result.trim().is_empty() {
        comment_parts.push(f.result.trim().to_string());
    }
    if !f.comment.trim().is_empty() && !comment_parts.iter().any(|x| x == f.comment.trim()) {
        comment_parts.push(f.comment.trim().to_string());
    }
    if let Some(m) = &scan {
        if !m.1.trim().is_empty() {
            comment_parts.push(format!("Источник: {} (OCR)", m.1.trim()));
        }
        if !m.2.trim().is_empty() {
            comment_parts.push(format!("Файл: {}", m.2.trim()));
        }
    }
    let comment = comment_parts.join(" · ");

    let raw_text = scan.as_ref().map(|s| s.0.clone()).unwrap_or_default();
    let details = json!({
        "source": "ocr",
        "scan_id": req.scan_id,
        "doc_type": doc_type,
        "result": f.result.trim(),
        "student_name": f.student_name.trim(),
        "school": f.school.trim(),
        "group_name": f.group_name.trim(),
        "raw_text": raw_text.chars().take(2000).collect::<String>(),
    });

    let row = students::ImportRow {
        kind: Some("portfolio".into()),
        title: Some(title),
        subject: Some(f.subject.trim().to_string()),
        category: Some(category),
        level: Some(f.level.trim().to_string()),
        comment: Some(comment),
        occurred_at: Some(normalize_date_input(&f.date)),
        ..Default::default()
    };
    let activity_id = match students::add_record_with_details(&state.db, req.student_id, &row, &details) {
        Ok(id) => id,
        Err(e) => return err(format!("не удалось добавить запись в портфолио: {e}"), StatusCode::BAD_REQUEST),
    };

    if req.update_school {
        let school = f.school.trim();
        if !school.is_empty() {
            let _ = state.db.conn().execute(
                "UPDATE students SET school = ?1, updated_at = datetime('now') WHERE id = ?2",
                params![school, req.student_id],
            );
        }
    }
    if !req.custom.is_empty() {
        if let Err(e) = columns::set_values(&state.db, req.student_id, &req.custom) {
            tracing::warn!("ocr apply custom: {e:#}");
        }
    }

    if let Some(scan_id) = req.scan_id {
        let conn = state.db.conn();
        let fields_json = serde_json::to_string(f).unwrap_or_else(|_| "{}".into());
        let _ = conn.execute(
            "UPDATE ocr_scans SET fields_json = ?1, student_id = ?2, applied = 1,
                    applied_activity_id = ?3, status = 'applied', updated_at = datetime('now')
             WHERE id = ?4",
            params![fields_json, req.student_id, activity_id, scan_id],
        );
        if let Some(rid) = req.used_result_id {
            let _ = conn.execute(
                "UPDATE ocr_model_results SET used = 1 WHERE id = ?1 AND scan_id = ?2",
                params![rid, scan_id],
            );
        }
    }

    Json(json!({
        "status": "ok",
        "activity_id": activity_id,
        "student_id": req.student_id,
        "student_name": student_name,
    }))
    .into_response()
}

// ─────────────────────────────── HTTP: сравнение моделей ───────────────────────────────

const OCR_SYSTEM_PROMPT: &str = "\
Ты извлекаешь структурированные данные из текста грамоты, диплома, сертификата или благодарности. \
Отвечай ТОЛЬКО одним JSON-объектом без пояснений и без markdown. \
Используй ключи: doc_type, title, student_name, school, group_name, level, result, subject, date, comment, category. \
Не придумывай данные, которых нет в тексте: если поле не встречается, оставь пустую строку. \
Дату верни в формате ГГГГ-ММ-ДД, если она есть в тексте. \
level — один из вариантов: Школьный, Муниципальный, Региональный, Всероссийский, Международный или пустая строка. \
doc_type и category — вид документа: Грамота, Диплом, Благодарность, Сертификат, Достижение.";

fn build_ocr_extract_prompt(text: &str) -> String {
    format!(
        "Текст документа, распознанный OCR:\n---\n{}\n---\n\nВерни JSON с полями документа.",
        text.chars().take(8000).collect::<String>()
    )
}

fn value_to_text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn pick(v: &Value, keys: &[&str]) -> String {
    for k in keys {
        if let Some(val) = v.get(*k) {
            let t = value_to_text(Some(val));
            if !t.is_empty() {
                return t;
            }
        }
    }
    String::new()
}

fn fields_from_llm_value(v: &Value) -> OcrFields {
    let mut f = OcrFields {
        doc_type: pick(v, &["doc_type", "document_type", "type", "вид", "документ"]),
        title: pick(v, &["title", "event", "event_name", "название", "событие", "номинация"]),
        student_name: pick(v, &["student_name", "full_name", "fio", "name", "фио", "ученик"]),
        school: pick(v, &["school", "school_name", "школа", "образовательная_организация"]),
        group_name: pick(v, &["group_name", "group", "class", "class_name", "группа", "класс"]),
        level: pick(v, &["level", "уровень"]),
        result: pick(v, &["result", "place", "award", "результат", "место", "награда"]),
        subject: pick(v, &["subject", "предмет", "дисциплина"]),
        date: pick(v, &["date", "issued_at", "дата", "дата_выдачи"]),
        comment: pick(v, &["comment", "description", "комментарий", "описание"]),
        category: pick(v, &["category", "категория", "вид_документа"]),
    };
    if f.category.is_empty() && !f.doc_type.is_empty() {
        f.category = f.doc_type.clone();
    }
    if f.title.is_empty() && !f.doc_type.is_empty() {
        f.title = f.doc_type.clone();
    }
    f.date = extract_date(&f.date);
    f
}

fn parse_llm_fields(raw: &str) -> (OcrFields, bool) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (OcrFields::default(), false);
    }
    let mut candidate = trimmed.to_string();
    // Снимаем markdown-обёртку с кодом, если модель её добавила.
    if let Some(start) = candidate.find("```") {
        let after = &candidate[start + 3..];
        let after = after.trim_start_matches(|c: char| !c.is_whitespace() && c != '{' && c != '[');
        if let Some(end) = after.rfind("```") {
            candidate = after[..end].trim().to_string();
        } else {
            candidate = after.trim().to_string();
        }
    }
    if let Ok(v) = serde_json::from_str::<Value>(&candidate) {
        let obj = if let Some(arr) = v.as_array() { arr.first().cloned() } else { Some(v) };
        if let Some(obj) = obj {
            if obj.is_object() {
                let f = fields_from_llm_value(&obj);
                let ok = !f.doc_type.is_empty()
                    || !f.title.is_empty()
                    || !f.student_name.is_empty()
                    || !f.school.is_empty()
                    || !f.result.is_empty()
                    || !f.date.is_empty();
                return (f, ok);
            }
        }
    }
    if let (Some(start), Some(end)) = (trimmed.find('{'), trimmed.rfind('}')) {
        if end > start {
            if let Ok(v) = serde_json::from_str::<Value>(&trimmed[start..=end]) {
                if let Some(obj) = v.as_object() {
                    let f = fields_from_llm_value(&Value::Object(obj.clone()));
                    let ok = !f.doc_type.is_empty()
                        || !f.title.is_empty()
                        || !f.student_name.is_empty()
                        || !f.school.is_empty()
                        || !f.result.is_empty()
                        || !f.date.is_empty();
                    return (f, ok);
                }
            }
        }
    }
    (OcrFields::default(), false)
}

fn agreement_score(a: &OcrFields, b: &OcrFields) -> Option<f64> {
    let pairs = [
        (&a.doc_type, &b.doc_type),
        (&a.title, &b.title),
        (&a.student_name, &b.student_name),
        (&a.school, &b.school),
        (&a.group_name, &b.group_name),
        (&a.level, &b.level),
        (&a.result, &b.result),
        (&a.subject, &b.subject),
        (&a.date, &b.date),
        (&a.comment, &b.comment),
        (&a.category, &b.category),
    ];
    let mut total = 0usize;
    let mut same = 0usize;
    for (x, y) in pairs {
        let nx = norm_compare(x);
        let ny = norm_compare(y);
        if nx.is_empty() && ny.is_empty() {
            continue;
        }
        total += 1;
        if !nx.is_empty() && !ny.is_empty() && (nx == ny || nx.contains(&ny) || ny.contains(&nx)) {
            same += 1;
        }
    }
    if total == 0 {
        None
    } else {
        Some((same as f64 / total as f64 * 1000.0).round() / 1000.0)
    }
}

#[derive(Deserialize)]
pub struct CompareReq {
    #[serde(default)]
    pub scan_id: Option<i64>,
    #[serde(default)]
    pub text: Option<String>,
    pub model_ids: Vec<String>,
    #[serde(default)]
    pub params: Option<Value>,
}

pub async fn compare_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CompareReq>,
) -> Response {
    // Подготовка: скан и текст.
    let (scan_id, text, baseline) = {
        let conn = state.db.conn();
        if let Some(scan_id) = req.scan_id {
            let row: Option<String> = match conn
                .query_row(
                    "SELECT ocr_text FROM ocr_scans WHERE id = ?1",
                    params![scan_id],
                    |r| r.get(0),
                )
                .optional()
            {
                Ok(v) => v,
                Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
            };
            let Some(stored_text) = row else {
                return err("скан не найден", StatusCode::NOT_FOUND);
            };
            let text = req
                .text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or(stored_text);
            if text.trim().is_empty() {
                return err("нет текста документа для сравнения моделей", StatusCode::BAD_REQUEST);
            }
            let parser = parse_fields(&text);
            let _ = conn.execute(
                "UPDATE ocr_scans SET ocr_text = ?1, parser_fields_json = ?2, updated_at = datetime('now') WHERE id = ?3",
                params![text, serde_json::to_string(&parser).unwrap_or_else(|_| "{}".into()), scan_id],
            );
            // Сравниваем модели с актуальным эвристическим разбором текста,
            // в том числе если пользователь поправил текст перед сравнением.
            (scan_id, text, parser)
        } else {
            let text = req
                .text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_default();
            if text.is_empty() {
                return err("выберите скан или введите текст документа", StatusCode::BAD_REQUEST);
            }
            let parser = parse_fields(&text);
            let fields_json = serde_json::to_string(&parser).unwrap_or_else(|_| "{}".into());
            if let Err(e) = conn.execute(
                "INSERT INTO ocr_scans(ocr_text, fields_json, parser_fields_json, status)
                 VALUES (?1, ?2, ?2, 'recognized')",
                params![text, fields_json],
            ) {
                return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR);
            }
            (conn.last_insert_rowid(), text, parser)
        }
    };

    // Установленные модели, без дублей.
    let mut models: Vec<(String, String, std::path::PathBuf)> = Vec::new();
    for raw in req.model_ids.iter().take(12) {
        let id = server::sanitize_id(raw);
        if id.is_empty() || models.iter().any(|(m, _, _)| m == &id) {
            continue;
        }
        let path = state.store.path_for(&id);
        if !path.exists() {
            return err(format!("модель «{id}» не найдена — сначала скачайте её"), StatusCode::BAD_REQUEST);
        }
        let name = crate::models::catalog_entry(&id)
            .map(|c| c.name.to_string())
            .unwrap_or_else(|| id.clone());
        models.push((id, name, path));
    }
    if models.is_empty() {
        return err("выберите хотя бы одну установленную модель", StatusCode::BAD_REQUEST);
    }

    let mut params = server::merged_params(&state, req.params.as_ref());
    params.temperature = 0.1;
    params.max_tokens = params.max_tokens.clamp(192, 512);
    // Сравнение идёт по фиксированной инструкции извлечения, без общего промпта анализа.
    params.system_prompt = OCR_SYSTEM_PROMPT.to_string();
    params.example_input = String::new();
    params.example_answer = String::new();

    let user_prompt = build_ocr_extract_prompt(&text);
    let messages = vec![
        ChatMessage { role: "system".into(), content: OCR_SYSTEM_PROMPT.to_string() },
        ChatMessage { role: "user".into(), content: user_prompt },
    ];

    // Создаём строки результатов (pending), чтобы прогресс и частичные результаты были в БД.
    let mut result_ids: Vec<(i64, String, String, std::path::PathBuf)> = Vec::new();
    {
        let conn = state.db.conn();
        for (id, name, path) in models {
            if let Err(e) = conn.execute(
                "INSERT INTO ocr_model_results(scan_id, model_id, model_name) VALUES (?1, ?2, ?3)",
                params![scan_id, id, name],
            ) {
                return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR);
            }
            result_ids.push((conn.last_insert_rowid(), id, name, path));
        }
    }

    let state2 = state.clone();
    server::keepalive(async move {
        run_compare(state2, scan_id, text, baseline, result_ids, messages, params).await
    })
}

async fn run_compare(
    state: Arc<AppState>,
    scan_id: i64,
    text: String,
    baseline: OcrFields,
    result_ids: Vec<(i64, String, String, std::path::PathBuf)>,
    messages: Vec<ChatMessage>,
    params: GenParams,
) -> Response {
    let _ = text;
    for (rid, model_id, model_name, path) in result_ids {
        {
            let conn = state.db.conn();
            let _ = conn.execute(
                "UPDATE ocr_model_results SET status = 'running' WHERE id = ?1",
                params![rid],
            );
        }
        match state.engine.generate(&path, &messages, &params).await {
            Ok(out) => {
                server::record_usage(&state.db, &model_id, "ocr_compare", &out);
                let (fields, parse_ok) = parse_llm_fields(&out.text);
                let agreement = agreement_score(&baseline, &fields);
                let fields_json = serde_json::to_string(&fields).unwrap_or_else(|_| "{}".into());
                let _ = state.db.conn().execute(
                    "UPDATE ocr_model_results SET status = 'ok', raw_answer = ?1, fields_json = ?2,
                        parse_ok = ?3, agreement = ?4, prompt_tokens = ?5, completion_tokens = ?6,
                        tokens_per_sec = ?7, duration_ms = ?8, loop_detected = ?9
                     WHERE id = ?10",
                    params![
                        out.text,
                        fields_json,
                        parse_ok as i64,
                        agreement,
                        out.prompt_tokens as i64,
                        out.completion_tokens as i64,
                        out.tokens_per_sec,
                        out.duration_ms as i64,
                        out.loop_detected as i64,
                        rid
                    ],
                );
                tracing::info!(
                    "OCR-сравнение скан #{scan_id}: {model_name} — {} ток/с, json={}, agreement={:?}",
                    out.tokens_per_sec.round(),
                    parse_ok,
                    agreement
                );
            }
            Err(e) => {
                let msg = format!("{e:#}");
                server::record_usage_error(&state.db, &model_id, "ocr_compare", &msg);
                let _ = state.db.conn().execute(
                    "UPDATE ocr_model_results SET status = 'error', error = ?1 WHERE id = ?2",
                    params![msg, rid],
                );
                tracing::warn!("OCR-сравнение скан #{scan_id}: {model_name} — ошибка: {msg}");
            }
        }
    }
    scan_detail_response(&state, scan_id)
}

// ─────────────────────────────── HTTP: чтение и статистика ───────────────────────────────

fn model_result_json(r: &Row<'_>) -> rusqlite::Result<Value> {
    let fields_raw: String = r.get(7)?;
    let fields: Value = serde_json::from_str(&fields_raw).unwrap_or_else(|_| json!({}));
    Ok(json!({
        "id": r.get::<_, i64>(0)?,
        "scan_id": r.get::<_, i64>(1)?,
        "model_id": r.get::<_, String>(2)?,
        "model_name": r.get::<_, String>(3)?,
        "status": r.get::<_, String>(4)?,
        "error": r.get::<_, String>(5)?,
        "raw_answer": r.get::<_, String>(6)?,
        "fields": fields,
        "parse_ok": r.get::<_, i64>(8)? != 0,
        "agreement": r.get::<_, Option<f64>>(9)?,
        "prompt_tokens": r.get::<_, i64>(10)?,
        "completion_tokens": r.get::<_, i64>(11)?,
        "tokens_per_sec": r.get::<_, f64>(12)?,
        "duration_ms": r.get::<_, i64>(13)?,
        "loop_detected": r.get::<_, i64>(14)? != 0,
        "used": r.get::<_, i64>(15)? != 0,
        "rating": r.get::<_, i64>(16)?,
        "created_at": r.get::<_, String>(17)?,
    }))
}

fn load_model_results(conn: &rusqlite::Connection, scan_id: i64) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT id, scan_id, model_id, model_name, status, error, raw_answer, fields_json,
                parse_ok, agreement, prompt_tokens, completion_tokens, tokens_per_sec,
                duration_ms, loop_detected, used, rating, created_at
         FROM ocr_model_results WHERE scan_id = ?1 ORDER BY id",
    )?;
    let rows = stmt.query_map(params![scan_id], model_result_json)?;
    rows.collect()
}

pub fn scan_detail_response(state: &AppState, scan_id: i64) -> Response {
    let conn = state.db.conn();
    let scan = match conn
        .query_row(
            "SELECT s.id, s.created_at, s.updated_at, s.original_filename, s.image_path, s.mime,
                    s.size_bytes, s.ocr_text, s.fields_json, s.parser_fields_json, s.student_id,
                    s.applied, s.applied_activity_id, s.status, s.error, st.full_name
             FROM ocr_scans s LEFT JOIN students st ON st.id = s.student_id
             WHERE s.id = ?1",
            params![scan_id],
            |r| {
                let fields_raw: String = r.get(8)?;
                let parser_raw: String = r.get(9)?;
                let fields: Value = serde_json::from_str(&fields_raw).unwrap_or_else(|_| json!({}));
                let parser_fields: Value = serde_json::from_str(&parser_raw).unwrap_or_else(|_| json!({}));
                let image_path: String = r.get(4)?;
                let image_url = if image_path.trim().is_empty() {
                    Value::Null
                } else {
                    json!(format!("/api/v1/ocr/scans/{scan_id}/image"))
                };
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "created_at": r.get::<_, String>(1)?,
                    "updated_at": r.get::<_, String>(2)?,
                    "original_filename": r.get::<_, String>(3)?,
                    "image_url": image_url,
                    "mime": r.get::<_, String>(5)?,
                    "size_bytes": r.get::<_, i64>(6)?,
                    "ocr_text": r.get::<_, String>(7)?,
                    "fields": fields,
                    "parser_fields": parser_fields,
                    "student_id": r.get::<_, Option<i64>>(10)?,
                    "student_name": r.get::<_, Option<String>>(15)?,
                    "applied": r.get::<_, i64>(11)? != 0,
                    "applied_activity_id": r.get::<_, Option<i64>>(12)?,
                    "status": r.get::<_, String>(13)?,
                    "error": r.get::<_, String>(14)?,
                }))
            },
        )
        .optional()
    {
        Ok(Some(v)) => v,
        Ok(None) => return err("скан не найден", StatusCode::NOT_FOUND),
        Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    };
    let results = match load_model_results(&conn, scan_id) {
        Ok(r) => r,
        Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    };
    Json(json!({"scan": scan, "results": results})).into_response()
}

pub async fn scan_detail_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
) -> Response {
    scan_detail_response(&state, id)
}

pub async fn image_handler(State(state): State<Arc<AppState>>, Path(id): Path<i64>) -> Response {
    let row: Option<(String, String)> = match state
        .db
        .conn()
        .query_row(
            "SELECT image_path, mime FROM ocr_scans WHERE id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
    {
        Ok(v) => v,
        Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    };
    let Some((image_path, mime)) = row else {
        return err("скан не найден", StatusCode::NOT_FOUND);
    };
    if image_path.trim().is_empty() {
        return err("у скана нет изображения", StatusCode::NOT_FOUND);
    }
    let path = if std::path::Path::new(&image_path).is_absolute() {
        std::path::PathBuf::from(&image_path)
    } else {
        state.data_dir.join(&image_path)
    };
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(_) => return err("файл изображения не найден", StatusCode::NOT_FOUND),
    };
    let mime = if mime.trim().is_empty() { "application/octet-stream".to_string() } else { mime };
    let mut resp = bytes.into_response();
    if let Ok(v) = HeaderValue::from_str(&mime) {
        resp.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    resp
}

pub async fn history_handler(State(state): State<Arc<AppState>>) -> Response {
    let conn = state.db.conn();
    let mut stmt = match conn.prepare(
        "SELECT s.id, s.created_at, s.original_filename, s.ocr_text, s.fields_json, s.student_id,
                s.applied, s.status, st.full_name,
                (SELECT COUNT(*) FROM ocr_model_results r WHERE r.scan_id = s.id),
                (SELECT COUNT(*) FROM ocr_model_results r WHERE r.scan_id = s.id AND r.status = 'ok'),
                (SELECT AVG(r.agreement) FROM ocr_model_results r WHERE r.scan_id = s.id AND r.agreement IS NOT NULL),
                CASE WHEN s.image_path <> '' THEN 1 ELSE 0 END
         FROM ocr_scans s LEFT JOIN students st ON st.id = s.student_id
         ORDER BY s.id DESC LIMIT 100",
    ) {
        Ok(s) => s,
        Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    };
    let rows = stmt.query_map([], |r| {
        let fields_raw: String = r.get(4)?;
        let fields: Value = serde_json::from_str(&fields_raw).unwrap_or_else(|_| json!({}));
        let text: String = r.get(3)?;
        Ok(json!({
            "id": r.get::<_, i64>(0)?,
            "created_at": r.get::<_, String>(1)?,
            "original_filename": r.get::<_, String>(2)?,
            "ocr_text_preview": text.chars().take(200).collect::<String>(),
            "fields": fields,
            "student_id": r.get::<_, Option<i64>>(5)?,
            "student_name": r.get::<_, Option<String>>(8)?,
            "applied": r.get::<_, i64>(6)? != 0,
            "status": r.get::<_, String>(7)?,
            "results_total": r.get::<_, i64>(9)?,
            "results_ok": r.get::<_, i64>(10)?,
            "avg_agreement": r.get::<_, Option<f64>>(11)?,
            "has_image": r.get::<_, i64>(12)? != 0,
        }))
    });
    let list: Vec<Value> = match rows {
        Ok(it) => it.filter_map(|x| x.ok()).collect(),
        Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    };
    Json(json!({"scans": list})).into_response()
}

pub async fn model_stats_handler(State(state): State<Arc<AppState>>) -> Response {
    let conn = state.db.conn();
    let mut stmt = match conn.prepare(
        "SELECT model_id, MAX(model_name), COUNT(*),
                SUM(CASE WHEN status = 'ok' THEN 1 ELSE 0 END),
                SUM(CASE WHEN status = 'error' THEN 1 ELSE 0 END),
                AVG(CASE WHEN status = 'ok' THEN duration_ms END),
                AVG(CASE WHEN status = 'ok' AND tokens_per_sec > 0 THEN tokens_per_sec END),
                AVG(CASE WHEN status = 'ok' THEN agreement END),
                AVG(NULLIF(rating, 0)),
                SUM(used),
                SUM(CASE WHEN status = 'ok' THEN completion_tokens ELSE 0 END),
                SUM(loop_detected),
                MAX(created_at),
                SUM(CASE WHEN status = 'ok' AND parse_ok = 1 THEN 1 ELSE 0 END)
         FROM ocr_model_results GROUP BY model_id ORDER BY COUNT(*) DESC, model_id",
    ) {
        Ok(s) => s,
        Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    };
    let rows = stmt.query_map([], |r| {
        let calls: i64 = r.get(2)?;
        let ok: i64 = r.get(3)?;
        let parse_ok: i64 = r.get(13)?;
        let json_rate = if ok > 0 { Some((parse_ok as f64 / ok as f64 * 1000.0).round() / 1000.0) } else { None };
        Ok(json!({
            "model_id": r.get::<_, String>(0)?,
            "model_name": r.get::<_, String>(1)?,
            "calls": calls,
            "ok": ok,
            "errors": r.get::<_, i64>(4)?,
            "parse_rate": json_rate,
            "avg_duration_ms": r.get::<_, Option<f64>>(5)?,
            "avg_tps": r.get::<_, Option<f64>>(6)?,
            "avg_agreement": r.get::<_, Option<f64>>(7)?,
            "avg_rating": r.get::<_, Option<f64>>(8)?,
            "used_count": r.get::<_, i64>(9)?,
            "completion_tokens": r.get::<_, i64>(10)?,
            "loops": r.get::<_, i64>(11)?,
            "last_used": r.get::<_, Option<String>>(12)?,
        }))
    });
    let list: Vec<Value> = match rows {
        Ok(it) => it.filter_map(|x| x.ok()).collect(),
        Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    };
    Json(json!({"models": list})).into_response()
}

#[derive(Deserialize)]
pub struct RatingReq {
    #[serde(default)]
    pub rating: i64,
}

pub async fn rate_result_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Json(req): Json<RatingReq>,
) -> Response {
    let rating = req.rating.clamp(0, 5);
    match state.db.conn().execute(
        "UPDATE ocr_model_results SET rating = ?1 WHERE id = ?2",
        params![rating, id],
    ) {
        Ok(0) => err("результат не найден", StatusCode::NOT_FOUND),
        Ok(_) => Json(json!({"status": "ok", "rating": rating})).into_response(),
        Err(e) => err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    }
}

pub async fn delete_scan_handler(State(state): State<Arc<AppState>>, Path(id): Path<i64>) -> Response {
    let image_path: Option<String> = match state
        .db
        .conn()
        .query_row("SELECT image_path FROM ocr_scans WHERE id = ?1", params![id], |r| r.get(0))
        .optional()
    {
        Ok(v) => v,
        Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    };
    let Some(image_path) = image_path else {
        return err("скан не найден", StatusCode::NOT_FOUND);
    };
    match state.db.conn().execute("DELETE FROM ocr_scans WHERE id = ?1", params![id]) {
        Ok(_) => {
            if !image_path.trim().is_empty() {
                let p = if std::path::Path::new(&image_path).is_absolute() {
                    std::path::PathBuf::from(&image_path)
                } else {
                    state.data_dir.join(&image_path)
                };
                let _ = std::fs::remove_file(p);
            }
            Json(json!({"status": "ok"})).into_response()
        }
        Err(e) => err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_school_certificate() {
        let text = "МБОУ «Школа № 12 г. Примерска»\nГРАМОТА\nНаграждается\nИванов Иван, ученик 7А класса\nза 1 место в школьной олимпиаде по математике\nДиректор: Петрова А. А.\n12.05.2025";
        let f = parse_fields(text);
        assert_eq!(f.doc_type, "Грамота");
        assert_eq!(f.level, "Школьный");
        assert_eq!(f.result, "1 место");
        assert_eq!(f.subject, "Математика");
        assert_eq!(f.date, "2025-05-12");
        assert_eq!(f.group_name, "7А");
        assert!(f.student_name.contains("Иванов"));
        assert!(f.school.contains("Школа"));
        assert!(f.title.to_lowercase().contains("олимпиад"));
    }

    #[test]
    fn parses_diploma_and_dates() {
        let text = "ДИПЛОМ II СТЕПЕНИ\nвыдан Петрову Петру, группа ИП-21\nРегиональный конкурс проектов по информатике\nДата: 3 марта 2024 г.";
        let f = parse_fields(text);
        assert_eq!(f.doc_type, "Диплом");
        assert_eq!(f.level, "Региональный");
        assert_eq!(f.subject, "Информатика");
        assert_eq!(f.date, "2024-03-03");
        assert_eq!(f.group_name, "ИП-21");
        assert!(f.result.contains("II"));
    }

    #[test]
    fn extracts_llm_json_from_fences() {
        let raw = "```json\n{\"doc_type\":\"Грамота\",\"title\":\"Олимпиада\",\"result\":\"1 место\",\"date\":\"12.05.2025\"}\n```";
        let (f, ok) = parse_llm_fields(raw);
        assert!(ok);
        assert_eq!(f.doc_type, "Грамота");
        assert_eq!(f.date, "2025-05-12");
    }
}
