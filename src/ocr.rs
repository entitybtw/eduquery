//! Сканирование грамот и документов: загрузка фото, частичный OCR через tesseract,
//! эвристический разбор, распознавание документа vision-моделью и портфолио.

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
use base64::Engine as _;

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
    /// Краткая связная сводка документа для портфолио (делает модель).
    #[serde(default)]
    pub summary: String,
    /// Текст документа, распознанный моделью (в том числе по фотографии).
    #[serde(default)]
    pub recognized_text: String,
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
    let vision = pick_vision_model(&state);
    match tesseract_version(&state.tesseract_bin).await {
        Ok(version) => Json(json!({
            "available": true,
            "binary": state.tesseract_bin,
            "lang": state.tesseract_lang,
            "version": version,
            "vision_available": vision.is_some(),
            "vision_model": vision,
        }))
        .into_response(),
        Err(message) => Json(json!({
            "available": false,
            "binary": state.tesseract_bin,
            "lang": state.tesseract_lang,
            "message": message,
            "vision_available": vision.is_some(),
            "vision_model": vision,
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
    if cleaned.is_empty() {
        return OcrFields::default();
    }
    let lower = cleaned.to_lowercase().replace('ё', "е");
    let (doc_type, category) = detect_doc_type(&lower);
    let title = detect_title(&cleaned, &doc_type);
    let student_name = normalize_person_name_to_nominative(&extract_person_name(&cleaned));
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
        summary: String::new(),
        recognized_text: cleaned,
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

// ─────────────────────────────── ФИО: падежи и род ───────────────────────────────

/// Частые русские имена в именительном падеже (в нижнем регистре, ё → е).
/// Нужны, чтобы понимать род и возвращать ФИО из документа в именительный падеж:
/// «Виктории Вересаевой» → «Виктория Вересаева», «Иванову Ивану» → «Иванов Иван».
const FEMALE_NAMES: &[&str] = &[
    "александра", "алена", "алина", "алиса", "алла", "анастасия", "ангелина", "анна",
    "антонина", "арина", "валентина", "валерия", "варвара", "вера", "вероника",
    "виктория", "галина", "дарья", "диана", "евангелина", "евгения", "екатерина",
    "елена", "елизавета", "жанна", "злата", "зоя", "инна", "ирина", "карина",
    "кира", "клавдия", "кристина", "ксения", "лада", "лариса", "леся", "лидия",
    "лилия", "любовь", "людмила", "маргарита", "марина", "мария", "марина", "милана",
    "мирослава", "надежда", "наталья", "наталия", "нелли", "нина", "оксана", "олеся",
    "ольга", "полина", "раиса", "регина", "роза", "сабина", "светлана", "снежана",
    "софия", "софья", "станислава", "стефания", "таисия", "тамара", "татьяна",
    "ульяна", "фаина", "эвелина", "элина", "эльвира", "эмилия", "юлиана", "юлия",
    "яна", "ясмина",
];

const MALE_NAMES: &[&str] = &[
    "александр", "алексей", "анатолий", "андрей", "антон", "аркадий", "арсений",
    "артем", "артур", "богдан", "борис", "вадим", "валентин", "валерий", "василий",
    "виктор", "виталий", "владимир", "владислав", "всеволод", "вячеслав", "гавриил",
    "геннадий", "георгий", "герман", "глеб", "григорий", "даниил", "данил", "данила",
    "денис", "дмитрий", "евгений", "егор", "ефим", "захар", "иван", "игнат", "игорь",
    "илья", "иннокентий", "кирилл", "константин", "лев", "леонид", "макар", "максим",
    "марк", "матвей", "михаил", "никита", "николай", "олег", "павел", "петр", "платон",
    "прохор", "роман", "ростислав", "руслан", "савелий", "семен", "сергей", "станислав",
    "степан", "тамерлан", "тимофей", "тимур", "федор", "филипп", "эдуард", "эльдар",
    "эмиль", "юрий", "ярослав", "саша", "дима", "ваня", "петя", "миша", "андрей",
];

fn in_name_list(token_lower: &str, list: &[&str]) -> bool {
    list.iter().any(|x| *x == token_lower)
}

fn drop_last_chars(s: &str, n: usize) -> String {
    let count = s.chars().count();
    s.chars().take(count.saturating_sub(n)).collect()
}

fn map_last_chars(orig: &str, lower: &str, suffix: &str, replacement: &str) -> Option<String> {
    if !lower.ends_with(suffix) {
        return None;
    }
    let stem = drop_last_chars(orig, suffix.chars().count());
    let mut out = format!("{stem}{replacement}");
    if orig.chars().next().map(|c| c.is_uppercase()).unwrap_or(false) {
        if let Some(first) = out.chars().next() {
            let upper: String = first.to_uppercase().collect();
            out = format!("{upper}{}", out.chars().skip(1).collect::<String>());
        }
    }
    Some(out)
}

fn capitalize_like(orig: &str, mapped: &str) -> String {
    let mut out = mapped.to_string();
    if orig.chars().next().map(|c| c.is_uppercase()).unwrap_or(false) {
        if let Some(first) = out.chars().next() {
            let upper: String = first.to_uppercase().collect();
            out = format!("{upper}{}", out.chars().skip(1).collect::<String>());
        }
    }
    out
}

/// Попробовать вернуть имя из падежной формы в именительный по словарю частых имён.
fn guess_known_name(orig: &str, lower: &str) -> Option<(String, bool)> {
    let direct_f = in_name_list(lower, FEMALE_NAMES);
    let direct_m = in_name_list(lower, MALE_NAMES);
    if direct_f != direct_m {
        return Some((orig.to_string(), direct_f));
    }
    if direct_f && direct_m {
        // Неоднозначное имя (например, Саша) — пусть род определит другой токен.
        return None;
    }
    // Женские имена на -ия (-ии, -ию, -ией) и на -ья (-ье, -ью, -ьей).
    for (suf, repl) in [("ией", "ия"), ("ии", "ия"), ("ию", "ия")] {
        if lower.ends_with(suf) {
            let cand = format!("{}{}", drop_last_chars(lower, suf.chars().count()), repl);
            if in_name_list(&cand, FEMALE_NAMES) && !in_name_list(&cand, MALE_NAMES) {
                if let Some(out) = map_last_chars(orig, lower, suf, repl) {
                    return Some((out, true));
                }
            }
        }
    }
    for (suf, repl) in [("ьей", "ья"), ("ьею", "ья"), ("ье", "ья"), ("ью", "ья")] {
        if lower.ends_with(suf) {
            let cand = format!("{}{}", drop_last_chars(lower, suf.chars().count()), repl);
            if in_name_list(&cand, FEMALE_NAMES) {
                if let Some(out) = map_last_chars(orig, lower, suf, repl) {
                    return Some((out, true));
                }
            }
        }
    }
    // Обычные окончания косвенных падежей: проверяем основы на списки имён.
    for suf in ["ою", "ой", "ы", "е", "у", "ей", "ею", "и", "ом", "а", "я", "ю", "ем"] {
        if !lower.ends_with(suf) {
            continue;
        }
        let stem = drop_last_chars(orig, suf.chars().count());
        let stem_lower = drop_last_chars(lower, suf.chars().count());
        // Мужские: основа как есть, + й, + ь, + а, + я.
        for cand_lower in [
            stem_lower.clone(),
            format!("{stem_lower}й"),
            format!("{stem_lower}ь"),
            format!("{stem_lower}а"),
            format!("{stem_lower}я"),
        ] {
            if in_name_list(&cand_lower, MALE_NAMES) && !in_name_list(&cand_lower, FEMALE_NAMES) {
                let repl = cand_lower.strip_prefix(&stem_lower).unwrap_or("");
                let mapped = format!("{}{}", stem, repl);
                return Some((capitalize_like(orig, &mapped), false));
            }
        }
        // Женские: основа + а / я.
        for cand_lower in [format!("{stem_lower}а"), format!("{stem_lower}я")] {
            if in_name_list(&cand_lower, FEMALE_NAMES) && !in_name_list(&cand_lower, MALE_NAMES) {
                let repl = cand_lower.strip_prefix(&stem_lower).unwrap_or("");
                let mapped = format!("{}{}", stem, repl);
                return Some((capitalize_like(orig, &mapped), true));
            }
        }
    }
    None
}

fn is_female_patronymic(lower: &str) -> bool {
    ["овна", "евна", "ична", "инична", "овне", "евне", "ичне", "овну", "евну",
     "ичну", "овной", "евной", "ичной", "овною", "евною", "ичною"]
        .iter()
        .any(|s| lower.ends_with(s))
}

fn is_male_patronymic(lower: &str) -> bool {
    ["ович", "евич", "ич", "овича", "евича", "ича", "овичу", "евичу", "ичу",
     "овичем", "евичем", "ичем", "овиче", "евиче", "иче"]
        .iter()
        .any(|s| lower.ends_with(s))
}

fn normalize_patronymic(orig: &str, lower: &str) -> Option<(String, bool)> {
    let female_rules = [
        ("овною", "овна"), ("овной", "овна"), ("овне", "овна"), ("овну", "овна"),
        ("евною", "евна"), ("евной", "евна"), ("евне", "евна"), ("евну", "евна"),
        ("ичною", "ична"), ("ичной", "ична"), ("ичне", "ична"), ("ичну", "ична"),
        ("иничной", "инична"), ("инична", "инична"),
    ];
    for (suf, repl) in female_rules {
        if lower.ends_with(suf) && !lower.ends_with(repl) {
            if let Some(out) = map_last_chars(orig, lower, suf, repl) {
                return Some((out, true));
            }
        }
    }
    if is_female_patronymic(lower) {
        return Some((orig.to_string(), true));
    }
    let male_rules = [
        ("овичем", "ович"), ("овичу", "ович"), ("овича", "ович"), ("овиче", "ович"),
        ("евичем", "евич"), ("евичу", "евич"), ("евича", "евич"), ("евиче", "евич"),
        ("ичем", "ич"), ("ичу", "ич"), ("ича", "ич"), ("иче", "ич"),
    ];
    for (suf, repl) in male_rules {
        if lower.ends_with(suf) && !lower.ends_with(repl) {
            if let Some(out) = map_last_chars(orig, lower, suf, repl) {
                return Some((out, false));
            }
        }
    }
    if is_male_patronymic(lower) {
        return Some((orig.to_string(), false));
    }
    None
}

fn surname_gender_clue(lower: &str) -> Option<bool> {
    if ["овой", "евой", "иной", "ыной", "ою", "ая", "яя", "ская", "цкая",
        "ова", "ева", "ина", "ына"].iter().any(|s| lower.ends_with(s))
    {
        return Some(true);
    }
    if ["ову", "еву", "ину", "ыну", "овым", "евым", "иным", "ыным",
        "ского", "скому", "ским", "ском", "ого", "ому", "ым"]
        .iter()
        .any(|s| lower.ends_with(s))
    {
        return Some(false);
    }
    None
}

/// Фамилия в именительном падеже с учётом рода.
fn normalize_surname(orig: &str, lower: &str, female: Option<bool>) -> String {
    if orig.chars().count() <= 2 || orig.contains('.') {
        return orig.to_string();
    }
    let fem = female.unwrap_or_else(|| surname_gender_clue(lower).unwrap_or(false));
    if fem {
        for (suf, repl) in [("ою", "а"), ("ую", "ая"), ("юю", "яя")] {
            if lower.ends_with(suf) {
                if let Some(out) = map_last_chars(orig, lower, suf, repl) {
                    return out;
                }
            }
        }
        if lower.ends_with("ой") {
            let stem_lower = drop_last_chars(lower, 2);
            let stem = drop_last_chars(orig, 2);
            let repl = if stem_lower.ends_with("ов")
                || stem_lower.ends_with("ев")
                || stem_lower.ends_with("ин")
                || stem_lower.ends_with("ын")
            {
                "а"
            } else {
                "ая"
            };
            return capitalize_like(orig, &format!("{stem}{repl}"));
        }
        if lower.ends_with("ей") {
            let stem = drop_last_chars(orig, 2);
            return capitalize_like(orig, &format!("{stem}яя"));
        }
        return orig.to_string();
    }
    // Мужские фамилии: прилагательные (-ский) и -ов/-ев/-ин/-ын.
    for (suf, repl) in [
        ("ского", "ский"), ("скому", "ский"), ("ским", "ский"), ("ском", "ский"),
    ] {
        if lower.ends_with(suf) {
            if let Some(out) = map_last_chars(orig, lower, suf, repl) {
                return out;
            }
        }
    }
    for suf in ["ым", "ом", "у", "а", "е"] {
        if lower.ends_with(suf) {
            let cand_lower = drop_last_chars(lower, suf.chars().count());
            if ["ов", "ев", "ин", "ын"].iter().any(|e| cand_lower.ends_with(e)) {
                let cand = drop_last_chars(orig, suf.chars().count());
                return capitalize_like(orig, &cand);
            }
        }
    }
    // Мягкий знак в мужских фамилиях: «Гоголю» → «Гоголь».
    if lower.ends_with('ю') || lower.ends_with('я') || lower.ends_with("ем") || lower.ends_with('е') {
        let suf_len = if lower.ends_with("ем") { 2 } else { 1 };
        let stem = drop_last_chars(orig, suf_len);
        if stem.chars().last().map(|c| c.is_alphabetic()).unwrap_or(false) {
            // Не трогаем уже известные окончания -ов/-ев/-ин.
            let cand_lower = drop_last_chars(lower, suf_len);
            if !["ов", "ев", "ин", "ын"].iter().any(|e| cand_lower.ends_with(e)) {
                return capitalize_like(orig, &format!("{stem}ь"));
            }
        }
    }
    orig.to_string()
}

/// Привести ФИО из косвенного падежа в именительный, понимая род:
/// «Виктории Вересаевой» → «Виктория Вересаева», «Иванову Ивану» → «Иванов Иван».
pub fn normalize_person_name_to_nominative(name: &str) -> String {
    let raw_tokens: Vec<String> = name
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| matches!(c, ',' | ';' | ':' | '!' | '?' | '«' | '»' | '"' | '(' | ')')).to_string())
        .filter(|w| !w.is_empty())
        .collect();
    if raw_tokens.is_empty() {
        return String::new();
    }
    // Определяем род по отчеству/имени, затем по окончанию фамилии.
    let mut gender: Option<bool> = None; // true — женский
    for tok in &raw_tokens {
        let lower = tok.to_lowercase().replace('ё', "е");
        if let Some((_, female)) = normalize_patronymic(tok, &lower) {
            gender = Some(female);
            break;
        }
        if let Some((_, female)) = guess_known_name(tok, &lower) {
            gender = Some(female);
            break;
        }
    }
    if gender.is_none() {
        for tok in &raw_tokens {
            let lower = tok.to_lowercase().replace('ё', "е");
            if let Some(female) = surname_gender_clue(&lower) {
                gender = Some(female);
                break;
            }
        }
    }
    let mut out = Vec::with_capacity(raw_tokens.len());
    for tok in &raw_tokens {
        if tok.chars().count() <= 2 || tok.contains('.') {
            out.push(tok.clone());
            continue;
        }
        let lower = tok.to_lowercase().replace('ё', "е");
        if let Some((p, _)) = normalize_patronymic(tok, &lower) {
            out.push(p);
            continue;
        }
        if let Some((n, female)) = guess_known_name(tok, &lower) {
            if gender.is_none() || gender == Some(female) {
                out.push(n);
                continue;
            }
        }
        if tok.contains('-') {
            let parts: Vec<String> = tok
                .split('-')
                .map(|p| {
                    let pl = p.to_lowercase().replace('ё', "е");
                    normalize_surname(p, &pl, gender)
                })
                .collect();
            out.push(parts.join("-"));
        } else {
            out.push(normalize_surname(tok, &lower, gender));
        }
    }
    out.join(" ")
}

/// Заменить в тексте вердикта падежные формы ФИО на именительные, если модель
/// написала их в косвенном падеже (например, «Виктории Вересаевой»).
fn normalize_name_mentions(text: &str, raw_name: &str, nominative: &str) -> String {
    let raw_tokens: Vec<String> = raw_name.split_whitespace().map(|s| s.to_lowercase()).collect();
    let norm_tokens: Vec<String> = nominative.split_whitespace().map(|s| s.to_string()).collect();
    if raw_tokens.len() != norm_tokens.len() || raw_tokens.join(" ") == norm_tokens.join(" ").to_lowercase() {
        return text.to_string();
    }
    let mut out = Vec::new();
    for chunk in text.split_inclusive(char::is_whitespace) {
        let (word, tail) = chunk.split_at(
            chunk
                .find(|c: char| !c.is_alphabetic() && c != '-')
                .unwrap_or(chunk.len()),
        );
        let low = word.to_lowercase().replace('ё', "е");
        let mut replaced = None;
        for (r, n) in raw_tokens.iter().zip(norm_tokens.iter()) {
            if low == *r {
                replaced = Some(capitalize_like(word, n));
                break;
            }
        }
        match replaced {
            Some(w) => {
                out.push(w);
                out.push(tail.to_string());
            }
            None => out.push(chunk.to_string()),
        }
    }
    out.concat()
}

/// Сравнение частей ФИО с учётом падежных окончаний: «Нестеровой» ~ «Нестерова»,
/// «Татьяне» ~ «Татьяна». Требуем длинный общий префикс, чтобы не путать разные имена.
fn name_token_matches(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let min_len = a.chars().count().min(b.chars().count());
    if min_len < 3 {
        return false;
    }
    let need = if min_len <= 5 { min_len.saturating_sub(1) } else { min_len.saturating_sub(2) };
    a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count() >= need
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
        let all_present = name_tokens
            .iter()
            .all(|t| hay_tokens.iter().any(|h| name_token_matches(t, h)));
        let mut score = if !name_norm.is_empty() && hay.contains(&name_norm) {
            1.0
        } else if all_present {
            0.98
        } else {
            let present = name_tokens
                .iter()
                .filter(|t| hay_tokens.iter().any(|h| name_token_matches(t, h)))
                .count();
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
        "summary": f.summary,
        "recognized_text": f.recognized_text,
    })
}

fn model_display_name(id: &str) -> String {
    crate::models::catalog_entry(id)
        .map(|c| c.name.to_string())
        .unwrap_or_else(|| id.to_string())
}

/// Идентификатор активной модели (по имени файла `<id>.gguf`).
fn active_model_id(state: &AppState) -> Option<String> {
    let path = state.engine.active_model()?;
    std::path::Path::new(&path)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
}

/// Установленная vision-модель с проектором: сначала активная, затем из каталога, затем любая.
fn pick_vision_model(state: &AppState) -> Option<String> {
    let files = state.store.list_files();
    let with_mmproj: Vec<String> = files
        .into_iter()
        .filter(|(id, _)| state.store.has_mmproj(id))
        .map(|(id, _)| id)
        .collect();
    if with_mmproj.is_empty() {
        return None;
    }
    if let Some(active) = active_model_id(state) {
        if with_mmproj.iter().any(|id| id == &active) {
            return Some(active);
        }
    }
    if let Some(id) = with_mmproj.iter().find(|id| crate::models::is_vision(id)) {
        return Some(id.clone());
    }
    with_mmproj.first().cloned()
}

fn installed_model_ids(state: &AppState) -> Vec<String> {
    state
        .store
        .list_files()
        .into_iter()
        .map(|(id, _)| id)
        .collect()
}

/// Выбрать модель для анализа документа: явная → vision → активная → первая установленная.
fn select_analyze_model(state: &AppState, explicit: Option<&str>) -> Result<String, String> {
    if let Some(raw) = explicit {
        let id = server::sanitize_id(raw.trim());
        if !id.is_empty() {
            if !state.store.path_for(&id).exists() {
                return Err(format!(
                    "модель «{id}» не найдена — скачайте её в разделе «Модели»"
                ));
            }
            return Ok(id);
        }
    }
    if let Some(id) = pick_vision_model(state) {
        return Ok(id);
    }
    if let Some(active) = active_model_id(state) {
        if state.store.path_for(&active).exists() {
            return Ok(active);
        }
    }
    installed_model_ids(state)
        .into_iter()
        .next()
        .ok_or_else(|| "нет установленных моделей — скачайте модель в разделе «Модели»".to_string())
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

    let (text, ocr_error) = match run_tesseract(&state, &full_path).await {
        Ok(t) => (t, None),
        Err(msg) => {
            // Без tesseract фотографию всё ещё может прочитать vision-модель.
            if pick_vision_model(&state).is_some() {
                (String::new(), Some(msg))
            } else {
                let _ = std::fs::remove_file(&full_path);
                return err(msg, StatusCode::SERVICE_UNAVAILABLE);
            }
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
                                   fields_json, parser_fields_json, student_id, status, error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'recognized', ?9)",
            params![
                original_name.chars().take(180).collect::<String>(),
                relative,
                mime,
                bytes.len() as i64,
                text,
                fields_json,
                fields_json,
                student_id,
                ocr_error.clone().unwrap_or_default()
            ],
        );
        if let Err(e) = inserted {
            return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR);
        }
        (conn.last_insert_rowid(), matched)
    };

    let vision_available = pick_vision_model(&state).is_some();
    Json(json!({
        "status": "ok",
        "scan_id": scan_id,
        "text": text,
        "fields": fields_summary(&fields),
        "parser_fields": fields_summary(&fields),
        "match": matched,
        "image_url": format!("/api/v1/ocr/scans/{scan_id}/image"),
        "ocr_error": ocr_error,
        "vision_available": vision_available,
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
    #[serde(default)]
    pub student_id: Option<i64>,
    /// Если ученика ещё нет в базе — создать его и сразу привязать документ.
    #[serde(default)]
    pub new_student: Option<students::NewStudent>,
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

/// Общий путь применения скана в портфолио: используется и ручной кнопкой,
/// и автоматическим добавлением после анализа фотографии.
fn apply_scan_to_portfolio(
    state: &AppState,
    scan_id: Option<i64>,
    student_id: i64,
    student_name: &str,
    f: &OcrFields,
    update_school: bool,
    custom: &HashMap<String, String>,
    used_result_id: Option<i64>,
    auto_applied: bool,
    scan_meta: Option<&(String, String, String)>,
) -> Result<i64, String> {
    let doc_type = f.doc_type.trim();
    let title = resolve_title(f);
    let category = if !f.category.trim().is_empty() {
        f.category.trim().to_string()
    } else if !doc_type.is_empty() {
        doc_type.to_string()
    } else {
        "Достижение".to_string()
    };
    let summary = if !f.summary.trim().is_empty() {
        summary_with_student(&f.summary, &f.student_name)
    } else {
        fallback_summary(f)
    };
    // Сводка модели показывается в карточке ученика и участвует в контексте ИИ.
    let comment = summary.clone();

    let raw_text = scan_meta.map(|s| s.0.clone()).unwrap_or_default();
    let recognized_text = if !f.recognized_text.trim().is_empty() {
        f.recognized_text.trim().to_string()
    } else {
        raw_text.clone()
    };
    let image_url = match (scan_id, scan_meta) {
        (Some(id), Some(m)) if !m.2.trim().is_empty() => {
            Some(format!("/api/v1/ocr/scans/{id}/image"))
        }
        _ => None,
    };
    let mut details = json!({
        "source": "ocr",
        "scan_id": scan_id,
        "doc_type": doc_type,
        "title": title,
        "summary": summary,
        "result": f.result.trim(),
        "student_name": f.student_name.trim(),
        "school": f.school.trim(),
        "group_name": f.group_name.trim(),
        "raw_text": raw_text.chars().take(4000).collect::<String>(),
        "recognized_text": recognized_text.chars().take(4000).collect::<String>(),
    });
    if let Some(url) = &image_url {
        if let Some(obj) = details.as_object_mut() {
            obj.insert("image_url".into(), json!(url));
            obj.insert("photo".into(), json!(url));
        }
    }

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
    let activity_id = students::add_record_with_details(&state.db, student_id, &row, &details)
        .map_err(|e| format!("не удалось добавить запись в портфолио: {e}"))?;

    if update_school {
        let school = f.school.trim();
        if !school.is_empty() {
            let _ = state.db.conn().execute(
                "UPDATE students SET school = ?1, updated_at = datetime('now') WHERE id = ?2",
                params![school, student_id],
            );
        }
    }
    if !custom.is_empty() {
        if let Err(e) = columns::set_values(&state.db, student_id, custom) {
            tracing::warn!("ocr apply custom: {e:#}");
        }
    }

    if let Some(scan_id) = scan_id {
        let conn = state.db.conn();
        let fields_json = serde_json::to_string(f).unwrap_or_else(|_| "{}".into());
        let _ = conn.execute(
            "UPDATE ocr_scans SET fields_json = ?1, student_id = ?2, applied = 1,
                    applied_activity_id = ?3, auto_applied = ?4, status = 'applied',
                    error = '', updated_at = datetime('now')
             WHERE id = ?5",
            params![
                fields_json,
                student_id,
                activity_id,
                auto_applied as i64,
                scan_id
            ],
        );
        if let Some(rid) = used_result_id {
            let _ = conn.execute(
                "UPDATE ocr_model_results SET used = 1 WHERE id = ?1 AND scan_id = ?2",
                params![rid, scan_id],
            );
        }
    }
    let _ = student_name;
    Ok(activity_id)
}

pub async fn apply_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ApplyReq>,
) -> Response {
    let scan: Option<(String, String, String, String)> = if let Some(scan_id) = req.scan_id {
        let conn = state.db.conn();
        match conn
            .query_row(
                "SELECT ocr_text, original_filename, image_path, fields_json FROM ocr_scans WHERE id = ?1",
                params![scan_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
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

    // Упрощённый сценарий: интерфейс передаёт только scan_id и student_id,
    // а поля и сводку берём из распознавания, сохранённого у скана.
    let mut fields = req.fields.clone();
    let req_empty = fields.doc_type.trim().is_empty()
        && fields.title.trim().is_empty()
        && fields.student_name.trim().is_empty()
        && fields.summary.trim().is_empty()
        && fields.recognized_text.trim().is_empty();
    if req_empty {
        if let Some((_, _, _, fields_raw)) = scan.as_ref() {
            if let Ok(stored) = serde_json::from_str::<OcrFields>(fields_raw) {
                fields = stored;
            }
        }
    }
    if !fields.student_name.trim().is_empty() {
        fields.student_name = normalize_person_name_to_nominative(&fields.student_name);
    }
    if fields.summary.trim().is_empty() {
        fields.summary = fallback_summary(&fields);
    }
    fields.summary = summary_with_student(&fields.summary, &fields.student_name);

    // Существующий ученик или создание нового из полей документа.
    let mut created_student = false;
    let (student_id, student_name): (i64, String) = if let Some(mut new_student) = req.new_student.clone() {
        if new_student.full_name.trim().is_empty() {
            new_student.full_name = fields.student_name.clone();
        }
        if new_student.group_name.trim().is_empty() {
            new_student.group_name = fields.group_name.clone();
        }
        if new_student.school.trim().is_empty() {
            new_student.school = fields.school.clone();
        }
        new_student.full_name = normalize_person_name_to_nominative(&new_student.full_name);
        if new_student.full_name.trim().is_empty() {
            return err("укажите ФИО нового ученика", StatusCode::BAD_REQUEST);
        }
        fields.student_name = new_student.full_name.clone();
        if !new_student.group_name.trim().is_empty() {
            fields.group_name = new_student.group_name.trim().to_string();
        }
        if !new_student.school.trim().is_empty() {
            fields.school = new_student.school.trim().to_string();
        }
        match students::create_student(&state.db, &new_student) {
            Ok(id) => {
                created_student = true;
                (id, new_student.full_name.trim().to_string())
            }
            Err(e) => return err(format!("не удалось создать ученика: {e}"), StatusCode::BAD_REQUEST),
        }
    } else {
        let Some(sid) = req.student_id else {
            return err("не выбран ученик", StatusCode::BAD_REQUEST);
        };
        let existing_student: Option<String> = match state
            .db
            .conn()
            .query_row("SELECT full_name FROM students WHERE id = ?1", params![sid], |r| r.get(0))
            .optional()
        {
            Ok(v) => v,
            Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
        };
        match existing_student {
            Some(name) => (sid, name),
            None => return err("ученик не найден", StatusCode::NOT_FOUND),
        }
    };

    let scan_meta = scan
        .as_ref()
        .map(|(t, f, p, _)| (t.clone(), f.clone(), p.clone()));
    let activity_id = match apply_scan_to_portfolio(
        &state,
        req.scan_id,
        student_id,
        &student_name,
        &fields,
        req.update_school,
        &req.custom,
        req.used_result_id,
        false,
        scan_meta.as_ref(),
    ) {
        Ok(id) => id,
        Err(e) => return err(e, StatusCode::BAD_REQUEST),
    };

    Json(json!({
        "status": "ok",
        "activity_id": activity_id,
        "student_id": student_id,
        "student_name": student_name,
        "summary": fields.summary,
        "created_student": created_student,
    }))
    .into_response()
}

// ─────────────────────────────── HTTP: распознавание документа моделью ───────────────────────────────

const OCR_SYSTEM_PROMPT: &str = "\
Ты распознаёшь грамоты, дипломы, сертификаты, благодарности и другие документы об успехах ученика \
и составляешь подробный вердикт по документу для портфолио ученика. \
Если передано изображение — анализируй само изображение целиком: расположение и порядок текстовых блоков, заголовки, рамки, шрифты, логотипы, эмблемы, гербы, печати, штампы, подписи и даты. \
Документ может быть повёрнут на 90 или 180 градусов, вверх ногами или слегка наклонён — мысленно разверни его и читай текст в правильном логическом порядке; повёрнутый документ всё равно нужно полностью распознать. \
Печати, штампы, подписи и рукописные пометки могут перекрывать часть текста: читай текст под печатью по видимым фрагментам и смыслу, восстанавливай закрытые слова, не пропускай строки из-за печати и отделяй текст документа от текста печати и штампа. \
Определяй тип документа и организацию/школу в том числе по логотипу, эмблеме и печатям, а не только по отдельным словам. \
Если передан только текст OCR — он может быть частичным и с ошибками; восстанови документ по смыслу. \
Отвечай ТОЛЬКО одним JSON-объектом без пояснений и без markdown. \
Ключи JSON: recognized_text, summary, doc_type, title, student_name, school, group_name, level, result, subject, date, comment, category. \
recognized_text — полный распознанный текст документа в логическом порядке, как он написан на изображении. \
summary — главное поле: подробный связный вердикт по документу на 3–5 предложений простыми словами. Напиши: что это за документ и какая организация/школа его выдала (если это есть в документе); кому он выдан — обязательно назови ФИО ученика в именительном падеже, а также класс/группу и школу, если они есть; за что или в честь чего выдан документ, название события/конкурса/олимпиады/курса; какой результат, место, награда, предмет или уровень указаны; когда выдан документ, если указана дата. Пиши развёрнуто и конкретно, не перечисляй поля списком и не повторяй канцелярские шаблоны вроде «Награждается…» или «Настоящая грамота…». \
doc_type — вид документа: Грамота, Диплом, Благодарность, Сертификат, Медаль или Достижение; category — то же или более точный вид (например «Похвальная грамота»). \
title — короткое название события, конкурса, олимпиады, курса или номинации (например «Онлайн-курс „Интернет-маркетинг 2.0“» или «Школьная олимпиада по математике»). Не пиши в title просто «Грамота», «Награждается» или обрывок фразы. \
student_name — ФИО ученика строго в именительном падеже и с правильным родом. Понимай косвенные падежи и женские/мужские формы: если в документе «Виктории Вересаевой» или «Виктории Вересаевой вручается…», пиши «Виктория Вересаева»; «Иванову Ивану» → «Иванов Иван»; «Нестеровой Татьяне» → «Нестерова Татьяна». Женские фамилии на -ова/-ева/-ина, мужские на -ов/-ев/-ин. Только имя без подписей и должностей. \
result — результат или награда: «1 место», «победитель», «призёр», «лауреат» и т. п., если указано. \
subject — предмет или тема, если указаны. \
level — один из вариантов: Школьный, Муниципальный, Региональный, Всероссийский, Международный или пустая строка. \
date — дата документа в формате ГГГГ-ММ-ДД, если она есть. \
Не придумывай данные, которых нет в документе: если поле не встречается, оставь пустую строку.";

fn build_ocr_extract_prompt(text: &str) -> String {
    format!(
        "OCR-текст документа (частичный, может содержать ошибки и пропуски):\n---\n{}\n---\n\nВосстанови документ по смыслу и верни JSON со всеми ключами из системной инструкции: в summary — подробный связный вердикт на 3–5 предложений, в title — название события/конкурса/курса, в recognized_text — полный исправленный текст документа.",
        text.chars().take(8000).collect::<String>()
    )
}

fn build_ocr_vision_prompt() -> String {
    String::from(
        "На изображении — документ ученика (грамота, диплом, сертификат, благодарность или другой). \
Самостоятельно прочитай изображение: определи расположение и порядок блоков, заголовки, логотип/эмблему/герб, печати, штампы, подписи и даты. \
Если документ повёрнут на 90 или 180 градусов, вверх ногами или наклонён — мысленно разверни его и прочитай все строки в правильном порядке. \
Если текст перекрыт печатью, штампом или подписью — прочитай его по видимым частям и восстанови по смыслу, не пропуская закрытые слова и строки. \
По оформлению и логотипу пойми, какой это документ и какая организация/школа его выдала. \
Верни JSON со всеми ключами из системной инструкции: в summary — подробный связный вердикт на 3–5 предложений (тип документа, организация, ФИО ученика в именительном падеже с правильным родом, класс/группа, событие, результат, предмет, уровень, дата), в title — название события/конкурса/курса, в recognized_text — полный текст документа в логическом порядке (включая текст под печатью и повёрнутые/наклонённые строки). \
Не пересказывай документ вместо распознавания: поля должны опираться на текст и реквизиты документа.",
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
        summary: pick(v, &["summary", "сводка", "краткое_описание", "кратко"]),
        recognized_text: pick(v, &[
            "recognized_text",
            "text",
            "ocr_text",
            "распознанный_текст",
            "текст",
            "document_text",
        ]),
    };
    if f.category.is_empty() && !f.doc_type.is_empty() {
        f.category = f.doc_type.clone();
    }
    if f.title.is_empty() && !f.doc_type.is_empty() {
        f.title = f.doc_type.clone();
    }
    f.date = extract_date(&f.date);
    f.recognized_text = clean_text(&f.recognized_text);
    f
}

fn normalize_level(raw: &str) -> String {
    let lower = raw.trim().to_lowercase();
    if lower.is_empty() {
        return String::new();
    }
    for (needle, canon) in [
        ("международ", "Международный"),
        ("всероссий", "Всероссийский"),
        ("регион", "Региональный"),
        ("муницип", "Муниципальный"),
        ("школьн", "Школьный"),
    ] {
        if lower.contains(needle) {
            return canon.to_string();
        }
    }
    String::new()
}

fn is_generic_title(title: &str, doc_type: &str) -> bool {
    let t = title.trim().to_lowercase();
    if t.is_empty() {
        return true;
    }
    let dt = doc_type.trim().to_lowercase();
    if !dt.is_empty() && (t == dt || t.contains(&dt)) {
        return true;
    }
    matches!(
        t.as_str(),
        "награждается"
            | "награждение"
            | "грамота"
            | "диплом"
            | "сертификат"
            | "благодарность"
            | "благодарственное письмо"
            | "почетная грамота"
            | "почётная грамота"
    )
}

fn looks_like_fragment(title: &str) -> bool {
    let t = title.trim();
    if t.chars().count() < 3 {
        return true;
    }
    matches!(t.chars().last().unwrap(), '!' | '?' | ',' | ';' | ':')
}

fn meaningful_title(title: &str, doc_type: &str) -> bool {
    !title.trim().is_empty()
        && !is_generic_title(title, doc_type)
        && !looks_like_fragment(title)
}

/// Подробный вердикт по полям, если модель не вернула его текстом.
fn fallback_summary(f: &OcrFields) -> String {
    let doc = if !f.doc_type.trim().is_empty() {
        f.doc_type.trim()
    } else {
        "Документ"
    };
    let mut s = doc.to_string();
    let title = f.title.trim();
    if meaningful_title(title, &f.doc_type) {
        s.push_str(&format!(" «{}»", title));
    }
    if !f.student_name.trim().is_empty() {
        s.push_str(&format!(" — документ ученика: {}", f.student_name.trim()));
    } else {
        s.push_str(" — документ об успехах ученика");
    }
    if !f.group_name.trim().is_empty() {
        s.push_str(&format!(", класс/группа: {}", f.group_name.trim()));
    }
    if !f.school.trim().is_empty() {
        s.push_str(&format!(", школа/организация: {}", f.school.trim()));
    }
    if !matches!(s.chars().last(), Some('.') | Some('!') | Some('?')) {
        s.push('.');
    }
    let mut details: Vec<String> = Vec::new();
    if !f.result.trim().is_empty() {
        details.push(format!("Результат или награда: {}", f.result.trim()));
    }
    if !f.subject.trim().is_empty() {
        details.push(format!("Предмет или тема: {}", f.subject.trim()));
    }
    if !f.level.trim().is_empty() {
        details.push(format!("Уровень: {}", f.level.trim()));
    }
    if !f.date.trim().is_empty() {
        details.push(format!("Дата документа: {}", f.date.trim()));
    }
    let comment = f.comment.trim();
    if !comment.is_empty() && !s.contains(comment) {
        details.push(format!("Дополнительно: {comment}"));
    }
    if !details.is_empty() {
        s.push(' ');
        s.push_str(&details.join(". "));
        s.push('.');
    }
    s
}

/// Есть ли в сводке ФИО ученика (с учётом падежных окончаний).
fn summary_has_student(summary: &str, student_name: &str) -> bool {
    let name_tokens: Vec<String> = norm_compare(student_name)
        .split_whitespace()
        .map(str::to_string)
        .collect();
    if name_tokens.is_empty() {
        return true;
    }
    let sum_tokens = token_set(summary);
    name_tokens
        .iter()
        .all(|t| sum_tokens.iter().any(|h| name_token_matches(t, h)))
}

/// Если модель не назвала ученика в сводке, дописываем ФИО в скобках.
fn summary_with_student(summary: &str, student_name: &str) -> String {
    let summary = summary.trim();
    let name = student_name.trim();
    if name.is_empty() || summary.is_empty() || summary_has_student(summary, name) {
        return summary.to_string();
    }
    let base = summary.trim_end_matches(['.', '!', '?']).trim();
    format!("{} ({}).", base, name)
}

/// Короткий заголовок для портфолио: осмысленное название события, иначе вид документа.
fn resolve_title(f: &OcrFields) -> String {
    let t = f.title.trim();
    if meaningful_title(t, &f.doc_type) {
        return t.chars().take(180).collect();
    }
    let dt = f.doc_type.trim();
    if !dt.is_empty() {
        return dt.chars().take(180).collect();
    }
    let summary = f.summary.trim();
    if !summary.is_empty() {
        let first = summary
            .split(['.', '!', '?'])
            .next()
            .unwrap_or("")
            .trim();
        if !first.is_empty() && first.chars().count() <= 90 {
            return first.to_string();
        }
    }
    "Достижение".to_string()
}

/// Слияние эвристического разбора и ответа модели.
///
/// Для текстовых моделей (они видят только OCR-текст) приоритет у эвристики:
/// модель заполняет пустые поля, но не затирает уже найденные. Для vision-моделей
/// приоритет у ответа модели, кроме заведомо некорректных значений (неизвестный
/// уровень, общий заголовок «Награждается», обрывок фразы). Распознанный текст
/// не укорачиваем: если модель вернула лишь заголовок, оставляем полный текст OCR.
fn merge_ocr_fields(base: &OcrFields, ai: &OcrFields, used_vision: bool) -> OcrFields {
    let choose = |b: &str, a: &str| -> String {
        let b = b.trim();
        let a = a.trim();
        if a.is_empty() {
            return b.to_string();
        }
        if b.is_empty() || used_vision {
            return a.to_string();
        }
        b.to_string()
    };
    let ai_level = normalize_level(&ai.level);
    let base_level = normalize_level(&base.level);
    let level = if !ai_level.is_empty() && (base_level.is_empty() || used_vision) {
        ai_level
    } else if !base_level.is_empty() {
        base_level
    } else {
        String::new()
    };
    let ai_title_ok = meaningful_title(&ai.title, &ai.doc_type);
    let base_title_ok = meaningful_title(&base.title, &base.doc_type);
    let title = if used_vision {
        if ai_title_ok {
            ai.title.trim().to_string()
        } else if base_title_ok {
            base.title.trim().to_string()
        } else {
            String::new()
        }
    } else if base_title_ok {
        base.title.trim().to_string()
    } else if ai_title_ok {
        ai.title.trim().to_string()
    } else {
        String::new()
    };
    let ai_text = ai.recognized_text.trim();
    let base_text = base.recognized_text.trim();
    let recognized_text = if ai_text.is_empty() {
        base_text.to_string()
    } else if used_vision || base_text.is_empty() {
        ai_text.to_string()
    } else if ai_text.chars().count() * 2 >= base_text.chars().count() {
        ai_text.to_string()
    } else {
        base_text.to_string()
    };
    let summary = choose(&base.summary, &ai.summary);
    let raw_student_name = choose(&base.student_name, &ai.student_name);
    let student_name = normalize_person_name_to_nominative(&raw_student_name);
    let mut f = OcrFields {
        doc_type: choose(&base.doc_type, &ai.doc_type),
        title,
        student_name,
        school: choose(&base.school, &ai.school),
        group_name: choose(&base.group_name, &ai.group_name),
        level,
        result: choose(&base.result, &ai.result),
        subject: choose(&base.subject, &ai.subject),
        date: choose(&base.date, &ai.date),
        comment: choose(&base.comment, &ai.comment),
        category: choose(&base.category, &ai.category),
        summary,
        recognized_text,
    };
    if !ai.doc_type.trim().is_empty() && ai.category.trim().is_empty() && f.category.trim().is_empty() {
        f.category = ai.doc_type.trim().to_string();
    }
    if f.summary.trim().is_empty() {
        f.summary = fallback_summary(&f);
    }
    f.summary = normalize_name_mentions(&f.summary, &raw_student_name, &f.student_name);
    f.summary = summary_with_student(&f.summary, &f.student_name);
    if f.title.trim().is_empty() {
        f.title = resolve_title(&f);
    }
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
                    || !f.date.is_empty()
                    || !f.summary.is_empty()
                    || !f.recognized_text.is_empty();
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
                        || !f.date.is_empty()
                        || !f.summary.is_empty()
                        || !f.recognized_text.is_empty();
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
pub struct AnalyzeReq {
    #[serde(default)]
    pub scan_id: Option<i64>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub params: Option<Value>,
    #[serde(default = "default_true")]
    pub auto_apply: bool,
    #[serde(default)]
    pub student_id: Option<i64>,
    #[serde(default)]
    pub update_school: bool,
}

fn default_true() -> bool {
    true
}

struct AnalyzeInput {
    state: Arc<AppState>,
    scan_id: i64,
    result_id: i64,
    model_id: String,
    model_name: String,
    path: std::path::PathBuf,
    messages: Vec<ChatMessage>,
    params: GenParams,
    text: String,
    baseline: OcrFields,
    filename: String,
    image_path: String,
    use_vision: bool,
    already_applied: bool,
    explicit_student_id: Option<i64>,
    update_school: bool,
    auto_apply: bool,
}

/// Распознать документ моделью (vision по фото или текстовая по OCR-тексту),
/// сохранить поля/метрики и сразу привязать документ к найденному ученику:
/// добавить в его галерею и портфолио с вердиктом.
pub async fn analyze_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AnalyzeReq>,
) -> Response {
    let scan_row: Option<(String, String, String, String, i64)> = if let Some(scan_id) = req.scan_id {
        match state
            .db
            .conn()
            .query_row(
                "SELECT ocr_text, original_filename, image_path, mime, applied
                 FROM ocr_scans WHERE id = ?1",
                params![scan_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
        {
            Ok(v) => v,
            Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
        }
    } else {
        None
    };
    if req.scan_id.is_some() && scan_row.is_none() {
        return err("скан не найден", StatusCode::NOT_FOUND);
    }

    let override_text = req
        .text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    let (scan_id, stored_text, filename, image_path, mime, already_applied) = match scan_row {
        Some((t, f, p, m, applied)) => (
            req.scan_id.unwrap_or_default(),
            t,
            f,
            p,
            m,
            applied != 0,
        ),
        None => {
            let text = match override_text.clone() {
                Some(t) => t,
                None => return err("выберите скан или введите текст документа", StatusCode::BAD_REQUEST),
            };
            let parser = parse_fields(&text);
            let fields_json = serde_json::to_string(&parser).unwrap_or_else(|_| "{}".into());
            let conn = state.db.conn();
            if let Err(e) = conn.execute(
                "INSERT INTO ocr_scans(ocr_text, fields_json, parser_fields_json, status)
                 VALUES (?1, ?2, ?2, 'recognized')",
                params![text, fields_json],
            ) {
                return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR);
            }
            (conn.last_insert_rowid(), text, String::new(), String::new(), String::new(), false)
        }
    };

    let text = override_text.unwrap_or(stored_text);
    let baseline = parse_fields(&text);

    let model_id = match select_analyze_model(&state, req.model_id.as_deref()) {
        Ok(id) => id,
        Err(e) => return err(e, StatusCode::BAD_REQUEST),
    };
    let path = state.store.path_for(&model_id);
    if !path.exists() {
        return err(
            format!("модель «{model_id}» не найдена — скачайте её в разделе «Модели»"),
            StatusCode::BAD_REQUEST,
        );
    }
    let model_name = model_display_name(&model_id);

    // Если у модели есть проектор и у скана есть фото — отправляем изображение.
    let mut use_vision = false;
    let mut image_data_url: Option<String> = None;
    if !image_path.trim().is_empty() && state.store.has_mmproj(&model_id) {
        let file_path = if std::path::Path::new(&image_path).is_absolute() {
            std::path::PathBuf::from(&image_path)
        } else {
            state.data_dir.join(&image_path)
        };
        if let Ok(bytes) = std::fs::read(&file_path) {
            let mime = if !mime.trim().is_empty() {
                mime.trim().to_string()
            } else if let Some((_, m)) = image_kind(&bytes) {
                m.to_string()
            } else {
                "image/jpeg".to_string()
            };
            let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
            image_data_url = Some(format!("data:{mime};base64,{encoded}"));
            use_vision = true;
        } else if text.trim().is_empty() {
            return err(
                "файл изображения не найден, а текста для анализа нет",
                StatusCode::NOT_FOUND,
            );
        }
    }
    if !use_vision && text.trim().is_empty() {
        if !image_path.trim().is_empty() {
            return err(
                "выбранная модель не поддерживает изображения, а OCR-текст пуст — установите vision-модель или введите текст вручную",
                StatusCode::BAD_REQUEST,
            );
        }
        return err("нет текста документа для анализа", StatusCode::BAD_REQUEST);
    }

    let mut params = server::merged_params(&state, req.params.as_ref());
    params.temperature = 0.1;
    params.max_tokens = params.max_tokens.clamp(1024, 3072);
    params.system_prompt = OCR_SYSTEM_PROMPT.to_string();
    params.example_input = String::new();
    params.example_answer = String::new();

    let user_message = if use_vision {
        let mut msg = ChatMessage::text("user", build_ocr_vision_prompt());
        if let Some(url) = image_data_url {
            msg.images.push(url);
        }
        msg
    } else {
        ChatMessage::text("user", build_ocr_extract_prompt(&text))
    };
    let messages = vec![
        ChatMessage::text("system", OCR_SYSTEM_PROMPT),
        user_message,
    ];

    let result_id = {
        let conn = state.db.conn();
        if let Err(e) = conn.execute(
            "INSERT INTO ocr_model_results(scan_id, model_id, model_name, used_vision)
             VALUES (?1, ?2, ?3, ?4)",
            params![scan_id, model_id, model_name, use_vision as i64],
        ) {
            return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR);
        }
        conn.last_insert_rowid()
    };

    let input = AnalyzeInput {
        state: state.clone(),
        scan_id,
        result_id,
        model_id,
        model_name,
        path,
        messages,
        params,
        text,
        baseline,
        filename,
        image_path,
        use_vision,
        already_applied,
        explicit_student_id: req.student_id,
        update_school: req.update_school,
        auto_apply: req.auto_apply,
    };
    server::keepalive(async move { run_analyze(input).await })
}

async fn run_analyze(input: AnalyzeInput) -> Response {
    let AnalyzeInput {
        state,
        scan_id,
        result_id,
        model_id,
        model_name,
        path,
        messages,
        params,
        text,
        baseline,
        filename,
        image_path,
        use_vision,
        already_applied,
        explicit_student_id,
        update_school,
        auto_apply,
    } = input;

    {
        let conn = state.db.conn();
        let _ = conn.execute(
            "UPDATE ocr_model_results SET status = 'running' WHERE id = ?1",
            params![result_id],
        );
    }

    let out = match state.engine.generate(&path, &messages, &params).await {
        Ok(o) => o,
        Err(e) => {
            let msg = format!("{e:#}");
            server::record_usage_error(&state.db, &model_id, "ocr_scan", &msg);
            let conn = state.db.conn();
            let _ = conn.execute(
                "UPDATE ocr_model_results SET status = 'error', error = ?1 WHERE id = ?2",
                params![msg, result_id],
            );
            let _ = conn.execute(
                "UPDATE ocr_scans SET error = ?1, last_model_id = ?2, updated_at = datetime('now')
                 WHERE id = ?3",
                params![msg, model_id, scan_id],
            );
            tracing::warn!("OCR-анализ скан #{scan_id}: {model_name} — ошибка: {msg}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": format!("ошибка анализа документа: {msg}")})),
            )
                .into_response();
        }
    };

    server::record_usage(&state.db, &model_id, "ocr_scan", &out);
    let (ai_fields, parse_ok) = parse_llm_fields(&out.text);
    let mut fields = merge_ocr_fields(&baseline, &ai_fields, use_vision);
    if fields.recognized_text.trim().is_empty() && !text.trim().is_empty() {
        fields.recognized_text = text.clone();
    }
    let effective_text = if !text.trim().is_empty() {
        text.clone()
    } else {
        fields.recognized_text.clone()
    };
    let agreement = agreement_score(&baseline, &ai_fields);
    let fields_json = serde_json::to_string(&fields).unwrap_or_else(|_| "{}".into());

    let matched = {
        let conn = state.db.conn();
        match_student_conn(&conn, &fields, &effective_text)
    };

    {
        let conn = state.db.conn();
        let _ = conn.execute(
            "UPDATE ocr_model_results SET status = 'ok', raw_answer = ?1, fields_json = ?2,
                parse_ok = ?3, agreement = ?4, prompt_tokens = ?5, completion_tokens = ?6,
                tokens_per_sec = ?7, duration_ms = ?8, loop_detected = ?9, used_vision = ?10
             WHERE id = ?11",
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
                use_vision as i64,
                result_id
            ],
        );
        let matched_id = matched.as_ref().map(|m| m.student_id);
        let _ = conn.execute(
            "UPDATE ocr_scans SET ocr_text = ?1, fields_json = ?2, student_id = COALESCE(?3, student_id),
                    last_model_id = ?4, error = '', updated_at = datetime('now')
             WHERE id = ?5",
            params![effective_text, fields_json, matched_id, model_id, scan_id],
        );
    }

    let explicit_student = explicit_student_id.and_then(|sid| {
        state
            .db
            .conn()
            .query_row(
                "SELECT full_name FROM students WHERE id = ?1",
                params![sid],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .map(|name| (sid, name))
    });
    // Автоматически привязываем документ к найденному ученику без порога уверенности:
    // распознавание должно работать по принципу «сфотографировал — готово».
    let matched_target = matched
        .as_ref()
        .map(|m| (m.student_id, m.full_name.clone()));
    let target = explicit_student.or(matched_target);

    let mut auto_applied = false;
    let mut apply_error: Option<String> = None;
    let mut applied_activity_id: Option<i64> = None;
    if auto_apply && !already_applied {
        if let Some((sid, sname)) = target {
            let meta = (effective_text.clone(), filename.clone(), image_path.clone());
            match apply_scan_to_portfolio(
                &state,
                Some(scan_id),
                sid,
                &sname,
                &fields,
                update_school,
                &HashMap::new(),
                Some(result_id),
                true,
                Some(&meta),
            ) {
                Ok(activity_id) => {
                    auto_applied = true;
                    applied_activity_id = Some(activity_id);
                }
                Err(e) => {
                    tracing::warn!("OCR-анализ скан #{scan_id}: не удалось автоматически добавить в портфолио: {e}");
                    apply_error = Some(e);
                }
            }
        }
    }

    let (applied, applied_activity_id, final_student_id, final_student_name) = {
        let conn = state.db.conn();
        let row: Option<(i64, Option<i64>, Option<i64>, Option<String>)> = conn
            .query_row(
                "SELECT s.applied, s.applied_activity_id, s.student_id, st.full_name
                 FROM ocr_scans s LEFT JOIN students st ON st.id = s.student_id
                 WHERE s.id = ?1",
                params![scan_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .ok()
            .flatten();
        match row {
            Some((ap, act, sid, sname)) => (
                ap != 0,
                applied_activity_id.or(act),
                sid,
                sname,
            ),
            None => (auto_applied, applied_activity_id, None, None),
        }
    };

    tracing::info!(
        "OCR-анализ скан #{scan_id}: {model_name} (vision={use_vision}) — {} ток/с, json={parse_ok}, авто={auto_applied}",
        out.tokens_per_sec.round()
    );

    Json(json!({
        "status": "ok",
        "scan_id": scan_id,
        "result_id": result_id,
        "model_id": model_id,
        "model_name": model_name,
        "used_vision": use_vision,
        "text": effective_text,
        "recognized_text": fields.recognized_text,
        "fields": fields_summary(&fields),
        "parser_fields": fields_summary(&baseline),
        "match": matched,
        "auto_applied": auto_applied,
        "applied": applied,
        "applied_activity_id": applied_activity_id,
        "student_id": final_student_id,
        "student_name": final_student_name,
        "apply_error": apply_error,
        "parse_ok": parse_ok,
        "agreement": agreement,
    }))
    .into_response()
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
        "used_vision": r.get::<_, i64>(16)? != 0,
        "rating": r.get::<_, i64>(17)?,
        "created_at": r.get::<_, String>(18)?,
    }))
}

fn load_model_results(conn: &rusqlite::Connection, scan_id: i64) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT id, scan_id, model_id, model_name, status, error, raw_answer, fields_json,
                parse_ok, agreement, prompt_tokens, completion_tokens, tokens_per_sec,
                duration_ms, loop_detected, used, used_vision, rating, created_at
         FROM ocr_model_results WHERE scan_id = ?1 ORDER BY id",
    )?;
    let rows = stmt.query_map(params![scan_id], model_result_json)?;
    rows.collect()
}

/// Сканы с фотографиями, привязанные к ученику (для галереи документов в карточке).
pub fn student_documents(db: &crate::db::Db, student_id: i64) -> Vec<Value> {
    let conn = db.conn();
    let mut stmt = match conn.prepare(
        "SELECT id, created_at, original_filename, image_path, mime, size_bytes, ocr_text,
                fields_json, applied, applied_activity_id, auto_applied, last_model_id, status
         FROM ocr_scans
         WHERE student_id = ?1 AND image_path <> ''
         ORDER BY id DESC LIMIT 200",
    ) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("student_documents: {e}");
            return Vec::new();
        }
    };
    let rows = stmt.query_map(params![student_id], |r| {
        let id: i64 = r.get(0)?;
        let fields_raw: String = r.get(7)?;
        let fields: Value = serde_json::from_str(&fields_raw).unwrap_or_else(|_| json!({}));
        let text: String = r.get(6)?;
        Ok(json!({
            "id": id,
            "created_at": r.get::<_, String>(1)?,
            "original_filename": r.get::<_, String>(2)?,
            "image_url": format!("/api/v1/ocr/scans/{id}/image"),
            "mime": r.get::<_, String>(4)?,
            "size_bytes": r.get::<_, i64>(5)?,
            "ocr_text_preview": text.chars().take(400).collect::<String>(),
            "fields": fields,
            "applied": r.get::<_, i64>(8)? != 0,
            "applied_activity_id": r.get::<_, Option<i64>>(9)?,
            "auto_applied": r.get::<_, i64>(10)? != 0,
            "last_model_id": r.get::<_, String>(11)?,
            "status": r.get::<_, String>(12)?,
        }))
    });
    match rows {
        Ok(it) => it.filter_map(|x| x.ok()).collect(),
        Err(e) => {
            tracing::warn!("student_documents: {e}");
            Vec::new()
        }
    }
}

pub fn scan_detail_response(state: &AppState, scan_id: i64) -> Response {
    let conn = state.db.conn();
    let scan = match conn
        .query_row(
            "SELECT s.id, s.created_at, s.updated_at, s.original_filename, s.image_path, s.mime,
                    s.size_bytes, s.ocr_text, s.fields_json, s.parser_fields_json, s.student_id,
                    s.applied, s.applied_activity_id, s.status, s.error, st.full_name,
                    s.auto_applied, s.last_model_id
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
                    "auto_applied": r.get::<_, i64>(16)? != 0,
                    "last_model_id": r.get::<_, String>(17)?,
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

#[derive(Deserialize)]
pub struct VerdictReq {
    #[serde(default)]
    pub summary: String,
}

/// Отредактировать вердикт нейросети у скана и обновить запись портфолио, если она создана.
pub async fn update_verdict_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Json(req): Json<VerdictReq>,
) -> Response {
    let summary = req.summary.trim().to_string();
    if summary.is_empty() {
        return err("вердикт не может быть пустым", StatusCode::BAD_REQUEST);
    }
    if summary.chars().count() > 4000 {
        return err("вердикт слишком длинный (максимум 4000 символов)", StatusCode::BAD_REQUEST);
    }
    let conn = state.db.conn();
    let row: Option<(String, Option<i64>)> = match conn
        .query_row(
            "SELECT fields_json, applied_activity_id FROM ocr_scans WHERE id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
    {
        Ok(v) => v,
        Err(e) => return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR),
    };
    let Some((fields_raw, applied_activity_id)) = row else {
        return err("скан не найден", StatusCode::NOT_FOUND);
    };
    let mut fields: OcrFields = serde_json::from_str(&fields_raw).unwrap_or_default();
    fields.summary = summary.clone();
    let fields_json = serde_json::to_string(&fields).unwrap_or_else(|_| "{}".into());
    if let Err(e) = conn.execute(
        "UPDATE ocr_scans SET fields_json = ?1, updated_at = datetime('now') WHERE id = ?2",
        params![fields_json, id],
    ) {
        return err(format!("ошибка БД: {e}"), StatusCode::INTERNAL_SERVER_ERROR);
    }

    // Обновляем поля использованного результата модели, чтобы подробности скана не расходились с вердиктом.
    let used_results: Vec<(i64, String)> = match conn.prepare(
        "SELECT id, fields_json FROM ocr_model_results WHERE scan_id = ?1 AND used = 1",
    ) {
        Ok(mut stmt) => match stmt.query_map(params![id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        }) {
            Ok(rows) => rows.filter_map(|x| x.ok()).collect(),
            Err(_) => Vec::new(),
        },
        Err(_) => Vec::new(),
    };
    for (rid, raw) in used_results {
        if let Ok(mut obj) = serde_json::from_str::<Value>(&raw) {
            if let Some(map) = obj.as_object_mut() {
                map.insert("summary".into(), json!(summary));
                if let Ok(updated) = serde_json::to_string(&obj) {
                    let _ = conn.execute(
                        "UPDATE ocr_model_results SET fields_json = ?1 WHERE id = ?2",
                        params![updated, rid],
                    );
                }
            }
        }
    }

    // Если скан уже добавлен в портфолио — обновляем комментарий и details.summary.
    let mut updated_activity = None;
    if let Some(aid) = applied_activity_id {
        let details_raw: Option<String> = conn
            .query_row(
                "SELECT details FROM activities WHERE id = ?1",
                params![aid],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        if let Some(raw) = details_raw {
            let mut details: Value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({}));
            if let Some(map) = details.as_object_mut() {
                map.insert("summary".into(), json!(summary));
            }
            let details_json = serde_json::to_string(&details).unwrap_or_else(|_| "{}".into());
            if conn
                .execute(
                    "UPDATE activities SET comment = ?1, details = ?2 WHERE id = ?3",
                    params![summary, details_json, aid],
                )
                .is_ok()
            {
                updated_activity = Some(aid);
            }
        }
    }

    Json(json!({
        "status": "ok",
        "scan_id": id,
        "summary": summary,
        "activity_id": updated_activity,
    }))
    .into_response()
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
                CASE WHEN s.image_path <> '' THEN 1 ELSE 0 END,
                s.auto_applied, s.last_model_id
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
            "auto_applied": r.get::<_, i64>(13)? != 0,
            "last_model_id": r.get::<_, String>(14)?,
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

    #[test]
    fn merge_text_model_keeps_heuristic_fields_and_full_text() {
        let text = "МБОУ «Школа № 12 г. Примерска»\nГРАМОТА\nНаграждается\nИван Петров, ученик ИП-22 группы\nза 1 место в школьной олимпиаде по математике\n12.05.2025";
        let base = parse_fields(text);
        let (ai, ok) = parse_llm_fields(
            r#"{"recognized_text":"МБОУ «Школа № 12 г. Примерска»","doc_type":"Грамота","title":"Награждается","student_name":"Иван Петров","school":"Школа № 12 г.","group_name":"Примерска","level":"1","result":"1 место в школьной олимпиаде по математике","subject":"Математика","date":"2025-05-12","comment":"Награждается Иван Петров"}"#,
        );
        assert!(ok);
        let f = merge_ocr_fields(&base, &ai, false);
        assert_eq!(f.result, "1 место");
        assert_eq!(f.group_name, "ИП-22");
        assert_eq!(f.level, "Школьный");
        assert_eq!(f.school, base.school);
        assert_eq!(f.title, base.title);
        assert_eq!(f.comment, "Награждается Иван Петров");
        assert_eq!(f.recognized_text, text);
        assert!(f.summary.contains("Грамота"));
    }

    #[test]
    fn vision_summary_preferred_and_bad_title_not_taken_from_heuristic() {
        let base = parse_fields("ПОХВАЛЬНАЯ ГРАМОТА\nучастнице онлайн-курса «Интернет-маркетинг 2.0»\nНестеровой Татьяне\nза успешную презентацию проекта!");
        let (ai, ok) = parse_llm_fields(
            r#"{"summary":"Похвальная грамота Татьяне Нестеровой за успешное обучение на онлайн-курсе «Интернет-маркетинг 2.0».","doc_type":"Грамота","title":"ПОХВАЛЬНАЯ ГРАМОТА","student_name":"Нестерова Татьяна","recognized_text":"ПОХВАЛЬНАЯ ГРАМОТА\nучастнице онлайн-курса «Интернет-маркетинг 2.0»\nНестеровой Татьяне\nза успешную презентацию проекта!"}"#,
        );
        assert!(ok);
        let f = merge_ocr_fields(&base, &ai, true);
        assert!(f.summary.contains("Интернет-маркетинг"));
        assert_eq!(f.student_name, "Нестерова Татьяна");
        assert!(!f.title.to_lowercase().contains("презентац"));
    }

    #[test]
    fn vision_summary_gets_student_name_if_model_omitted_it() {
        let base = parse_fields("ГРАМОТА\nНаграждается Иван Петров\nза 1 место в школьной олимпиаде по математике");
        let (ai, ok) = parse_llm_fields(
            r#"{"summary":"Грамота ученику за 1 место в школьном конкурсе по математике.","doc_type":"Грамота","title":"Школьная олимпиада по математике","student_name":"Иван Петров","recognized_text":"ГРАМОТА\nНаграждается Иван Петров"}"#,
        );
        assert!(ok);
        let f = merge_ocr_fields(&base, &ai, true);
        assert!(f.summary.contains("Иван Петров"), "summary: {}", f.summary);
        assert_eq!(
            summary_with_student("Грамота Ивану Петрову за победу.", "Иван Петров"),
            "Грамота Ивану Петрову за победу."
        );
    }

    #[test]
    fn name_token_matching_handles_dative_case() {
        assert!(name_token_matches("нестеровой", "нестерова"));
        assert!(name_token_matches("татьяне", "татьяна"));
        assert!(!name_token_matches("иванов", "петров"));
    }

    #[test]
    fn normalizes_declined_names_to_nominative_and_gender() {
        assert_eq!(
            normalize_person_name_to_nominative("Виктории Вересаевой"),
            "Виктория Вересаева"
        );
        assert_eq!(
            normalize_person_name_to_nominative("Вересаевой Виктории"),
            "Вересаева Виктория"
        );
        assert_eq!(
            normalize_person_name_to_nominative("Нестеровой Татьяне"),
            "Нестерова Татьяна"
        );
        assert_eq!(
            normalize_person_name_to_nominative("Иванову Ивану Петровичу"),
            "Иванов Иван Петрович"
        );
        assert_eq!(
            normalize_person_name_to_nominative("Иванова Ивана"),
            "Иванов Иван"
        );
        assert_eq!(
            normalize_person_name_to_nominative("Петровой Анне Сергеевне"),
            "Петрова Анна Сергеевна"
        );
    }

    #[test]
    fn parse_and_merge_convert_student_name_and_verdict() {
        let base = parse_fields(
            "ГРАМОТА\nНаграждается Вересаевой Виктории, ученицы 7А класса\nза 1 место в школьной олимпиаде по математике\n12.05.2025",
        );
        assert_eq!(base.student_name, "Вересаева Виктория");
        let (ai, ok) = parse_llm_fields(
            r#"{"summary":"Грамота вручена Виктории Вересаевой за 1 место на школьной олимпиаде по математике.","doc_type":"Грамота","title":"Школьная олимпиада по математике","student_name":"Виктории Вересаевой","group_name":"7А","school":"Школа № 12","result":"1 место","subject":"Математика","date":"2025-05-12","recognized_text":"ГРАМОТА"}"#,
        );
        assert!(ok);
        let f = merge_ocr_fields(&base, &ai, true);
        assert_eq!(f.student_name, "Виктория Вересаева");
        assert!(f.summary.contains("Виктория Вересаева"), "summary: {}", f.summary);
    }

    #[test]
    fn detailed_verdict_prompt_and_fallback_include_all_facts() {
        assert!(OCR_SYSTEM_PROMPT.contains("3–5"));
        assert!(OCR_SYSTEM_PROMPT.contains("Виктории Вересаевой"));
        assert!(OCR_SYSTEM_PROMPT.contains("Виктория Вересаева"));
        let f = OcrFields {
            doc_type: "Грамота".into(),
            title: "Школьная олимпиада по математике".into(),
            student_name: "Виктория Вересаева".into(),
            group_name: "7А".into(),
            school: "Школа № 12".into(),
            result: "1 место".into(),
            subject: "Математика".into(),
            level: "Школьный".into(),
            date: "2025-05-12".into(),
            ..Default::default()
        };
        let s = fallback_summary(&f);
        for needle in [
            "Грамота", "Школьная олимпиада по математике", "Виктория Вересаева",
            "7А", "Школа № 12", "1 место", "Математика", "Школьный", "2025-05-12",
        ] {
            assert!(s.contains(needle), "missing {needle} in {s}");
        }
    }

    #[test]
    fn vision_prompt_asks_for_layout_and_logo_without_ocr_text() {
        let p = build_ocr_vision_prompt();
        assert!(p.contains("логотип"));
        assert!(p.contains("расположение"));
        assert!(p.contains("печати"));
        assert!(p.contains("повёрнут"));
        assert!(p.contains("90 или 180"));
        assert!(p.contains("перекрыт печатью"));
        assert!(!p.contains("Текст OCR"));
        assert!(OCR_SYSTEM_PROMPT.contains("логотип"));
        assert!(OCR_SYSTEM_PROMPT.contains("summary"));
        assert!(OCR_SYSTEM_PROMPT.contains("повёрнут"));
        assert!(OCR_SYSTEM_PROMPT.contains("Печати"));
        assert!(p.contains("summary"));
    }

    #[test]
    fn merge_vision_model_prefers_ai_but_cleans_level_and_title() {
        let base = OcrFields::default();
        let (ai, ok) = parse_llm_fields(
            r#"{"doc_type":"Диплом","title":"Диплом","student_name":"Петров Пётр","level":"региональный","result":"2 место","recognized_text":"ДИПЛОМ II СТЕПЕНИ\nПетров Пётр"}"#,
        );
        assert!(ok);
        let f = merge_ocr_fields(&base, &ai, true);
        assert_eq!(f.doc_type, "Диплом");
        assert_eq!(f.student_name, "Петров Пётр");
        assert_eq!(f.level, "Региональный");
        assert_eq!(f.title, "Диплом");
        assert!(f.recognized_text.contains("Петров Пётр"));
    }
}
