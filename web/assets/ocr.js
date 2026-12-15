/* Электронный Завуч (eduquery) — сканирование документов: OCR, vision-модели, портфолио. */
'use strict';

const ocr = {
  scanId: null,
  parserFields: null,
  match: null,
  pendingStudentId: null,
  models: [],
  results: [],
  currentScan: null,
  selectedResultId: null,
  analyzing: false,
  applying: false,
  previewUrl: null,
  lastAnalyze: null,
};

const OCR_FIELD_ORDER = [
  'doc_type', 'category', 'title', 'student_name', 'school', 'group_name',
  'level', 'result', 'subject', 'date', 'comment',
];
const OCR_FIELD_LABELS = {
  doc_type: 'Тип документа',
  category: 'Категория',
  title: 'Название / событие',
  student_name: 'Ученик',
  school: 'Школа',
  group_name: 'Класс / группа',
  level: 'Уровень',
  result: 'Результат',
  subject: 'Предмет',
  date: 'Дата',
  comment: 'Комментарий',
};

function ocrEl(id) { return $(id); }
function ocrVal(id) { const el = ocrEl(id); return el ? String(el.value || '').trim() : ''; }
function ocrSetVal(id, v) { const el = ocrEl(id); if (el) el.value = v == null ? '' : String(v); }
function ocrNum(v, digits = 1) {
  if (v == null || Number.isNaN(+v)) return '—';
  const p = 10 ** digits;
  return (Math.round(+v * p) / p).toString().replace('.', ',');
}
function ocrPct(v) {
  if (v == null || Number.isNaN(+v)) return '—';
  return Math.round(+v * 100) + '%';
}
function ocrDuration(ms) {
  if (!ms) return '—';
  return ocrNum(ms / 1000) + ' с';
}

function syncOcrColumns() {
  const sel = ocrEl('ocrCustomCol');
  if (!sel) return;
  const cur = sel.value;
  const cols = (typeof state !== 'undefined' && state.columns) || [];
  sel.innerHTML = '<option value="">— не заполнять —</option>' +
    cols.map((c) => `<option value="${esc(c.key)}">${esc(c.title)}</option>`).join('');
  if (cur && cols.some((c) => c.key === cur)) sel.value = cur;
}

function onStudentSelectsSynced() {
  if (ocr.pendingStudentId != null) {
    const sel = ocrEl('ocrStudent');
    const val = String(ocr.pendingStudentId);
    if (sel && Array.from(sel.options).some((o) => o.value === val)) {
      sel.value = val;
      ocr.pendingStudentId = null;
    }
  }
  syncOcrColumns();
}

function fillOcrForm(f) {
  f = f || {};
  ocrSetVal('ocrDocType', f.doc_type);
  ocrSetVal('ocrCategory', f.category);
  ocrSetVal('ocrTitle', f.title);
  ocrSetVal('ocrStudentName', f.student_name);
  ocrSetVal('ocrSchool', f.school);
  ocrSetVal('ocrGroup', f.group_name);
  ocrSetVal('ocrResult', f.result);
  ocrSetVal('ocrSubject', f.subject);
  ocrSetVal('ocrComment', f.comment);
  const rawDate = String(f.date || '').trim();
  ocrSetVal('ocrDate', /^\d{4}-\d{2}-\d{2}/.test(rawDate) ? rawDate.slice(0, 10) : '');
  const lvl = ocrEl('ocrLevel');
  if (lvl) {
    const target = String(f.level || '').trim().toLowerCase();
    const opt = Array.from(lvl.options).find((o) => o.value.toLowerCase() === target);
    lvl.value = opt ? opt.value : '';
  }
}

function collectOcrFields() {
  const aiText = ocrVal('ocrAiText');
  return {
    doc_type: ocrVal('ocrDocType'),
    category: ocrVal('ocrCategory'),
    title: ocrVal('ocrTitle'),
    student_name: ocrVal('ocrStudentName'),
    school: ocrVal('ocrSchool'),
    group_name: ocrVal('ocrGroup'),
    level: ocrVal('ocrLevel'),
    result: ocrVal('ocrResult'),
    subject: ocrVal('ocrSubject'),
    date: ocrVal('ocrDate'),
    comment: ocrVal('ocrComment'),
    recognized_text: aiText || ocrVal('ocrText'),
  };
}

function applyOcrMatch(match) {
  const hint = ocrEl('ocrMatchHint');
  const sel = ocrEl('ocrStudent');
  if (match) {
    if (!ocrVal('ocrSchool') && match.school) ocrSetVal('ocrSchool', match.school);
    if (hint) {
      hint.style.color = '';
      const conf = Math.round((+match.confidence || 0) * 100);
      hint.textContent = `Похоже на: ${match.full_name}${match.group_name ? ' (' + match.group_name + ')' : ''} — совпадение ${conf}%.`;
    }
    if (sel && Array.from(sel.options).some((o) => o.value === String(match.student_id))) {
      sel.value = String(match.student_id);
      ocr.pendingStudentId = null;
    } else {
      ocr.pendingStudentId = match.student_id;
    }
  } else {
    if (hint) {
      hint.style.color = 'var(--warn)';
      hint.textContent = 'Совпадение с учеником не найдено — выберите ученика в списке.';
    }
  }
}

function ocrSetStudentSelect(studentId) {
  const sel = ocrEl('ocrStudent');
  if (!sel || studentId == null) return;
  if (Array.from(sel.options).some((o) => o.value === String(studentId))) {
    sel.value = String(studentId);
    ocr.pendingStudentId = null;
  } else {
    ocr.pendingStudentId = studentId;
  }
}

function ocrShowSummary(html, kind = 'notice') {
  const box = ocrEl('ocrAiSummary');
  if (!box) return;
  if (!html) { box.style.display = 'none'; box.innerHTML = ''; return; }
  box.style.display = '';
  box.className = kind;
  box.innerHTML = html;
}

function ocrResetAi() {
  ocrSetVal('ocrAiText', '');
  ocrShowSummary('');
  ocr.lastAnalyze = null;
  const panel = ocrEl('ocrResultPanel');
  if (panel) panel.style.display = 'none';
  const tag = ocrEl('ocrResultTag');
  if (tag) tag.textContent = '';
}

async function loadOcrStatus() {
  const box = ocrEl('ocrStatus');
  if (!box) return;
  try {
    const st = await api('/api/v1/ocr/status');
    const vision = !!st.vision_available;
    if (st.available && !vision) {
      box.style.display = '';
      box.className = 'notice';
      box.textContent = 'Vision-модель не установлена: документ распознаётся только по частичному тексту OCR. ' +
        'Скачайте vision-модель (например, Qwen2.5-VL 3B) в разделе «Модели», чтобы ИИ сам читал фотографию, ' +
        'расположение блоков, логотипы и печати.';
      return;
    }
    box.style.display = '';
    box.className = 'notice';
    if (!st.available && vision) {
      box.textContent = 'OCR tesseract недоступен (' + (st.message || 'не установлен') +
        '), но установлена vision-модель' + (st.vision_model ? ' «' + modelName(st.vision_model) + '»' : '') +
        ': фотография будет распознана нейросетью.';
    } else if (st.available && vision) {
      box.textContent = 'Доступна vision-модель' + (st.vision_model ? ' «' + modelName(st.vision_model) + '»' : '') +
        ': нейросеть сама читает фотографию, расположение блоков, логотипы и печати; OCR используется лишь как частичная подсказка.';
    } else {
      box.textContent = 'Распознавание фотографий недоступно: ' + (st.message || 'tesseract не установлен') +
        '. Можно вставить текст документа вручную в поле ниже и нажать «Разобрать текст».';
    }
  } catch (e) {
    box.style.display = '';
    box.className = 'notice';
    box.textContent = 'Не удалось проверить OCR: ' + e.message;
  }
}

function loadOcr() {
  syncOcrColumns();
  loadOcrStatus();
  loadOcrModels();
  loadOcrHistory();
}

async function loadOcrModels() {
  const sel = ocrEl('ocrModel');
  if (!sel) return;
  try {
    const r = await api('/api/v1/models');
    const files = (r.files || []).map(pairOf);
    const mmproj = new Set(r.mmproj || []);
    ocr.models = files.map(({ id, size }) => ({ id, size, vision: mmproj.has(id) }));
    const cur = sel.value;
    const opts = ['<option value="">Авто: vision-модель (читает фото)</option>'];
    const sorted = ocr.models.slice().sort((a, b) => Number(b.vision) - Number(a.vision));
    sorted.forEach(({ id, size, vision }) => {
      opts.push(`<option value="${esc(id)}">${esc(modelName(id))}${vision ? ' · vision (читает фото)' : ' · только текст OCR'} · ${esc(id)} · ${fmtBytes(size)}</option>`);
    });
    sel.innerHTML = opts.join('');
    if (cur && ocr.models.some((m) => m.id === cur)) sel.value = cur;
  } catch (e) {
    sel.innerHTML = '<option value="">Не удалось загрузить модели: ' + esc(e.message) + '</option>';
  }
}

function handleOcrFile(input) {
  const file = input && input.files && input.files[0];
  if (!file) return;
  input.value = '';
  if (ocr.previewUrl) URL.revokeObjectURL(ocr.previewUrl);
  ocr.previewUrl = URL.createObjectURL(file);
  const img = ocrEl('ocrPreview');
  const wrap = ocrEl('ocrPreviewWrap');
  if (img) img.src = ocr.previewUrl;
  if (wrap) wrap.style.display = '';
  ocrResetAi();
  const hint = ocrEl('ocrMatchHint');
  if (hint) { hint.style.color = ''; hint.textContent = 'Распознаю документ…'; }
  ocrRecognizeFile(file);
}

function ocrParseJsonResponse(r, raw) {
  let data = null;
  try { data = raw ? JSON.parse(raw) : null; } catch { data = { error: raw || ('HTTP ' + r.status) }; }
  if (!r.ok) throw new Error((data && data.error) || ('HTTP ' + r.status));
  if (data && data.error && Object.keys(data).length === 1) throw new Error(data.error);
  return data || {};
}

async function ocrRecognizeFile(file) {
  const hint = ocrEl('ocrMatchHint');
  const fd = new FormData();
  fd.append('file', file, file.name || 'photo.jpg');
  try {
    const r = await fetch('/api/v1/ocr/recognize', { method: 'POST', body: fd });
    if (r.status === 401) { showLogin(); throw new Error('сессия истекла'); }
    const data = ocrParseJsonResponse(r, await r.text());

    ocr.scanId = data.scan_id || null;
    ocr.parserFields = data.parser_fields || data.fields || null;
    ocr.match = data.match || null;
    ocr.results = [];
    ocr.currentScan = null;
    ocr.selectedResultId = null;
    ocrResetAi();
    ocrSetVal('ocrText', data.text || '');
    fillOcrForm(data.fields || {});
    renderOcrResults([], null);
    const msg = ocrEl('ocrApplyMsg');
    if (msg) { msg.textContent = ''; msg.className = 'output'; }
    applyOcrMatch(data.match);
    if (data.ocr_error) {
      ocrShowSummary('OCR tesseract не сработал: ' + esc(data.ocr_error) +
        '. Фотография будет распознана vision-моделью.', 'notice');
    }
    if (hint) {
      const prefix = data.ocr_error
        ? 'OCR недоступен. '
        : (data.text ? 'OCR распознал текст частично. ' : 'Текст OCR не распознан. ');
      hint.textContent = prefix + (hint.textContent || '');
    }
    loadOcrHistory();

    if (!can('analyze')) {
      if (hint) hint.textContent += ' Распознавание ИИ недоступно — нет права «Запросы к ИИ».';
      return;
    }
    if (!ocr.models.length) {
      ocrShowSummary('Установленных моделей нет — скачайте модель во вкладке «Модели», чтобы распознавать документ нейросетью.', 'notice');
      if (hint) hint.textContent += ' Установите модель для распознавания ИИ.';
      return;
    }
    await analyzeOcr({ auto: true });
  } catch (e) {
    if (hint) {
      hint.style.color = 'var(--bad)';
      hint.textContent = 'Не удалось распознать: ' + e.message + ' — можно вставить текст вручную.';
    }
    toast('OCR: ' + e.message, 'err');
  }
}

async function parseOcrText() {
  const text = ocrVal('ocrText');
  if (!text) { toast('Вставьте или распознайте текст документа', 'err'); return; }
  const hint = ocrEl('ocrMatchHint');
  if (hint) { hint.style.color = ''; hint.textContent = 'Разбираю текст…'; }
  try {
    const body = { text };
    if (ocr.scanId) body.scan_id = ocr.scanId;
    const r = await api('/api/v1/ocr/parse', { method: 'POST', body });
    ocr.parserFields = r.parser_fields || r.fields || null;
    ocr.match = r.match || null;
    if (r.scan_id) ocr.scanId = r.scan_id;
    fillOcrForm(r.fields || {});
    ocr.selectedResultId = null;
    renderOcrResults(ocr.results, ocr.currentScan);
    applyOcrMatch(r.match);
    if (hint) hint.textContent = 'Текст разобран. ' + hint.textContent;
    loadOcrHistory();
  } catch (e) {
    if (hint) { hint.style.color = 'var(--bad)'; hint.textContent = 'Ошибка разбора: ' + e.message; }
    toast('Ошибка разбора: ' + e.message, 'err');
  }
}

async function analyzeOcr(opts = {}) {
  if (ocr.analyzing) return;
  const auto = !!opts.auto;
  const text = ocrVal('ocrText');
  if (!ocr.scanId && !text) {
    toast('Сфотографируйте документ, вставьте текст или откройте скан', 'err');
    return;
  }
  if (!ocr.scanId && !text) return;
  if (state.engine && !state.engine.installed) {
    toast('Сначала установите движок llama.cpp', 'err');
    if (can('models')) openSetup();
    return;
  }
  ocr.analyzing = true;
  const btn = document.querySelector('#p-ocr button[onclick="analyzeOcr()"]');
  if (btn) btn.disabled = true;
  const hint = ocrEl('ocrMatchHint');
  if (hint) { hint.style.color = ''; hint.textContent = 'Модель распознаёт документ…'; }
  ocrShowSummary('<div class="busy"><div class="spin"></div>Модель читает документ и определяет тип…</div>', 'notice');
  const panel = ocrEl('ocrResultPanel');
  if (panel) panel.style.display = '';
  const tag = ocrEl('ocrResultTag');
  if (tag) tag.innerHTML = '<span class="tag tag-w">выполняется…</span>';

  try {
    const body = {
      model_id: ocrVal('ocrModel') || undefined,
      auto_apply: !!(ocrEl('ocrAutoApply') && ocrEl('ocrAutoApply').checked),
      update_school: !!(ocrEl('ocrUpdateSchool') && ocrEl('ocrUpdateSchool').checked),
    };
    if (ocr.scanId) body.scan_id = ocr.scanId;
    if (text) body.text = text;

    const r = await api('/api/v1/ocr/analyze', { method: 'POST', body });
    ocr.lastAnalyze = r;
    if (r.scan_id) ocr.scanId = r.scan_id;
    ocr.parserFields = r.parser_fields || null;
    ocr.match = r.match || null;
    fillOcrForm(r.fields || {});
    if (r.text != null) ocrSetVal('ocrText', r.text);
    ocrSetVal('ocrAiText', r.recognized_text || r.text || '');

    const how = r.used_vision ? 'по фотографии (расположение, логотипы, печати)' : 'по частичному тексту OCR';
    const f = r.fields || {};
    const type = f.doc_type ? ' · ' + esc(f.doc_type) : '';
    let summary = `<b>${esc(r.model_name || r.model_id || 'Модель')}</b> распознала документ ${how}${type}.`;
    if (r.auto_applied && r.student_name) {
      summary += `<br><span style="color:var(--ok)">Добавлено в портфолио: ${esc(r.student_name)}` +
        (r.applied_activity_id ? ` (запись #${r.applied_activity_id})` : '') + '.</span>';
    } else if (r.applied && r.student_name) {
      summary += `<br><span style="color:var(--ok)">Запись в портфолио уже есть: ${esc(r.student_name)}` +
        (r.applied_activity_id ? ` (#${r.applied_activity_id})` : '') + '.</span>';
    } else if (r.apply_error) {
      summary += `<br><span style="color:var(--bad)">Не удалось добавить автоматически: ${esc(r.apply_error)}. Проверьте данные и ученика.</span>`;
    } else if (r.student_name) {
      summary += `<br>Ученик: <b>${esc(r.student_name)}</b>. Проверьте поля и нажмите «Добавить в портфолио».`;
    } else {
      summary += '<br>Ученик не определён автоматически — выберите его в списке и проверьте поля.';
    }
    ocrShowSummary(summary, r.auto_applied ? 'notice notice-ok' : 'notice');

    applyOcrMatch(r.match);
    if (r.student_id != null) ocrSetStudentSelect(r.student_id);
    if (hint) {
      hint.style.color = '';
      hint.textContent = r.used_vision
        ? 'Документ распознан по фотографии.'
        : 'Документ распознан по частичному тексту OCR.';
    }

    if (r.scan_id) {
      try {
        const d = await api('/api/v1/ocr/scans/' + r.scan_id);
        const scan = d.scan || d;
        ocr.currentScan = scan;
        ocr.results = d.results || [];
        if (scan.fields) fillOcrForm(scan.fields);
        if (scan.ocr_text) ocrSetVal('ocrText', scan.ocr_text);
        const aiText = (scan.fields && scan.fields.recognized_text) || r.recognized_text || r.text || '';
        if (aiText) ocrSetVal('ocrAiText', aiText);
        ocrSetStudentSelect(scan.student_id != null ? scan.student_id : r.student_id);
      } catch { /* панель результата останется с текущими данными */ }
    }
    if (tag) {
      tag.innerHTML = `<span class="tag ${r.used_vision ? 'tag-a' : ''}">${esc(r.model_name || r.model_id || '')} · ${r.used_vision ? 'vision' : 'текст OCR'}</span>`;
    }
    renderOcrResults(ocr.results, ocr.currentScan);

    toast(r.auto_applied ? 'Документ добавлен в портфолио' : 'Документ распознан', 'ok');
    await loadOcrHistory();
    if (r.auto_applied || r.applied) loadStudents();
  } catch (e) {
    if (hint) { hint.style.color = 'var(--bad)'; hint.textContent = 'Ошибка распознавания ИИ: ' + e.message; }
    ocrShowSummary('<span style="color:var(--bad)">Не удалось распознать документ моделью: ' + esc(e.message) + '</span>', 'notice');
    if (tag) tag.innerHTML = '<span class="tag tag-r">ошибка</span>';
    if (!auto) toast('Ошибка ИИ: ' + e.message, 'err');
    else toast('ИИ: ' + e.message, 'err');
  } finally {
    ocr.analyzing = false;
    if (btn) btn.disabled = false;
  }
}

async function applyOcr() {
  if (ocr.applying) return;
  const sid = ocrVal('ocrStudent');
  if (!sid) { toast('Выберите ученика в базе', 'err'); const sel = ocrEl('ocrStudent'); if (sel) sel.focus(); return; }
  const fields = collectOcrFields();
  if (!fields.title && !fields.doc_type) { toast('Укажите хотя бы тип или название документа', 'err'); return; }
  const body = {
    student_id: +sid,
    fields,
    update_school: !!(ocrEl('ocrUpdateSchool') && ocrEl('ocrUpdateSchool').checked),
  };
  if (ocr.scanId) body.scan_id = ocr.scanId;
  const col = ocrVal('ocrCustomCol');
  const val = ocrVal('ocrCustomVal');
  if (col && val) body.custom = { [col]: val };
  if (ocr.selectedResultId) body.used_result_id = ocr.selectedResultId;

  ocr.applying = true;
  const btn = document.querySelector('#p-ocr button[onclick="applyOcr()"]');
  if (btn) btn.disabled = true;
  const msg = ocrEl('ocrApplyMsg');
  if (msg) { msg.className = 'output'; msg.innerHTML = '<div class="busy"><div class="spin"></div>Сохраняю…</div>'; }
  try {
    const r = await api('/api/v1/ocr/apply', { method: 'POST', body });
    if (msg) msg.innerHTML = `<span style="color:var(--ok)">Добавлено в портфолио: ${esc(r.student_name)} (запись #${r.activity_id}).</span>`;
    toast('Запись добавлена в портфолио', 'ok');
    if (ocr.selectedResultId) {
      const used = (ocr.results || []).find((x) => x.id === ocr.selectedResultId);
      if (used) used.used = true;
      ocr.selectedResultId = null;
      renderOcrResults(ocr.results, ocr.currentScan);
    }
    await Promise.all([loadOcrHistory(), loadStudents()]);
    if (ocr.scanId) {
      try {
        const d = await api('/api/v1/ocr/scans/' + ocr.scanId);
        ocr.currentScan = d.scan || ocr.currentScan;
        ocr.results = d.results || ocr.results;
        renderOcrResults(ocr.results, ocr.currentScan);
      } catch { /* игнорируем */ }
    }
  } catch (e) {
    if (msg) { msg.className = 'output'; msg.innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>'; }
    toast('Ошибка: ' + e.message, 'err');
  } finally {
    ocr.applying = false;
    if (btn) btn.disabled = false;
  }
}

function resultStatusTag(status) {
  if (status === 'ok') return '<span class="tag tag-ok">готово</span>';
  if (status === 'error') return '<span class="tag tag-r">ошибка</span>';
  if (status === 'running') return '<span class="tag tag-w">выполняется</span>';
  return '<span class="tag">в очереди</span>';
}

function renderOcrResults(results, scan) {
  const box = ocrEl('ocrResults');
  if (!box) return;
  const panel = ocrEl('ocrResultPanel');
  results = results || [];
  if (!results.length) {
    box.innerHTML = '';
    if (panel && !ocr.analyzing) panel.style.display = 'none';
    return;
  }
  if (panel) panel.style.display = '';
  const canRate = typeof can === 'function' && can('import');
  box.innerHTML = results.map((r) => {
    const fields = r.fields || {};
    const selected = ocr.selectedResultId === r.id;
    const rows = OCR_FIELD_ORDER
      .filter((k) => fields[k] != null && String(fields[k]).trim())
      .map((k) => `<dt>${esc(OCR_FIELD_LABELS[k] || k)}</dt><dd>${esc(fields[k])}</dd>`).join('');
    const stars = canRate
      ? [1, 2, 3, 4, 5].map((n) =>
        `<button class="star ${n <= (r.rating || 0) ? 'on' : ''}" title="${n} из 5" onclick="rateOcrResult(${r.id}, ${n})">★</button>`).join('') +
        (r.rating ? `<button class="b b-sm" style="margin-left:6px" onclick="rateOcrResult(${r.id}, 0)">Сбросить</button>` : '')
      : `<span class="bm-static-stars">${'★'.repeat(r.rating || 0)}${'☆'.repeat(5 - (r.rating || 0))}</span>`;
    const recognized = fields.recognized_text && String(fields.recognized_text).trim()
      ? `<div class="ocr-recognized"><div class="muted" style="margin-bottom:4px">Распознанный текст</div><div class="ocr-recognized-text">${esc(fields.recognized_text)}</div></div>`
      : '';
    const body = r.status === 'ok'
      ? (recognized + (rows
          ? `<dl class="kv ocr-fields">${rows}</dl>`
          : (recognized ? '' : '<div class="muted">Модель не заполнила ни одного поля.</div>')))
      : r.status === 'error'
        ? `<div class="bm-error">${esc(r.error || 'ошибка генерации')}</div>`
        : `<div class="muted" style="padding:8px 0">${r.status === 'running' ? 'Модель обрабатывает документ…' : 'Ожидает очереди.'}</div>`;
    return `<div class="ocr-result ${selected ? 'selected' : ''}">
      <div class="ocr-result-h">
        <div><b>${esc(r.model_name)}</b><div class="muted mono">${esc(r.model_id)}</div></div>
        <div class="ocr-tags">
          ${resultStatusTag(r.status)}
          ${r.used_vision ? '<span class="tag tag-a">vision по фото</span>' : '<span class="tag">по тексту OCR</span>'}
          ${r.parse_ok ? '<span class="tag tag-ok">JSON ок</span>' : (r.status === 'ok' ? '<span class="tag tag-w">JSON не разобран</span>' : '')}
          ${r.loop_detected ? '<span class="tag tag-w">зацикливание</span>' : ''}
          ${r.used ? '<span class="tag tag-a">использовано</span>' : ''}
        </div>
      </div>
      <div class="bm-metrics">
        <span title="Скорость генерации">${r.tokens_per_sec ? ocrNum(r.tokens_per_sec) + ' ток/с' : '—'}</span>
        <span title="Токены запроса / ответа">${r.prompt_tokens} / ${r.completion_tokens} ток.</span>
        <span title="Время генерации">${ocrDuration(r.duration_ms)}</span>
        <span title="Согласие с эвристическим разбором">Согласие: ${ocrPct(r.agreement)}</span>
      </div>
      ${body}
      ${r.status === 'ok' ? `<div class="ocr-result-actions">
        <button class="b b-sm b-p" onclick="applyOcrResult(${r.id})">Применить поля в форме</button>
        <span class="ocr-rating"><span class="muted">Оценка:</span> ${stars}</span>
      </div>` : ''}
      ${r.raw_answer ? `<details class="bm-prompt" style="margin-top:8px"><summary>Ответ модели целиком</summary><pre class="code">${esc(r.raw_answer)}</pre></details>` : ''}
    </div>`;
  }).join('');
}

function applyOcrResult(id) {
  const r = (ocr.results || []).find((x) => x.id === id);
  if (!r) return;
  fillOcrForm(r.fields || {});
  if (r.fields && r.fields.recognized_text) ocrSetVal('ocrAiText', r.fields.recognized_text);
  ocr.selectedResultId = id;
  renderOcrResults(ocr.results, ocr.currentScan);
  const hint = ocrEl('ocrMatchHint');
  if (hint) {
    hint.style.color = '';
    hint.textContent = `Поля взяты из ответа модели «${r.model_name}». Проверьте данные и ученика перед сохранением.`;
  }
  const msg = ocrEl('ocrApplyMsg');
  if (msg) { msg.textContent = ''; msg.className = 'output'; }
  const pane = document.querySelector('#p-ocr .grid2');
  if (pane && pane.scrollIntoView) pane.scrollIntoView({ behavior: 'smooth', block: 'start' });
  toast('Поля модели подставлены в форму', 'ok');
}

async function rateOcrResult(id, rating) {
  try {
    await api(`/api/v1/ocr/results/${id}/rating`, { method: 'POST', body: { rating } });
    const r = (ocr.results || []).find((x) => x.id === id);
    if (r) r.rating = rating;
    renderOcrResults(ocr.results, ocr.currentScan);
    loadOcrStats();
  } catch (e) {
    toast('Ошибка оценки: ' + e.message, 'err');
  }
}

async function loadOcrHistory() {
  const box = ocrEl('ocrHistory');
  if (!box) return;
  try {
    const r = await api('/api/v1/ocr/history');
    const scans = r.scans || [];
    if (!scans.length) {
      box.innerHTML = '<div class="empty">Сканов пока нет. Сфотографируйте грамоту или документ.</div>';
      return;
    }
    const canDelete = typeof can === 'function' && can('import');
    box.innerHTML = `<div class="table-wrap"><table>
      <thead><tr>
        <th>Дата</th><th>Документ</th><th>Ученик</th><th>Модель</th><th>Статус</th><th></th>
      </tr></thead><tbody>` + scans.map((s) => {
        const f = s.fields || {};
        const doc = [f.doc_type, f.title].filter((x) => x && String(x).trim()).join(' · ') || s.original_filename || 'Без названия';
        const student = s.student_name || f.student_name || '—';
        const status = s.applied
          ? `<span class="tag tag-ok">в портфолио</span>${s.auto_applied ? ' <span class="tag tag-a">авто</span>' : ''}`
          : `<span class="tag">${esc(s.status === 'recognized' ? 'распознан' : s.status)}</span>`;
        const model = s.last_model_id ? esc(modelName(s.last_model_id)) : '—';
        return `<tr>
          <td class="muted" style="white-space:nowrap">${esc(fmtDate(s.created_at))}</td>
          <td><b>${esc(doc)}</b>${s.original_filename ? `<div class="muted">${esc(s.original_filename)}</div>` : ''}</td>
          <td>${esc(student)}</td>
          <td class="muted">${model}</td>
          <td>${status}</td>
          <td style="text-align:right;white-space:nowrap">
            <button class="b b-sm" onclick="openOcrScan(${s.id})">Открыть</button>
            ${canDelete ? `<button class="b b-sm b-r" onclick="deleteOcrScan(${s.id})">Удалить</button>` : ''}
          </td>
        </tr>`;
      }).join('') + '</tbody></table></div>';
  } catch (e) {
    box.innerHTML = '<div class="empty">Не удалось загрузить историю: ' + esc(e.message) + '</div>';
  }
}

async function openOcrScan(id) {
  try {
    const d = await api('/api/v1/ocr/scans/' + id);
    const scan = d.scan || d;
    const results = d.results || [];
    ocr.scanId = scan.id;
    ocr.currentScan = scan;
    ocr.results = results;
    ocr.parserFields = scan.parser_fields || null;
    ocr.match = null;
    ocrSetVal('ocrText', scan.ocr_text || '');
    const aiText = (scan.fields && scan.fields.recognized_text) || scan.ocr_text || '';
    ocrSetVal('ocrAiText', aiText);
    fillOcrForm(scan.fields || {});
    ocrShowSummary('');

    const img = ocrEl('ocrPreview');
    const wrap = ocrEl('ocrPreviewWrap');
    if (scan.image_url) {
      if (ocr.previewUrl) { URL.revokeObjectURL(ocr.previewUrl); ocr.previewUrl = null; }
      if (img) img.src = scan.image_url + '?t=' + Date.now();
      if (wrap) wrap.style.display = '';
    } else {
      if (wrap) wrap.style.display = 'none';
      if (img) img.removeAttribute('src');
    }

    ocrSetStudentSelect(scan.student_id);
    const used = results.find((x) => x.used);
    ocr.selectedResultId = used ? used.id : null;
    const hint = ocrEl('ocrMatchHint');
    if (hint) {
      hint.style.color = '';
      hint.textContent = scan.applied
        ? 'Скан уже добавлен в портфолио. Можно открыть историю или добавить ещё раз после правки.'
        : 'Скан открыт из истории. Проверьте поля и ученика.';
    }
    const msg = ocrEl('ocrApplyMsg');
    if (msg) { msg.textContent = ''; msg.className = 'output'; }
    const last = results.slice().reverse().find((x) => x.status === 'ok') || results[results.length - 1];
    const tag = ocrEl('ocrResultTag');
    if (tag) {
      tag.innerHTML = last
        ? `<span class="tag ${last.used_vision ? 'tag-a' : ''}">${esc(last.model_name)} · ${last.used_vision ? 'vision' : 'текст OCR'}</span>`
        : '';
    }
    renderOcrResults(results, scan);
    if (scan.applied && scan.student_name) {
      ocrShowSummary(`Документ добавлен в портфолио: <b>${esc(scan.student_name)}</b>` +
        (scan.applied_activity_id ? ` (запись #${scan.applied_activity_id})` : '') +
        (scan.auto_applied ? '. Добавлено автоматически после распознавания.' : '.'), 'notice notice-ok');
    }
    const pane = ocrEl('p-ocr');
    if (pane && pane.scrollIntoView) pane.scrollIntoView({ behavior: 'smooth', block: 'start' });
  } catch (e) {
    toast('Ошибка открытия скана: ' + e.message, 'err');
  }
}

async function deleteOcrScan(id) {
  if (!confirm('Удалить скан и все результаты распознавания моделей по нему?')) return;
  try {
    await api('/api/v1/ocr/scans/' + id, { method: 'DELETE' });
    toast('Скан удалён', 'ok');
    if (ocr.scanId === id) {
      ocr.scanId = null;
      ocr.currentScan = null;
      ocr.results = [];
      ocr.selectedResultId = null;
      ocrResetAi();
      renderOcrResults([], null);
    }
    await loadOcrHistory();
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

async function loadOcrStats() {
  const box = ocrEl('ocrModelStats');
  if (!box) return;
  try {
    const r = await api('/api/v1/ocr/model-stats');
    const list = r.models || [];
    if (!list.length) {
      box.innerHTML = '<div class="empty">Распознаваний документов моделями пока не было.</div>';
      return;
    }
    box.innerHTML = `<div class="table-wrap"><table>
      <thead><tr>
        <th>Модель</th><th class="num">Вызовов</th><th class="num">Успешно</th><th class="num">Ошибок</th>
        <th class="num">JSON</th><th class="num">Ток/с</th><th class="num">Время</th>
        <th class="num">Согласие</th><th class="num">Оценка</th><th class="num">Использовано</th>
        <th class="num">Циклы</th><th>Последний раз</th>
      </tr></thead><tbody>` + list.map((m) => `<tr>
        <td><b>${esc(m.model_name)}</b><div class="muted mono">${esc(m.model_id)}</div></td>
        <td class="num">${m.calls}</td>
        <td class="num">${m.ok}</td>
        <td class="num">${m.errors}</td>
        <td class="num">${ocrPct(m.parse_rate)}</td>
        <td class="num">${m.avg_tps != null ? ocrNum(m.avg_tps) : '—'}</td>
        <td class="num">${ocrDuration(m.avg_duration_ms)}</td>
        <td class="num">${ocrPct(m.avg_agreement)}</td>
        <td class="num">${m.avg_rating != null ? ocrNum(m.avg_rating, 2) : '—'}</td>
        <td class="num">${m.used_count}</td>
        <td class="num">${m.loops || 0}</td>
        <td class="muted" style="white-space:nowrap">${esc(fmtDate(m.last_used))}</td>
      </tr>`).join('') + '</tbody></table></div>';
  } catch (e) {
    box.innerHTML = '<div class="empty">Не удалось загрузить статистику: ' + esc(e.message) + '</div>';
  }
}

document.addEventListener('DOMContentLoaded', () => {
  const sel = ocrEl('ocrStudent');
  if (sel) sel.addEventListener('change', () => { ocr.pendingStudentId = null; });
});
