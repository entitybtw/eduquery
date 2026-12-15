/* Электронный Завуч (eduquery) — сканирование документов: OCR, поля, сравнение моделей. */
'use strict';

const ocr = {
  scanId: null,
  parserFields: null,
  match: null,
  pendingStudentId: null,
  models: [],
  selectedModels: new Set(),
  results: [],
  currentScan: null,
  selectedResultId: null,
  comparing: false,
  applying: false,
  previewUrl: null,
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

async function loadOcrStatus() {
  const box = ocrEl('ocrStatus');
  if (!box) return;
  try {
    const st = await api('/api/v1/ocr/status');
    if (st.available) {
      box.style.display = 'none';
      box.textContent = '';
    } else {
      box.style.display = '';
      box.className = 'notice';
      box.textContent = 'Распознавание фотографий недоступно: ' + (st.message || 'tesseract не установлен') +
        ' Можно вставить текст документа вручную в поле ниже и нажать «Разобрать текст».';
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
  loadOcrStats();
}

async function loadOcrModels() {
  const box = ocrEl('ocrModels');
  if (!box) return;
  try {
    const r = await api('/api/v1/models');
    ocr.models = (r.files || []).map(pairOf);
    const available = ocr.models.map((m) => m.id);
    ocr.selectedModels = new Set([...ocr.selectedModels].filter((id) => available.includes(id)));
    if (!ocr.selectedModels.size && available.length) {
      available.slice(0, Math.min(3, available.length)).forEach((id) => ocr.selectedModels.add(id));
    }
    renderOcrModels();
  } catch (e) {
    box.innerHTML = '<span class="muted">Не удалось загрузить установленные модели: ' + esc(e.message) + '</span>';
  }
}

function renderOcrModels() {
  const box = ocrEl('ocrModels');
  if (!box) return;
  box.innerHTML = ocr.models.length ? ocr.models.map(({ id, size }) => `<label class="check">
      <input type="checkbox" value="${esc(id)}" ${ocr.selectedModels.has(id) ? 'checked' : ''} onchange="ocrToggleModel(this.value, this.checked)">
      <span><b>${esc(modelName(id))}</b> <span class="muted">${esc(id)} · ${fmtBytes(size)}</span></span>
    </label>`).join('') : '<div class="muted">Нет установленных моделей. Скачайте их во вкладке «Модели» (полный режим).</div>';
}

function ocrToggleModel(id, checked) {
  if (checked) ocr.selectedModels.add(id);
  else ocr.selectedModels.delete(id);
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
  const hint = ocrEl('ocrMatchHint');
  if (hint) { hint.style.color = ''; hint.textContent = 'Распознаю документ…'; }
  ocrRecognizeFile(file);
}

async function ocrRecognizeFile(file) {
  const hint = ocrEl('ocrMatchHint');
  const fd = new FormData();
  fd.append('file', file, file.name || 'photo.jpg');
  try {
    const r = await fetch('/api/v1/ocr/recognize', { method: 'POST', body: fd });
    if (r.status === 401) { showLogin(); throw new Error('сессия истекла'); }
    const raw = await r.text();
    let data = null;
    try { data = raw ? JSON.parse(raw) : null; } catch { data = { error: raw || ('HTTP ' + r.status) }; }
    if (!r.ok) throw new Error((data && data.error) || ('HTTP ' + r.status));
    if (data && data.error && Object.keys(data).length === 1) throw new Error(data.error);

    ocr.scanId = data.scan_id || null;
    ocr.parserFields = data.parser_fields || data.fields || null;
    ocr.match = data.match || null;
    ocr.results = [];
    ocr.currentScan = null;
    ocr.selectedResultId = null;
    ocrSetVal('ocrText', data.text || '');
    fillOcrForm(data.fields || {});
    renderOcrResults([], null);
    const msg = ocrEl('ocrApplyMsg');
    if (msg) { msg.textContent = ''; msg.className = 'output'; }
    applyOcrMatch(data.match);
    if (data.match && hint) {
      hint.textContent = 'Текст распознан. ' + hint.textContent;
    } else if (!data.match && hint) {
      hint.textContent = 'Текст распознан. ' + hint.textContent;
    }
    loadOcrHistory();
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
    await Promise.all([loadOcrHistory(), loadOcrStats(), loadStudents()]);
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
  results = results || [];
  if (!results.length) { box.innerHTML = ''; return; }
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
    const body = r.status === 'ok'
      ? (rows
          ? `<dl class="kv ocr-fields">${rows}</dl>`
          : '<div class="muted">Модель не заполнила ни одного поля.</div>')
      : r.status === 'error'
        ? `<div class="bm-error">${esc(r.error || 'ошибка генерации')}</div>`
        : `<div class="muted" style="padding:8px 0">${r.status === 'running' ? 'Модель обрабатывает документ…' : 'Ожидает очереди.'}</div>`;
    return `<div class="ocr-result ${selected ? 'selected' : ''}">
      <div class="ocr-result-h">
        <div><b>${esc(r.model_name)}</b><div class="muted mono">${esc(r.model_id)}</div></div>
        <div class="ocr-tags">
          ${resultStatusTag(r.status)}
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

async function compareOcrModels() {
  if (ocr.comparing) return;
  const text = ocrVal('ocrText');
  if (!text) { toast('Сначала распознайте документ или вставьте текст', 'err'); return; }
  const ids = [...ocr.selectedModels];
  if (!ids.length) { toast('Выберите хотя бы одну модель', 'err'); return; }
  if (state.engine && !state.engine.installed) {
    toast('Сначала установите движок llama.cpp', 'err');
    if (can('models')) openSetup();
    return;
  }
  ocr.comparing = true;
  const tag = ocrEl('ocrCompareTag');
  if (tag) tag.innerHTML = '<span class="tag tag-w">выполняется…</span>';
  const msg = ocrEl('ocrCompareMsg');
  if (msg) { msg.className = 'output'; busy(msg, 'Модели извлекают поля из документа…'); }
  const btn = document.querySelector('#p-ocr button[onclick="compareOcrModels()"]');
  if (btn) btn.disabled = true;
  try {
    const body = { text, model_ids: ids };
    if (ocr.scanId) body.scan_id = ocr.scanId;
    const r = await api('/api/v1/ocr/compare', { method: 'POST', body });
    const scan = r.scan || null;
    const results = r.results || [];
    if (scan && scan.id) { ocr.scanId = scan.id; ocr.currentScan = scan; }
    ocr.results = results;
    renderOcrResults(results, scan);
    if (msg) {
      const ok = results.filter((x) => x.status === 'ok').length;
      msg.innerHTML = `<span style="color:var(--ok)">Сравнение завершено: ${ok} из ${results.length} моделей вернули результат. Результаты сохранены в базе.</span>`;
    }
    if (tag) tag.innerHTML = '';
    loadOcrHistory();
    loadOcrStats();
  } catch (e) {
    if (msg) { msg.className = 'output'; msg.innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>'; }
    if (tag) tag.innerHTML = '';
    toast('Ошибка сравнения: ' + e.message, 'err');
  } finally {
    ocr.comparing = false;
    if (btn) btn.disabled = false;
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
        <th>Дата</th><th>Документ</th><th>Ученик</th><th>Статус</th>
        <th class="num">Модели</th><th class="num">Согласие</th><th></th>
      </tr></thead><tbody>` + scans.map((s) => {
        const f = s.fields || {};
        const doc = [f.doc_type, f.title].filter((x) => x && String(x).trim()).join(' · ') || s.original_filename || 'Без названия';
        const student = s.student_name || f.student_name || '—';
        const status = s.applied
          ? '<span class="tag tag-ok">в портфолио</span>'
          : `<span class="tag">${esc(s.status === 'recognized' ? 'распознан' : s.status)}</span>`;
        return `<tr>
          <td class="muted" style="white-space:nowrap">${esc(fmtDate(s.created_at))}</td>
          <td><b>${esc(doc)}</b>${s.original_filename ? `<div class="muted">${esc(s.original_filename)}</div>` : ''}</td>
          <td>${esc(student)}</td>
          <td>${status}</td>
          <td class="num">${s.results_total ? `${s.results_ok}/${s.results_total}` : '—'}</td>
          <td class="num">${ocrPct(s.avg_agreement)}</td>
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
    fillOcrForm(scan.fields || {});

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

    const sel = ocrEl('ocrStudent');
    if (sel) {
      if (scan.student_id != null && Array.from(sel.options).some((o) => o.value === String(scan.student_id))) {
        sel.value = String(scan.student_id);
        ocr.pendingStudentId = null;
      } else if (scan.student_id != null) {
        ocr.pendingStudentId = scan.student_id;
      } else {
        sel.value = '';
      }
    }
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
    renderOcrResults(results, scan);
    const pane = ocrEl('p-ocr');
    if (pane && pane.scrollIntoView) pane.scrollIntoView({ behavior: 'smooth', block: 'start' });
  } catch (e) {
    toast('Ошибка открытия скана: ' + e.message, 'err');
  }
}

async function deleteOcrScan(id) {
  if (!confirm('Удалить скан и все результаты сравнения моделей по нему?')) return;
  try {
    await api('/api/v1/ocr/scans/' + id, { method: 'DELETE' });
    toast('Скан удалён', 'ok');
    if (ocr.scanId === id) {
      ocr.scanId = null;
      ocr.currentScan = null;
      ocr.results = [];
      ocr.selectedResultId = null;
      renderOcrResults([], null);
    }
    await Promise.all([loadOcrHistory(), loadOcrStats()]);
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
      box.innerHTML = '<div class="empty">Сравнений моделей пока не было.</div>';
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
