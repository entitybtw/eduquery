//! Детерминированное обезличивание примера характеристики.
//!
//! Сервер вырезает из вставленного или загруженного образца персональные данные:
//! русские ФИО в разных падежах и родах, инициалы, отчества и фамилии → `[ФИО]`;
//! даты рождения при явном указании (`дата рождения`, `родился`, `года рождения`,
//! `г.р.`) → `[ДАТА РОЖДЕНИЯ]`; улицу с домом и квартирой → `[АДРЕС]`.
//! Названия организаций, классы вида `8В`, учебные предметы и обычные слова не
//! затрагиваются. Внешних зависимостей модуль не требует.

/// Результат обезличивания.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AnonymizeResult {
    pub text: String,
    /// Всего заменено фрагментов (ФИО + даты рождения + адреса).
    pub replacements: usize,
    /// Сколько фрагментов с именами заменено на `[ФИО]`.
    pub name_replacements: usize,
    /// Сколько дат рождения заменено на `[ДАТА РОЖДЕНИЯ]`.
    pub birth_date_replacements: usize,
    /// Сколько адресов (улица с домом/квартирой) заменено на `[АДРЕС]`.
    pub address_replacements: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum EditKind {
    BirthDate,
    Address,
    Name,
}

impl EditKind {
    fn placeholder(self) -> &'static str {
        match self {
            EditKind::BirthDate => "[ДАТА РОЖДЕНИЯ]",
            EditKind::Address => "[АДРЕС]",
            EditKind::Name => "[ФИО]",
        }
    }

    fn priority(self) -> u8 {
        match self {
            EditKind::BirthDate => 0,
            EditKind::Address => 1,
            EditKind::Name => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Edit {
    start: usize,
    end: usize,
    kind: EditKind,
}

/// Заменить персональные данные в тексте на понятные пометки.
pub fn anonymize(input: &str) -> AnonymizeResult {
    let mut edits = Vec::new();
    for (start, end) in find_birth_dates(input) {
        edits.push(Edit { start, end, kind: EditKind::BirthDate });
    }
    for (start, end) in find_addresses(input) {
        edits.push(Edit { start, end, kind: EditKind::Address });
    }
    for (start, end) in find_names(input) {
        edits.push(Edit { start, end, kind: EditKind::Name });
    }

    edits.sort_by_key(|e| (e.start, e.kind.priority(), std::cmp::Reverse(e.end)));
    let mut chosen: Vec<Edit> = Vec::new();
    for edit in edits {
        if let Some(last) = chosen.last() {
            if edit.start < last.end {
                continue;
            }
        }
        chosen.push(edit);
    }

    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    let mut replacements = 0usize;
    let mut name_replacements = 0usize;
    let mut birth_date_replacements = 0usize;
    let mut address_replacements = 0usize;

    for edit in chosen {
        if edit.start < cursor || edit.end > input.len() || edit.start >= edit.end {
            continue;
        }
        out.push_str(&input[cursor..edit.start]);
        out.push_str(edit.kind.placeholder());
        cursor = edit.end;
        replacements += 1;
        match edit.kind {
            EditKind::BirthDate => birth_date_replacements += 1,
            EditKind::Address => address_replacements += 1,
            EditKind::Name => name_replacements += 1,
        }
    }
    out.push_str(&input[cursor..]);

    AnonymizeResult {
        text: out,
        replacements,
        name_replacements,
        birth_date_replacements,
        address_replacements,
    }
}

// ─────────────────────────────── Даты рождения ───────────────────────────────

fn find_birth_dates(input: &str) -> Vec<(usize, usize)> {
    let bytes = input.as_bytes();
    let mut candidates = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()) {
            if let Some(end) = scan_date_at(input, i) {
                candidates.push((i, end));
                i = end;
                continue;
            }
        }
        i += 1;
    }

    let mut out = Vec::new();
    for (start, end) in candidates {
        if !has_birth_context(input, start, end) {
            continue;
        }
        let end = extend_birth_end(input, end);
        out.push((start, end));
    }
    out
}

fn scan_date_at(input: &str, pos: usize) -> Option<usize> {
    let b = input.as_bytes();
    if pos > 0 && b[pos - 1].is_ascii_alphanumeric() {
        return None;
    }

    // ISO: 2012-05-12.
    if let Some((year, n1)) = read_digits(b, pos, 4, 4) {
        let p1 = pos + n1;
        if b.get(p1) == Some(&b'-') {
            if let Some((month, n2)) = read_digits(b, p1 + 1, 2, 2) {
                let p2 = p1 + 1 + n2;
                if b.get(p2) == Some(&b'-') {
                    if let Some((day, n3)) = read_digits(b, p2 + 1, 2, 2) {
                        let end = p2 + 1 + n3;
                        if valid_date(day, month, year) && boundary_after(b, end) {
                            return Some(end);
                        }
                    }
                }
            }
        }
    }

    // 12.05.2012, 12/05/2012, 12-05-2012 (год может быть двузначным).
    if let Some((day, n_day)) = read_digits(b, pos, 1, 2) {
        let sep_pos = pos + n_day;
        let sep = *b.get(sep_pos)?;
        if matches!(sep, b'.' | b'/' | b'-') {
            if let Some((month, n_month)) = read_digits(b, sep_pos + 1, 1, 2) {
                let sep2_pos = sep_pos + 1 + n_month;
                if b.get(sep2_pos) == Some(&sep) {
                    if let Some((year_raw, n_year)) = read_digits(b, sep2_pos + 1, 2, 4) {
                        let end = sep2_pos + 1 + n_year;
                        let year = if n_year == 2 {
                            if year_raw <= 30 { 2000 + year_raw } else { 1900 + year_raw }
                        } else {
                            year_raw
                        };
                        if valid_date(day, month, year) && boundary_after(b, end) {
                            return Some(end);
                        }
                    }
                }
            }
        }
    }

    // 12 мая 2012 / 12 мая 2012 г.
    if let Some((day, n_day)) = read_digits(b, pos, 1, 2) {
        let mut p = pos + n_day;
        if p < b.len() && b[p].is_ascii_whitespace() {
            while p < b.len() && b[p].is_ascii_whitespace() {
                p += 1;
            }
            let month_start = p;
            while p < b.len() {
                let ch = input[p..].chars().next().unwrap_or('\0');
                if ch.is_alphabetic() || ch == '.' {
                    p += ch.len_utf8();
                } else {
                    break;
                }
            }
            if p > month_start {
                let month_word = input[month_start..p]
                    .trim_end_matches('.')
                    .to_lowercase()
                    .replace('ё', "е");
                if let Some(month) = parse_month(&month_word) {
                    let mut q = p;
                    while q < b.len() && b[q].is_ascii_whitespace() {
                        q += 1;
                    }
                    if let Some((year, n_year)) = read_digits(b, q, 4, 4) {
                        let end = q + n_year;
                        if valid_date(day, month, year) && boundary_after(b, end) {
                            return Some(end);
                        }
                    }
                }
            }
        }
    }

    // Отдельный год — принимается только при явном контексте рождения
    // («2012 года рождения», «дата рождения: 2012»).
    if let Some((year, n)) = read_digits(b, pos, 4, 4) {
        let end = pos + n;
        if (1900..=2100).contains(&year) && boundary_after(b, end) {
            return Some(end);
        }
    }

    None
}

fn read_digits(b: &[u8], pos: usize, min: usize, max: usize) -> Option<(u32, usize)> {
    let mut n = 0usize;
    let mut val = 0u32;
    while n < max && pos + n < b.len() && b[pos + n].is_ascii_digit() {
        val = val * 10 + u32::from(b[pos + n] - b'0');
        n += 1;
    }
    if n < min {
        return None;
    }
    // Не отрезаем часть более длинного числа.
    if pos + n < b.len() && b[pos + n].is_ascii_digit() {
        return None;
    }
    Some((val, n))
}

fn boundary_after(b: &[u8], end: usize) -> bool {
    end >= b.len() || !(b[end].is_ascii_alphanumeric() || b[end] >= 0x80 && b[end] < 0xC0)
}

fn valid_date(day: u32, month: u32, year: u32) -> bool {
    (1..=31).contains(&day) && (1..=12).contains(&month) && (1900..=2100).contains(&year)
}

fn parse_month(word: &str) -> Option<u32> {
    let m = match word {
        "января" | "январь" | "янв" => 1,
        "февраля" | "февраль" | "фев" => 2,
        "марта" | "март" | "мар" => 3,
        "апреля" | "апрель" | "апр" => 4,
        "мая" | "май" => 5,
        "июня" | "июнь" | "июн" => 6,
        "июля" | "июль" | "июл" => 7,
        "августа" | "август" | "авг" => 8,
        "сентября" | "сентябрь" | "сент" | "сен" => 9,
        "октября" | "октябрь" | "окт" => 10,
        "ноября" | "ноябрь" | "ноя" => 11,
        "декабря" | "декабрь" | "дек" => 12,
        _ => return None,
    };
    Some(m)
}

fn has_birth_context(input: &str, start: usize, end: usize) -> bool {
    let from = start.saturating_sub(100);
    let from = floor_char_boundary(input, from);
    let before = input[from..start].to_lowercase().replace('ё', "е");
    const BEFORE: &[&str] = &[
        "дата рождения",
        "даты рождения",
        "дату рождения",
        "д.р.",
        "д. р.",
        "родился",
        "родилась",
        "родившийся",
        "родившаяся",
        "рожден",
        "рождён",
        "рожд.",
        "birth",
    ];
    if BEFORE.iter().any(|m| before.contains(m)) {
        return true;
    }

    let to = ceil_char_boundary(input, (end + 50).min(input.len()));
    let after = input[end..to].to_lowercase().replace('ё', "е");
    if contains_any(&after, &[
        "года рождения",
        "год рождения",
        "г.р.",
        "г. р.",
        "г.р",
        "дата рождения",
        "даты рождения",
        "рождения",
    ]) {
        return true;
    }
    false
}

fn extend_birth_end(input: &str, end: usize) -> usize {
    let tail = &input[end..];
    let ws: usize = tail
        .chars()
        .take_while(|c| c.is_whitespace())
        .map(|c| c.len_utf8())
        .sum();
    let rest = &tail[ws..];
    let low = rest.to_lowercase().replace('ё', "е");
    const SUFFIXES: &[&str] = &[
        "года рождения",
        "год рождения",
        "г. рожд.",
        "г.рожд.",
        "года р.",
        "год р.",
        "г. р.",
        "г.р.",
        "г. р",
        "г.р",
        "года",
        "год",
    ];
    for suf in SUFFIXES {
        if low.starts_with(suf) {
            let after = low[suf.len()..].chars().next();
            if suf.ends_with(|c: char| c.is_alphabetic())
                && after.is_some_and(|c| c.is_alphabetic())
            {
                continue;
            }
            return end + ws + suf.len();
        }
    }
    end
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| haystack.contains(n))
}

fn floor_char_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_char_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

// ─────────────────────────────── Адреса ───────────────────────────────

#[derive(Debug, Clone)]
struct WordTok {
    start: usize,
    end: usize,
    raw: String,
    lower: String,
    starts_upper: bool,
    starts_digit: bool,
}

fn word_tokens(input: &str) -> Vec<WordTok> {
    let chars: Vec<(usize, char)> = input.char_indices().collect();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    let n = chars.len();
    while i < n {
        let (start, c) = chars[i];
        if !c.is_alphanumeric() {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < n {
            let ch = chars[j].1;
            if ch.is_alphanumeric() {
                j += 1;
            } else if (ch == '-' || ch == '/')
                && j + 1 < n
                && chars[j - 1].1.is_alphanumeric()
                && chars[j + 1].1.is_alphanumeric()
            {
                j += 1;
            } else {
                break;
            }
        }
        let end = if j < n { chars[j].0 } else { input.len() };
        let raw = input[start..end].to_string();
        let lower = raw.to_lowercase().replace('ё', "е");
        let first = raw.chars().next().unwrap_or(' ');
        tokens.push(WordTok {
            start,
            end,
            raw,
            lower,
            starts_upper: first.is_uppercase(),
            starts_digit: first.is_ascii_digit(),
        });
        i = j;
    }
    tokens
}

fn is_street_marker(lower: &str) -> bool {
    matches!(
        lower,
        "ул" | "улица" | "улицы" | "улице" | "улицу" | "улицей" | "улиц"
            | "проспект" | "просп" | "пр-т"
            | "переулок" | "пер"
            | "бульвар" | "бул" | "б-р"
            | "шоссе" | "набережная" | "наб"
            | "площадь" | "пл"
            | "проезд" | "пр-д"
            | "тупик" | "туп"
            | "аллея" | "микрорайон" | "мкр"
            | "квартал" | "кв-л" | "линия"
    )
}

fn is_house_marker(lower: &str) -> bool {
    matches!(
        lower,
        "д" | "дом"
            | "вл" | "владение"
            | "зд" | "здание"
            | "стр" | "строение"
            | "корп" | "корпус"
            | "к" | "кв" | "квартира"
            | "оф" | "офис"
            | "пом" | "помещение"
            | "лит" | "литера"
    )
}

fn find_addresses(input: &str) -> Vec<(usize, usize)> {
    let tokens = word_tokens(input);
    let mut edits: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i < tokens.len() {
        let marker = &tokens[i];
        if !is_street_marker(&marker.lower) {
            i += 1;
            continue;
        }
        if edits.last().is_some_and(|(_, e)| marker.start < *e) {
            i += 1;
            continue;
        }
        if let Some((start, end)) = parse_address_at(input, &tokens, i) {
            edits.push((start, end));
            while i < tokens.len() && tokens[i].start < end {
                i += 1;
            }
            continue;
        }
        i += 1;
    }

    // «мкр. Северный, ул. Школьная, д. 1» — один адрес, одна пометка.
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in edits {
        if let Some(last) = merged.last_mut() {
            let gap = &input[last.1..start];
            if gap.chars().all(|c| c.is_whitespace() || c == ',') {
                last.1 = end;
                continue;
            }
        }
        merged.push((start, end));
    }
    merged
}

fn parse_address_at(input: &str, tokens: &[WordTok], marker_idx: usize) -> Option<(usize, usize)> {
    let marker = &tokens[marker_idx];
    let first_idx = marker_idx + 1;
    if first_idx >= tokens.len() {
        return None;
    }
    let gap = &input[marker.end..tokens[first_idx].start];
    if !gap.chars().all(|c| c.is_whitespace() || c == '.') {
        return None;
    }
    let first = &tokens[first_idx];
    if is_house_marker(&first.lower) || is_street_marker(&first.lower) {
        return None;
    }

    let mut last_name_idx = first_idx;
    let mut first_is_title = first.starts_upper;
    if first.starts_digit {
        // «ул. 8 Марта», «ул. 40 лет Победы».
        let mut found_title = false;
        let mut k = first_idx + 1;
        let mut consumed = 0usize;
        while k < tokens.len() && consumed < 3 {
            let prev = &tokens[k - 1];
            let cur = &tokens[k];
            let g = &input[prev.end..cur.start];
            if !g.chars().all(|c| c.is_whitespace()) {
                break;
            }
            if is_house_marker(&cur.lower) || cur.starts_digit {
                break;
            }
            if !cur.raw.chars().all(|c| c.is_alphabetic() || c == '-') {
                break;
            }
            if cur.starts_upper {
                found_title = true;
            }
            last_name_idx = k;
            k += 1;
            consumed += 1;
        }
        if !found_title {
            return None;
        }
        first_is_title = true;
    } else if first.raw.chars().all(|c| c.is_alphabetic() || c == '-') {
        let mut k = first_idx + 1;
        while k < tokens.len() && (k - first_idx) < 4 {
            let prev = &tokens[k - 1];
            let cur = &tokens[k];
            let g = &input[prev.end..cur.start];
            if !g.chars().all(|c| c.is_whitespace()) {
                break;
            }
            if cur.starts_digit || !cur.starts_upper || is_house_marker(&cur.lower) {
                break;
            }
            if !cur.raw.chars().all(|c| c.is_alphabetic() || c == '-') {
                break;
            }
            last_name_idx = k;
            k += 1;
        }
    } else {
        return None;
    }

    let street_name = &tokens[first_idx..=last_name_idx];
    let first_lower = first.lower.as_str();
    if matches!(
        first_lower,
        "была" | "был" | "было" | "были"
            | "стала" | "стал" | "стало" | "стали"
            | "находится" | "расположена" | "расположен"
            | "проходит" | "проходят" | "является" | "являются"
            | "будет" | "будут" | "очень" | "самая" | "самый" | "самое"
            | "одна" | "один" | "одно" | "это" | "эта" | "этот" | "эти"
            | "для" | "под" | "над" | "рядом" | "напротив" | "возле"
            | "около" | "через" | "вдоль" | "мимо" | "каждой" | "каждого"
            | "нашей" | "нашего" | "своей" | "своего"
    ) {
        return None;
    }

    let after_name_idx = last_name_idx + 1;
    let (end, has_house) = parse_house_chain(
        input,
        tokens,
        after_name_idx,
        street_name.last().unwrap().end,
    );

    if !first_is_title && !has_house && !has_address_cue_before(input, marker.start) {
        return None;
    }
    if !has_house && first_lower.chars().count() < 2 {
        return None;
    }

    Some((marker.start, end))
}

fn parse_house_chain(
    input: &str,
    tokens: &[WordTok],
    start_idx: usize,
    prev_end: usize,
) -> (usize, bool) {
    let mut end = prev_end;
    let mut idx = start_idx;
    let mut has_house = false;
    let mut count = 0usize;
    while idx < tokens.len() && count < 6 {
        let cur = &tokens[idx];
        let gap = &input[end..cur.start];
        if !gap.chars().all(|c| c.is_whitespace() || c == ',') || gap.matches(',').count() > 1 {
            break;
        }
        if is_house_marker(&cur.lower) {
            let next_idx = idx + 1;
            if next_idx >= tokens.len() {
                break;
            }
            let mut marker_end = cur.end;
            if input[marker_end..].starts_with('.') {
                marker_end += 1;
            }
            let val = &tokens[next_idx];
            let vgap = &input[marker_end..val.start];
            if !vgap.chars().all(|c| c.is_whitespace()) {
                break;
            }
            let letter_marker = matches!(cur.lower.as_str(), "лит" | "литера");
            let valid_val = val.starts_digit
                || (letter_marker
                    && val.raw.chars().count() <= 3
                    && val.raw.chars().all(|c| c.is_alphanumeric()));
            if !valid_val || is_house_marker(&val.lower) {
                break;
            }
            end = val.end;
            has_house = true;
            idx = next_idx + 1;
            count += 1;
            continue;
        }
        if cur.starts_digit
            && cur.raw.chars().all(|c| c.is_ascii_digit() || c == '/' || c == '-' || c.is_alphabetic())
            && cur.raw.chars().count() <= 8
        {
            end = cur.end;
            has_house = true;
            idx += 1;
            count += 1;
            continue;
        }
        break;
    }
    (end, has_house)
}

fn has_address_cue_before(input: &str, pos: usize) -> bool {
    let from = floor_char_boundary(input, pos.saturating_sub(70));
    let before = input[from..pos].to_lowercase().replace('ё', "е");
    contains_any(
        &before,
        &[
            "адрес", "прожива", "зарегистр", "прописан", "живет", "живёт",
            "место жительства", "место проживания",
        ],
    )
}

// ─────────────────────────────── ФИО ───────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenKind {
    None,
    /// Фамилия по характерному окончанию (-ов, -ева, -ин, -ская…), но без
    /// подтверждения именем, отчеством, инициалами или подсказкой.
    WeakSurname,
    /// Неоднозначное имя вроде «Вера», «Надежда», «Роман».
    WeakFirst,
    Strong,
    Initial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SurnameKind {
    None,
    Typical,
    Adjective,
}

#[derive(Debug, Clone)]
struct NameToken {
    start: usize,
    end: usize,
    text: String,
    lower: String,
    kind: TokenKind,
}

fn find_names(input: &str) -> Vec<(usize, usize)> {
    let mut tokens = tokenize_names(input);
    for idx in 0..tokens.len() {
        let prev_cue = idx > 0 && name_preceded_by_cue(input, &tokens, idx);
        match tokens[idx].kind {
            TokenKind::WeakSurname => {
                if prev_cue && surname_kind(&tokens[idx].lower) == SurnameKind::Typical {
                    tokens[idx].kind = TokenKind::Strong;
                }
            }
            TokenKind::WeakFirst => {
                if prev_cue {
                    tokens[idx].kind = TokenKind::Strong;
                }
            }
            _ => {}
        }
    }

    let mut out = Vec::new();
    let mut i = 0usize;
    while i < tokens.len() {
        if tokens[i].kind == TokenKind::None {
            i += 1;
            continue;
        }
        let start_idx = i;
        let mut last_idx = i;
        let mut has_weak_surname = tokens[i].kind == TokenKind::WeakSurname;
        let mut has_weak_first = tokens[i].kind == TokenKind::WeakFirst;
        let mut j = i + 1;
        while j < tokens.len() && tokens[j].kind != TokenKind::None {
            let between = &input[tokens[j - 1].end..tokens[j].start];
            if !between.chars().all(|c| c.is_whitespace()) {
                break;
            }
            let group_has_word = (start_idx..=last_idx)
                .any(|k| tokens[k].kind != TokenKind::Initial);
            if tokens[last_idx].kind == TokenKind::Initial
                && tokens[j].kind != TokenKind::Initial
                && group_has_word
            {
                break;
            }
            // В одной группе не может быть двух «слабых» фамилий или двух
            // неоднозначных имён: иначе обычные прилагательные склеивались бы с ФИО.
            let next_kind = tokens[j].kind;
            if next_kind == TokenKind::WeakSurname && has_weak_surname {
                break;
            }
            if next_kind == TokenKind::WeakFirst && has_weak_first {
                break;
            }
            if next_kind == TokenKind::WeakSurname {
                has_weak_surname = true;
            }
            if next_kind == TokenKind::WeakFirst {
                has_weak_first = true;
            }
            last_idx = j;
            j += 1;
        }

        let mut strong = false;
        let mut weak_surname = false;
        let mut weak_first = false;
        let mut initial_letters = 0usize;
        for tok in &tokens[start_idx..=last_idx] {
            match tok.kind {
                TokenKind::Strong => strong = true,
                TokenKind::WeakSurname => weak_surname = true,
                TokenKind::WeakFirst => weak_first = true,
                TokenKind::Initial => {
                    initial_letters += tok.text.chars().filter(|c| c.is_alphabetic()).count()
                }
                TokenKind::None => {}
            }
        }
        let maskable = strong
            || initial_letters >= 2
            || (initial_letters >= 1 && (weak_surname || weak_first))
            || (weak_surname && weak_first);
        if maskable {
            out.push((tokens[start_idx].start, tokens[last_idx].end));
        }
        i = last_idx + 1;
    }
    out
}

fn name_preceded_by_cue(input: &str, tokens: &[NameToken], idx: usize) -> bool {
    if idx == 0 {
        return false;
    }
    let prev = &tokens[idx - 1];
    if prev.kind == TokenKind::None && prev.text.ends_with('.') {
        // Инициалы/сокращение перед фамилией не считаем подсказкой.
        return false;
    }
    let gap = &input[prev.end..tokens[idx].start];
    if !gap.chars().all(|c| c.is_whitespace() || matches!(c, ':' | ',' | '-' | '—')) {
        return false;
    }
    const CUES: &[&str] = &[
        "на", "для", "ученик", "ученика", "ученику", "ученица", "ученицы",
        "ученицу", "ученице", "обучающийся", "обучающегося", "обучающейся",
        "воспитанник", "воспитанника", "воспитанница", "воспитанницы",
        "ребенок", "ребенка", "фамилия", "имя", "фио", "руководитель",
        "классный", "учитель", "педагог", "психолог", "директор", "завуч",
        "характеристика", "характеристику", "характеристике", "представление",
        "грамота", "награждается", "наградить", "вручается", "выдана", "выдан",
        "гражданин", "гражданина", "гражданка", "гражданки", "товарищ",
        "господин", "госпожа", "подпись", "подписал", "подписала", "составил",
        "составила", "подготовил", "подготовила", "ответственный", "ответственная",
    ];
    CUES.contains(&prev.lower.as_str())
}

fn tokenize_names(input: &str) -> Vec<NameToken> {
    let chars: Vec<(usize, char)> = input.char_indices().collect();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    let n = chars.len();

    while i < n {
        let (start, c) = chars[i];
        if !c.is_alphabetic() {
            i += 1;
            continue;
        }

        // Инициалы: «И.», «И.И.», «А.С.», вплотную к фамилии.
        let can_be_initial = i == 0 || !(chars[i - 1].1.is_alphanumeric() || chars[i - 1].1 == '-');
        if c.is_uppercase() && can_be_initial && i + 1 < n && chars[i + 1].1 == '.' {
            let mut j = i;
            loop {
                if j + 1 < n && is_initial_letter(chars[j].1) && chars[j + 1].1 == '.' {
                    j += 2;
                } else {
                    break;
                }
            }
            let end = if j < n { chars[j].0 } else { input.len() };
            let text = input[start..end].to_string();
            let lower = text.to_lowercase().replace('ё', "е");
            tokens.push(NameToken {
                start,
                end,
                text,
                lower,
                kind: TokenKind::Initial,
            });
            i = j;
            continue;
        }

        let mut j = i;
        while j < n {
            let ch = chars[j].1;
            if ch.is_alphabetic() {
                j += 1;
            } else if ch == '-'
                && j + 1 < n
                && chars[j + 1].1.is_alphabetic()
                && j > 0
                && chars[j - 1].1.is_alphabetic()
            {
                j += 1;
            } else {
                break;
            }
        }
        let end = if j < n { chars[j].0 } else { input.len() };
        let text = input[start..end].to_string();
        let lower = text.to_lowercase().replace('ё', "е");
        let kind = if chars[i].1.is_uppercase() {
            classify_word(&lower)
        } else {
            TokenKind::None
        };
        tokens.push(NameToken {
            start,
            end,
            text,
            lower,
            kind,
        });
        i = j;
    }
    tokens
}

fn is_initial_letter(c: char) -> bool {
    c.is_uppercase() && (c.is_ascii_alphabetic() || ('\u{0400}'..='\u{04FF}').contains(&c))
}

fn classify_word(lower: &str) -> TokenKind {
    if lower.chars().count() < 2 || is_stop_word(lower) {
        return TokenKind::None;
    }
    if is_patronymic(lower) {
        return TokenKind::Strong;
    }
    if let Some(base) = first_name_base(lower) {
        if is_ambiguous_name(base) {
            return TokenKind::WeakFirst;
        }
        return TokenKind::Strong;
    }
    match surname_kind(lower) {
        SurnameKind::Typical | SurnameKind::Adjective => TokenKind::WeakSurname,
        SurnameKind::None => TokenKind::None,
    }
}

const MALE_NAMES: &[&str] = &[
    "александр", "алексей", "анатолий", "андрей", "антон", "аркадий", "арсений",
    "артем", "артур", "афанасий", "богдан", "борис", "вадим", "валентин",
    "валерий", "василий", "вениамин", "виктор", "виталий", "владимир",
    "владислав", "всеволод", "вячеслав", "гавриил", "геннадий", "георгий",
    "герман", "глеб", "григорий", "давид", "даниил", "данила", "демид",
    "демьян", "денис", "дмитрий", "евгений", "евдоким", "егор", "елисей",
    "емельян", "еремей", "ефим", "ефрем", "захар", "зиновий", "иван",
    "игнат", "игорь", "иларион", "илья", "иннокентий", "иосиф", "исаак",
    "капитон", "карп", "касьян", "кирилл", "клим", "кондрат", "константин",
    "корней", "кузьма", "лаврентий", "лазарь", "лев", "леон", "леонид",
    "лука", "лукьян", "любим", "макар", "максим", "максимилиан", "марк",
    "мартын", "матвей", "мефодий", "мирон", "митрофан", "михаил", "модест",
    "моисей", "назар", "наум", "никанор", "никита", "никифор", "николай",
    "олег", "онисим", "орест", "павел", "панкрат", "пантелей", "парамон",
    "петр", "платон", "поликарп", "порфирий", "потап", "прокофий", "прохор",
    "радислав", "ратмир", "родион", "роман", "ростислав", "рубен", "руслан",
    "рюрик", "савва", "савелий", "самсон", "самуил", "святослав", "севастьян",
    "семен", "серафим", "сергей", "сидор", "симон", "сократ", "соломон",
    "софрон", "спартак", "спиридон", "станислав", "степан", "тарас", "терентий",
    "тимофей", "тимур", "тихон", "трифон", "трофим", "устин", "фаддей",
    "федор", "федосей", "феоктист", "феофан", "филарет", "филимон", "филипп",
    "фирс", "фока", "фома", "фотий", "фрол", "харитон", "харлам", "христофор",
    "эдуард", "эммануил", "эраст", "эрнест", "юлиан", "юлий", "юрий",
    "яков", "ян", "януарий", "ярослав",
];

const FEMALE_NAMES: &[&str] = &[
    "августа", "аврора", "агата", "агафья", "агнесса", "агния", "аделина",
    "аида", "аксинья", "акулина", "алевтина", "александра", "алена", "алина",
    "алиса", "алла", "альбина", "анастасия", "ангелина", "анжела", "анна",
    "антонина", "анфиса", "ариадна", "арина", "валентина", "валерия",
    "варвара", "василиса", "вера", "вероника", "виктория", "виолетта",
    "владислава", "галина", "глафира", "дарья", "диана", "дина", "евгения",
    "евдокия", "екатерина", "елена", "елизавета", "есения", "жанна", "зинаида",
    "злата", "зоя", "иванна", "изабелла", "илона", "инга", "инесса", "инна",
    "ираида", "ирина", "карина", "кира", "клавдия", "клара", "кристина",
    "ксения", "лада", "лариса", "лидия", "лилия", "любовь", "людмила",
    "магдалина", "маргарита", "марианна", "марина", "мария", "марта",
    "матрепа", "милана", "милослава", "мирослава", "надежда", "наталья",
    "наталия", "нелли", "ника", "нина", "нонна", "оксана", "олеся", "ольга",
    "пелагея", "полина", "прасковья", "раиса", "регина", "римма", "роза",
    "роксана", "сабина", "светлана", "серафима", "снежана", "софия", "софья",
    "станислава", "стелла", "стефания", "таисия", "тамара", "татьяна",
    "ульяна", "фаина", "фекла", "христина", "эвелина", "элеонора", "элина",
    "элла", "эльвира", "эмилия", "эмма", "юлиана", "юлия", "яна", "янина",
    "ясмина", "ярослава",
];

fn first_name_base(word: &str) -> Option<&'static str> {
    if let Some(name) = find_in_name_list(word, MALE_NAMES) {
        return Some(name);
    }
    find_in_name_list(word, FEMALE_NAMES)
}

fn find_in_name_list(word: &str, list: &[&'static str]) -> Option<&'static str> {
    if let Some(&name) = list.iter().find(|n| **n == word) {
        return Some(name);
    }
    // Падежные окончания: из формы получаем основу и пробуем именительный.
    // Список отсортирован от длинных окончаний к коротким.
    const FORMS: &[(&str, &[&str])] = &[
        ("ою", &["а"]),
        ("ею", &["я"]),
        ("ой", &["а"]),
        ("ей", &["я"]),
        ("ью", &["ь"]),
        ("ом", &["", "й", "ь"]),
        ("ем", &["", "й", "ь"]),
        ("ы", &["а"]),
        ("и", &["", "а", "я", "й", "ь"]),
        ("е", &["", "а", "я", "й", "ь"]),
        ("у", &["", "а", "я", "й", "ь"]),
        ("ю", &["", "а", "я", "й", "ь"]),
        ("а", &["", "й", "ь"]),
        ("я", &["й", "ь"]),
    ];
    for (suffix, replacements) in FORMS {
        let Some(stem) = word.strip_suffix(suffix) else {
            continue;
        };
        for rep in *replacements {
            let mut cand = format!("{stem}{rep}");
            if let Some(&name) = list.iter().find(|n| **n == cand) {
                return Some(name);
            }
            // Нерегулярные основы: Павел → Павла, Лев → Льва.
            if stem == "павл" {
                cand = "павел".to_string();
                if let Some(&name) = list.iter().find(|n| **n == cand) {
                    return Some(name);
                }
            }
            if stem == "льв" {
                cand = "лев".to_string();
                if let Some(&name) = list.iter().find(|n| **n == cand) {
                    return Some(name);
                }
            }
        }
    }
    None
}

fn is_ambiguous_name(base: &str) -> bool {
    matches!(
        base,
        "вера" | "надежда" | "любовь" | "роман" | "лев" | "роза" | "лилия"
    )
}

fn is_patronymic(word: &str) -> bool {
    const OV_EV: &[&str] = &[
        "ович", "овича", "овичу", "овичем", "овиче",
        "евич", "евича", "евичу", "евичем", "евиче",
        "овна", "овны", "овне", "овну", "овной", "овною",
        "евна", "евны", "евне", "евну", "евной", "евною",
    ];
    if OV_EV.iter().any(|s| {
        word.strip_suffix(s)
            .is_some_and(|base| base.chars().count() >= 2)
    }) {
        return true;
    }
    const ICH_FEMALE_PREFIXES: &[&str] = &[
        "ильиничн", "никитичн", "кузьминичн", "фоминичн", "лукиничн",
        "саввичн", "игнатичн",
    ];
    if ICH_FEMALE_PREFIXES.iter().any(|p| word.starts_with(p)) {
        return true;
    }
    const ICH_MALE: &[&str] = &[
        "ильич", "никитич", "кузьмич", "фомич", "лукич", "саввич", "игнатич",
    ];
    for base in ICH_MALE {
        if word == *base {
            return true;
        }
        for suffix in ["а", "у", "ем", "е"] {
            if word == format!("{base}{suffix}") {
                return true;
            }
        }
    }
    false
}

fn surname_kind(word: &str) -> SurnameKind {
    if word.chars().count() < 4 {
        return SurnameKind::None;
    }
    const TYPICAL: &[&str] = &[
        "ов", "ова", "ову", "овы", "овым", "овом", "ове", "овой", "овою",
        "овых", "овыми",
        "ев", "ева", "еву", "евы", "евым", "евом", "еве", "евой", "евою",
        "евых", "евыми",
        "ин", "ина", "ину", "ины", "иным", "ином", "ине", "иной", "иною",
        "иных", "иными",
        "ын", "ына", "ыну", "ыны", "ыным", "ыном", "ыне", "ыной", "ыною",
        "ыных", "ыными",
        "енко",
        "ский", "ская", "ское", "ские", "ского", "ской", "скому", "скую",
        "ским", "скими", "ских",
        "цкий", "цкая", "цкое", "цкие", "цкого", "цкой", "цкому", "цкую",
        "цким", "цкими", "цких",
        "ых", "их",
    ];
    if TYPICAL.iter().any(|s| word.ends_with(s)) {
        return SurnameKind::Typical;
    }
    const ADJECTIVE: &[&str] = &[
        "ая", "яя", "ой", "ый", "ий", "ое", "ее", "ые", "ие", "ого", "его",
        "ому", "ему", "ым", "им", "ую", "юю", "ыми", "ими",
    ];
    if ADJECTIVE.iter().any(|s| word.ends_with(s)) {
        return SurnameKind::Adjective;
    }
    SurnameKind::None
}

/// Слова, которые не должны приниматься за ФИО даже с заглавной буквы.
fn is_stop_word(lower: &str) -> bool {
    matches!(
        lower,
        "дисциплина" | "дисциплины" | "дисциплине" | "дисциплину" | "дисциплиной"
            | "машина" | "машины" | "машине" | "машину" | "машиной"
            | "картина" | "картины" | "картине" | "картину" | "картиной"
            | "основа" | "основы" | "основе" | "основу" | "основой"
            | "голова" | "головы" | "голове" | "голову" | "головой"
            | "слова" | "сова" | "совы" | "сове" | "сову" | "совой"
            | "слева" | "справа" | "снова" | "сначала" | "ровно" | "готов"
            | "готова" | "готовы" | "здоров" | "здорова" | "один" | "одна"
            | "одно" | "одни" | "одного" | "одной" | "одному" | "одним" | "одном"
            | "женщина" | "мужчина" | "магазин" | "гражданин" | "гражданка"
            | "королева" | "дева" | "дерева" | "покров" | "кров" | "улов"
            | "остов" | "зов" | "ров" | "гнев" | "хлев"
            | "медицина" | "медицины" | "медицине" | "медицину" | "медициной"
            | "викторина" | "викторины" | "викторине" | "викторину" | "викториной"
            | "причина" | "причины" | "причине" | "причину" | "причиной"
            | "пружина" | "пружины" | "пружине" | "пружину" | "пружиной"
            | "тишина" | "тишины" | "тишине" | "тишину" | "тишиной"
            | "величина" | "величины" | "величине" | "величину" | "величиной"
            | "долина" | "долины" | "долине" | "долину" | "долиной"
            | "малина" | "малины" | "малине" | "малину" | "малиной"
            | "рябина" | "рябины" | "рябине" | "рябину" | "рябиной"
            | "калина" | "калины" | "калине" | "калину" | "калиной"
            | "резина" | "резины" | "резине" | "резину" | "резиной"
            | "корзина" | "корзины" | "корзине" | "корзину" | "корзиной"
            | "аллея" | "аллеи" | "аллее" | "аллею" | "аллеей" | "аллеею"
            | "олимпиада" | "олимпиады" | "олимпиаде" | "олимпиаду" | "олимпиадой"
            | "российская" | "российской" | "российскую" | "российское"
            | "российские" | "российских" | "российского" | "российским"
            | "городская" | "городской" | "городскую" | "городские"
            | "городских" | "городского" | "сельская" | "сельской" | "сельскую"
            | "сельские" | "сельских" | "средняя" | "средней" | "среднюю"
            | "среднее" | "средние" | "средних" | "среднего" | "основная"
            | "основной" | "основное" | "основные" | "основных" | "муниципальная"
            | "муниципальной" | "муниципальное" | "муниципальные" | "муниципальных"
            | "государственная" | "государственной" | "государственное"
            | "государственные" | "бюджетная" | "бюджетной" | "бюджетное"
            | "бюджетные" | "общеобразовательная" | "общеобразовательной"
            | "общеобразовательное" | "общеобразовательные" | "начальная"
            | "начальной" | "начальное" | "старшая" | "старшей" | "высшая"
            | "высшей" | "профессиональная" | "профессиональной" | "специальная"
            | "специальной" | "коррекционная" | "музыкальная" | "музыкальной"
            | "художественная" | "художественной" | "спортивная" | "спортивной"
            | "детская" | "детской" | "юношеская" | "юношеской" | "районная"
            | "районной" | "областная" | "областной" | "краевая" | "краевой"
            | "республиканская" | "республиканской" | "международная"
            | "международной" | "всероссийская" | "всероссийской" | "региональная"
            | "региональной" | "частная" | "частной" | "автономная" | "автономной"
            | "кассенная" | "казенная" | "казённая"
            | "творческая" | "творческой" | "творческую" | "творческие" | "творческих"
            | "практическая" | "практической" | "практическую" | "практические" | "практических"
            | "теоретическая" | "теоретической" | "теоретическую" | "теоретические" | "теоретических"
            | "исследовательская" | "исследовательской" | "исследовательскую"
            | "исследовательские" | "исследовательских"
            | "организаторская" | "организаторской" | "организаторскую"
            | "лидерская" | "лидерской" | "лидерскую"
            | "праздничная" | "праздничной" | "праздничную" | "праздничные"
            | "праздничных" | "отличник" | "отличница" | "отличники" | "отличницы"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_names_in_cases_and_genders() {
        let r = anonymize("Иванов Иван Иванович обучается в 7А классе.");
        assert_eq!(r.text, "[ФИО] обучается в 7А классе.");
        assert_eq!(r.name_replacements, 1);

        let r = anonymize("Характеристика на Викторию Вересаеву, ученицу 8В.");
        assert_eq!(r.text, "Характеристика на [ФИО], ученицу 8В.");
        assert_eq!(r.name_replacements, 1);

        assert_eq!(
            anonymize("Беседа с Ивановой Анной Петровной и Петровым Сергеем Ивановичем.").text,
            "Беседа с [ФИО] и [ФИО]."
        );
        assert_eq!(
            anonymize("Передано Иванову Ивану Ивановичу, Петровой Марии Сергеевне.").text,
            "Передано [ФИО], [ФИО]."
        );
        assert_eq!(
            anonymize("У Марка Толстого и Анны Толстой высокие результаты.").text,
            "У [ФИО] и [ФИО] высокие результаты."
        );
    }

    #[test]
    fn initials_and_surname_context() {
        assert_eq!(anonymize("Ответственный: Иванов И.И.").text, "Ответственный: [ФИО]");
        assert_eq!(
            anonymize("Классный руководитель И. И. Иванова").text,
            "Классный руководитель [ФИО]"
        );
        assert_eq!(anonymize("Петрова Мария Петровна").text, "[ФИО]");
        assert_eq!(anonymize("Характеристика на Иванову.").text, "Характеристика на [ФИО].");
        assert_eq!(anonymize("Ученица Сидорова учится на отлично.").text, "Ученица [ФИО] учится на отлично.");

        // Два идущих подряд человека не склеиваются в одну пометку.
        let r = anonymize("Классный руководитель: Петрова М. И. Иванов И. И. проявил себя.");
        assert_eq!(r.text, "Классный руководитель: [ФИО] [ФИО] проявил себя.");
        assert_eq!(r.name_replacements, 2);
    }

    #[test]
    fn birth_dates_only_with_birth_context() {
        let r = anonymize("Иванов Иван, дата рождения 12.05.2012, ученик 7А.");
        assert_eq!(r.text, "[ФИО], дата рождения [ДАТА РОЖДЕНИЯ], ученик 7А.");
        assert_eq!(r.birth_date_replacements, 1);

        let r = anonymize("Петрова Анна, родилась 5 мая 2011 года, ученица 8Б.");
        assert_eq!(r.text, "[ФИО], родилась [ДАТА РОЖДЕНИЯ], ученица 8Б.");

        assert_eq!(
            anonymize("Сидоров Пётр, 2010 года рождения.").text,
            "[ФИО], [ДАТА РОЖДЕНИЯ]."
        );
        assert_eq!(
            anonymize("Дата рождения: 2012-03-04. Класс 7В.").text,
            "Дата рождения: [ДАТА РОЖДЕНИЯ]. Класс 7В."
        );
        // Обычные даты событий не трогаем.
        assert_eq!(
            anonymize("Олимпиада прошла 12 мая 2024 года.").text,
            "Олимпиада прошла 12 мая 2024 года."
        );
    }

    #[test]
    fn streets_and_houses() {
        assert_eq!(
            anonymize("Проживает по адресу: г. Примерск, ул. Школьная, д. 12, кв. 34.").text,
            "Проживает по адресу: г. Примерск, [АДРЕС]."
        );
        assert_eq!(
            anonymize("Адрес: г. Примерск, улица Лесная, дом 5, квартира 7.").text,
            "Адрес: г. Примерск, [АДРЕС]."
        );
        assert_eq!(
            anonymize("Зарегистрирована на ул. Большой Садовой, 10/2.").text,
            "Зарегистрирована на [АДРЕС]."
        );
        assert_eq!(
            anonymize("На улице Школьной, д. 1, корп. 2, кв. 3.").text,
            "На [АДРЕС]."
        );
        // Без адресного контекста обычные слова не замазываются.
        assert_eq!(
            anonymize("Улица была пустой, а школьная программа сложной.").text,
            "Улица была пустой, а школьная программа сложной."
        );
    }

    #[test]
    fn keeps_organizations_and_regular_words() {
        let text = "МБОУ «Школа № 12 г. Примерска», Российская Федерация, Ивановская область. \
                    Классный руководитель отметил дисциплину и готовность к уроку. \
                    Медицина, викторина, отличник и праздничная программа — не имена.";
        let r = anonymize(text);
        assert_eq!(r.text, text);
        assert_eq!(r.replacements, 0);
    }

    #[test]
    fn keeps_existing_placeholder() {
        assert_eq!(anonymize("[ФИО] обучается в школе").text, "[ФИО] обучается в школе");
    }
}
