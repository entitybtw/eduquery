//! Официальная характеристика: извлечение шапки из примера, очистка ответа
//! модели и сборка готового документа.
//!
//! Модель пишет только основную часть, а шапка организации, заголовок,
//! подписи и дата добавляются детерминированно — так документ всегда остаётся
//! целым и не теряет реквизиты школы.

use crate::students::StudentDetail;

/// Данные ученика, которые нужны для шапки и подписей документа.
#[derive(Debug, Clone)]
pub struct CharacteristicMeta {
    pub full_name: String,
    pub class_name: String,
    pub school: String,
    pub birth_date: String,
    pub address: String,
    pub class_teacher: String,
}

impl CharacteristicMeta {
    pub fn from_detail(d: &StudentDetail) -> Self {
        let mut class_teacher = String::new();
        for (key, title) in &d.summary.custom_titles {
            if title.trim().eq_ignore_ascii_case("классный руководитель") {
                if let Some(v) = d.summary.custom.get(key) {
                    class_teacher = v.trim().to_string();
                    if !class_teacher.is_empty() {
                        break;
                    }
                }
            }
        }
        Self {
            full_name: d.summary.full_name.trim().to_string(),
            class_name: d.summary.group_name.trim().to_string(),
            school: d.summary.school.trim().to_string(),
            birth_date: d.summary.birth_date.trim().to_string(),
            address: d.summary.address.trim().to_string(),
            class_teacher,
        }
    }
}

/// Готовая к сборке характеристика: метаданные ученика и шапка организации.
#[derive(Debug, Clone)]
pub struct CharacteristicDoc {
    pub meta: CharacteristicMeta,
    pub header: String,
}

impl CharacteristicDoc {
    pub fn new(meta: CharacteristicMeta, header: &str) -> Self {
        Self {
            meta,
            header: header.trim().to_string(),
        }
    }

    /// Собрать полный документ из ответа модели.
    pub fn assemble(&self, raw_body: &str) -> String {
        compose_document(&self.meta, &self.header, raw_body)
    }
}

/// Выделить шапку организации из текста примера: всё до строки с заголовком
/// «Характеристика». Если заголовка нет или текст начинается сразу с него,
/// возвращается пустая строка.
pub fn extract_header_from_example(input: &str) -> String {
    let lines: Vec<&str> = input.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        let low = line.trim().to_lowercase();
        if low.starts_with("характеристика") {
            let mut header = lines[..i].join("\n");
            header = trim_blank_lines(&header).to_string();
            if header.chars().count() > 6000 || header.lines().count() > 40 {
                // Слишком длинный «заголовок» — скорее всего, это не шапка.
                return String::new();
            }
            return header;
        }
    }
    String::new()
}

/// Собрать полный документ: шапка организации, заголовок, основной текст,
/// подписи и дата.
pub fn compose_document(meta: &CharacteristicMeta, header: &str, raw_body: &str) -> String {
    let personalized = personalize_placeholders(raw_body, meta);
    let without_brackets = strip_bracket_notes(&personalized);
    let cleaned = clean_body(&without_brackets);
    let body = fix_class_phrase(&cleaned, meta);
    let mut parts: Vec<String> = Vec::new();

    let header = trim_blank_lines(header);
    if !header.is_empty() {
        parts.push(header.to_string());
    }

    let mut title = String::from("Характеристика\n");
    if meta.class_name.is_empty() {
        title.push_str("ученика\n");
    } else {
        title.push_str(&format!("ученика {} класса\n", meta.class_name));
    }
    if !meta.school.is_empty() {
        title.push_str(&meta.school);
        title.push('\n');
    }
    let mut name_line = meta.full_name.clone();
    let birth = format_date_ru(&meta.birth_date);
    if !birth.is_empty() {
        if !name_line.is_empty() {
            name_line.push_str(", ");
        }
        name_line.push_str(&birth);
        name_line.push_str(" г. р.");
    }
    if !name_line.is_empty() {
        title.push_str(&name_line);
    }
    parts.push(title.trim_end().to_string());

    if !body.is_empty() {
        parts.push(body);
    }

    let mut signature = String::new();
    if meta.school.is_empty() {
        signature.push_str("Директор ________________________ / ________________________ /\n");
    } else {
        signature.push_str(&format!(
            "Директор {} ________________________ / ________________________ /\n",
            meta.school
        ));
    }
    if meta.class_teacher.is_empty() {
        signature.push_str(
            "Классный руководитель ________________________ / ________________________ /\n",
        );
    } else {
        signature.push_str(&format!(
            "Классный руководитель ________________________ / {} /\n",
            meta.class_teacher
        ));
    }
    let now = chrono::Local::now();
    signature.push_str(&format!(
        "«{:02}» {} {} г.",
        chrono::Datelike::day(&now),
        month_name_ru(chrono::Datelike::month(&now)),
        chrono::Datelike::year(&now)
    ));
    parts.push(signature);

    parts.join("\n\n")
}

/// Подставить данные ученика вместо плейсхолдеров из примера.
fn personalize_placeholders(raw: &str, meta: &CharacteristicMeta) -> String {
    let birth = format_date_ru(&meta.birth_date);
    let name = if meta.full_name.trim().is_empty() {
        "ученик".to_string()
    } else {
        meta.full_name.trim().to_string()
    };
    let mut s = raw.to_string();
    for (from, to) in [
        ("[ФИО]", name.as_str()),
        ("[ДАТА РОЖДЕНИЯ]", birth.as_str()),
        ("[АДРЕС]", meta.address.trim()),
        ("[ШКОЛА]", meta.school.trim()),
        ("[КЛАСС]", meta.class_name.trim()),
    ] {
        if from == "[АДРЕС]" && to.is_empty() {
            // Без адреса не оставляем пустой плейсхолдер.
            s = replace_ci(&s, from, "не указан");
            continue;
        }
        s = replace_ci(&s, from, to);
    }
    s
}

fn replace_ci(haystack: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return haystack.to_string();
    }
    let lower_hay = haystack.to_lowercase();
    let lower_needle = needle.to_lowercase();
    if lower_hay.len() != haystack.len() || lower_needle.len() != needle.len() {
        return haystack.replace(needle, replacement);
    }
    let mut out = String::with_capacity(haystack.len());
    let mut rest = 0usize;
    while let Some(pos) = lower_hay[rest..].find(&lower_needle) {
        let start = rest + pos;
        out.push_str(&haystack[rest..start]);
        out.push_str(replacement);
        rest = start + lower_needle.len();
    }
    out.push_str(&haystack[rest..]);
    out
}

/// Убрать квадратные скобки со служебными пометками модели (`[ФИО]`,
/// `[ПРОВЕРКА ...]`, `[ДОБАВЛЕНО ПО ВАЖНОСТИ]`), латинские вставки и
/// поправить пунктуацию после удаления.
fn strip_bracket_notes(input: &str) -> String {
    let mut without_brackets = String::with_capacity(input.len());
    let mut depth = 0usize;
    for ch in input.chars() {
        match ch {
            '[' => depth += 1,
            ']' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            _ if depth == 0 => without_brackets.push(ch),
            _ => {}
        }
    }
    let no_latin = strip_latin_words(&without_brackets);
    fix_punctuation(&no_latin)
}

/// Убрать токены с латинскими или другими некириллическими буквами
/// (артефакты вроде `wears` или `по班级`), кроме числовых вроде `7A`.
fn strip_latin_words(text: &str) -> String {
    let mut out_lines: Vec<String> = Vec::new();
    for line in text.lines() {
        let mut kept: Vec<&str> = Vec::new();
        for token in line.split_whitespace() {
            let core = token.trim_matches(|c: char| !c.is_alphanumeric());
            let has_foreign_alpha = core
                .chars()
                .any(|c| c.is_alphabetic() && !is_cyrillic_letter(c));
            let has_digit = core.chars().any(|c| c.is_ascii_digit());
            if has_foreign_alpha && !has_digit {
                continue;
            }
            kept.push(token);
        }
        out_lines.push(kept.join(" "));
    }
    out_lines.join("
")
}

fn is_cyrillic_letter(c: char) -> bool {
    matches!(c, '\u{0400}'..='\u{04FF}')
}

/// Склеить разорванные пробелом числа и даты: `3. 33` → `3.33`, `11. 10. 2026` → `11.10.2026`.
fn collapse_digit_dot_spaces(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        out.push(c);
        if c == '.' && i > 0 && chars[i - 1].is_ascii_digit() {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j > i + 1 && j < chars.len() && chars[j].is_ascii_digit() {
                i = j;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Поправить пробелы и висящую пунктуацию после удаления вставок.
fn fix_punctuation(text: &str) -> String {
    let mut result: Vec<String> = Vec::new();
    for line in text.lines() {
        let mut t = collapse_digit_dot_spaces(line);
        loop {
            let next = t
                .replace("  ", " ")
                .replace(" ,", ",")
                .replace(" .", ".")
                .replace(" ;", ";")
                .replace(" :", ":")
                .replace(" !", "!")
                .replace(" ?", "?")
                .replace(",,", ",")
                .replace(",,", ",")
                .replace(", ,", ",")
                .replace(",;", ";")
                .replace("; ,", ";")
                .replace("( )", "")
                .replace("()", "");
            if next == t {
                break;
            }
            t = next;
        }
        let t = t
            .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ':' | ';' | '.'))
            .trim_end();
        result.push(t.to_string());
    }
    result.join("
")
}

/// Поправить частую ошибку малых моделей: «окончил 7Б класс» вместо
/// «обучается в 7Б классе», и простые падежные опечатки в названиях занятий.
fn fix_class_phrase(body: &str, meta: &CharacteristicMeta) -> String {
    let mut s = body.to_string();
    let class = meta.class_name.trim();
    if !class.is_empty() {
        for wrong in [
            format!("окончил {class} класс"),
            format!("окончила {class} класс"),
            format!("оканчивает {class} класс"),
            format!("заканчивает {class} класс"),
            format!("закончил {class} класс"),
        ] {
            s = replace_ci(&s, &wrong, &format!("обучается в {class} классе"));
        }
        for wrong in [
            format!("окончил {} класс", class.to_lowercase()),
            format!("окончила {} класс", class.to_lowercase()),
        ] {
            s = replace_ci(&s, &wrong, &format!("обучается в {class} классе"));
        }
    }
    for (wrong, right) in [
        ("учительом", "учителем"),
        ("воспитательом", "воспитателем"),
        ("преподавательом", "преподавателем"),
    ] {
        s = replace_ci(&s, wrong, right);
    }
    s
}

/// Очистить ответ модели: убрать markdown, списки, служебные заголовки,
/// повторы шапки/подписей и заключительные приписки вроде «данных недостаточно».
pub fn clean_body(raw: &str) -> String {
    let text = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut blocks: Vec<String> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut started = false;
    let mut after_title = false;
    let mut subtitle_lines = 0usize;

    let flush = |blocks: &mut Vec<String>, current: &mut Vec<String>| {
        if !current.is_empty() {
            let joined = current.join(" ");
            let joined = normalize_spaces(&joined);
            if !joined.is_empty() {
                blocks.push(joined);
            }
            current.clear();
        }
    };

    for original in text.lines() {
        let trimmed = original.trim();
        if trimmed.is_empty() {
            if after_title {
                after_title = false;
            }
            flush(&mut blocks, &mut current);
            continue;
        }
        if trimmed.starts_with("```") {
            continue;
        }
        let raw_line = strip_markdown_prefix(trimmed);
        let raw_line = strip_leading_field_label(&raw_line);
        if raw_line.is_empty() {
            continue;
        }
        if is_meta_note(&raw_line) {
            continue;
        }
        if !started {
            if is_leading_title(&raw_line) {
                after_title = true;
                continue;
            }
            if is_leading_subtitle(&raw_line)
                || (after_title
                    && subtitle_lines < 4
                    && raw_line.chars().count() <= 120
                    && !raw_line.ends_with('.')
                    && !raw_line.ends_with('!')
                    && !raw_line.ends_with('?'))
            {
                subtitle_lines += 1;
                continue;
            }
            after_title = false;
            started = true;
        }
        if is_signature_line(&raw_line) {
            break;
        }
        if is_heading_only(&raw_line) {
            flush(&mut blocks, &mut current);
            continue;
        }
        if is_list_line(trimmed) {
            flush(&mut blocks, &mut current);
            let item = strip_list_marker(&raw_line);
            if !item.is_empty() && !is_meta_note(&item) && !is_heading_only(&item) {
                blocks.push(normalize_spaces(&item));
            }
            continue;
        }
        current.push(raw_line);
    }
    flush(&mut blocks, &mut current);

    // Убираем повторы предложений и абзацев, которые малые модели любят
    // выводить циклами, и обрезаем оборванное последнее предложение.
    let blocks = dedupe_blocks(blocks);
    let mut result = blocks.join("\n\n");
    result = trim_incomplete_tail(&result);
    result
}

/// Убрать повторяющиеся предложения (длиннее 30 символов) и пустые абзацы.
fn dedupe_blocks(blocks: Vec<String>) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<String> = Vec::new();
    for block in blocks {
        let mut kept: Vec<String> = Vec::new();
        for sentence in split_sentences(&block) {
            let sentence = sentence.trim();
            if sentence.is_empty() {
                continue;
            }
            let key: String = sentence
                .to_lowercase()
                .chars()
                .map(|c| if c.is_alphanumeric() { c } else { ' ' })
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if key.chars().count() > 30 && seen.iter().any(|s| s == &key) {
                continue;
            }
            if key.chars().count() > 30 {
                seen.push(key);
            }
            kept.push(sentence.to_string());
        }
        if !kept.is_empty() {
            out.push(kept.join(" "));
        }
    }
    out
}

fn split_sentences(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        current.push(ch);
        if matches!(ch, '.' | '!' | '?') {
            // Многоточие и закрывающие кавычки оставляем в том же предложении.
            while matches!(chars.peek(), Some('.' | '!' | '?' | '»' | '"' | ')')) {
                current.push(chars.next().unwrap());
            }
            // Конец предложения — только если дальше пробел или конец текста:
            // так не разрезаются числа `3.33`, даты `11.10.2026` и домены.
            let boundary = chars.peek().map_or(true, |c| c.is_whitespace() || *c == '«');
            if boundary {
                let trimmed = current.trim().to_string();
                if !trimmed.is_empty() {
                    out.push(trimmed);
                }
                current.clear();
            }
        }
    }
    let rest = current.trim().to_string();
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// Если ответ обрезан по лимиту токенов и заканчивается незавершённым
/// предложением, отбрасываем хвост.
fn trim_incomplete_tail(text: &str) -> String {
    let trimmed = text.trim_end();
    if trimmed.is_empty() {
        return String::new();
    }
    let last = trimmed.chars().last().unwrap_or('.');
    if matches!(last, '.' | '!' | '?' | '»' | '"' | ')') {
        return trimmed.to_string();
    }
    let Some(cut) = trimmed
        .char_indices()
        .rev()
        .find(|(_, c)| matches!(c, '.' | '!' | '?'))
        .map(|(idx, _)| idx)
    else {
        return trimmed.to_string();
    };
    let tail_len = trimmed[cut + 1..].chars().count();
    if tail_len > 40 {
        trimmed[..=cut].trim_end().to_string()
    } else {
        format!("{trimmed}.")
    }
}

fn normalize_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

fn trim_blank_lines(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace())
}

fn strip_markdown_prefix(line: &str) -> String {
    let mut s = line.trim().to_string();
    // Заголовки markdown: ##, ### и т. п.
    if s.starts_with('#') {
        s = s.trim_start_matches('#').trim().to_string();
    }
    // Списки и их маркеры.
    s = strip_list_marker(&s);
    // Жирный/курсив в начале и в конце строки.
    while (s.starts_with("**") && s.ends_with("**") && s.len() >= 4)
        || (s.starts_with("__") && s.ends_with("__") && s.len() >= 4)
    {
        s = s[2..s.len() - 2].trim().to_string();
    }
    s.replace("**", "").replace("__", "").trim().to_string()
}

/// Снять подпись поля в начале строки ответа модели («Учёба: ...», «Вывод: ...»).
fn strip_leading_field_label(line: &str) -> String {
    let trimmed = line.trim();
    let Some(colon) = trimmed.find(':') else {
        return trimmed.to_string();
    };
    let label = trimmed[..colon].trim();
    if label.is_empty() || label.chars().count() > 40 || label.contains('.') {
        return trimmed.to_string();
    }
    let low = label.to_lowercase();
    let labels = [
        "учёба",
        "учеба",
        "успеваемость",
        "семья",
        "семья и быт",
        "интересы",
        "внеурочная деятельность",
        "характер",
        "личностные качества",
        "поведение",
        "вывод",
        "заключение",
        "общие сведения",
        "дополнительные сведения",
        "портфолио",
        "достижения",
        "сведения о семье",
        "взаимоотношения",
        "внешний вид",
        "семейное воспитание",
        "сведения об учётах",
        "сведения об учетах",
        "отношение к учёбе",
        "поведение и отношения",
        "семейное воспитание и участие родителей",
        "профилактический учёт",
        "профилактический учет",
        "сведения об учёте",
        "сведения об учете",
        "внеурочная деятельность и портфолио",
        "фио",
        "класс",
        "школа",
        "дата рождения",
        "адрес",
        "адрес проживания",
        "отец",
        "мать",
        "обучение и успеваемость",
        "интересы и внеурочная деятельность",
        "предметы, которые даются лучше или хуже",
        "упоминане",
        "упоминания",
        "проверено",
    ];
    if labels.iter().any(|l| low == *l || low.starts_with(&format!("{l} ("))) {
        trimmed[colon + 1..].trim().to_string()
    } else {
        trimmed.to_string()
    }
}

fn is_list_line(line: &str) -> bool {
    let s = line.trim();
    if s.starts_with("- ") || s.starts_with("* ") || s.starts_with("• ") || s.starts_with("— ")
    {
        return true;
    }
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() {
        let rest = &s[digits.len()..];
        if rest.starts_with(". ") || rest.starts_with(") ") {
            return true;
        }
    }
    false
}

fn strip_list_marker(s: &str) -> String {
    let s = s.trim();
    for prefix in ["- ", "* ", "• ", "— ", "– "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return rest.trim().to_string();
        }
    }
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() {
        let rest = &s[digits.len()..];
        if let Some(r) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return r.trim().to_string();
        }
    }
    s.to_string()
}

fn is_leading_title(line: &str) -> bool {
    let low = line.trim().to_lowercase();
    low.starts_with("характеристика") && line.chars().count() < 140
}

fn is_leading_subtitle(line: &str) -> bool {
    let s = line.trim();
    if s.is_empty() || s.ends_with('.') || s.ends_with('!') || s.ends_with('?') {
        return false;
    }
    let low = s.to_lowercase();
    low.starts_with("ученика")
        || low.starts_with("ученицы")
        || low.starts_with("обучающегося")
        || low.starts_with("обучающейся")
        || low.starts_with("мбоу")
        || low.starts_with("гбоу")
        || low.starts_with("маоу")
        || low.starts_with("мкоу")
        || low.starts_with("муниципальн")
        || low.starts_with("государственн")
        || s.contains("«") && s.contains("класса")
}

fn is_meta_note(line: &str) -> bool {
    let low = line.trim().to_lowercase();
    if low.is_empty() {
        return false;
    }
    let phrases = [
        "данных недостаточно",
        "данные не хватило",
        "данных не хватило",
        "недостаточно данных",
        "не хватило данных",
        "для более точных выводов",
        "имеющихся данных недостаточно",
        "на основе имеющихся данных",
        "к сожалению, данных",
        "примечание: данных",
    ];
    phrases.iter().any(|p| low.contains(p))
}

fn is_signature_line(line: &str) -> bool {
    let low = line.trim().to_lowercase();
    if low.starts_with("директор")
        || low.starts_with("классный руководитель")
        || low.starts_with("подпись")
        || low.starts_with("дата:")
        || low == "м.п."
    {
        return true;
    }
    is_date_line(line)
}

fn is_date_line(line: &str) -> bool {
    let s = line.trim();
    if s.is_empty() || s.chars().count() > 32 {
        return false;
    }
    let digits = s.chars().filter(|c| c.is_ascii_digit()).count();
    if digits < 4 {
        return false;
    }
    let numeric = s
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '/' | ' '))
        && s.chars().count() <= 16
        && (s.contains('.') || s.contains('-') || s.contains('/'));
    let low = s.to_lowercase();
    let month_line = (s.starts_with('«') || s.starts_with('"'))
        && low.ends_with("г.")
        && s.split_whitespace().count() <= 5;
    numeric || month_line
}

fn is_heading_only(line: &str) -> bool {
    let s = line
        .trim()
        .trim_end_matches(':')
        .trim()
        .to_lowercase();
    matches!(
        s.as_str(),
        "идентификация"
            | "фио"
            | "дата рождения"
            | "класс"
            | "курс"
            | "группы по предметам"
            | "школа"
            | "семья и быт"
            | "сведения о семье"
            | "адрес проживания"
            | "успеваемость"
            | "успеваемость (работы)"
            | "оценки"
            | "интересы и склонности"
            | "внеурочная деятельность"
            | "характер и личностные качества"
            | "взаимоотношения в коллективе и с педагогами"
            | "взаимоотношения в коллективе"
            | "внешний вид и соблюдение правил"
            | "семейное воспитание"
            | "сведения об учётах"
            | "сведения об учетах"
            | "вывод"
            | "подпись"
            | "данные об ученике"
            | "сведения об ученике"
            | "поведение и отношения"
            | "семейное воспитание и участие родителей"
            | "профилактический учёт"
            | "профилактический учет"
            | "внеурочная деятельность и портфолио"
    )
}

fn format_date_ru(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return String::new();
    }
    // ISO-дата 2012-05-12 → 12.05.2012.
    let bytes = s.as_bytes();
    if bytes.len() >= 10 && bytes[4] == b'-' && bytes[7] == b'-' {
        if s[..4].chars().all(|c| c.is_ascii_digit())
            && s[5..7].chars().all(|c| c.is_ascii_digit())
            && s[8..10].chars().all(|c| c.is_ascii_digit())
        {
            return format!("{}.{}.{}", &s[8..10], &s[5..7], &s[..4]);
        }
    }
    if let Some(rest) = s.strip_suffix(" г. р.") {
        return format_date_ru(rest);
    }
    s.to_string()
}

fn month_name_ru(month: u32) -> &'static str {
    match month {
        1 => "января",
        2 => "февраля",
        3 => "марта",
        4 => "апреля",
        5 => "мая",
        6 => "июня",
        7 => "июля",
        8 => "августа",
        9 => "сентября",
        10 => "октября",
        11 => "ноября",
        12 => "декабря",
        _ => "месяца",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta() -> CharacteristicMeta {
        CharacteristicMeta {
            full_name: "Иванов Иван Иванович".into(),
            class_name: "7А".into(),
            school: "МБОУ «Школа № 12 г. Примерска»".into(),
            birth_date: "2012-05-12".into(),
            address: "г. Примерск, ул. Речная, д. 23, кв. 70".into(),
            class_teacher: "Петрова Мария Сергеевна".into(),
        }
    }

    #[test]
    fn extracts_header_and_body_from_example() {
        let example = "УПРАВЛЕНИЕ ОБРАЗОВАНИЯ ГОРОДА ПРИМЕРСКА\n\
МБОУ «Школа № 12 г. Примерска»\n\
ул. Школьная, д. 1, г. Примерск\n\
тел. (8000) 00-00-00\n\
\n\
Характеристика\n\
ученика 7А класса\n\
МБОУ «Школа № 12 г. Примерска»\n\
Сидоров Пётр Петрович, 01.02.2012 г. р.\n\
\n\
Сидоров Пётр Петрович проживает по адресу: ул. Лесная, д. 5.\n\
\n\
Учится хорошо, посещает секцию робототехники.\n\
\n\
Директор МБОУ «Школа № 12 г. Примерска» Петрова И. И.\n\
Классный руководитель Иванова А. А.\n";
        let header = extract_header_from_example(example);
        assert!(header.starts_with("УПРАВЛЕНИЕ ОБРАЗОВАНИЯ"));
        assert!(header.contains("тел.") && !header.contains("Характеристика"));
    }

    #[test]
    fn cleans_markdown_and_meta_notes() {
        let raw = "## Характеристика\n**Иванов Иван Иванович** учится хорошо.\n\n- Занимается робототехникой.\n- Участвует в олимпиадах.\n\nДанных не хватило для более точных выводов.";
        let clean = clean_body(raw);
        assert!(!clean.contains("##"));
        assert!(!clean.contains("**"));
        assert!(!clean.contains("Данных не хватило"));
        assert!(clean.contains("Занимается робототехникой."));
        assert!(clean.contains("Участвует в олимпиадах."));
    }

    #[test]
    fn drops_leading_title_and_signature() {
        let raw = "Характеристика\nученика 7А класса\nМБОУ «Школа»\nИванов Иван\n\nИванов Иван обучается в 7А классе. Проявляет интерес к физике.\n\nДиректор МБОУ «Школа» Петрова И. И.\nКлассный руководитель Сидорова А. А.";
        let clean = clean_body(raw);
        assert_eq!(
            clean,
            "Иванов Иван обучается в 7А классе. Проявляет интерес к физике."
        );
    }

    #[test]
    fn composes_full_document() {
        let meta = meta();
        let doc = compose_document(
            &meta,
            "МБОУ «Школа № 12 г. Примерска»\nтел. (8000) 00-00-00",
            "Иванов Иван обучается в 7А классе. Проявляет интерес к математике.",
        );
        assert!(doc.starts_with("МБОУ «Школа № 12 г. Примерска»\nтел."));
        assert!(doc.contains("Характеристика\nученика 7А класса\nМБОУ «Школа № 12 г. Примерска»\nИванов Иван Иванович, 12.05.2012 г. р."));
        assert!(doc.contains("Иванов Иван обучается в 7А классе."));
        assert!(doc.contains("Директор МБОУ «Школа № 12 г. Примерска»"));
        assert!(doc.contains("Классный руководитель ________________________ / Петрова Мария Сергеевна /"));
        assert!(doc.contains(" г."));
    }

    #[test]
    fn replaces_placeholders_and_removes_bracketed_notes() {
        let meta = meta();
        let doc = compose_document(
            &meta,
            "",
            "[ФИО] проживает по адресу: [АДРЕС]. [ПРОВЕРКА ДАТА РОЖДЕНИЯ] Отец [ФИО], \nвременно wears [ДОБАВЛЕНО ПО ВАЖНОСТИ] работает.",
        );
        assert!(doc.contains("Иванов Иван Иванович проживает по адресу: г. Примерск, ул. Речная, д. 23, кв. 70."));
        assert!(!doc.contains('[') && !doc.contains(']'));
        assert!(!doc.contains("wears"));
        assert!(!doc.to_lowercase().contains("добавлено"));
        assert!(!doc.to_lowercase().contains("проверка"));
    }

    #[test]
    fn drops_repeated_sentences_and_incomplete_tail() {
        let raw = "Ученик учится в 7А классе и проявляет интерес к физике.\n\nУченик учится в 7А классе и проявляет интерес к физике.\n\nОн участвует в олимпиадах и конкурсах разного уровня.\n\nОн участвует в олимпиадах и конкурсах";
        let clean = clean_body(raw);
        assert_eq!(clean.matches("проявляет интерес к физике").count(), 1);
        assert!(!clean.ends_with("конкурсах"));
    }

    #[test]
    fn fixes_class_phrase_and_grammar_artifacts() {
        let meta = meta();
        let doc = compose_document(
            &meta,
            "",
            "Иванов Иван Иванович окончил 7А класс. Отец работает учительом.",
        );
        assert!(doc.contains("обучается в 7А классе"));
        assert!(doc.contains("учителем"));
        assert!(!doc.contains("окончил"));
    }

    #[test]
    fn removes_foreign_scripts_and_joins_numbers() {
        let cleaned = strip_bracket_notes("Оценка 3.\u{a0}33, дата 11. 10. 2026. Дежурил по班级 без напоминания.");
        assert!(cleaned.contains("3.33"));
        assert!(cleaned.contains("11.10.2026"));
        assert!(!cleaned.contains('班'));
        assert!(cleaned.contains("Дежурил без напоминания"));
        let doc = compose_document(&meta(), "", "В учении Ивана оценка 3. 33, дата 11. 10. 2026, рост 1. 75 м.");
        assert!(doc.contains("3.33"), "doc: {doc}");
        assert!(doc.contains("11.10.2026"), "doc: {doc}");
        assert!(doc.contains("1.75"), "doc: {doc}");
    }

    #[test]
    fn empty_header_falls_back_to_title_only() {
        let meta = CharacteristicMeta {
            full_name: "Смирнова Анна".into(),
            class_name: "8Б".into(),
            school: "".into(),
            birth_date: "".into(),
            address: "".into(),
            class_teacher: "".into(),
        };
        let doc = compose_document(&meta, "", "Смирнова Анна учится хорошо.");
        assert!(!doc.contains("г. р."));
        assert!(doc.contains("Характеристика\nученика 8Б класса\nСмирнова Анна"));
    }
}
