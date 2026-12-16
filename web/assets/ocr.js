/* Электронный Завуч (eduquery) — сканирование документов: фото, vision-модель, вердикт и портфолио. */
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
  applied: false,
  appliedStudentId: null,
  appliedStudentName: null,
  createdStudentName: null,
  editingSummary: false,
  summaryBeforeEdit: '',
};

const OCR_FIELD_ORDER = [
  'doc_type', 'category', 'title', 'student_name', 'school', 'group_name',
  'level', 'result', 'subject', 'date', 'comment', 'summary',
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
  summary: 'Сводка',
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

function syncOcrColumns() { /* столбцы в форме сканирования больше не заполняются */ }

function onStudentSelectsSynced() {
  if (ocr.pendingStudentId != null) {
    const sel = ocrEl('ocrStudent');
    const val = String(ocr.pendingStudentId);
    if (sel && Array.from(sel.options).some((o) => o.value === val)) {
      sel.value = val;
      ocr.pendingStudentId = null;
      ocrUpdateApplyUi();
    }
  }
}

function ocrStudentName(id) {
  if (id == null || id === '') return '';
  const s = (state.students || []).find((x) => String(x.id) === String(id));
  if (s) return s.full_name;
  const sel = ocrEl('ocrStudent');
  const opt = sel && Array.from(sel.options).find((o) => o.value === String(id));
  return opt ? opt.textContent.replace(/\s*\([^)]*\)\s*$/, '') : '';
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

function ocrSetNotice(html, kind = 'notice') {
  const box = ocrEl('ocrAiSummary');
  if (!box) return;
  if (!html) { box.style.display = 'none'; box.innerHTML = ''; return; }
  box.style.display = '';
  box.className = kind;
  box.innerHTML = html;
}

function ocrFallbackSummary(f) {
  f = f || {};
  const doc = String(f.doc_type || 'Документ').trim();
  let s = doc;
  const title = String(f.title || '').trim();
  if (title && title.toLowerCase() !== doc.toLowerCase() &&
      !/^(грамота|диплом|сертификат|благодарность|медаль|достижение)$/i.test(title)) {
    s += ' «' + title + '»';
  }
  if (f.student_name) s += ' — документ ученика: ' + f.student_name;
  if (f.group_name) s += ', класс/группа: ' + f.group_name;
  if (f.school) s += ', школа/организация: ' + f.school;
  const details = [];
  if (f.result) details.push('Результат или награда: ' + f.result);
  if (f.subject) details.push('Предмет или тема: ' + f.subject);
  if (f.level) details.push('Уровень: ' + f.level);
  if (f.date) details.push('Дата документа: ' + f.date);
  if (f.comment) details.push('Дополнительно: ' + f.comment);
  if (!/[.!?]$/.test(s)) s += '.';
  if (details.length) s += ' ' + details.join('. ') + '.';
  return s;
}

function ocrDisplaySummary(f) {
  f = f || {};
  const s = String(f.summary || '').trim();
  return s || ocrFallbackSummary(f);
}

function ocrUpdateApplyUi() {
  const manual = ocrEl('ocrManualBlock');
  const openBtn = ocrEl('ocrOpenStudentBtn');
  const sel = ocrEl('ocrStudent');
  const manualHint = ocrEl('ocrManualHint');
  const createBlock = ocrEl('ocrCreateBlock');
  const createBtn = ocrEl('ocrCreateBtn');
  if (ocr.applied) {
    if (manual) manual.style.display = 'none';
    if (openBtn) {
      openBtn.style.display = ocr.appliedStudentId != null ? '' : 'none';
      openBtn.textContent = ocr.appliedStudentName ? `Открыть ученика: ${ocr.appliedStudentName}` : 'Открыть ученика';
    }
    return;
  }
  if (openBtn) openBtn.style.display = 'none';
  if (manual) manual.style.display = ocr.scanId ? '' : 'none';
  if (createBlock) createBlock.style.display = (typeof can === 'function' && can('import')) ? '' : 'none';
  if (createBtn) {
    createBtn.disabled = !!ocr.applying;
    createBtn.textContent = ocr.applying ? 'Добавляю…' : 'Создать ученика и добавить грамоту';
  }
  if (sel) sel.disabled = !!ocr.applying;
  if (manualHint) {
    manualHint.textContent = ocr.applying
      ? 'Добавляю документ в галерею и портфолио…'
      : 'Ученик не определён автоматически — выберите его в списке или создайте нового, и документ сразу добавится в галерею и портфолио.';
  }
}

function ocrUpdateVerdictUi() {
  const editBtn = ocrEl('ocrEditSummaryBtn');
  const saveBtn = ocrEl('ocrSaveSummaryBtn');
  const cancelBtn = ocrEl('ocrCancelSummaryBtn');
  const view = ocrEl('ocrResultSummary');
  const area = ocrEl('ocrResultSummaryEdit');
  if (!editBtn) return;
  const canEdit = typeof can === 'function' && can('import') && !!ocr.scanId;
  if (!canEdit) {
    editBtn.style.display = 'none';
    if (saveBtn) saveBtn.style.display = 'none';
    if (cancelBtn) cancelBtn.style.display = 'none';
    if (view) view.style.display = '';
    if (area) area.style.display = 'none';
    ocr.editingSummary = false;
    return;
  }
  if (ocr.editingSummary) {
    editBtn.style.display = 'none';
    if (saveBtn) {
      saveBtn.style.display = '';
      saveBtn.disabled = !!ocr.applying;
      saveBtn.textContent = ocr.applying ? 'Сохраняю…' : 'Сохранить';
    }
    if (cancelBtn) { cancelBtn.style.display = ''; cancelBtn.disabled = !!ocr.applying; }
    if (view) view.style.display = 'none';
    if (area) area.style.display = '';
  } else {
    editBtn.style.display = '';
    editBtn.disabled = !!ocr.applying;
    if (saveBtn) saveBtn.style.display = 'none';
    if (cancelBtn) cancelBtn.style.display = 'none';
    if (view) view.style.display = '';
    if (area) area.style.display = 'none';
  }
}

function startEditOcrSummary() {
  if (!ocr.scanId) return;
  const view = ocrEl('ocrResultSummary');
  const area = ocrEl('ocrResultSummaryEdit');
  ocr.summaryBeforeEdit = view ? (view.textContent || '') : '';
  if (area) {
    area.value = ocr.summaryBeforeEdit;
    area.style.height = 'auto';
    area.style.height = Math.min(220, Math.max(96, area.scrollHeight || 96)) + 'px';
  }
  ocr.editingSummary = true;
  ocrUpdateVerdictUi();
  if (area) { area.focus(); try { area.setSelectionRange(area.value.length, area.value.length); } catch { /* ignore */ } }
}

function cancelEditOcrSummary() {
  const area = ocrEl('ocrResultSummaryEdit');
  if (area) area.value = ocr.summaryBeforeEdit;
  ocr.editingSummary = false;
  ocrUpdateVerdictUi();
}

async function saveOcrSummary() {
  if (ocr.applying) return;
  const area = ocrEl('ocrResultSummaryEdit');
  const summary = area ? area.value.trim() : '';
  if (!summary) { toast('Вердикт не может быть пустым', 'err'); if (area) area.focus(); return; }
  if (!ocr.scanId) { toast('Сначала откройте скан', 'err'); return; }
  ocr.applying = true;
  ocrUpdateVerdictUi();
  ocrUpdateApplyUi();
  try {
    const r = await api(`/api/v1/ocr/scans/${ocr.scanId}/verdict`, { method: 'POST', body: { summary } });
    ocr.editingSummary = false;
    const saved = (r && r.summary) || summary;
    if (ocr.currentScan) {
      ocr.currentScan.fields = ocr.currentScan.fields || {};
      ocr.currentScan.fields.summary = saved;
    }
    let filled = false;
    try {
      const d = await api('/api/v1/ocr/scans/' + ocr.scanId);
      const scan = d.scan || d;
      ocr.currentScan = scan;
      ocr.results = d.results || ocr.results;
      ocrFillResult(scan, null, {});
      renderOcrResults(ocr.results, scan);
      filled = true;
    } catch { /* обновим карточку локально ниже */ }
    if (!filled) {
      const view = ocrEl('ocrResultSummary');
      if (view) view.textContent = saved;
      if (area) area.value = saved;
      ocrUpdateVerdictUi();
    }
    toast('Вердикт сохранён', 'ok');
    await loadOcrHistory();
    if ((ocr.currentScan && ocr.currentScan.applied) || ocr.applied) loadStudents();
  } catch (e) {
    toast('Ошибка сохранения вердикта: ' + e.message, 'err');
  } finally {
    ocr.applying = false;
    ocrUpdateVerdictUi();
    ocrUpdateApplyUi();
  }
}

function ocrResetResult(opts = {}) {
  ocr.scanId = null;
  ocr.parserFields = null;
  ocr.match = null;
  ocr.results = [];
  ocr.currentScan = null;
  ocr.selectedResultId = null;
  ocr.lastAnalyze = null;
  ocr.applied = false;
  ocr.appliedStudentId = null;
  ocr.appliedStudentName = null;
  ocr.createdStudentName = null;
  ocr.editingSummary = false;
  ocr.summaryBeforeEdit = '';
  const card = ocrEl('ocrResultCard');
  if (card) card.style.display = 'none';
  ocrSetNotice('');
  ['ocrNewName', 'ocrNewGroup', 'ocrNewSchool'].forEach((id) => ocrSetVal(id, ''));
  const cmsg = ocrEl('ocrCreateMsg');
  if (cmsg) { cmsg.textContent = ''; cmsg.className = 'output'; }
  const summaryEdit = ocrEl('ocrResultSummaryEdit');
  if (summaryEdit) { summaryEdit.value = ''; summaryEdit.style.display = 'none'; }
  const sum = ocrEl('ocrResultSummary');
  if (sum) sum.textContent = '';
  const meta = ocrEl('ocrResultMeta');
  if (meta) meta.innerHTML = '';
  const aiText = ocrEl('ocrAiText');
  if (aiText) aiText.textContent = '';
  const tag = ocrEl('ocrResultTag');
  if (tag) tag.textContent = '';
  const msg = ocrEl('ocrApplyMsg');
  if (msg) { msg.textContent = ''; msg.className = 'output'; }
  renderOcrResults([], null);
  ocrUpdateApplyUi();
  ocrUpdateVerdictUi();
  if (!opts.keepText) ocrSetVal('ocrText', '');
  if (!opts.keepPreview) {
    const wrap = ocrEl('ocrPreviewWrap');
    if (wrap) wrap.style.display = 'none';
    const img = ocrEl('ocrPreview');
    if (img) img.removeAttribute('src');
    if (ocr.previewUrl) { URL.revokeObjectURL(ocr.previewUrl); ocr.previewUrl = null; }
  }
}

function ocrRenderPreview(src) {
  const img = ocrEl('ocrPreview');
  const wrap = ocrEl('ocrPreviewWrap');
  if (!img || !wrap || !src) return;
  img.src = src;
  wrap.style.display = '';
}

function ocrFillResult(scan, analysis, opts = {}) {
  const card = ocrEl('ocrResultCard');
  if (!card) return;
  const fields = (scan && scan.fields) || (analysis && analysis.fields) || ocr.parserFields || {};
  const summary = ocrDisplaySummary(fields);
  const recognized = (fields.recognized_text || (scan && scan.ocr_text) ||
    (analysis && (analysis.recognized_text || analysis.text)) || '').trim();

  card.style.display = '';
  ocr.editingSummary = false;
  const sumEl = ocrEl('ocrResultSummary');
  if (sumEl) sumEl.textContent = summary || 'Модель не смогла составить вердикт — попробуйте другую модель или добавьте фото чётче.';
  const sumEdit = ocrEl('ocrResultSummaryEdit');
  if (sumEdit) { sumEdit.value = summary || ''; sumEdit.style.display = 'none'; }
  const aiText = ocrEl('ocrAiText');
  if (aiText) aiText.textContent = recognized || 'Текст документа не распознан.';
  const meta = ocrEl('ocrResultMeta');
  if (meta) {
    const tags = [
      fields.doc_type, fields.result, fields.date, fields.level, fields.subject, fields.school,
    ].filter((x) => x && String(x).trim()).map((x) => `<span class="tag">${esc(x)}</span>`);
    meta.innerHTML = tags.join('');
  }

  const sid = (scan && scan.student_id != null ? scan.student_id : null)
    ?? (analysis && analysis.student_id != null ? analysis.student_id : null)
    ?? (ocr.match && ocr.match.student_id != null ? ocr.match.student_id : null);
  if (sid != null) ocrSetStudentSelect(sid);

  const hint = ocrEl('ocrMatchHint');
  ocr.applied = !!(scan && scan.applied) || !!(analysis && (analysis.auto_applied || analysis.applied));
  ocr.appliedStudentId = (scan && scan.student_id != null) ? scan.student_id
    : (analysis && analysis.student_id != null ? analysis.student_id : sid);
  ocr.appliedStudentName = (scan && scan.student_name) || (analysis && analysis.student_name) ||
    ocrStudentName(ocr.appliedStudentId);

  if (hint) {
    hint.style.color = '';
    const m = ocr.match || (analysis && analysis.match) || null;
    if (ocr.applied) {
      hint.textContent = ocr.appliedStudentName
        ? `Ученик определён: ${ocr.appliedStudentName} — документ добавлен в галерею и портфолио.`
        : 'Документ добавлен в галерею и портфолио.';
    } else if (m && m.full_name) {
      const conf = Math.round((+m.confidence || 0) * 100);
      hint.textContent = `Похоже на: ${m.full_name}${m.group_name ? ' (' + m.group_name + ')' : ''} — совпадение ${conf}%. Если это он, выберите ученика в списке.`;
    } else if (sid != null) {
      hint.textContent = 'Ученик выбран: ' + (ocrStudentName(sid) || ('#' + sid));
    } else {
      hint.textContent = 'Ученик не определён автоматически — выберите его в списке, и документ сразу добавится в галерею и портфолио.';
    }
  }

  if (ocr.applied) {
    if (ocr.createdStudentName && ocr.createdStudentName === ocr.appliedStudentName) {
      ocrSetNotice(`Ученик создан: <b>${esc(ocr.appliedStudentName)}</b> — документ добавлен в галерею и портфолио.`, 'notice notice-ok');
    } else {
      const msg = `Документ добавлен в галерею и портфолио: <b>${esc(ocr.appliedStudentName || 'ученик')}</b>.`;
      ocrSetNotice(msg, 'notice notice-ok');
    }
  } else if (opts.applyError) {
    ocrSetNotice(`<span style="color:var(--bad)">Не удалось добавить автоматически: ${esc(opts.applyError)}. Выберите ученика в списке ниже или создайте нового.</span>`, 'notice');
  } else if (opts.notice) {
    ocrSetNotice(opts.notice, 'notice');
  }

  if (!ocr.applied) {
    const f2 = fields || {};
    const setName = (id, v) => { const el = ocrEl(id); if (el) el.value = v == null ? '' : String(v); };
    setName('ocrNewName', f2.student_name || '');
    setName('ocrNewGroup', f2.group_name || '');
    setName('ocrNewSchool', f2.school || '');
  }

  const tag = ocrEl('ocrResultTag');
  if (tag) {
    const last = (ocr.results || []).slice().reverse().find((x) => x.status === 'ok');
    const modelName = (last && last.model_name) || (analysis && (analysis.model_name || analysis.model_id)) || '';
    const vision = last ? !!last.used_vision : !!(analysis && analysis.used_vision);
    tag.innerHTML = modelName
      ? `<span class="tag ${vision ? 'tag-a' : ''}">${esc(modelName)} · ${vision ? 'vision по фото' : 'текст OCR'}</span>`
      : '';
  }
  ocrUpdateApplyUi();
  ocrUpdateVerdictUi();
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
        'расположение блоков, логотипы и печати и составлял вердикт.';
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
        ': нейросеть сама читает фотографию, составляет вердикт и определяет ученика.';
    } else {
      box.textContent = 'Распознавание фотографий недоступно: ' + (st.message || 'tesseract не установлен') +
        '. Можно вставить текст документа вручную и нажать «Распознать по тексту».';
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
  ocrUpdateApplyUi();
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

function ocrLoadImageElement(url) {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error('не удалось открыть изображение'));
    img.src = url;
  });
}

/**
 * Подготовить фото документа перед загрузкой: применить EXIF-поворот, чтобы телефонное фото
 * не легло боком, при необходимости развернуть альбомный кадр в вертикальный и уменьшить
 * слишком большие снимки. Возвращает уже ориентированный файл для распознавания и портфолио.
 */
async function prepareOcrImage(file, forcePortrait) {
  const fallback = { file, name: (file && file.name) || 'photo.jpg' };
  if (!file || !/^image\//.test(file.type || '') || typeof document === 'undefined') return fallback;
  let source = null;
  let sourceUrl = null;
  try {
    if (typeof createImageBitmap === 'function') {
      try {
        source = await createImageBitmap(file, { imageOrientation: 'from-image' });
      } catch {
        try { source = await createImageBitmap(file); } catch { source = null; }
      }
    }
    if (!source) {
      sourceUrl = URL.createObjectURL(file);
      source = await ocrLoadImageElement(sourceUrl);
    }
    const w = source.naturalWidth || source.width || 0;
    const h = source.naturalHeight || source.height || 0;
    if (!w || !h) return fallback;
    const maxSide = 2048;
    const scale = Math.min(1, maxSide / Math.max(w, h));
    const sw = Math.max(1, Math.round(w * scale));
    const sh = Math.max(1, Math.round(h * scale));
    const rotate = !!forcePortrait && sw > sh;
    const cw = rotate ? sh : sw;
    const ch = rotate ? sw : sh;
    const canvas = document.createElement('canvas');
    canvas.width = cw;
    canvas.height = ch;
    const ctx = canvas.getContext('2d');
    if (!ctx) return fallback;
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = 'high';
    if (rotate) {
      ctx.translate(cw / 2, ch / 2);
      ctx.rotate(Math.PI / 2);
      ctx.drawImage(source, -sw / 2, -sh / 2, sw, sh);
    } else {
      ctx.drawImage(source, 0, 0, sw, sh);
    }
    const type = file.type === 'image/png' ? 'image/png' : 'image/jpeg';
    const blob = await new Promise((resolve) => canvas.toBlob(resolve, type, 0.92));
    if (!blob) return fallback;
    const base = ((file.name || 'photo').replace(/\.[^.]+$/, '')) || 'photo';
    const name = `${base}.${type === 'image/png' ? 'png' : 'jpg'}`;
    return { file: blob, name };
  } catch {
    return fallback;
  } finally {
    if (source && typeof source.close === 'function') { try { source.close(); } catch { /* ignore */ } }
    if (sourceUrl) URL.revokeObjectURL(sourceUrl);
  }
}

async function handleOcrFile(input) {
  const file = input && input.files && input.files[0];
  if (!file) return;
  input.value = '';
  ocrResetResult({ keepPreview: false });
  const hint = ocrEl('ocrMatchHint');
  if (hint) { hint.style.color = ''; hint.textContent = 'Готовлю фото…'; }
  const ua = navigator.userAgent || '';
  const mobile = (window.matchMedia && (
    window.matchMedia('(pointer: coarse)').matches ||
    window.matchMedia('(max-width: 820px)').matches
  )) || /Android|iPhone|iPad|iPod|Mobile/i.test(ua);
  const forcePortrait = (input && input.id === 'ocrCameraInput') || !!mobile;
  let prepared = { file, name: file.name || 'photo.jpg' };
  try { prepared = await prepareOcrImage(file, forcePortrait); } catch { /* загрузим как есть */ }
  if (ocr.previewUrl) URL.revokeObjectURL(ocr.previewUrl);
  ocr.previewUrl = URL.createObjectURL(prepared.file);
  ocrRenderPreview(ocr.previewUrl);
  if (hint) hint.textContent = 'Распознаю документ…';
  ocrRecognizeFile(prepared.file, prepared.name);
}

function ocrParseJsonResponse(r, raw) {
  let data = null;
  try { data = raw ? JSON.parse(raw) : null; } catch { data = { error: raw || ('HTTP ' + r.status) }; }
  if (!r.ok) throw new Error((data && data.error) || ('HTTP ' + r.status));
  if (data && data.error && Object.keys(data).length === 1) throw new Error(data.error);
  return data || {};
}

async function ocrRecognizeFile(file, filename) {
  const hint = ocrEl('ocrMatchHint');
  const fd = new FormData();
  fd.append('file', file, filename || file.name || 'photo.jpg');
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
    ocr.applied = false;
    ocrSetVal('ocrText', data.text || '');
    const msg = ocrEl('ocrApplyMsg');
    if (msg) { msg.textContent = ''; msg.className = 'output'; }
    renderOcrResults([], null);
    if (hint) {
      const prefix = data.ocr_error
        ? 'OCR недоступен. '
        : (data.text ? 'Текст OCR распознан частично. ' : 'Текст OCR не распознан. ');
      hint.textContent = prefix + 'Модель читает документ…';
    }
    loadOcrHistory();

    if (!can('analyze')) {
      if (hint) hint.textContent = 'Распознавание ИИ недоступно — нет права «Запросы к ИИ».';
      ocrFillResult(null, null, { notice: 'Нет права на запросы к ИИ — показан предварительный разбор.' });
      return;
    }
    if (!ocr.models.length) {
      ocrSetNotice('Установленных моделей нет — скачайте модель во вкладке «Модели», чтобы распознавать документ нейросетью.', 'notice');
      if (hint) hint.textContent = 'Установите модель для распознавания ИИ.';
      ocrFillResult(null, null, {});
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

async function analyzeOcrText() {
  const text = ocrVal('ocrText');
  if (!text) { toast('Вставьте текст документа', 'err'); return; }
  ocrResetResult({ keepPreview: false });
  await analyzeOcr({ auto: true, manual: true });
}

async function analyzeOcr(opts = {}) {
  if (ocr.analyzing) return;
  const auto = opts.auto !== false;
  const manual = !!opts.manual;
  const text = manual ? ocrVal('ocrText') : '';
  if (!ocr.scanId && !text) {
    toast('Сфотографируйте документ, выберите фото или вставьте текст', 'err');
    return;
  }
  if (state.engine && !state.engine.installed) {
    toast('Сначала установите движок llama.cpp', 'err');
    if (can('models')) openSetup();
    return;
  }
  ocr.analyzing = true;
  const hint = ocrEl('ocrMatchHint');
  if (hint) { hint.style.color = ''; hint.textContent = 'Модель читает документ и готовит вердикт…'; }
  const card = ocrEl('ocrResultCard');
  if (card) card.style.display = '';
  const sumEl = ocrEl('ocrResultSummary');
  if (sumEl) sumEl.innerHTML = '<div class="busy"><div class="spin"></div>Модель читает документ и составляет вердикт…</div>';
  ocrSetNotice('');

  try {
    const body = {
      model_id: ocrVal('ocrModel') || undefined,
      auto_apply: true,
    };
    if (ocr.scanId) body.scan_id = ocr.scanId;
    if (text) body.text = text;

    const r = await api('/api/v1/ocr/analyze', { method: 'POST', body });
    ocr.lastAnalyze = r;
    if (r.scan_id) ocr.scanId = r.scan_id;
    ocr.parserFields = r.parser_fields || null;
    ocr.match = r.match || null;
    if (r.text != null) ocrSetVal('ocrText', r.text);

    let scan = null;
    let results = [];
    if (r.scan_id) {
      try {
        const d = await api('/api/v1/ocr/scans/' + r.scan_id);
        scan = d.scan || d;
        results = d.results || [];
        ocr.currentScan = scan;
        ocr.results = results;
        if (scan.fields) ocr.parserFields = scan.fields;
        if (scan.image_url) {
          if (ocr.previewUrl) { URL.revokeObjectURL(ocr.previewUrl); ocr.previewUrl = null; }
          ocrRenderPreview(scan.image_url + '?t=' + Date.now());
        }
        const used = results.find((x) => x.used);
        ocr.selectedResultId = used ? used.id : null;
      } catch { /* карточка результата останется с данными ответа */ }
    }
    if (scan && scan.student_id != null) ocrSetStudentSelect(scan.student_id);
    else if (r.student_id != null) ocrSetStudentSelect(r.student_id);

    const f = (scan && scan.fields) || r.fields || {};
    const how = r.used_vision ? 'по фотографии (расположение, логотипы, печати)' : 'по частичному тексту OCR';
    let notice = `<b>${esc(r.model_name || r.model_id || 'Модель')}</b> распознала документ ${how}${f.doc_type ? ' · ' + esc(f.doc_type) : ''}.`;
    if (!r.auto_applied && !r.applied && !r.apply_error) {
      notice += ' Ученик не определён автоматически — выберите его в списке, и документ сразу добавится в галерею и портфолио.';
    }
    ocrFillResult(scan, r, { notice, applyError: r.apply_error });
    renderOcrResults(results, scan);

    if (hint && !ocr.applied) {
      hint.style.color = '';
      hint.textContent = r.apply_error
        ? 'Документ распознан, но автоматически добавить не удалось — выберите ученика в списке.'
        : 'Документ распознан · ученик не определён — выберите его в списке.';
    }

    toast((r.auto_applied || r.applied) ? 'Документ добавлен в галерею и портфолио' : 'Документ распознан', 'ok');
    await loadOcrHistory();
    if (r.auto_applied || r.applied) loadStudents();
  } catch (e) {
    if (hint) { hint.style.color = 'var(--bad)'; hint.textContent = 'Ошибка распознавания ИИ: ' + e.message; }
    const s = ocrEl('ocrResultSummary');
    if (s) s.textContent = 'Не удалось распознать документ моделью: ' + e.message;
    ocrSetNotice(`<span style="color:var(--bad)">Не удалось распознать документ моделью: ${esc(e.message)}</span>`, 'notice');
    if (!auto) toast('Ошибка ИИ: ' + e.message, 'err');
    else toast('ИИ: ' + e.message, 'err');
  } finally {
    ocr.analyzing = false;
    ocrUpdateApplyUi();
  }
}

async function applyOcr() {
  if (ocr.applying || ocr.applied) return;
  const sid = ocrVal('ocrStudent');
  if (!sid) return;
  if (!ocr.scanId) { toast('Сначала загрузите или сфотографируйте документ', 'err'); return; }
  const body = { scan_id: ocr.scanId, student_id: +sid };
  if (ocr.selectedResultId) body.used_result_id = ocr.selectedResultId;

  ocr.applying = true;
  ocrUpdateApplyUi();
  const msg = ocrEl('ocrApplyMsg');
  if (msg) { msg.className = 'output'; msg.innerHTML = '<div class="busy"><div class="spin"></div>Добавляю в галерею и портфолио…</div>'; }
  try {
    const r = await api('/api/v1/ocr/apply', { method: 'POST', body });
    if (msg) msg.innerHTML = `<span style="color:var(--ok)">Документ добавлен в галерею и портфолио: ${esc(r.student_name)}.</span>`;
    toast('Документ добавлен в галерею и портфолио', 'ok');
    if (ocr.scanId) {
      try {
        const d = await api('/api/v1/ocr/scans/' + ocr.scanId);
        const scan = d.scan || d;
        ocr.currentScan = scan;
        ocr.results = d.results || ocr.results;
        ocrFillResult(scan, null, {});
        renderOcrResults(ocr.results, scan);
      } catch {
        ocr.applied = true;
        ocr.appliedStudentId = r.student_id;
        ocr.appliedStudentName = r.student_name;
        ocrUpdateApplyUi();
      }
    }
    await Promise.all([loadOcrHistory(), loadStudents()]);
  } catch (e) {
    if (msg) { msg.className = 'output'; msg.innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>'; }
    toast('Ошибка: ' + e.message, 'err');
  } finally {
    ocr.applying = false;
    ocrUpdateApplyUi();
    ocrUpdateVerdictUi();
  }
}

async function createStudentAndApplyOcr() {
  if (ocr.applying || ocr.applied) return;
  const full_name = ocrVal('ocrNewName');
  if (!full_name) {
    toast('Введите ФИО ученика', 'err');
    const el = ocrEl('ocrNewName');
    if (el) el.focus();
    return;
  }
  if (!ocr.scanId) { toast('Сначала загрузите или сфотографируйте документ', 'err'); return; }
  ocr.applying = true;
  ocrUpdateApplyUi();
  const msg = ocrEl('ocrCreateMsg');
  if (msg) { msg.className = 'output'; msg.innerHTML = '<div class="busy"><div class="spin"></div>Создаю ученика и добавляю документ…</div>'; }
  try {
    const body = {
      scan_id: ocr.scanId,
      new_student: {
        full_name: ocrVal('ocrNewName'),
        group_name: ocrVal('ocrNewGroup'),
        school: ocrVal('ocrNewSchool'),
      },
    };
    if (ocr.selectedResultId) body.used_result_id = ocr.selectedResultId;
    const r = await api('/api/v1/ocr/apply', { method: 'POST', body });
    ocr.createdStudentName = r.student_name || full_name;
    toast('Ученик создан, документ добавлен в галерею и портфолио', 'ok');
    if (msg) msg.innerHTML = `<span style="color:var(--ok)">Ученик создан: ${esc(r.student_name)} — документ добавлен в галерею и портфолио.</span>`;
    if (ocr.scanId) {
      try {
        const d = await api('/api/v1/ocr/scans/' + ocr.scanId);
        const scan = d.scan || d;
        ocr.currentScan = scan;
        ocr.results = d.results || ocr.results;
        ocrFillResult(scan, null, {});
        renderOcrResults(ocr.results, scan);
      } catch {
        ocr.applied = true;
        ocr.appliedStudentId = r.student_id;
        ocr.appliedStudentName = r.student_name;
        ocrUpdateApplyUi();
      }
    }
    await Promise.all([loadOcrHistory(), loadStudents()]);
  } catch (e) {
    if (msg) { msg.className = 'output'; msg.innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>'; }
    toast('Ошибка: ' + e.message, 'err');
  } finally {
    ocr.applying = false;
    ocrUpdateApplyUi();
    ocrUpdateVerdictUi();
  }
}

function openAppliedStudent() {
  if (ocr.appliedStudentId != null) openStudent(ocr.appliedStudentId);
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
    if (panel) panel.style.display = 'none';
    return;
  }
  if (panel) panel.style.display = '';
  const canRate = typeof can === 'function' && can('import');
  box.innerHTML = results.map((r) => {
    const fields = r.fields || {};
    const rows = OCR_FIELD_ORDER
      .filter((k) => fields[k] != null && String(fields[k]).trim())
      .map((k) => `<dt>${esc(OCR_FIELD_LABELS[k] || k)}</dt><dd>${esc(fields[k])}</dd>`).join('');
    const stars = canRate
      ? [1, 2, 3, 4, 5].map((n) =>
        `<button class="star ${n <= (r.rating || 0) ? 'on' : ''}" title="${n} из 5" onclick="rateOcrResult(${r.id}, ${n})">★</button>`).join('') +
        (r.rating ? `<button class="b b-sm" style="margin-left:6px" onclick="rateOcrResult(${r.id}, 0)">Сбросить</button>` : '')
      : `<span class="bm-static-stars">${'★'.repeat(r.rating || 0)}${'☆'.repeat(5 - (r.rating || 0))}</span>`;
    const body = r.status === 'ok'
      ? (rows ? `<dl class="kv ocr-fields">${rows}</dl>` : '<div class="muted">Модель не заполнила ни одного поля.</div>')
      : r.status === 'error'
        ? `<div class="bm-error">${esc(r.error || 'ошибка генерации')}</div>`
        : `<div class="muted" style="padding:8px 0">${r.status === 'running' ? 'Модель обрабатывает документ…' : 'Ожидает очереди.'}</div>`;
    return `<div class="ocr-result">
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
        <span class="ocr-rating"><span class="muted">Оценка:</span> ${stars}</span>
      </div>` : ''}
      ${r.raw_answer ? `<details class="bm-prompt" style="margin-top:8px"><summary>Ответ модели целиком</summary><pre class="code">${esc(r.raw_answer)}</pre></details>` : ''}
    </div>`;
  }).join('');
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
      box.innerHTML = '<div class="empty">Сканов пока нет. Сфотографируйте грамоту или загрузите фото.</div>';
      return;
    }
    const canDelete = typeof can === 'function' && can('import');
    box.innerHTML = `<div class="table-wrap"><table>
      <thead><tr>
        <th>Дата</th><th>Документ</th><th>Ученик</th><th>Модель</th><th>Статус</th><th></th>
      </tr></thead><tbody>` + scans.map((s) => {
        const f = s.fields || {};
        const docType = f.doc_type || '';
        const title = f.title && f.title !== docType ? f.title : '';
        const doc = [docType, title].filter((x) => x && String(x).trim()).join(' · ') || s.original_filename || 'Без названия';
        const summary = f.summary || '';
        const student = s.student_name || f.student_name || '—';
        const status = s.applied
          ? `<span class="tag tag-ok">в портфолио</span>${s.auto_applied ? ' <span class="tag tag-a">авто</span>' : ''}`
          : `<span class="tag">${esc(s.status === 'recognized' ? 'распознан' : s.status)}</span>`;
        const model = s.last_model_id ? esc(modelName(s.last_model_id)) : '—';
        return `<tr>
          <td class="muted" style="white-space:nowrap">${esc(fmtDate(s.created_at))}</td>
          <td><b>${esc(doc)}</b>${summary ? `<div class="muted ocr-history-summary">${esc(summary)}</div>` : (s.original_filename ? `<div class="muted">${esc(s.original_filename)}</div>` : '')}</td>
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
    ocr.parserFields = scan.fields || scan.parser_fields || null;
    ocr.match = null;
    ocr.applied = false;
    ocr.appliedStudentId = null;
    ocr.appliedStudentName = null;
    ocr.createdStudentName = null;
    ocrSetVal('ocrText', scan.ocr_text || '');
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
    const msg = ocrEl('ocrApplyMsg');
    if (msg) { msg.textContent = ''; msg.className = 'output'; }
    const notice = scan.applied
      ? ''
      : 'Скан открыт из истории — выберите ученика в списке, и документ сразу добавится в галерею и портфолио.';
    ocrFillResult(scan, null, { notice });
    const hint = ocrEl('ocrMatchHint');
    if (hint) {
      hint.style.color = '';
      hint.textContent = scan.applied
        ? 'Скан уже добавлен в галерею и портфолио.'
        : 'Скан открыт из истории · выберите ученика в списке.';
    }
    renderOcrResults(results, scan);
    const pane = ocrEl('p-ocr');
    if (pane && pane.scrollIntoView) pane.scrollIntoView({ behavior: 'smooth', block: 'start' });
  } catch (e) {
    toast('Ошибка открытия скана: ' + e.message, 'err');
  }
}

async function deleteOcrScan(id) {
  if (!confirm('Удалить скан и результаты распознавания по нему?')) return;
  try {
    await api('/api/v1/ocr/scans/' + id, { method: 'DELETE' });
    toast('Скан удалён', 'ok');
    if (ocr.scanId === id) {
      ocrResetResult({ keepText: true });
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
  if (sel) sel.addEventListener('change', () => {
    ocr.pendingStudentId = null;
    if (ocr.applying || ocr.applied) return;
    if (sel.value) applyOcr();
  });
});
