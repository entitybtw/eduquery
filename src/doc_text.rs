//! Извлечение текста из загруженного документа для примера характеристики.
//!
//! Поддерживаются DOCX, ODT, RTF, HTML, а также обычные текстовые форматы
//! (TXT, MD, CSV, JSON, XML и др.) в UTF-8, UTF-16 и Windows-1251.
//! Старый двоичный `.doc` и PDF отклоняются с понятным сообщением.

use std::io::Read;

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;

/// Максимальный размер загружаемого файла.
pub const MAX_DOCUMENT_BYTES: usize = 25 * 1024 * 1024;
/// Максимальная длина извлечённого текста в символах.
pub const MAX_DOCUMENT_CHARS: usize = 200_000;
/// Предел распаковки одного элемента ZIP-документа.
const MAX_UNZIPPED_BYTES: usize = 40 * 1024 * 1024;

/// Извлечь текст из файла по его имени и содержимому.
pub fn extract_text(file_name: &str, bytes: &[u8]) -> Result<String, String> {
    if bytes.is_empty() {
        return Err("пустой файл".into());
    }
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err("файл слишком большой (максимум 25 МБ)".into());
    }
    let ext = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(file_name)
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();

    let raw = match ext.as_str() {
        "docx" | "docm" | "dotx" => extract_docx(bytes)?,
        "odt" | "ott" => extract_odt(bytes)?,
        "rtf" => extract_rtf(&decode_text(bytes)),
        "html" | "htm" | "xhtml" => extract_html(&decode_text(bytes)),
        "txt" | "text" | "md" | "markdown" | "csv" | "tsv" | "json" | "xml" | "yaml" | "yml"
        | "log" | "ini" | "conf" | "cfg" | "tex" | "rst" => decode_text(bytes),
        "doc" => {
            return Err(
                "старый формат .doc не поддерживается: пересохраните документ как .docx, .rtf или .txt"
                    .into(),
            )
        }
        "pdf" => {
            return Err(
                "PDF не поддерживается: прикрепите документ в формате .docx, .odt, .rtf, .html или .txt"
                    .into(),
            )
        }
        "odg" | "ods" | "odp" | "pptx" | "xlsx" | "xls" | "zip" | "rar" | "7z" => {
            return Err(format!(
                "формат «.{ext}» не поддерживается: нужен .docx, .odt, .rtf, .html или текстовый файл"
            ))
        }
        "" => sniff_text(file_name, bytes)?,
        other => {
            if is_probably_binary(bytes) {
                return Err(format!(
                    "формат «.{other}» не поддерживается: нужен .docx, .odt, .rtf, .html или текстовый файл"
                ));
            }
            decode_text(bytes)
        }
    };
    finalize(raw)
}

fn sniff_text(file_name: &str, bytes: &[u8]) -> Result<String, String> {
    if bytes.starts_with(b"PK\x03\x04") {
        if let Ok(t) = extract_docx(bytes) {
            return Ok(t);
        }
        if let Ok(t) = extract_odt(bytes) {
            return Ok(t);
        }
        return Err(format!(
            "архив «{file_name}» не похож на документ DOCX или ODT"
        ));
    }
    if bytes.starts_with(b"{\\rtf") {
        return Ok(extract_rtf(&decode_text(bytes)));
    }
    if is_probably_binary(bytes) {
        return Err(format!(
            "не удалось определить формат файла «{file_name}»: нужен .docx, .odt, .rtf, .html или текстовый файл"
        ));
    }
    Ok(decode_text(bytes))
}

/// Похоже ли содержимое на двоичные данные (много управляющих байтов).
fn is_probably_binary(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(4096)];
    let mut control = 0usize;
    for &b in sample {
        if b == 0 {
            return true;
        }
    }
    let decoded = decode_text(sample);
    for c in decoded.chars().take(2000) {
        if c.is_control() && !matches!(c, '\n' | '\r' | '\t') {
            control += 1;
        }
    }
    control > decoded.chars().take(2000).count() / 10
}

fn finalize(raw: String) -> Result<String, String> {
    let mut out = String::with_capacity(raw.len());
    let mut empty_lines = 0usize;
    for ch in raw.chars() {
        let c = match ch {
            '\r' => '\n',
            '\u{00A0}' => ' ',
            '\u{FEFF}' => continue,
            c if c == '\n' || c == '\t' || !c.is_control() => c,
            _ => continue,
        };
        if c == '\n' {
            empty_lines += 1;
            if empty_lines > 2 {
                continue;
            }
        } else {
            empty_lines = 0;
        }
        out.push(c);
    }
    let cleaned = out
        .split('\n')
        .map(|line| line.trim_end())
        .collect::<Vec<_>>()
        .join("\n");
    let cleaned = cleaned.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}');
    if cleaned.is_empty() {
        return Err("в документе не найден текст".into());
    }
    let count = cleaned.chars().count();
    if count > MAX_DOCUMENT_CHARS {
        return Err(format!(
            "документ слишком длинный ({count} знаков, максимум {MAX_DOCUMENT_CHARS})"
        ));
    }
    Ok(cleaned.to_string())
}

// ─────────────────────────────── Кодировки ───────────────────────────────

/// Декодировать текст: UTF-8 (с BOM и без), UTF-16 с BOM, иначе Windows-1251.
pub fn decode_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(rest, true);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(rest, false);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => {
            let (cow, _, _) = encoding_rs::WINDOWS_1251.decode(bytes);
            cow.into_owned()
        }
    }
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| {
            if little_endian {
                u16::from_le_bytes([c[0], c[1]])
            } else {
                u16::from_be_bytes([c[0], c[1]])
            }
        })
        .collect();
    String::from_utf16_lossy(&units)
}

fn cp1251_char(byte: u8) -> char {
    if byte < 0x80 {
        byte as char
    } else {
        encoding_rs::WINDOWS_1251
            .decode(&[byte])
            .0
            .chars()
            .next()
            .unwrap_or('?')
    }
}

// ─────────────────────────────── ZIP внутри DOCX/ODT ───────────────────────────────

fn le16(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off + 2)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

fn le32(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off + 4)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// Найти и распаковать элемент ZIP-архива по одному из имён.
fn zip_read_entry(zip: &[u8], names: &[&str]) -> Result<Option<Vec<u8>>, String> {
    if zip.len() < 22 || !zip.starts_with(b"PK\x03\x04") {
        return Err("файл повреждён или не является документом DOCX/ODT".into());
    }
    let min_pos = zip.len().saturating_sub(22 + 65535);
    let mut eocd = None;
    let mut pos = zip.len() - 22;
    loop {
        if &zip[pos..pos + 4] == b"PK\x05\x06" {
            let comment_len = le16(zip, pos + 20).unwrap_or(0) as usize;
            if pos + 22 + comment_len <= zip.len() {
                eocd = Some(pos);
                break;
            }
        }
        if pos == min_pos {
            break;
        }
        pos -= 1;
    }
    let eocd = eocd.ok_or_else(|| "не удалось найти оглавление архива документа".to_string())?;
    let total = le16(zip, eocd + 10).unwrap_or(0) as usize;
    let cd_off = le32(zip, eocd + 16).unwrap_or(0) as usize;
    if cd_off == 0xFFFF_FFFF || total == 0xFFFF {
        return Err("архивы ZIP64 не поддерживаются".into());
    }
    let mut p = cd_off;
    for _ in 0..total {
        if p + 46 > zip.len() || &zip[p..p + 4] != b"PK\x01\x02" {
            return Err("повреждено оглавление архива документа".into());
        }
        let flags = le16(zip, p + 8).unwrap_or(0);
        let method = le16(zip, p + 10).unwrap_or(0);
        let comp_size = le32(zip, p + 20).unwrap_or(0) as usize;
        let uncomp_size = le32(zip, p + 24).unwrap_or(0) as usize;
        let name_len = le16(zip, p + 28).unwrap_or(0) as usize;
        let extra_len = le16(zip, p + 30).unwrap_or(0) as usize;
        let comment_len = le16(zip, p + 32).unwrap_or(0) as usize;
        let local_off = le32(zip, p + 42).unwrap_or(0) as usize;
        let name_end = p + 46 + name_len;
        if name_end > zip.len() {
            return Err("повреждено имя файла в архиве документа".into());
        }
        let name = &zip[p + 46..name_end];
        let next = name_end + extra_len + comment_len;
        if names.iter().any(|n| n.as_bytes() == name) {
            if flags & 1 != 0 {
                return Err("зашифрованные документы не поддерживаются".into());
            }
            if uncomp_size > MAX_UNZIPPED_BYTES {
                return Err("документ слишком большой после распаковки".into());
            }
            if local_off + 30 > zip.len() || &zip[local_off..local_off + 4] != b"PK\x03\x04" {
                return Err("повреждён заголовок документа в архиве".into());
            }
            let l_name = le16(zip, local_off + 26).unwrap_or(0) as usize;
            let l_extra = le16(zip, local_off + 28).unwrap_or(0) as usize;
            let data_start = local_off + 30 + l_name + l_extra;
            let data_end = data_start
                .checked_add(comp_size)
                .ok_or_else(|| "повреждён размер данных в архиве документа".to_string())?;
            if data_end > zip.len() {
                return Err("повреждены данные документа в архиве".into());
            }
            let comp = &zip[data_start..data_end];
            let data = match method {
                0 => comp.to_vec(),
                8 => {
                    let mut out = Vec::new();
                    let mut decoder = flate2::read::DeflateDecoder::new(comp);
                    decoder
                        .by_ref()
                        .take((MAX_UNZIPPED_BYTES + 1) as u64)
                        .read_to_end(&mut out)
                        .map_err(|e| format!("не удалось распаковать документ: {e}"))?;
                    if out.len() > MAX_UNZIPPED_BYTES {
                        return Err("документ слишком большой после распаковки".into());
                    }
                    out
                }
                other => {
                    return Err(format!(
                        "метод сжатия документа ({other}) не поддерживается"
                    ))
                }
            };
            return Ok(Some(data));
        }
        p = next;
    }
    Ok(None)
}

// ─────────────────────────────── DOCX ───────────────────────────────

fn extract_docx(bytes: &[u8]) -> Result<String, String> {
    let data = zip_read_entry(bytes, &["word/document.xml"])?
        .ok_or_else(|| "файл не похож на DOCX: не найден основной текст документа".to_string())?;
    let xml = decode_text(&data);
    parse_word_xml(&xml)
}

fn parse_word_xml(xml: &str) -> Result<String, String> {
    let mut reader = Reader::from_str(xml);
    let mut out = String::new();
    let mut in_text = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match local_name(&e).as_slice() {
                b"t" => in_text = true,
                b"tab" => out.push('\t'),
                b"br" | b"cr" => out.push('\n'),
                _ => {}
            },
            Ok(Event::Empty(e)) => match local_name(&e).as_slice() {
                b"tab" => out.push('\t'),
                b"br" | b"cr" => out.push('\n'),
                _ => {}
            },
            Ok(Event::Text(e)) if in_text => {
                if let Ok(t) = e.xml_content() {
                    out.push_str(&t);
                }
            }
            Ok(Event::CData(e)) if in_text => {
                out.push_str(&String::from_utf8_lossy(&e));
            }
            Ok(Event::GeneralRef(e)) if in_text => {
                out.push_str(&resolve_xml_entity(&e));
            }
            Ok(Event::End(e)) => {
                let name = e.local_name();
                match name.as_ref() {
                    b"t" => in_text = false,
                    b"p" => out.push('\n'),
                    b"tc" => out.push('\t'),
                    b"tr" => out.push('\n'),
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("не удалось разобрать документ DOCX: {e}")),
            _ => {}
        }
    }
    Ok(out)
}

fn local_name(e: &BytesStart<'_>) -> Vec<u8> {
    e.local_name().as_ref().to_vec()
}

fn resolve_xml_entity(e: &quick_xml::events::BytesRef<'_>) -> String {
    if let Ok(Some(ch)) = e.resolve_char_ref() {
        return ch.to_string();
    }
    match e.decode().ok().as_deref() {
        Some("amp") => "&".into(),
        Some("lt") => "<".into(),
        Some("gt") => ">".into(),
        Some("quot") => "\"".into(),
        Some("apos") => "'".into(),
        _ => String::new(),
    }
}

// ─────────────────────────────── ODT ───────────────────────────────

fn extract_odt(bytes: &[u8]) -> Result<String, String> {
    let data = zip_read_entry(bytes, &["content.xml"])?
        .ok_or_else(|| "файл не похож на ODT: не найден content.xml".to_string())?;
    let xml = decode_text(&data);
    parse_odt_xml(&xml)
}

fn parse_odt_xml(xml: &str) -> Result<String, String> {
    let mut reader = Reader::from_str(xml);
    let mut out = String::new();
    let mut skip_depth = 0usize;
    let mut in_paragraph = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = local_name(&e);
                if skip_depth > 0 {
                    skip_depth += 1;
                    continue;
                }
                match name.as_slice() {
                    b"annotation" => skip_depth = 1,
                    b"p" | b"h" => in_paragraph = true,
                    b"tab" => out.push('\t'),
                    b"line-break" => out.push('\n'),
                    b"s" => {
                        let count = attr_usize(&e, b"c").unwrap_or(1).min(100);
                        for _ in 0..count {
                            out.push(' ');
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                if skip_depth > 0 {
                    continue;
                }
                match local_name(&e).as_slice() {
                    b"tab" => out.push('\t'),
                    b"line-break" => out.push('\n'),
                    b"s" => {
                        let count = attr_usize(&e, b"c").unwrap_or(1).min(100);
                        for _ in 0..count {
                            out.push(' ');
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(e)) => {
                if skip_depth == 0 && in_paragraph {
                    if let Ok(t) = e.xml_content() {
                        out.push_str(&t);
                    }
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if skip_depth == 0 && in_paragraph {
                    out.push_str(&resolve_xml_entity(&e));
                }
            }
            Ok(Event::End(e)) => {
                if skip_depth > 0 {
                    skip_depth -= 1;
                    continue;
                }
                match e.local_name().as_ref() {
                    b"p" | b"h" => {
                        in_paragraph = false;
                        out.push('\n');
                    }
                    b"table-cell" => out.push('\t'),
                    b"table-row" => out.push('\n'),
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("не удалось разобрать документ ODT: {e}")),
            _ => {}
        }
    }
    Ok(out)
}

fn attr_usize(e: &BytesStart<'_>, local: &[u8]) -> Option<usize> {
    for attr in e.attributes().flatten() {
        if attr.key.local_name().as_ref() == local {
            let val = attr.unescape_value().ok()?;
            return val.trim().parse().ok();
        }
    }
    None
}

// ─────────────────────────────── RTF ───────────────────────────────

const RTF_SKIP_DESTINATIONS: &[&str] = &[
    "fonttbl",
    "colortbl",
    "stylesheet",
    "info",
    "pict",
    "object",
    "header",
    "headerl",
    "headerr",
    "headerf",
    "footer",
    "footerl",
    "footerr",
    "footerf",
    "listtable",
    "listoverridetable",
    "revtbl",
    "rsidtbl",
    "generator",
    "xmlnstbl",
    "themedata",
    "colorschememapping",
    "latentstyles",
    "datastore",
    "pgdsctbl",
    "filetbl",
    "footnote",
    "annotation",
];

fn extract_rtf(input: &str) -> String {
    let s = input.as_bytes();
    let mut out = String::new();
    let mut skip_stack: Vec<bool> = vec![false];
    let mut at_group_start = false;
    let mut i = 0usize;
    let skip_now = |stack: &[bool]| stack.last().copied().unwrap_or(false);

    while i < s.len() {
        let b = s[i];
        match b {
            b'{' => {
                let parent_skip = skip_now(&skip_stack);
                skip_stack.push(parent_skip);
                at_group_start = true;
                i += 1;
            }
            b'}' => {
                if skip_stack.len() > 1 {
                    skip_stack.pop();
                }
                at_group_start = false;
                i += 1;
            }
            b'\\' => {
                i += 1;
                if i >= s.len() {
                    break;
                }
                let c = s[i];
                if c.is_ascii_alphabetic() {
                    let start = i;
                    while i < s.len() && s[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let word = String::from_utf8_lossy(&s[start..i]).to_string();
                    let mut param: i32 = 0;
                    let mut has_param = false;
                    let mut neg = false;
                    if i < s.len() && s[i] == b'-' {
                        neg = true;
                        i += 1;
                    }
                    while i < s.len() && s[i].is_ascii_digit() {
                        has_param = true;
                        param = param.saturating_mul(10) + (s[i] - b'0') as i32;
                        i += 1;
                    }
                    if neg {
                        param = -param;
                    }
                    if i < s.len() && s[i] == b' ' {
                        i += 1;
                    }
                    let was_group_start = at_group_start;
                    at_group_start = false;
                    let skipping = skip_now(&skip_stack);
                    if RTF_SKIP_DESTINATIONS.contains(&word.as_str()) {
                        if let Some(top) = skip_stack.last_mut() {
                            *top = true;
                        }
                        continue;
                    }
                    if skipping {
                        if word == "u" {
                            // пропустить fallback-символ после \uN
                            if i < s.len() && s[i] == b'?' {
                                i += 1;
                            } else if i + 4 <= s.len() && &s[i..i + 2] == b"\\'" {
                                i += 4;
                            }
                        }
                        continue;
                    }
                    match word.as_str() {
                        "par" | "line" | "page" | "sect" => out.push('\n'),
                        "tab" => out.push('\t'),
                        "cell" => out.push('\t'),
                        "row" => out.push('\n'),
                        "emdash" => out.push('—'),
                        "endash" => out.push('–'),
                        "lquote" => out.push('‘'),
                        "rquote" => out.push('’'),
                        "ldblquote" => out.push('«'),
                        "rdblquote" => out.push('»'),
                        "bullet" => out.push('•'),
                        "u" if has_param => {
                            let code = if param < 0 {
                                (param + 65536) as u32
                            } else {
                                param as u32
                            };
                            if let Some(ch) = char::from_u32(code) {
                                out.push(ch);
                            }
                            if i < s.len() && s[i] == b'?' {
                                i += 1;
                            } else if i + 4 <= s.len() && &s[i..i + 2] == b"\\'" {
                                i += 4;
                            }
                        }
                        _ => {}
                    }
                    let _ = was_group_start;
                } else {
                    at_group_start = false;
                    let skipping = skip_now(&skip_stack);
                    match c {
                        b'\\' | b'{' | b'}' => {
                            if !skipping {
                                out.push(c as char);
                            }
                            i += 1;
                        }
                        b'~' => {
                            if !skipping {
                                out.push(' ');
                            }
                            i += 1;
                        }
                        b'-' | b'_' => {
                            if !skipping && c == b'_' {
                                out.push('-');
                            }
                            i += 1;
                        }
                        b'*' => {
                            if let Some(top) = skip_stack.last_mut() {
                                *top = true;
                            }
                            i += 1;
                        }
                        b'\'' => {
                            i += 1;
                            if i + 2 <= s.len() {
                                let hi = hex_val(s[i]);
                                let lo = hex_val(s[i + 1]);
                                i += 2;
                                if !skipping {
                                    if let (Some(h), Some(l)) = (hi, lo) {
                                        out.push(cp1251_char(h * 16 + l));
                                    }
                                }
                            }
                        }
                        b'\n' | b'\r' => {
                            i += 1;
                        }
                        other => {
                            if !skipping {
                                out.push(other as char);
                            }
                            i += 1;
                        }
                    }
                }
            }
            b'\r' | b'\n' => {
                // Переводы строк в исходнике RTF не являются текстом.
                i += 1;
            }
            _ => {
                at_group_start = false;
                let ch = input[i..].chars().next().unwrap_or('?');
                if !skip_now(&skip_stack) {
                    out.push(ch);
                }
                i += ch.len_utf8();
            }
        }
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

// ─────────────────────────────── HTML ───────────────────────────────

fn extract_html(html: &str) -> String {
    let bytes = html.as_bytes();
    let mut out = String::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if html[i..].starts_with("<!--") {
            if let Some(p) = html[i + 4..].find("-->") {
                i = i + 4 + p + 3;
            } else {
                break;
            }
            continue;
        }
        if bytes[i] == b'<' {
            let Some(rel) = html[i..].find('>') else {
                break;
            };
            let tag = &html[i + 1..i + rel];
            let closing = tag.starts_with('/');
            let inner = tag.trim_start_matches('/').trim_start();
            let name = inner
                .split(|c: char| c.is_whitespace() || c == '/' || c == '>')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            let after = i + rel + 1;
            if tag.starts_with('!') || tag.starts_with('?') {
                i = after;
                continue;
            }
            if matches!(name.as_str(), "script" | "style" | "head" | "title" | "noscript") {
                if !closing {
                    let close = format!("</{name}");
                    if let Some(p) = find_ascii_ci(&html[after..], &close) {
                        let rest = &html[after + p..];
                        if let Some(gt) = rest.find('>') {
                            i = after + p + gt + 1;
                            continue;
                        }
                    }
                    break;
                }
                i = after;
                continue;
            }
            let need_newline = matches!(
                name.as_str(),
                "br" | "p"
                    | "div"
                    | "li"
                    | "tr"
                    | "h1"
                    | "h2"
                    | "h3"
                    | "h4"
                    | "h5"
                    | "h6"
                    | "hr"
                    | "blockquote"
                    | "pre"
                    | "table"
                    | "ul"
                    | "ol"
            );
            if need_newline {
                out.push('\n');
            } else if matches!(name.as_str(), "td" | "th") && closing {
                out.push('\t');
            }
            i = after;
            continue;
        }
        let next = html[i..].find('<').map(|p| i + p).unwrap_or(bytes.len());
        out.push_str(&decode_html_entities(&html[i..next]));
        i = next;
    }
    out
}

fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| {
        h[i..i + n.len()]
            .iter()
            .zip(n)
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
    })
}

fn decode_html_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        let Some(semi) = after.find(';').filter(|&p| p <= 12) else {
            out.push('&');
            rest = after;
            continue;
        };
        let entity = &after[..semi];
        let replacement: Option<String> = match entity {
            "amp" => Some("&".into()),
            "lt" => Some("<".into()),
            "gt" => Some(">".into()),
            "quot" => Some("\"".into()),
            "apos" => Some("'".into()),
            "nbsp" => Some(" ".into()),
            "laquo" => Some("«".into()),
            "raquo" => Some("»".into()),
            "mdash" => Some("—".into()),
            "ndash" => Some("–".into()),
            "hellip" => Some("…".into()),
            "lsquo" => Some("‘".into()),
            "rsquo" => Some("’".into()),
            "ldquo" => Some("“".into()),
            "rdquo" => Some("”".into()),
            _ if entity.starts_with('#') => {
                let num = if let Some(hex) = entity
                    .strip_prefix("#x")
                    .or_else(|| entity.strip_prefix("#X"))
                {
                    u32::from_str_radix(hex, 16).ok()
                } else {
                    entity[1..].parse::<u32>().ok()
                };
                num.and_then(char::from_u32).map(|c| c.to_string())
            }
            _ => None,
        };
        if let Some(rep) = replacement {
            out.push_str(&rep);
            rest = &after[semi + 1..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                if crc & 1 != 0 {
                    crc = (crc >> 1) ^ 0xEDB8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        !crc
    }

    /// Минимальный ZIP без сжатия — только для тестов.
    fn stored_zip(name: &str, data: &[u8]) -> Vec<u8> {
        let name_b = name.as_bytes();
        let crc = crc32(data);
        let size = data.len() as u32;
        let mut out = Vec::new();
        // Локальный заголовок.
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_b);
        out.extend_from_slice(data);
        let cd_off = out.len() as u32;
        // Центральный каталог.
        out.extend_from_slice(b"PK\x01\x02");
        out.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(name_b);
        let cd_size = out.len() as u32 - cd_off;
        // Конец центрального каталога.
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn plain_text_and_encodings() {
        let text = extract_text("пример.txt", "  Иванов Иван, 7А класс.\r\n\r\n\r\nТекст.  ".as_bytes()).unwrap();
        assert_eq!(text, "Иванов Иван, 7А класс.\n\nТекст.");

        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice("Пример с BOM".as_bytes());
        assert_eq!(extract_text("bom.txt", &bom).unwrap(), "Пример с BOM");

        // Windows-1251: «Пример».
        let cp = [0xCF, 0xF0, 0xE8, 0xEC, 0xE5, 0xF0];
        assert_eq!(extract_text("win.txt", &cp).unwrap(), "Пример");

        // UTF-16 LE с BOM.
        let mut u16le = vec![0xFF, 0xFE];
        for u in "Привет".encode_utf16() {
            u16le.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(extract_text("u16.txt", &u16le).unwrap(), "Привет");
    }

    #[test]
    fn html_strips_tags_and_decodes_entities() {
        let html = "<html><head><title>Служебное</title><style>p{color:red}</style></head>\
                    <body><p>Характеристика на <b>Иванова</b> И.&nbsp;И.</p>\
                    <p>Успеваемость &laquo;отличная&raquo; &amp; активная.</p>\
                    <script>alert(1)</script></body></html>";
        let got = extract_text("пример.html", html.as_bytes()).unwrap();
        assert_eq!(
            got,
            "Характеристика на Иванова И. И.\n\nУспеваемость «отличная» & активная."
        );
    }

    #[test]
    fn docx_zip_and_xml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:body>
<w:p><w:r><w:t>Характеристика на Иванова</w:t></w:r><w:r><w:t xml:space="preserve"> Ивана &amp; Петра</w:t></w:r></w:p>
<w:p><w:r><w:t>Класс 7А</w:t></w:r><w:r><w:tab/><w:t>отлично</w:t></w:r></w:p>
</w:body></w:document>"#;
        let zip = stored_zip("word/document.xml", xml.as_bytes());
        let got = extract_text("пример.docx", &zip).unwrap();
        assert_eq!(got, "Характеристика на Иванова Ивана & Петра\nКласс 7А\tотлично");

        assert!(extract_text("пример.doc", b"binary").unwrap_err().contains(".doc"));
        assert!(extract_text("пример.pdf", b"%PDF-1.7").unwrap_err().contains("PDF"));
    }

    #[test]
    fn odt_zip_and_xml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
 xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
<office:body><office:text>
<text:p>Иванова <text:span>Анна</text:span><text:s text:c="2"/>Петровна</text:p>
<text:p>Ученица 8Б<text:tab/>отличница</text:p>
<office:annotation><text:p>Скрытая заметка</text:p></office:annotation>
</office:text></office:body></office:document-content>"#;
        let zip = stored_zip("content.xml", xml.as_bytes());
        let got = extract_text("пример.odt", &zip).unwrap();
        assert_eq!(got, "Иванова Анна  Петровна\nУченица 8Б\tотличница");
    }

    #[test]
    fn rtf_cyrillic_and_unicode() {
        let rtf = r"{\rtf1\ansi\ansicpg1251 {\fonttbl{\f0 Times New Roman;}} {\*\generator Writer;} \pard \'c8\'e2\'e0\'ed\'ee\'e2 \'c8\'e2\'e0\'ed\par \u1055?етров, 7А\par}";
        let got = extract_text("пример.rtf", rtf.as_bytes()).unwrap();
        assert_eq!(got, "Иванов Иван\nПетров, 7А");
    }

    #[test]
    fn rejects_empty_binary_and_long() {
        assert!(extract_text("a.txt", b"").is_err());
        assert!(extract_text("a.bin", &[0u8, 1, 2, 3, 0, 255, 254]).is_err());
        let long = "а".repeat(MAX_DOCUMENT_CHARS + 1);
        assert!(extract_text("long.txt", long.as_bytes()).is_err());
        assert!(extract_text("noext.png", b"\x89PNG\r\n\x1a\n\0\0").is_err());
    }
}
