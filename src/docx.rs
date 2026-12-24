//! Сборка минимального DOCX из готового текста характеристики.
//!
//! Без внешних зависимостей: пакет OOXML собирается через уже имеющийся
//! ZIP-писатель (`admin_api::build_zip_store`), а `word/document.xml`
//! формируется вручную с оформлением официального документа.

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c == '\t' => out.push(' '),
            c if c.is_control() && c != '\n' && c != '\r' => {}
            c => out.push(c),
        }
    }
    out
}

struct Style {
    align: &'static str,
    bold: bool,
    size: u16,
    indent_first: bool,
    space_after: u16,
    line_spacing: u16,
}

fn paragraph(text: &str, st: &Style) -> String {
    let mut ppr = String::from("<w:pPr>");
    if st.align == "both" {
        ppr.push_str("<w:jc w:val=\"both\"/>");
    } else if st.align == "center" {
        ppr.push_str("<w:jc w:val=\"center\"/>");
    }
    if st.indent_first {
        ppr.push_str("<w:ind w:firstLine=\"709\"/>");
    }
    if st.line_spacing > 0 {
        ppr.push_str(&format!(
            "<w:spacing w:after=\"{}\" w:line=\"{}\" w:lineRule=\"auto\"/>",
            st.space_after, st.line_spacing
        ));
    } else if st.space_after > 0 {
        ppr.push_str(&format!("<w:spacing w:after=\"{}\"/>", st.space_after));
    }
    ppr.push_str("</w:pPr>");

    let bold = if st.bold { "<w:b/>" } else { "" };
    let rpr = format!(
        "<w:rPr><w:rFonts w:ascii=\"Times New Roman\" w:hAnsi=\"Times New Roman\" w:cs=\"Times New Roman\"/>{bold}<w:sz w:val=\"{}\"/><w:szCs w:val=\"{}\"/></w:rPr>",
        st.size, st.size
    );
    format!(
        "<w:p>{ppr}<w:r>{rpr}<w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
        xml_escape(text)
    )
}

/// Построить DOCX с официальным оформлением: шапка и заголовок по центру,
/// основной текст с красной строкой и выравниванием по ширине, подписи слева.
pub fn build_docx(text: &str) -> Vec<u8> {
    let owned: Vec<String> = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .lines()
        .map(|s| s.to_string())
        .collect();
    let lines: Vec<&str> = owned.iter().map(String::as_str).collect();
    let title_idx = lines
        .iter()
        .position(|l| l.trim().to_lowercase().starts_with("характеристика"));

    let header_style = Style {
        align: "center",
        bold: false,
        size: 22,
        indent_first: false,
        space_after: 0,
        line_spacing: 0,
    };
    let title_style = Style {
        align: "center",
        bold: true,
        size: 28,
        indent_first: false,
        space_after: 120,
        line_spacing: 0,
    };
    let subtitle_style = Style {
        align: "center",
        bold: false,
        size: 24,
        indent_first: false,
        space_after: 0,
        line_spacing: 0,
    };
    let body_style = Style {
        align: "both",
        bold: false,
        size: 24,
        indent_first: true,
        space_after: 120,
        line_spacing: 360,
    };
    let sign_style = Style {
        align: "left",
        bold: false,
        size: 24,
        indent_first: false,
        space_after: 0,
        line_spacing: 0,
    };

    let mut body = String::new();

    if let Some(idx) = title_idx {
        for line in &lines[..idx] {
            let t = line.trim();
            if !t.is_empty() {
                body.push_str(&paragraph(t, &header_style));
            }
        }
        body.push_str(&paragraph(lines[idx].trim(), &title_style));
        let mut i = idx + 1;
        while i < lines.len() && !lines[i].trim().is_empty() {
            let t = lines[i].trim();
            if t.starts_with("Директор") || t.starts_with("Классный руководитель") {
                break;
            }
            body.push_str(&paragraph(t, &subtitle_style));
            i += 1;
        }
        append_rest(&mut body, &lines[i..], &body_style, &sign_style);
    } else {
        append_rest(&mut body, &lines, &body_style, &sign_style);
    }

    if body.is_empty() {
        body.push_str(&paragraph("", &body_style));
    }

    let document_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>{body}\
<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/>\
<w:pgMar w:top=\"1134\" w:right=\"850\" w:bottom=\"1134\" w:left=\"1701\" w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/>\
</w:sectPr></w:body></w:document>"
    );

    let content_types = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
<Default Extension=\"xml\" ContentType=\"application/xml\"/>\
<Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/>\
</Types>";
    let rels = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/>\
</Relationships>";

    crate::admin_api::build_zip_store(&[
        ("[Content_Types].xml".to_string(), content_types.as_bytes().to_vec()),
        ("_rels/.rels".to_string(), rels.as_bytes().to_vec()),
        ("word/document.xml".to_string(), document_xml.into_bytes()),
    ])
}

fn append_rest(body: &mut String, lines: &[&str], body_style: &Style, sign_style: &Style) {
    let mut i = 0usize;
    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        // Собираем абзац до пустой строки.
        let mut block: Vec<&str> = Vec::new();
        while i < lines.len() && !lines[i].trim().is_empty() {
            block.push(lines[i].trim());
            i += 1;
        }
        if block.is_empty() {
            continue;
        }
        let first = block[0];
        let is_signature = first.starts_with("Директор")
            || first.starts_with("Классный руководитель")
            || first.starts_with("Подпись")
            || first.starts_with('«')
            || first.starts_with("Дата");
        if is_signature {
            for line in block {
                if line.starts_with("«") || line.starts_with("Дата") {
                    // Дату размещаем отдельным абзацем с отступом сверху.
                    body.push_str(&paragraph("", &Style {
                        align: "left",
                        bold: false,
                        size: 24,
                        indent_first: false,
                        space_after: 0,
                        line_spacing: 0,
                    }));
                }
                body.push_str(&paragraph(line, sign_style));
            }
        } else {
            let joined = block.join(" ");
            body.push_str(&paragraph(&joined, body_style));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_docx_with_title_and_body() {
        let text = "МБОУ «Школа № 12 г. Примерска»\nул. Школьная, д. 1\n\nХарактеристика\nученика 7А класса\nМБОУ «Школа № 12 г. Примерска»\nИванов Иван Иванович, 12.05.2012 г. р.\n\nИванов Иван учится хорошо & занимается спортом <робототехника>.\n\nДиректор МБОУ «Школа № 12 г. Примерска» ________ / ________ /\nКлассный руководитель ________ / Петрова М. С. /\n«24» декабря 2026 г.";
        let bytes = build_docx(text);
        assert!(bytes.starts_with(b"PK\x03\x04"));
        let extracted = crate::doc_text::extract_text("characteristic.docx", &bytes).expect("docx читается");
        assert!(extracted.contains("Характеристика"));
        assert!(extracted.contains("Иванов Иван учится хорошо & занимается спортом <робототехника>."));
        assert!(extracted.contains("Классный руководитель"));
        let xml = String::from_utf8_lossy(&bytes);
        assert!(xml.contains("&amp;"));
        assert!(xml.contains("&lt;робототехника&gt;"));
    }
}
