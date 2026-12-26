/* eduquery — клиентская логика веб-интерфейса. */
'use strict';

const $ = (id) => document.getElementById(id);
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) =>
  ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

const state = {
  students: [],
  models: [],
  files: [],
  catalog: [],
  partials: [],
  downloads: [],
  activeModel: '',
  currentStudent: null,
  me: null,
  engine: null,
  allPerms: [],
  editUserId: null,
  stopDownloadId: null,
  partialsPrompted: false,
  setupDismissed: false,
  prevEngineRunning: false,
  prevDl: {},
  theme: localStorage.getItem('eq-theme') || 'dark',
  accent: localStorage.getItem('eq-accent') || '#7a9db8',
  columns: [],
  columnTemplates: [],
  editColumnId: null,
  simpleMode: false,
};

// ─────────────────────────────── Утилиты ───────────────────────────────

function toast(msg, kind = '') {
  const t = document.createElement('div');
  t.className = 'toast ' + kind;
  t.textContent = msg;
  $('toasts').appendChild(t);
  setTimeout(() => t.remove(), 4200);
}

async function api(path, opts = {}) {
  const o = Object.assign({ headers: {} }, opts);
  const isForm = typeof FormData !== 'undefined' && o.body instanceof FormData;
  if (o.body && typeof o.body !== 'string' && !isForm) {
    o.headers['Content-Type'] = 'application/json';
    o.body = JSON.stringify(o.body);
  }
  const r = await fetch(path, o);
  if (r.status === 401) {
    showLogin();
    throw new Error('сессия истекла');
  }
  const text = await r.text();
  let data = null;
  try { data = text ? JSON.parse(text) : null; } catch { data = { raw: text }; }
  if (!r.ok) throw new Error((data && data.error) || `HTTP ${r.status}`);
  // Долгие запросы к ИИ отвечают 200 + пробелы-«пульс», ошибка приходит в теле.
  if (data && typeof data === 'object' && data.error && Object.keys(data).length === 1) throw new Error(data.error);
  return data;
}

function fmtBytes(n) {
  n = Number(n) || 0;
  if (n < 1024) return n + ' Б';
  if (n < 1048576) return (n / 1024).toFixed(1) + ' КБ';
  if (n < 1073741824) return (n / 1048576).toFixed(1) + ' МБ';
  return (n / 1073741824).toFixed(2) + ' ГБ';
}

function pct(v) {
  if (v === null || v === undefined) return '—';
  return Math.round(v * 100) + '%';
}

function barClass(v) {
  if (v === null || v === undefined) return '';
  if (v >= 0.8) return 'g';
  if (v >= 0.5) return 'w';
  return 'r';
}

function fmtDate(s) {
  if (!s) return '—';
  return String(s).replace('T', ' ').slice(0, 16);
}

function busy(el, text = 'Генерация…') {
  el.innerHTML = '<div class="busy"><div class="spin"></div>' + esc(text) + '</div>';
}

function mdToHtml(src) {
  if (!src) return '';
  // Минимальный markdown-рендерер: заголовки, списки, блоки кода, inline-код, жирный.
  const blocks = [];
  let text = String(src).replace(/```(\w*)\n([\s\S]*?)```/g, (m, lang, code) => {
    blocks.push('<pre><code>' + esc(code) + '</code></pre>');
    return '@@BLOCK' + (blocks.length - 1) + '@@';
  });

  const lines = text.split('\n');
  let html = '';
  let inList = false;

  const inline = (s) => esc(s)
    .replace(/`([^`]+)`/g, '<code>$1</code>')
    .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
    .replace(/(^|\s)\*([^*\n]+)\*/g, '$1<em>$2</em>');

  const closeList = () => { if (inList) { html += '</ul>'; inList = false; } };

  for (const raw of lines) {
    const line = raw.trimEnd();
    if (/^@@BLOCK\d+@@$/.test(line.trim())) {
      closeList();
      html += blocks[+line.trim().match(/\d+/)[0]];
      continue;
    }
    if (!line.trim()) { closeList(); continue; }
    let m;
    if ((m = line.match(/^(#{1,6})\s+(.*)$/))) {
      closeList();
      const lvl = Math.min(3, m[1].length);
      html += `<h${lvl}>${inline(m[2])}</h${lvl}>`;
      continue;
    }
    if ((m = line.match(/^\s*[-*]\s+(.*)$/))) {
      if (!inList) { html += '<ul>'; inList = true; }
      html += `<li>${inline(m[1])}</li>`;
      continue;
    }
    if ((m = line.match(/^\s*(\d+)[.)]\s+(.*)$/))) {
      if (!inList) { html += '<ol>'; inList = true; }
      html += `<li>${inline(m[2])}</li>`;
      continue;
    }
    if ((m = line.match(/^>\s?(.*)$/))) {
      closeList();
      html += `<blockquote>${inline(m[1])}</blockquote>`;
      continue;
    }
    if (/^---+$/.test(line.trim())) { closeList(); html += '<hr>'; continue; }
    closeList();
    html += `<p>${inline(line)}</p>`;
  }
  closeList();
  return html;
}

function setOutput(el, text, loopDetected) {
  el.className = 'output md';
  el.innerHTML = mdToHtml(text);
  if (loopDetected) {
    el.insertAdjacentHTML('afterbegin',
      '<div class="notice">Модель ушла в повтор — генерация прервана. Попробуй другую модель или снизь температуру.</div>');
  }
}

// ─────────────────────────────── Вкладки ───────────────────────────────

const TABS = ['dashboard', 'students', 'ocr', 'stats', 'analyze', 'benchmarks', 'models', 'settings', 'users'];
const SIMPLE_HIDDEN_TABS = ['dashboard', 'stats', 'benchmarks', 'models', 'users'];
const SIMPLE_RECORD_KINDS = ['grade', 'portfolio'];

function can(perm) {
  const a = state.me && state.me.account;
  if (!a) return false;
  return a.role === 'admin' || (a.perms || []).includes(perm);
}

function isAdmin() {
  return !!(state.me && state.me.account && state.me.account.role === 'admin');
}

const TAB_PERM = { dashboard: 'view', students: 'view', ocr: 'import', stats: 'view', analyze: 'analyze', benchmarks: 'view', models: null, settings: null, users: 'users' };

function tabAllowed(t) {
  const need = TAB_PERM[t];
  return need === null || can(need);
}

function initSimpleMode() {
  const stored = localStorage.getItem('eq-simple');
  // Простой режим включён по умолчанию для всех — обычному пользователю не нужны
  // бенчмарки, модели, питание и сложная статистика. Полный режим включается кнопкой.
  state.simpleMode = stored === null ? true : stored === '1';
  applySimpleMode();
}

function applySimpleMode() {
  document.body.classList.toggle('simple', !!state.simpleMode);
  const btn = $('simpleToggle');
  if (btn) btn.textContent = state.simpleMode ? 'Полный режим' : 'Простой режим';
  const cb = $('setSimple');
  if (cb) cb.checked = !!state.simpleMode;
  const kindSel = $('rcKind');
  if (kindSel) {
    let changed = false;
    Array.from(kindSel.options).forEach((opt) => {
      const simpleHidden = state.simpleMode && !SIMPLE_RECORD_KINDS.includes(opt.value);
      opt.hidden = simpleHidden;
      opt.disabled = simpleHidden;
    });
    if (state.simpleMode && !SIMPLE_RECORD_KINDS.includes(kindSel.value)) {
      kindSel.value = 'grade';
      changed = true;
    }
    if (changed && typeof rcKindChanged === 'function') rcKindChanged();
  }
}

function toggleSimple(value) {
  state.simpleMode = value === undefined ? !state.simpleMode : !!value;
  localStorage.setItem('eq-simple', state.simpleMode ? '1' : '0');
  applySimpleMode();
  applyPerms();
  const active = document.querySelector('.ntb.a');
  const cur = active && active.dataset.tab;
  if (state.simpleMode && cur && SIMPLE_HIDDEN_TABS.includes(cur)) {
    const first = TABS.find((t) => tabAllowed(t) && !SIMPLE_HIDDEN_TABS.includes(t) && t !== 'users');
    if (first) tab(first);
  } else if (cur === 'students') {
    loadStudents();
  } else if (cur === 'analyze') {
    loadStudents();
  }
}

function applyPerms() {
  document.querySelectorAll('.ntb').forEach((b) => {
    const t = b.dataset.tab;
    const hiddenSimple = state.simpleMode && SIMPLE_HIDDEN_TABS.includes(t);
    b.style.display = tabAllowed(t) && !hiddenSimple ? '' : 'none';
  });
  document.querySelectorAll('[data-perm]').forEach((el) => {
    const hiddenSimple = state.simpleMode && el.classList.contains('adv-only');
    el.style.display = can(el.dataset.perm) && !hiddenSimple ? '' : 'none';
  });
}

function tab(name) {
  if (!tabAllowed(name)) { toast('Нет прав для этого раздела', 'err'); return; }
  document.querySelectorAll('.ntb').forEach((b) =>
    b.classList.toggle('a', b.dataset.tab === name));
  const activeBtn = document.querySelector(`.ntb[data-tab="${name}"]`);
  const navTabs = activeBtn && activeBtn.parentElement;
  if (activeBtn && navTabs && navTabs.scrollWidth > navTabs.clientWidth) {
    const left = activeBtn.offsetLeft - (navTabs.clientWidth - activeBtn.offsetWidth) / 2;
    navTabs.scrollTo({ left: Math.max(0, left), behavior: 'smooth' });
  }
  TABS.forEach((t) => {
    $('p-' + t).style.display = t === name ? '' : 'none';
  });
  if (name === 'dashboard') loadOverview();
  if (name === 'students') loadStudents();
  if (name === 'ocr') { loadStudents(); loadOcr(); }
  if (name === 'stats') loadStats();
  if (name === 'analyze') { loadStudents(); syncStudentSelects(); }
  if (name === 'benchmarks') { loadStudents(); loadBench(); }
  if (name === 'models') { loadModels(); loadEngine(); }
  if (name === 'settings') {
    loadParams();
    loadCharacteristicExample();
    if (can('models')) { loadUsageStats(); loadOcrStats(); }
  }
  if (name === 'users') loadUsers();
}

// ─────────────────────────────── Тема ───────────────────────────────

const ACCENT_PRESETS = [
  { name: 'Стальной синий', color: '#7a9db8' },
  { name: 'Мятный', color: '#aae5a4' },
  { name: 'Зелёный', color: '#6ba76b' },
  { name: 'Небесный', color: '#5b8fb9' },
  { name: 'Синий', color: '#2a78d6' },
  { name: 'Индиго', color: '#6366f1' },
  { name: 'Фиолетовый', color: '#8b5cf6' },
  { name: 'Бирюзовый', color: '#149e9e' },
  { name: 'Янтарный', color: '#c28a2c' },
  { name: 'Оранжевый', color: '#d9773a' },
  { name: 'Красный', color: '#c45a5a' },
  { name: 'Розовый', color: '#c25a8a' },
];

function renderAccentSwatches() {
  const box = $('accentSwatches');
  if (!box) return;
  box.innerHTML = ACCENT_PRESETS.map((p) =>
    `<button type="button" class="accent-swatch" data-color="${esc(p.color)}" title="${esc(p.name)}" aria-label="${esc(p.name)}" style="background:${esc(p.color)}" onclick="applyAccent('${esc(p.color)}')"></button>`).join('');
  updateAccentSwatches();
}

function updateAccentSwatches() {
  const cur = String(state.accent || '').toLowerCase();
  document.querySelectorAll('.accent-swatch').forEach((el) => {
    el.classList.toggle('active', String(el.dataset.color || '').toLowerCase() === cur);
  });
}

function applyAccent(hex) {
  if (!/^#[0-9a-fA-F]{3,8}$/.test(hex)) return;
  document.documentElement.style.setProperty('--accent', hex);
  localStorage.setItem('eq-accent', hex);
  state.accent = hex;
  const p = $('acPick'); if (p) p.value = hex;
  updateAccentSwatches();
}

function setTheme(t) {
  document.documentElement.dataset.theme = t;
  localStorage.setItem('eq-theme', t);
  state.theme = t;
  const s = $('themeSel'); if (s) s.value = t;
}

function cycleTheme() {
  const cs = ['dark', 'light', 'black'];
  setTheme(cs[(cs.indexOf(state.theme) + 1) % cs.length]);
}

// ─────────────────────────────── Авторизация ───────────────────────────────

function showLogin() {
  $('login').style.display = '';
  $('app').style.display = 'none';
}

async function doLogin() {
  const u = $('iUser').value.trim();
  const p = $('iPass').value;
  $('loginHint').textContent = '';
  try {
    const r = await api('/api/v1/login', { method: 'POST', body: { username: u, password: p } });
    localStorage.setItem('eq-token', r.token);
    $('iPass').value = '';
    await boot();
  } catch (e) {
    $('loginHint').textContent = e.message || 'ошибка входа';
  }
}

async function doLogout() {
  try { await api('/api/v1/logout', { method: 'POST' }); } catch { /* уже вышли */ }
  localStorage.removeItem('eq-token');
  showLogin();
}

async function boot() {
  const me = await api('/api/v1/me');
  state.me = me;
  $('login').style.display = 'none';
  $('app').style.display = '';
  state.activeModel = me.active_model || '';
  updateActiveLabel();
  renderMeBox();
  initSimpleMode();
  applyPerms();

  const visible = TABS.filter((t) => tabAllowed(t) && !(state.simpleMode && SIMPLE_HIDDEN_TABS.includes(t)) && t !== 'users');
  const fallback = TABS.filter((t) => tabAllowed(t) && t !== 'users');
  const first = visible[0] || fallback[0];
  const startTab = state.simpleMode ? (first || 'students') : (can('view') ? 'dashboard' : (first || 'models'));
  tab(startTab);
  if (can('view') && startTab === 'dashboard') await loadOverview();
  await loadCatalog();

  // Первый запуск: движок llama.cpp ещё не установлен.
  await pollJobs();
  if (state.engine && !state.engine.installed && !state.setupDismissed) {
    if (can('models')) openSetup();
    else toast('Движок ИИ не установлен — обратитесь к администратору', 'err');
  } else {
    maybeOfferPartials();
  }
}

function renderMeBox() {
  const me = state.me;
  if (!me || !me.account) { $('meBox').textContent = ''; return; }
  const a = me.account;
  let t = me.anonymous ? '' : a.username;
  if (a.daily_limit > 0) t += ` · ИИ ${me.usage.day}/${a.daily_limit} за сутки`;
  else if (a.hourly_limit > 0) t += ` · ИИ ${me.usage.hour}/${a.hourly_limit} в час`;
  $('meBox').textContent = t;
  $('meBox').style.display = me.anonymous ? 'none' : '';
}

function updateActiveLabel() {
  const el = $('activeModel');
  el.textContent = state.activeModel
    ? (state.activeModel.split('/').pop().replace(/\.gguf$/, '') || '—')
    : 'не выбрана';
  el.style.color = state.activeModel ? 'var(--accent)' : 'var(--bad)';
}

// ─────────────────────────────── Обзор ───────────────────────────────

async function loadOverview() {
  try {
    const o = await api('/api/v1/overview');
    $('ovCards').innerHTML = [
      ['Учеников', o.students, 'в потоке'],
      ['Учебных записей', o.activities, 'работы, оценки, занятия'],
      ['Средний результат', pct(o.avg_ratio), 'за работы'],
      ['Средняя оценка', o.avg_grade != null ? (Math.round(o.avg_grade * 100) / 100).toString().replace('.', ',') : '—', 'по 5-балльной шкале'],
      ['Пропущено уроков', o.absences, `без уважительной причины: ${o.absences_unexcused}`],
      ['Портфолио', o.portfolio, 'достижений и грамот'],
      ['Поведение', `${o.praises} / ${o.remarks}`, 'поощрений / замечаний'],
      ['Питание', o.meals ? Math.round((o.meals_eaten / o.meals) * 100) + '%' : '—', 'дней, когда питались'],
    ].map(([k, v, s]) => `<div class="card"><div class="k">${k}</div><div class="v">${v}</div><div class="s">${s}</div></div>`).join('');

    $('ovGroups').innerHTML = o.top_groups.length ? `<table><thead><tr><th>Класс</th><th class="num">Чел.</th><th class="num">Результат</th><th style="width:120px"></th></tr></thead><tbody>` +
      o.top_groups.map((g) => `<tr>
        <td>${esc(g.group_name)}</td>
        <td class="num">${g.students}</td>
        <td class="num">${pct(g.avg_ratio)}</td>
        <td><div class="bar"><i class="${barClass(g.avg_ratio)}" style="width:${Math.round((g.avg_ratio || 0) * 100)}%"></i></div></td>
      </tr>`).join('') + '</tbody></table>' : '<div class="empty">Нет данных.</div>';

    $('ovKinds').innerHTML = o.kind_breakdown.length ? `<table><thead><tr><th>Тип</th><th class="num">Кол-во</th><th class="num">Результат</th></tr></thead><tbody>` +
      o.kind_breakdown.map((k) => `<tr>
        <td>${esc(kindLabel(k.kind))}</td>
        <td class="num">${k.count}</td>
        <td class="num">${pct(k.avg_ratio)}</td>
      </tr>`).join('') + '</tbody></table>' : '<div class="empty">Нет данных.</div>';
  } catch (e) {
    toast('Не удалось загрузить обзор: ' + e.message, 'err');
  }
}

function kindLabel(k) {
  return ({
    task: 'Домашние работы',
    quiz: 'Контрольные',
    submission: 'Проекты',
    attendance: 'Занятия',
    grade: 'Оценки',
    absence: 'Пропуски',
    portfolio: 'Портфолио',
    behavior: 'Поведение',
    meal: 'Питание',
  })[k] || k;
}

async function seedDemo() {
  if (!confirm('Перезаписать текущие данные демонстрационным набором?')) return;
  try {
    const r = await api('/api/v1/seed', { method: 'POST' });
    toast(`Сгенерировано активностей: ${r.activities}`, 'ok');
    loadOverview();
    loadStudents();
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

// ─────────────────────────────── Ученики ───────────────────────────────

async function loadStudents() {
  const q = encodeURIComponent($('qStudents').value);
  const g = encodeURIComponent($('fGroup').value);
  const s = encodeURIComponent($('fSort').value);
  try {
    const [r, colRes] = await Promise.all([
      api(`/api/v1/students?q=${q}&group=${g}&sort=${s}`),
      api('/api/v1/columns').catch(() => null),
    ]);
    state.students = r.students || [];
    if (colRes && Array.isArray(colRes.columns)) {
      state.columns = colRes.columns;
      state.columnTemplates = colRes.templates || [];
    }

    // Классы для фильтра (загружаем один раз и кешируем опции).
    if (!$('fGroup').dataset.loaded) {
      const gr = await api('/api/v1/groups');
      const sel = $('fGroup');
      gr.groups.forEach((x) => {
        const o = document.createElement('option');
        o.value = x; o.textContent = x;
        sel.appendChild(o);
      });
      sel.dataset.loaded = '1';
    }

    const simple = !!state.simpleMode;
    const summaryEl = $('studentsSummary');
    if (summaryEl) {
      if (simple && state.students.length) {
        const grades = state.students.map((s) => s.avg_grade).filter((v) => v != null);
        const avg = grades.length ? grades.reduce((a, b) => a + b, 0) / grades.length : null;
        const portfolio = state.students.reduce((a, s) => a + (s.portfolio || 0), 0);
        summaryEl.innerHTML = [
          ['Учеников', state.students.length, 'в базе'],
          ['Средний балл', avg != null ? (Math.round(avg * 100) / 100).toString().replace('.', ',') : '—', 'по 5-балльной шкале'],
          ['Портфолио', portfolio, 'грамот и достижений'],
        ].map(([k, v, sub]) => `<div class="card"><div class="k">${k}</div><div class="v">${v}</div><div class="s">${sub}</div></div>`).join('');
      } else {
        summaryEl.innerHTML = '';
      }
    }
    const customCols = (state.columns || []).filter((c) => c.show_in_table);
    if (!state.students.length) {
      $('studentsList').innerHTML = `<div class="empty">${simple
        ? 'Ученики не найдены. Нажмите «Добавить ученика», чтобы создать первого.'
        : 'Ученики не найдены. Сгенерируйте демо-данные или импортируйте файл.'}</div>`;
    } else if (simple) {
      $('studentsList').innerHTML = `<div class="list table-wrap"><table>
        <thead><tr>
          <th>Ученик</th><th>Класс</th>
          <th class="num" title="Средний балл по выставленным оценкам">Ср. балл</th>
          <th class="num">Портфолио</th><th></th>
        </tr></thead><tbody>` +
        state.students.map((s) => `<tr>
          <td><b>${esc(s.full_name)}</b><br><span class="mono">${esc(s.external_id)}</span></td>
          <td>${esc(s.group_name) || '—'}${subjectGroupsInline(s)}</td>
          <td class="num"><b>${s.avg_grade != null ? (Math.round(s.avg_grade * 10) / 10).toString().replace('.', ',') : '—'}</b></td>
          <td class="num">${s.portfolio}</td>
          <td style="text-align:right;white-space:nowrap">
            ${can('import') ? `<button class="b b-sm b-p" onclick="openRecord(${s.id}, 'grade')" title="Поставить оценку">Оценка</button>` : ''}
            <button class="b b-sm" onclick="openStudent(${s.id})">Открыть</button>
          </td>
        </tr>`).join('') + '</tbody></table></div>';
    } else {
      $('studentsList').innerHTML = `<div class="list table-wrap"><table>
        <thead><tr>
          <th>Ученик</th><th>Класс</th><th>Школа</th>
          <th class="num" title="Средний балл по выставленным оценкам">Ср. балл</th><th class="num">Результат</th>
          <th class="num" title="Пропущено уроков (без уважительной причины)">Пропуски</th>
          <th class="num">Портфолио</th><th class="num" title="Замечания и нарушения">Замечания</th>
          <th class="num" title="Доля дней, когда питался">Питание</th>
          ${customCols.map((c) => `<th title="${esc(c.key)}">${esc(c.title)}</th>`).join('')}
          <th>Семья</th><th>Последняя</th><th></th>
        </tr></thead><tbody>` +
        state.students.map((s) => `<tr>
          <td><b>${esc(s.full_name)}</b><br><span class="mono">${esc(s.external_id)}</span></td>
          <td>${esc(s.group_name) || '—'}${subjectGroupsInline(s)}</td>
          <td class="family-cell" title="${esc(s.school || '')}">${esc(s.school || '—')}</td>
          <td class="num">${s.avg_grade != null ? (Math.round(s.avg_grade * 10) / 10).toString().replace('.', ',') : '—'}</td>
          <td class="num">${pct(s.avg_ratio)}</td>
          <td class="num">${s.absences}${s.absences_unexcused ? ` <span class="muted">(${s.absences_unexcused})</span>` : ''}</td>
          <td class="num">${s.portfolio}</td>
          <td class="num">${s.remarks}</td>
          <td class="num">${s.meals ? Math.round((s.meals_eaten / s.meals) * 100) + '%' : '—'}</td>
          ${customCols.map((c) => {
            const v = (s.custom && s.custom[c.key]) || '';
            return `<td class="custom-cell" title="${esc(v)}">${esc(v || '—')}</td>`;
          }).join('')}
          <td class="family-cell" title="${esc([s.birth_date, s.address, s.family].filter(Boolean).join(' · '))}">${esc(s.family || '—')}</td>
          <td class="muted">${esc(fmtDate(s.last_activity))}</td>
          <td style="text-align:right;white-space:nowrap">
            ${can('import') ? `<button class="b b-sm" onclick="openRecord(${s.id}, 'grade')" title="Поставить оценку">Оценка</button>` : ''}
            <button class="b b-sm" onclick="openStudent(${s.id})">Открыть</button>
            ${can('analyze') ? `<button class="b b-sm b-p" onclick="quickAnalyze(${s.id})">ИИ</button>` : ''}
          </td>
        </tr>`).join('') + '</tbody></table></div>';
    }
    syncStudentSelects();
    if (typeof syncOcrColumns === 'function') syncOcrColumns();
  } catch (e) {
    toast('Ошибка загрузки учеников: ' + e.message, 'err');
  }
}

function subjectGroupsText(groups) {
  return (groups || [])
    .filter((g) => g && String(g.subject || '').trim() && String(g.group_name || '').trim())
    .map((g) => `${g.subject}: ${g.group_name}`)
    .join('; ');
}

function subjectGroupsInline(s) {
  const text = subjectGroupsText(s.subject_groups);
  return text ? `<br><span class="muted sg-inline">${esc(text)}</span>` : '';
}

function syncStudentSelects() {
  const opts = state.students.map((s) =>
    `<option value="${s.id}">${esc(s.full_name)} (${esc(s.group_name || s.external_id)})</option>`).join('');
  ['anStudent', 'anA', 'anB', 'fqStudent', 'chStudent', 'bmStudent'].forEach((id) => {
    const el = $(id);
    if (!el) return;
    const cur = el.value;
    el.innerHTML = opts;
    if (cur && state.students.some((s) => String(s.id) === cur)) el.value = cur;
  });
  const ocrSel = $('ocrStudent');
  if (ocrSel) {
    const cur = ocrSel.value;
    ocrSel.innerHTML = '<option value="">— выберите ученика —</option>' + opts;
    if (cur && state.students.some((s) => String(s.id) === cur)) ocrSel.value = cur;
  }
  // Для сравнения по умолчанию — разные ученики.
  const a = $('anA'), b = $('anB');
  if (a && b && state.students.length > 1) {
    if (!a.value) a.value = state.students[0].id;
    if (!b.value || b.value === a.value) b.value = state.students[1].id;
  }
  if (typeof onStudentSelectsSynced === 'function') onStudentSelectsSynced();
}

async function openStudent(id) {
  try {
    const d = await api('/api/v1/students/' + id);
    const s = d.summary;
    state.currentStudent = d;
    $('sdTitle').innerHTML = `${esc(s.full_name)} <span class="muted">${esc(s.external_id)}${s.group_name ? ' · ' + esc(s.group_name) : ''}</span>`;

    const maxRatio = Math.max(...d.timeline.map((t) => t.count), 1);
    const spark = d.timeline.length ? `<div class="spark">` + d.timeline.map((t) =>
      `<div style="height:${Math.round((t.count / maxRatio) * 100)}%" title="${esc(t.period)}: ${t.count}"><span>${esc(t.period.slice(5))}</span></div>`).join('') + `</div>` : '';

    const simple = !!state.simpleMode;
    let html = '';
    if (simple) {
      const docsCount = (d.documents || []).length;
      html += `<div class="cards">
        <div class="card"><div class="k">Средний балл</div><div class="v">${s.avg_grade != null ? (Math.round(s.avg_grade * 100) / 100).toString().replace('.', ',') : '—'}</div><div class="s">по 5-балльной шкале</div></div>
        <div class="card"><div class="k">Портфолио</div><div class="v">${s.portfolio}</div><div class="s">грамот и достижений</div></div>
        <div class="card"><div class="k">Документы</div><div class="v">${docsCount}</div><div class="s">фото в галерее</div></div>
      </div>`;
    } else {
      html += `<div class="cards">
        <div class="card"><div class="k">Средняя оценка</div><div class="v">${s.avg_grade != null ? (Math.round(s.avg_grade * 100) / 100).toString().replace('.', ',') : '—'}</div></div>
        <div class="card"><div class="k">Результат за работы</div><div class="v">${pct(s.avg_ratio)}</div></div>
        <div class="card"><div class="k">Пропущено уроков</div><div class="v">${s.absences}</div><div class="s">без уважительной причины: ${s.absences_unexcused}</div></div>
        <div class="card"><div class="k">Портфолио</div><div class="v">${s.portfolio}</div></div>
        <div class="card"><div class="k">Поощрений / замечаний</div><div class="v">${s.praises} / ${s.remarks}</div></div>
        <div class="card"><div class="k">Время на работы</div><div class="v">${s.total_minutes != null ? Math.round(s.total_minutes / 60) + ' ч' : '—'}</div></div>
      </div>`;
    }

    const famRows = [];
    if (s.group_name) famRows.push(['Класс', s.group_name]);
    const sgText = subjectGroupsText(s.subject_groups);
    if (sgText) famRows.push(['Группы по предметам', sgText]);
    if (s.school) famRows.push(['Школа', s.school]);
    if (s.birth_date) famRows.push(['Дата рождения', s.birth_date]);
    if (s.address) famRows.push(['Адрес', s.address]);
    if (s.family) famRows.push(['Семья и быт', s.family]);
    html += `<div class="sec"><div class="sec-t" style="display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap">
      <span>Профиль, семья и быт</span>${can('import') ? `<button class="b b-sm" onclick="openProfile(${s.id})">Заполнить профиль и семью</button>` : ''}</div>`;
    html += famRows.length
      ? `<dl class="kv family-kv">` + famRows.map(([k, v]) => `<dt>${esc(k)}</dt><dd>${esc(v)}</dd>`).join('') + '</dl>'
      : '<div class="muted">Сведения не заполнены. Добавьте школу, дату рождения, адрес и информацию о семье.</div>';
    if (!s.family || !s.family.trim()) {
      html += `<div class="notice" style="margin-top:8px">Семья не заполнена. Укажите родителей, братьев и сестёр, условия воспитания — эти данные попадут в официальную характеристику.</div>`;
    }
    html += '</div>';

    const customRows = Object.entries(s.custom || {}).filter(([, v]) => v && String(v).trim());
    if (customRows.length) {
      const titles = s.custom_titles || {};
      html += `<div class="sec"><div class="sec-t">Дополнительные сведения</div><dl class="kv family-kv">` +
        customRows.map(([k, v]) => `<dt>${esc(titles[k] || k)}</dt><dd>${esc(v)}</dd>`).join('') + '</dl></div>';
    }

    if (!simple) {
      if (d.strengths.length) {
        html += `<div class="sec"><div class="sec-t">Сильные стороны</div><ul>` +
          d.strengths.map((s) => `<li>${esc(s)}</li>`).join('') + '</ul></div>';
      }
      if (d.weaknesses.length) {
        html += `<div class="sec"><div class="sec-t">Зоны внимания</div><ul>` +
          d.weaknesses.map((s) => `<li>${esc(s)}</li>`).join('') + '</ul></div>';
      }

      if (d.by_subject.length) {
        html += `<div class="sec"><div class="sec-t">По предметам</div><table><thead><tr>
          <th>Предмет</th><th class="num">Работ</th><th class="num">Результат</th><th class="num">Время</th><th style="width:110px"></th>
          </tr></thead><tbody>` + d.by_subject.map((s) => `<tr>
            <td>${esc(s.subject)}</td>
            <td class="num">${s.count}</td>
            <td class="num">${pct(s.avg_ratio)}</td>
            <td class="num">${s.total_minutes != null ? Math.round(s.total_minutes) + ' мин' : '—'}</td>
            <td><div class="bar"><i class="${barClass(s.avg_ratio)}" style="width:${Math.round((s.avg_ratio || 0) * 100)}%"></i></div></td>
          </tr>`).join('') + '</tbody></table></div>';
      }

      if (d.timeline.length) {
        html += `<div class="sec"><div class="sec-t">Динамика по месяцам</div>` + spark + `
          <table style="margin-top:20px"><thead><tr><th>Месяц</th><th class="num">Активностей</th><th class="num">Результат</th></tr></thead><tbody>` +
          d.timeline.map((t) => `<tr><td>${esc(t.period)}</td><td class="num">${t.count}</td><td class="num">${pct(t.avg_ratio)}</td></tr>`).join('') +
          '</tbody></table></div>';
      }

      if (d.recent.length) {
        html += `<div class="sec"><div class="sec-t">Последние работы</div><table><thead><tr>
          <th>Дата</th><th>Тип</th><th>Работа</th><th>Предмет</th><th class="num">Баллы</th><th>Статус</th>
          </tr></thead><tbody>` + d.recent.slice(0, 30).map((a) => `<tr>
            <td class="muted">${esc(fmtDate(a.occurred_at))}</td>
            <td class="muted">${esc(kindLabel(a.kind))}</td>
            <td>${esc(a.title)}</td>
            <td>${esc(a.subject)}</td>
            <td class="num">${a.score != null && a.max_score ? a.score + '/' + a.max_score : '—'}</td>
            <td>${statusTag(a.status)}</td>
          </tr>`).join('') + '</tbody></table></div>';
      }
    }

    html += studentExtras(d);

    html += `<div class="sec" style="display:flex;gap:8px;flex-wrap:wrap">
      ${can('analyze') ? `${simple ? '' : `<button class="b b-p" onclick="analyzeStudent(${s.id})">Полный разбор (ИИ)</button>`}
      <button class="b ${simple ? 'b-p' : ''}" onclick="characteristicFor(${s.id})">Официальная характеристика</button>
      ${simple ? '' : `<button class="b" onclick="askAbout(${s.id})">Задать вопрос</button>`}` : ''}
      ${can('import') ? `<button class="b" onclick="openProfile(${s.id})">Изменить профиль</button>` : ''}
    </div>`;

    $('sdBody').innerHTML = html;
    $('mStudent').classList.add('on');
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

function statusTag(s) {
  const map = {
    done: ['tag-ok', 'выполнено вовремя'],
    late: ['tag-w', 'с опозданием'],
    missing: ['tag-r', 'не выполнено'],
    submitted: ['tag-ok', 'сдано'],
    excused: ['tag-ok', 'уважительная'],
    unexcused: ['tag-r', 'без уваж. причины'],
    ate: ['tag-ok', 'питался'],
    skipped: ['tag-w', 'не питался'],
  };
  const [cls, label] = map[s] || ['tag-a', s || '—'];
  return `<span class="tag ${cls}">${esc(label)}</span>`;
}

function closeStudent() {
  $('mStudent').classList.remove('on');
}

function openStudentDocument(scanId) {
  if (typeof tabAllowed === 'function' && tabAllowed('ocr')) {
    closeStudent();
    tab('ocr');
    if (typeof openOcrScan === 'function') openOcrScan(scanId);
  } else {
    window.open('/api/v1/ocr/scans/' + scanId + '/image', '_blank', 'noopener');
  }
}

// ─────────────────────────────── Профиль ученика ───────────────────────────────

let profileStudentId = null;

function parseFamilyFields(text) {
  const out = { mother: '', father: '', siblings: '', living: '', extra: '' };
  const rest = [];
  for (const raw of String(text || '').split(/\r?\n/)) {
    const line = raw.trim();
    if (!line) continue;
    const m = line.match(/^(Мать|Отец|Братья и сёстры|Условия воспитания и быта)\s*:\s*(.*)$/i);
    if (!m) { rest.push(line); continue; }
    const key = m[1].toLowerCase();
    if (key === 'мать') out.mother = m[2].trim();
    else if (key === 'отец') out.father = m[2].trim();
    else if (key.startsWith('братья')) out.siblings = m[2].trim();
    else out.living = m[2].trim();
  }
  out.extra = rest.join('\n');
  return out;
}

function composeFamilyFields() {
  const lines = [];
  const add = (label, id) => {
    const el = $(id);
    const v = el ? el.value.trim() : '';
    if (v) lines.push(`${label}: ${v}`);
  };
  add('Мать', 'pfMother');
  add('Отец', 'pfFather');
  add('Братья и сёстры', 'pfSiblings');
  add('Условия воспитания и быта', 'pfLiving');
  const extra = ($('pfFamily') && $('pfFamily').value.trim()) || '';
  if (extra) lines.push(extra);
  return lines.join('\n');
}

async function openProfile(id) {
  const sid = id || (state.currentStudent && state.currentStudent.summary.id);
  if (!sid) { toast('Сначала откройте ученика', 'err'); return; }
  try {
    const d = await api('/api/v1/students/' + sid);
    const s = d.summary;
    profileStudentId = s.id;
    if (!state.columns.length) {
      try {
        const c = await api('/api/v1/columns');
        state.columns = c.columns || [];
        state.columnTemplates = c.templates || [];
      } catch { /* столбцы необязательны для профиля */ }
    }
    $('pfName').value = s.full_name || '';
    $('pfGroup').value = s.group_name || '';
    $('pfSchool').value = s.school || '';
    $('pfGrade').value = s.grade != null ? s.grade : '';
    $('pfBirth').value = s.birth_date || '';
    $('pfEmail').value = s.email || '';
    $('pfAddress').value = s.address || '';
    const fam = parseFamilyFields(s.family || '');
    $('pfMother').value = fam.mother;
    $('pfFather').value = fam.father;
    $('pfSiblings').value = fam.siblings;
    $('pfLiving').value = fam.living;
    $('pfFamily').value = fam.extra;
    renderProfileSubjectGroups(s.subject_groups || []);
    renderProfileCustom(s.custom || {});
    const delBtn = $('pfDeleteBtn');
    if (delBtn) delBtn.style.display = can('import') ? '' : 'none';
    $('pfMsg').textContent = '';
    $('mProfile').classList.add('on');
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

function closeProfile() { $('mProfile').classList.remove('on'); }

function renderProfileSubjectGroups(groups) {
  const box = $('pfSubjectGroups');
  if (!box) return;
  box.innerHTML = '';
  (groups || []).forEach((g) => addProfileSubjectGroup(g.subject || '', g.group_name || ''));
}

function addProfileSubjectGroup(subject, group) {
  const box = $('pfSubjectGroups');
  if (!box) return;
  const row = document.createElement('div');
  row.className = 'sg-row pf-sg-row';
  row.innerHTML = `<input class="pf-sg-subject" placeholder="Предмет (например, Английский язык)" value="${esc(subject || '')}">
    <input class="pf-sg-group" placeholder="Группа (например, Группа 1)" value="${esc(group || '')}">
    <button class="b b-sm b-r" type="button" title="Удалить группу" onclick="this.closest('.pf-sg-row').remove()">×</button>`;
  box.appendChild(row);
}

function collectProfileSubjectGroups() {
  const out = [];
  document.querySelectorAll('#pfSubjectGroups .pf-sg-row').forEach((row) => {
    const subject = (row.querySelector('.pf-sg-subject')?.value || '').trim();
    const group_name = (row.querySelector('.pf-sg-group')?.value || '').trim();
    if (subject && group_name) out.push({ subject, group_name });
  });
  return out;
}

function openNewStudent() {
  if (!can('import')) { toast('Нет прав для добавления учеников', 'err'); return; }
  ['nsName', 'nsGroup', 'nsSchool', 'nsGrade', 'nsEmail', 'nsExternal'].forEach((id) => {
    const el = $(id);
    if (el) el.value = '';
  });
  const msg = $('nsMsg');
  if (msg) { msg.textContent = ''; msg.className = 'output'; }
  $('mNewStudent').classList.add('on');
  const nameEl = $('nsName');
  if (nameEl) nameEl.focus();
}

function closeNewStudent() { $('mNewStudent').classList.remove('on'); }

async function createStudent() {
  const full_name = $('nsName').value.trim();
  if (!full_name) {
    $('nsMsg').className = 'output';
    $('nsMsg').innerHTML = '<span style="color:var(--bad)">Введите ФИО ученика</span>';
    $('nsName').focus();
    return;
  }
  const body = {
    full_name,
    group_name: $('nsGroup').value.trim(),
    school: $('nsSchool').value.trim(),
    email: $('nsEmail').value.trim(),
  };
  const ext = $('nsExternal').value.trim();
  if (ext) body.external_id = ext;
  const g = Math.round(+$('nsGrade').value || 0);
  if (g >= 1 && g <= 11) body.grade = g;
  try {
    const r = await api('/api/v1/students', { method: 'POST', body });
    closeNewStudent();
    toast('Ученик создан', 'ok');
    await loadStudents();
    if (r && r.id) openStudent(r.id);
  } catch (e) {
    $('nsMsg').className = 'output';
    $('nsMsg').innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
  }
}

async function deleteCurrentStudent() {
  if (!profileStudentId) return;
  const name = $('pfName') ? $('pfName').value.trim() : '';
  if (!confirm(`Удалить ученика${name ? ' «' + name + '»' : ''} вместе со всеми его оценками, записями и портфолио? Это действие нельзя отменить.`)) return;
  try {
    await api('/api/v1/students/' + profileStudentId, { method: 'DELETE' });
    const id = profileStudentId;
    closeProfile();
    if (state.currentStudent && state.currentStudent.summary.id === id) closeStudent();
    toast('Ученик удалён', 'ok');
    await loadStudents();
    loadOverview();
  } catch (e) {
    $('pfMsg').className = 'output';
    $('pfMsg').innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
  }
}

function renderProfileCustom(values) {
  const box = $('pfCustom');
  if (!box) return;
  const cols = state.columns || [];
  if (!cols.length) { box.innerHTML = ''; return; }
  box.innerHTML = `<div class="sec-t" style="margin-top:4px">Дополнительные сведения</div><div class="form-grid">` +
    cols.map((c) => {
      const val = values[c.key] || '';
      const attrs = `data-col-key="${esc(c.key)}"`;
      let input;
      if (c.kind === 'select') {
        const opts = (c.options || []).slice();
        if (val && !opts.includes(val)) opts.push(val);
        input = `<select ${attrs}>` + (val ? '' : '<option value="">— не указано —</option>') +
          opts.map((o) => `<option value="${esc(o)}" ${o === val ? 'selected' : ''}>${esc(o)}</option>`).join('') + '</select>';
      } else if (c.kind === 'date') {
        input = `<input type="date" ${attrs} value="${esc(val)}">`;
      } else if (c.kind === 'number') {
        input = `<input type="number" step="any" ${attrs} value="${esc(val)}">`;
      } else {
        input = `<input ${attrs} value="${esc(val)}">`;
      }
      return `<div class="fg"><label>${esc(c.title)}</label>${input}</div>`;
    }).join('') + '</div>';
}

async function saveProfile() {
  if (!profileStudentId) return;
  const custom = {};
  document.querySelectorAll('#pfCustom [data-col-key]').forEach((el) => {
    custom[el.dataset.colKey] = el.value.trim();
  });
  const body = {
    full_name: $('pfName').value.trim(),
    group_name: $('pfGroup').value.trim(),
    school: $('pfSchool').value.trim(),
    email: $('pfEmail').value.trim(),
    birth_date: $('pfBirth').value.trim(),
    address: $('pfAddress').value.trim(),
    family: composeFamilyFields(),
    custom,
    subject_groups: collectProfileSubjectGroups(),
  };
  const g = Math.round(+$('pfGrade').value || 0);
  if (g >= 1 && g <= 11) body.grade = g;
  try {
    await api(`/api/v1/students/${profileStudentId}/profile`, { method: 'POST', body });
    closeProfile();
    toast('Профиль сохранён', 'ok');
    await loadStudents();
    await openStudent(profileStudentId);
  } catch (e) {
    $('pfMsg').className = 'output';
    $('pfMsg').innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
  }
}

async function copyOutput(id) {
  const el = $(id);
  const text = (el && (el.innerText || el.textContent)) || '';
  if (!text.trim()) { toast('Пока нечего копировать', 'err'); return; }
  try {
    await navigator.clipboard.writeText(text);
    toast('Текст скопирован', 'ok');
  } catch {
    try {
      const r = document.createRange();
      r.selectNodeContents(el);
      const sel = window.getSelection();
      sel.removeAllRanges();
      sel.addRange(r);
      document.execCommand('copy');
      sel.removeAllRanges();
      toast('Текст скопирован', 'ok');
    } catch {
      toast('Не удалось скопировать — выделите текст вручную', 'err');
    }
  }
}

// ─────────────────────────────── Импорт ───────────────────────────────

async function importFile(input) {
  const files = Array.from(input.files || []);
  if (!files.length) return;
  const replace = $('importReplace').checked;
  if (replace && !confirm('Все текущие данные (ученики, активности, история анализов) будут удалены и заменены содержимым файлов. Продолжить?')) {
    input.value = '';
    return;
  }
  const out = $('importResult');
  busy(out, 'Импорт…');
  let html = '';
  for (let i = 0; i < files.length; i++) {
    const f = files[i];
    try {
      const buf = await f.arrayBuffer();
      const head = new TextDecoder('utf-8', { fatal: false }).decode(buf.slice(0, 64)).trim();
      const isJson = f.name.toLowerCase().endsWith('.json') || head.startsWith('[');
      const mode = replace && i === 0 ? '?mode=replace' : '';
      const r = await api('/api/v1/import' + mode, {
        method: 'POST',
        headers: { 'Content-Type': isJson ? 'application/json' : 'text/csv' },
        body: buf,
      });
      html += `<div style="margin-bottom:8px"><b>${esc(f.name)}:</b> строк ${r.rows_read}, новых учеников ${r.students_created},
        обновлено ${r.students_updated}, записей добавлено ${r.activities_created}.` +
        (r.errors.length ? `<div style="color:var(--bad)">Ошибки (${r.errors.length}):<br>` +
          r.errors.slice(0, 10).map((e) => esc(e)).join('<br>') + '</div>' : '') + '</div>';
    } catch (e) {
      html += `<div style="margin-bottom:8px;color:var(--bad)"><b>${esc(f.name)}:</b> ${esc(e.message)}</div>`;
    }
  }
  out.className = 'output';
  out.innerHTML = html;
  loadStudents();
  loadOverview();
  toast('Импорт завершён', 'ok');
  input.value = '';
  $('importReplace').checked = false;
}

// ─────────────────────────────── Экспорт ───────────────────────────────

async function download(url) {
  try {
    const r = await fetch(url);
    if (!r.ok) {
      let m = 'HTTP ' + r.status;
      try { m = (await r.json()).error || m; } catch { /* не JSON */ }
      throw new Error(m);
    }
    const blob = await r.blob();
    const cd = r.headers.get('Content-Disposition') || '';
    let name = 'table.csv';
    const m5987 = cd.match(/filename\*=UTF-8''([^;]+)/i);
    if (m5987) { try { name = decodeURIComponent(m5987[1]); } catch { /* оставляем имя по умолчанию */ } }
    else { const m = cd.match(/filename="([^"]+)"/); if (m) name = m[1]; }
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = name;
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(a.href), 5000);
  } catch (e) {
    toast('Не удалось скачать: ' + e.message, 'err');
  }
}

function exportUrl(name) {
  download('/api/v1/export/' + name);
}

function exportStudents() {
  const q = encodeURIComponent($('qStudents').value);
  const g = encodeURIComponent($('fGroup').value);
  const s = encodeURIComponent($('fSort').value);
  download(`/api/v1/export/students.csv?q=${q}&group=${g}&sort=${s}`);
}

function documentFilterQuery(useFilters) {
  if (!useFilters) return '';
  const q = encodeURIComponent(($('qStudents') && $('qStudents').value) || '');
  const g = encodeURIComponent(($('fGroup') && $('fGroup').value) || '');
  return `?q=${q}&group=${g}`;
}

function exportDocuments(useFilters) {
  download('/api/v1/export/documents.csv' + documentFilterQuery(useFilters));
}

function exportOcrImages(useFilters) {
  download('/api/v1/export/ocr-images.zip' + documentFilterQuery(useFilters));
}

// ─────────────────────────────── Статистика моделей ───────────────────────────────

const USAGE_SOURCE_LABELS = {
  generate: 'Генерация',
  benchmark: 'Бенчмарк',
  ocr_scan: 'Распознавание документа',
  ocr_compare: 'Сравнение OCR',
  student: 'Разбор ученика',
  compare: 'Сравнение учеников',
  overview: 'Обзор',
  ask: 'Вопрос по ученику',
  characteristic: 'Характеристика',
};

function usageSourceLabel(s) {
  return USAGE_SOURCE_LABELS[s] || s || '—';
}

function usageDuration(ms) {
  if (ms == null || Number.isNaN(+ms)) return '—';
  const v = +ms;
  if (v >= 60000) return (Math.round((v / 60000) * 10) / 10).toString().replace('.', ',') + ' мин';
  return (Math.round((v / 1000) * 10) / 10).toString().replace('.', ',') + ' с';
}

function usageNum(v, digits = 1) {
  if (v == null || Number.isNaN(+v)) return '—';
  const p = 10 ** digits;
  return (Math.round(+v * p) / p).toString().replace('.', ',');
}

function usageTokens(row) {
  const p = Number(row.prompt_tokens) || 0;
  const c = Number(row.completion_tokens) || 0;
  return `${p} / ${c}`;
}

async function loadUsageStats() {
  const box = $('usageStats');
  if (!box) return;
  box.innerHTML = '<div class="muted">Загружаю статистику…</div>';
  try {
    const r = await api('/api/v1/usage/stats');
    const o = r.overall || {};
    if (!o.calls) {
      box.innerHTML = '<div class="empty">Обращений к моделям пока не было. Статистика появится автоматически после первого запроса.</div>';
      return;
    }
    let html = `<div class="cards">
      <div class="card"><div class="k">Всего вызовов</div><div class="v">${o.calls}</div><div class="s">успешно: ${o.ok}, ошибок: ${o.errors}</div></div>
      <div class="card"><div class="k">Токены</div><div class="v">${o.total_tokens}</div><div class="s">запрос: ${o.prompt_tokens}, ответ: ${o.completion_tokens}</div></div>
      <div class="card"><div class="k">Средняя скорость</div><div class="v">${usageNum(o.avg_tps)}</div><div class="s">ток/с</div></div>
      <div class="card"><div class="k">Среднее время</div><div class="v">${usageDuration(o.avg_duration_ms)}</div><div class="s">на вызов</div></div>
      <div class="card"><div class="k">Зацикливания</div><div class="v">${o.loops || 0}</div><div class="s">прерванные повторы</div></div>
      <div class="card"><div class="k">Последний вызов</div><div class="v" style="font-size:15px">${esc(fmtDate(o.last_at))}</div><div class="s">по всем моделям</div></div>
    </div>`;

    const table = (rows, cols, rowFn) => `<div class="table-wrap"><table><thead><tr>${cols.map(([title, cls]) => `<th${cls ? ` class="${cls}"` : ''}>${title}</th>`).join('')}</tr></thead><tbody>` +
      rows.map(rowFn).join('') + '</tbody></table></div>';

    html += '<div class="sec"><div class="sec-t">По моделям</div>';
    html += (r.by_model || []).length ? table(r.by_model, [
      ['Модель', ''], ['Вызовов', 'num'], ['Успешно', 'num'], ['Ошибок', 'num'],
      ['Токены (запрос / ответ)', 'num'], ['Ток/с', 'num'], ['Среднее время', 'num'],
      ['Циклы', 'num'], ['Последний раз', ''],
    ], (m) => `<tr>
      <td><b>${esc(m.model_name || m.model_id)}</b><div class="muted mono">${esc(m.model_id)}</div></td>
      <td class="num">${m.calls}</td><td class="num">${m.ok}</td><td class="num">${m.errors}</td>
      <td class="num">${usageTokens(m)}</td>
      <td class="num">${usageNum(m.avg_tps)}</td>
      <td class="num">${usageDuration(m.avg_duration_ms)}</td>
      <td class="num">${m.loops || 0}</td>
      <td class="muted" style="white-space:nowrap">${esc(fmtDate(m.last_at))}</td></tr>`) : '<div class="empty">Нет данных.</div>';
    html += '</div>';

    html += '<div class="sec"><div class="sec-t">По источникам</div>';
    html += (r.by_source || []).length ? table(r.by_source, [
      ['Источник', ''], ['Вызовов', 'num'], ['Успешно', 'num'], ['Ошибок', 'num'],
      ['Токены (запрос / ответ)', 'num'], ['Ток/с', 'num'], ['Среднее время', 'num'],
      ['Циклы', 'num'], ['Последний раз', ''],
    ], (s) => `<tr>
      <td><b>${esc(usageSourceLabel(s.source))}</b><div class="muted mono">${esc(s.source)}</div></td>
      <td class="num">${s.calls}</td><td class="num">${s.ok}</td><td class="num">${s.errors}</td>
      <td class="num">${usageTokens(s)}</td>
      <td class="num">${usageNum(s.avg_tps)}</td>
      <td class="num">${usageDuration(s.avg_duration_ms)}</td>
      <td class="num">${s.loops || 0}</td>
      <td class="muted" style="white-space:nowrap">${esc(fmtDate(s.last_at))}</td></tr>`) : '<div class="empty">Нет данных.</div>';
    html += '</div>';

    html += '<div class="sec"><div class="sec-t">Модель × источник</div>';
    html += (r.by_pair || []).length ? table(r.by_pair, [
      ['Модель', ''], ['Источник', ''], ['Вызовов', 'num'], ['Ошибок', 'num'],
      ['Токены (запрос / ответ)', 'num'], ['Ток/с', 'num'], ['Время', 'num'], ['Циклы', 'num'],
    ], (p) => `<tr>
      <td>${esc(p.model_name || p.model_id)}<div class="muted mono">${esc(p.model_id)}</div></td>
      <td>${esc(usageSourceLabel(p.source))}<div class="muted mono">${esc(p.source)}</div></td>
      <td class="num">${p.calls}</td><td class="num">${p.errors}</td>
      <td class="num">${usageTokens(p)}</td>
      <td class="num">${usageNum(p.avg_tps)}</td>
      <td class="num">${usageDuration(p.avg_duration_ms)}</td>
      <td class="num">${p.loops || 0}</td></tr>`) : '<div class="empty">Нет данных.</div>';
    html += '</div>';

    html += '<div class="sec"><div class="sec-t">Последние вызовы</div>';
    html += (r.recent || []).length ? table(r.recent, [
      ['Время', ''], ['Модель', ''], ['Источник', ''], ['Токены (запрос / ответ)', 'num'],
      ['Ток/с', 'num'], ['Время', 'num'], ['Статус', ''],
    ], (x) => `<tr>
      <td class="muted" style="white-space:nowrap">${esc(fmtDate(x.created_at))}</td>
      <td>${esc(x.model_name || x.model_id)}<div class="muted mono">${esc(x.model_id)}</div></td>
      <td>${esc(usageSourceLabel(x.source))}<div class="muted mono">${esc(x.source)}</div></td>
      <td class="num">${usageTokens(x)}</td>
      <td class="num">${usageNum(x.tokens_per_sec)}</td>
      <td class="num">${usageDuration(x.duration_ms)}</td>
      <td>${x.ok ? '<span class="tag tag-ok">успешно</span>' : `<span class="tag tag-r">ошибка</span>${x.error ? `<div class="muted">${esc(x.error)}</div>` : ''}`}${x.loop_detected ? ' <span class="tag tag-w">цикл</span>' : ''}</td></tr>`) : '<div class="empty">Нет данных.</div>';
    html += '</div>';

    box.innerHTML = html;
  } catch (e) {
    box.innerHTML = '<div class="empty">Не удалось загрузить статистику: ' + esc(e.message) + '</div>';
  }
}

// ─────────────────────────────── Модели ───────────────────────────────

function pairOf(x) {
  return Array.isArray(x) ? { id: String(x[0] ?? ''), size: Number(x[1]) || 0 } : { id: String(x.id ?? ''), size: Number(x.size) || 0 };
}

function activeId() {
  return String(state.activeModel || '').split('/').pop().replace(/\.gguf$/, '');
}

function modelName(id) {
  const c = state.catalog.find((x) => x.id === id);
  return c ? c.name : id;
}

async function loadModels() {
  try {
    const r = await api('/api/v1/models');
    state.models = r.models || [];
    state.activeModel = r.active || '';
    const files = (r.files || []).map(pairOf);
    const mmproj = new Set(r.mmproj || []);
    state.mmproj = mmproj;
    const partials = (r.partials || []).map(pairOf);
    const dl = r.downloads || [];
    state.files = files;
    state.partials = partials;
    state.downloads = dl;
    const active = activeId();
    const manage = can('models');
    const runningOf = (id) => dl.find((d) => d.id === id && d.status === 'running');

    $('catalogList').innerHTML = state.catalog.length ? state.catalog.map((c) => {
      const file = files.find((f) => f.id === c.id);
      const part = partials.find((p) => p.id === c.id);
      const running = runningOf(c.id);
      const isActive = active === c.id;
      const totalSize = c.total_size_approx || c.size_approx;
      const partPct = part && totalSize ? Math.min(99, Math.round((part.size / totalSize) * 100)) : 0;
      return `<div class="list-row">
        <div class="grow">
          <b>${esc(c.name)}</b> <span class="tag">${esc(c.params)}</span>
          ${c.vision ? '<span class="tag tag-a">vision</span>' : ''}
          ${c.recommended ? '<span class="tag tag-a">рекомендуется</span>' : ''}
          ${isActive ? '<span class="tag tag-ok">активна</span>' : ''}
          ${part && !file ? `<span class="tag tag-w">недокачано ${partPct}%</span>` : ''}
          <div class="muted" style="margin-top:3px">${esc(c.description)}</div>
          <div class="muted" style="margin-top:2px">${fmtBytes(totalSize)}${c.vision && c.mmproj_size_approx ? ` (модель ${fmtBytes(c.size_approx)} + проектор ${fmtBytes(c.mmproj_size_approx)})` : ''} · нужно RAM: ${c.min_ram_mb} МБ</div>
        </div>
        <div style="text-align:right;white-space:nowrap">
          ${!manage
            ? (isActive ? '<span class="tag tag-ok">активна</span>' : '')
            : running
              ? `<span class="tag tag-w">скачивается</span>
                 <button class="b b-sm b-r" onclick="openStopDownload('${esc(c.id)}')">Остановить</button>`
              : file
                ? `<button class="b b-sm b-g" onclick="activateModel('${esc(c.id)}')">${isActive ? 'Активна' : 'Сделать активной'}</button>
                   <button class="b b-sm b-r" onclick="deleteModel('${esc(c.id)}')">Удалить</button>`
                : part
                  ? `<button class="b b-sm b-p" onclick="downloadModel('${esc(c.id)}')">Продолжить (${fmtBytes(part.size)})</button>
                     <button class="b b-sm b-r" onclick="deletePartial('${esc(c.id)}')">Удалить остатки</button>`
                  : `<button class="b b-sm b-p" onclick="downloadModel('${esc(c.id)}')">Скачать</button>`}
        </div>
      </div>`;
    }).join('') : '<div class="empty">Каталог недоступен. Нажмите «Обновить» или проверьте подключение к сети.</div>';

    const installedRows = files.map(({ id, size }) => {
      const cat = state.catalog.find((x) => x.id === id);
      const vision = cat && cat.vision;
      const hasProj = mmproj.has(id);
      return `<div class="list-row">
        <div class="grow"><b>${esc(modelName(id))}</b>
        ${vision ? '<span class="tag tag-a">vision</span>' : ''}
        ${vision && !hasProj ? '<span class="tag tag-w">нет проектора</span>' : ''}
        <div class="muted mono">${esc(id)} · ${fmtBytes(size)}${hasProj ? ' + проектор' : ''}</div></div>
        <div style="white-space:nowrap">
          ${manage
            ? (active === id ? '<span class="tag tag-ok">активна</span>' : `<button class="b b-sm b-g" onclick="activateModel('${esc(id)}')">Активировать</button>`)
              + `<button class="b b-sm b-r" onclick="deleteModel('${esc(id)}')">Удалить</button>`
            : (active === id ? '<span class="tag tag-ok">активна</span>' : '')}
        </div>
      </div>`;
    });
    const partialRows = partials.filter((p) => !files.some((f) => f.id === p.id)).map(({ id, size }) => `<div class="list-row">
        <div class="grow"><b>${esc(modelName(id))}</b>
        <div class="muted mono">${esc(id)} · недокачано ${fmtBytes(size)}</div></div>
        <div style="white-space:nowrap">
          ${manage
            ? (runningOf(id)
              ? `<span class="tag tag-w">скачивается</span>
                 <button class="b b-sm b-r" onclick="openStopDownload('${esc(id)}')">Остановить</button>`
              : `<button class="b b-sm b-p" onclick="downloadModel('${esc(id)}')">Продолжить</button>
                 <button class="b b-sm b-r" onclick="deletePartial('${esc(id)}')">Удалить остатки</button>`)
            : ''}
        </div>
      </div>`);
    $('modelList').innerHTML = installedRows.concat(partialRows).join('') || '<div class="empty">Моделей пока нет.</div>';

    // Прогресс загрузок.
    if (dl.length) {
      $('dlStatus').className = 'output';
      $('dlStatus').innerHTML = dl.map((d) => {
        const pctv = d.total ? Math.round((d.received / d.total) * 100) : 0;
        const stateTag = d.status === 'running'
          ? (d.phase === 'mmproj' ? 'скачивается проектор' : 'скачивается')
          : d.status === 'done' ? 'готово'
          : d.status === 'error' ? 'ошибка'
          : d.status === 'cancelled' ? 'остановлено'
          : d.status;
        return `<div style="margin-bottom:6px"><b>${esc(d.name)}</b> — ${esc(stateTag)}
          ${d.total ? `(${pctv}%, ${fmtBytes(d.received)} / ${fmtBytes(d.total)})` : `(${fmtBytes(d.received)})`}
          ${d.status === 'running' ? ` <button class="b b-sm b-r" onclick="openStopDownload('${esc(d.id)}')">Остановить</button>` : ''}
          ${d.error ? `<br><span style="color:var(--bad)">${esc(d.error)}</span>` : ''}</div>`;
      }).join('');
      // Обновляем, пока идёт загрузка.
      if (dl.some((d) => d.status === 'running')) setTimeout(loadModels, 1200);
    } else if ($('dlStatus').textContent.trim() === '' && partials.length) {
      $('dlStatus').className = 'output';
      $('dlStatus').innerHTML = '<span class="muted">Есть недокачанные модели: нажмите «Продолжить», и загрузка пойдёт с места обрыва.</span>';
    }

    updateActiveLabel();
  } catch (e) {
    toast('Ошибка загрузки моделей: ' + e.message, 'err');
    if (!$('catalogList').innerHTML.trim()) {
      $('catalogList').innerHTML = '<div class="empty">Не удалось загрузить каталог. Проверьте сеть и нажмите «Обновить».</div>';
    }
  }
}

function restoreCatalogCache() {
  try {
    const raw = localStorage.getItem('eq-catalog');
    const cached = raw ? JSON.parse(raw) : null;
    if (Array.isArray(cached)) state.catalog = cached;
  } catch { /* кэш повреждён — просто загрузим заново */ }
}

async function loadCatalog() {
  restoreCatalogCache();
  try {
    const r = await api('/api/v1/models/catalog');
    if (Array.isArray(r.catalog)) {
      state.catalog = r.catalog;
      try { localStorage.setItem('eq-catalog', JSON.stringify(r.catalog)); } catch { /* переполнение кэша */ }
    }
  } catch (e) {
    if (!state.catalog.length) toast('Не удалось загрузить каталог: ' + e.message, 'err');
  }
  await loadModels();
}

async function downloadModel(id) {
  try {
    await api('/api/v1/models/download', { method: 'POST', body: { id } });
    toast('Загрузка началась', 'ok');
    state.prevDl[id] = 'running';
    pollJobs();
    loadModels();
    renderSetup();
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

async function downloadCustom() {
  const id = $('cmId').value.trim();
  const name = $('cmName').value.trim() || id;
  const url = $('cmUrl').value.trim();
  if (!id || !url) { toast('Нужны идентификатор и ссылка', 'err'); return; }
  try {
    await api('/api/v1/models/download/custom', { method: 'POST', body: { id, name, url } });
    toast('Загрузка началась', 'ok');
    state.prevDl[id] = 'running';
    pollJobs();
    loadModels();
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

// ── Остановка загрузки ──

function openStopDownload(id) {
  const d = (state.downloads || []).find((x) => x.id === id);
  state.stopDownloadId = id;
  $('stopDlName').textContent = d ? d.name : modelName(id);
  $('stopDlMsg').textContent = '';
  $('stopDlSaved').disabled = false;
  $('stopDlDelete').disabled = false;
  $('mStopDownload').classList.add('on');
}

function closeStopDownload() {
  state.stopDownloadId = null;
  $('mStopDownload').classList.remove('on');
  $('stopDlSaved').disabled = false;
  $('stopDlDelete').disabled = false;
}

async function confirmStopDownload(removePartial) {
  const id = state.stopDownloadId;
  if (!id) return;
  const name = $('stopDlName').textContent;
  $('stopDlSaved').disabled = true;
  $('stopDlDelete').disabled = true;
  $('stopDlMsg').className = 'output';
  $('stopDlMsg').textContent = 'Останавливаю загрузку…';
  try {
    try {
      await api('/api/v1/models/download/cancel', { method: 'POST', body: { id } });
    } catch (e) {
      // Загрузка могла завершиться сама — это не мешает убрать остатки.
      if (!/не выполняется/.test(e.message)) throw e;
    }
    if (removePartial) {
      await api('/api/v1/models/' + encodeURIComponent(id) + '/partial', { method: 'DELETE' });
    }
    closeStopDownload();
    toast(removePartial
      ? `Загрузка «${name}» остановлена, остатки удалены`
      : `Загрузка «${name}» остановлена, остатки сохранены`, 'ok');
    // Свой тост уже показан — не дублируем его из pollJobs.
    state.prevDl[id] = 'cancelled';
    pollJobs();
    loadModels();
  } catch (e) {
    $('stopDlMsg').innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
    $('stopDlSaved').disabled = false;
    $('stopDlDelete').disabled = false;
  }
}

// ── Недокачанные модели после перезапуска ──

function runningDownload(id) {
  return (state.downloads || []).some((d) => d.id === id && d.status === 'running');
}

function partialList() {
  return (state.partials || []).filter((p) =>
    !(state.files || []).some((f) => f.id === p.id) && !runningDownload(p.id));
}

function maybeOfferPartials() {
  if (state.partialsPrompted || !can('models')) return;
  const list = partialList();
  if (!list.length) return;
  state.partialsPrompted = true;
  renderPartialsModal();
  $('mPartials').classList.add('on');
}

function closePartials() {
  $('mPartials').classList.remove('on');
}

function renderPartialsModal() {
  const list = partialList();
  if (!list.length) { closePartials(); return; }
  $('partialsBody').innerHTML = list.map(({ id, size }) => {
    const c = state.catalog.find((x) => x.id === id);
    const pctv = c && c.size_approx ? Math.min(99, Math.round((size / c.size_approx) * 100)) : null;
    return `<div class="list-row">
      <div class="grow">
        <b>${esc(modelName(id))}</b>
        <div class="muted mono">${esc(id)} · ${fmtBytes(size)}${pctv !== null ? ` · примерно ${pctv}%` : ''}</div>
      </div>
      <div style="white-space:nowrap">
        <button class="b b-sm b-p" onclick="resumePartial('${esc(id)}')">Продолжить</button>
        <button class="b b-sm b-r" onclick="deletePartial('${esc(id)}')">Удалить остатки</button>
      </div>
    </div>`;
  }).join('');
}

async function resumePartial(id) {
  closePartials();
  await downloadModel(id);
}

async function deletePartial(id) {
  const name = modelName(id);
  if (!confirm(`Удалить недокачанный файл «${name}»? Скачивание придётся начать заново.`)) return;
  try {
    await api('/api/v1/models/' + encodeURIComponent(id) + '/partial', { method: 'DELETE' });
    state.partials = (state.partials || []).filter((p) => p.id !== id);
    toast('Остатки загрузки удалены', 'ok');
    renderPartialsModal();
    loadModels();
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

async function activateModel(id) {
  try {
    await api('/api/v1/models/activate', { method: 'POST', body: { id } });
    toast('Модель активирована: ' + id, 'ok');
    loadModels();
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

async function deleteModel(id) {
  if (!confirm('Удалить модель ' + id + '?')) return;
  try {
    await api('/api/v1/models/' + encodeURIComponent(id), { method: 'DELETE' });
    toast('Удалено', 'ok');
    loadModels();
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

// ─────────────────────────────── Параметры ───────────────────────────────

async function loadParams() {
  try {
    const p = await api('/api/v1/params');
    $('pTemp').value = p.temperature;
    $('pTopP').value = p.top_p;
    $('pTopK').value = p.top_k;
    $('pRepeat').value = p.repeat_penalty;
    $('pDry').value = p.dry_multiplier ?? 0.8;
    $('pMaxTok').value = p.max_tokens;
    $('pCtx').value = p.n_ctx;
    $('pThreads').value = p.n_threads;
    $('pGpuLayers').value = p.gpu_layers || 'auto';
    $('pGpuDevice').value = p.gpu_device || '';
    $('pGpuSplit').value = p.gpu_split_mode || '';
    $('pGpuMain').value = p.gpu_main || 0;
    $('pGpuTensor').value = p.gpu_tensor_split || '';
    $('pSeed').value = p.seed;
    $('pSystem').value = p.system_prompt || '';
    $('pExampleIn').value = p.example_input || '';
    $('pExampleOut').value = p.example_answer || '';
    if (can('models')) {
      api('/api/v1/engine/status').then((e) => { state.engine = e; updateGpuEngineUi(e); }).catch(() => {});
    }
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

async function saveParams() {
  const body = {
    temperature: +$('pTemp').value,
    top_p: +$('pTopP').value,
    top_k: +$('pTopK').value,
    repeat_penalty: +$('pRepeat').value,
    dry_multiplier: +$('pDry').value,
    max_tokens: +$('pMaxTok').value,
    n_ctx: +$('pCtx').value,
    n_threads: +$('pThreads').value,
    gpu_layers: $('pGpuLayers').value.trim() || 'auto',
    gpu_device: $('pGpuDevice').value.trim(),
    gpu_split_mode: $('pGpuSplit').value,
    gpu_main: +$('pGpuMain').value || 0,
    gpu_tensor_split: $('pGpuTensor').value.trim(),
    seed: +$('pSeed').value,
    system_prompt: $('pSystem').value,
    example_input: $('pExampleIn').value,
    example_answer: $('pExampleOut').value,
  };
  try {
    await api('/api/v1/params', { method: 'POST', body });
    $('paramsMsg').className = 'output';
    $('paramsMsg').innerHTML = '<span style="color:var(--ok)">Сохранено.</span>';
    toast('Параметры сохранены', 'ok');
  } catch (e) {
    $('paramsMsg').className = 'output';
    $('paramsMsg').innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
    toast('Ошибка: ' + e.message, 'err');
  }
}

function clearExample() {
  $('pExampleIn').value = '';
  $('pExampleOut').value = '';
  toast('Пример очищен — не забудьте сохранить параметры', 'ok');
}

function ceAnonymize() {
  const el = $('ceAnon');
  return el ? el.checked : true;
}

function updateCharacteristicExampleUi() {
  const on = ceAnonymize();
  const btn = $('ceSaveBtn');
  if (btn) btn.textContent = on ? 'Обезличить и сохранить' : 'Сохранить без обезличивания';
  const warn = $('ceWarn');
  if (warn) warn.style.display = on ? 'none' : '';
}

function ceStatsText(r) {
  if (!r || r.anonymized === false) return '';
  const total = r.replacements || 0;
  if (!total) return ' Персональные данные в тексте не найдены.';
  const names = r.name_replacements || 0;
  const dates = r.birth_date_replacements || 0;
  const addr = r.address_replacements || 0;
  return ` Обезличено фрагментов: ${total} (ФИО: ${names}, даты рождения: ${dates}, адреса: ${addr}).`;
}

function ceConfirmNoAnonymize() {
  if (ceAnonymize()) return true;
  return confirm('Сохранить пример без обезличивания? В тексте останутся реальные ФИО, даты рождения и адреса.');
}

async function loadCharacteristicExample() {
  updateCharacteristicExampleUi();
  const el = $('ceText');
  if (!el) return;
  try {
    const r = await api('/api/v1/characteristic-example');
    el.value = r.text || '';
    const hdr = $('ceHeader');
    if (hdr) hdr.value = r.header || '';
  } catch (e) {
    const msg = $('ceMsg');
    if (msg) {
      msg.className = 'output';
      msg.innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
    }
  }
}

async function saveCharacteristicExample() {
  const el = $('ceText');
  const msg = $('ceMsg');
  const text = (el && el.value.trim()) || '';
  if (!text) {
    if (msg) {
      msg.className = 'output';
      msg.innerHTML = '<span style="color:var(--bad)">Вставьте текст примера характеристики</span>';
    }
    return;
  }
  if (!ceConfirmNoAnonymize()) return;
  const anonymize = ceAnonymize();
  try {
    const headerEl = $('ceHeader');
    const header = headerEl ? headerEl.value.trim() : '';
    const r = await api('/api/v1/characteristic-example', { method: 'POST', body: { text, anonymize, header } });
    if (el) el.value = r.text || '';
    if (headerEl) headerEl.value = r.header || '';
    if (msg) {
      msg.className = 'output';
      msg.innerHTML = r.anonymized === false
        ? '<span style="color:var(--warn)">Пример сохранён без обезличивания — в нём остались персональные данные.</span>'
        : `<span style="color:var(--ok)">Пример сохранён.${esc(ceStatsText(r))}</span>`;
    }
    toast(r.anonymized === false ? 'Пример сохранён без обезличивания' : 'Пример характеристики сохранён', 'ok');
  } catch (e) {
    if (msg) {
      msg.className = 'output';
      msg.innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
    }
    toast('Ошибка: ' + e.message, 'err');
  }
}

async function uploadCharacteristicDocument(input) {
  const file = input && input.files && input.files[0];
  if (!file) return;
  const msg = $('ceMsg');
  if (!ceConfirmNoAnonymize()) {
    input.value = '';
    return;
  }
  const anonymize = ceAnonymize();
  if (msg) {
    msg.className = 'output';
    msg.innerHTML = `<span class="muted">Читаю документ «${esc(file.name)}»…</span>`;
  }
  try {
    const form = new FormData();
    form.append('file', file, file.name);
    form.append('anonymize', anonymize ? 'true' : 'false');
    const r = await api('/api/v1/characteristic-example/document', { method: 'POST', body: form });
    const el = $('ceText');
    if (el) el.value = r.text || '';
    const hdr = $('ceHeader');
    if (hdr) hdr.value = r.header || '';
    if (msg) {
      msg.className = 'output';
      const src = r.source ? ` из файла «${esc(r.source)}»` : '';
      msg.innerHTML = r.anonymized === false
        ? `<span style="color:var(--warn)">Пример сохранён${src} без обезличивания — в нём остались персональные данные.</span>`
        : `<span style="color:var(--ok)">Пример сохранён${src}.${esc(ceStatsText(r))}</span>`;
    }
    toast('Документ загружен, пример сохранён', 'ok');
  } catch (e) {
    if (msg) {
      msg.className = 'output';
      msg.innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
    }
    toast('Ошибка: ' + e.message, 'err');
  } finally {
    input.value = '';
  }
}

async function deleteCharacteristicExample() {
  if (!confirm('Удалить сохранённый пример характеристики?')) return;
  const el = $('ceText');
  const msg = $('ceMsg');
  try {
    await api('/api/v1/characteristic-example', { method: 'DELETE' });
    if (el) el.value = '';
    const hdr = $('ceHeader');
    if (hdr) hdr.value = '';
    if (msg) {
      msg.className = 'output';
      msg.innerHTML = '<span style="color:var(--ok)">Пример удалён.</span>';
    }
    toast('Пример удалён', 'ok');
  } catch (e) {
    if (msg) {
      msg.className = 'output';
      msg.innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
    }
    toast('Ошибка: ' + e.message, 'err');
  }
}

// ─────────────────────────────── Анализ ───────────────────────────────
function requireModel() {
  if (state.engine && !state.engine.installed) {
    toast('Сначала установите движок llama.cpp (вкладка «Модели»)', 'err');
    if (can('models')) openSetup();
    return false;
  }
  if (!state.activeModel) {
    toast(state.simpleMode
      ? 'Модель ИИ не настроена — обратитесь к администратору или включите полный режим'
      : 'Сначала скачайте и активируйте модель во вкладке «Модели»', 'err');
    if (!state.simpleMode) tab('models');
    return false;
  }
  return true;
}

async function analyzeStudent(id) {
  if (!requireModel()) return;
  const sid = id || $('anStudent').value;
  if (!sid) { toast('Выберите ученика', 'err'); return; }
  const out = $('anOutput');
  busy(out, 'Модель анализирует данные ученика…');
  try {
    const r = await api('/api/v1/analyze/student', {
      method: 'POST',
      body: { student_id: +sid, focus: $('anFocus').value.trim() || null },
    });
    setOutput(out, r.text, r.loop_detected);
    if (id) { $('mStudent').classList.remove('on'); tab('analyze'); $('anStudent').value = String(sid); }
  } catch (e) {
    out.className = 'output';
    out.innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
  }
}

async function quickAnalyze(id) {
  if (!requireModel()) return;
  $('anStudent').value = String(id);
  tab('analyze');
  await analyzeStudent(id);
}

function characteristicDocHtml(text) {
  const lines = String(text || '').replace(/\r/g, '').split('\n');
  const titleIdx = lines.findIndex((l) => /^характеристика(?:\s|$)/i.test(l.trim()));
  let html = '<div class="doc-paper">';
  let i = 0;
  if (titleIdx > 0) {
    const header = lines.slice(0, titleIdx).join('\n').trim();
    if (header) html += `<div class="doc-header">${esc(header)}</div>`;
  }
  if (titleIdx >= 0) {
    i = titleIdx;
    html += `<div class="doc-title">${esc(lines[i].trim())}</div>`;
    i++;
    const sub = [];
    while (i < lines.length && lines[i].trim() !== '') {
      sub.push(lines[i].trim());
      i++;
    }
    if (sub.length) html += `<div class="doc-subtitle">${esc(sub.join('\n'))}</div>`;
  }
  const rest = lines.slice(i).join('\n');
  for (const block of rest.split(/\n{2,}/).map((b) => b.trim()).filter(Boolean)) {
    const first = block.split('\n')[0].trim();
    if (/^(Директор|Классный руководитель|Подпись|Дата)(?:\s|$)/i.test(first) || /^[«\d]/.test(first) && /\d{4}\s*г\.$/.test(first)) {
      html += `<div class="doc-sign">${esc(block).replace(/\n/g, '<br>')}</div>`;
    } else {
      html += `<p class="doc-p">${esc(block).replace(/\n/g, '<br>')}</p>`;
    }
  }
  html += '</div>';
  return html;
}

function setCharacteristicOutput(el, text, loopDetected) {
  el.className = 'output doc-out';
  el.innerHTML = characteristicDocHtml(text);
  if (loopDetected) {
    el.insertAdjacentHTML('afterbegin',
      '<div class="notice">Модель ушла в повтор — генерация прервана. Попробуй другую модель или снизь температуру.</div>');
  }
  el._rawText = text;
}

async function analyzeCharacteristic() {
  if (!requireModel()) return;
  const sid = $('chStudent').value;
  if (!sid) { toast('Выберите ученика', 'err'); return; }
  const out = $('chOutput');
  busy(out, 'Модель составляет характеристику…');
  try {
    const r = await api('/api/v1/analyze/characteristic', {
      method: 'POST',
      body: { student_id: +sid },
    });
    setCharacteristicOutput(out, r.text, r.loop_detected);
  } catch (e) {
    out.className = 'output';
    out.innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
  }
}

async function characteristicFor(id) {
  $('chStudent').value = String(id);
  $('mStudent').classList.remove('on');
  tab('analyze');
  await analyzeCharacteristic();
}

function openProfileForCharacteristic() {
  const sid = $('chStudent').value;
  if (!sid) { toast('Выберите ученика', 'err'); return; }
  openProfile(+sid);
}

function characteristicRawText() {
  const el = $('chOutput');
  return (el && (el._rawText || el.innerText || el.textContent)) || '';
}

function characteristicStudentName() {
  const sel = $('chStudent');
  return sel && sel.selectedOptions[0]
    ? sel.selectedOptions[0].textContent.replace(/\s*\([^)]*\)\s*$/, '').trim()
    : 'ученик';
}

function saveCharacteristicBlob(blob, filename) {
  const a = document.createElement('a');
  a.href = URL.createObjectURL(blob);
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(a.href), 5000);
}

function downloadCharacteristic() {
  const text = characteristicRawText();
  if (!text.trim()) { toast('Сначала сгенерируйте характеристику', 'err'); return; }
  const name = characteristicStudentName();
  saveCharacteristicBlob(new Blob([text], { type: 'text/plain;charset=utf-8' }), `Характеристика — ${name}.txt`);
  toast('Файл характеристики скачан', 'ok');
}

async function downloadCharacteristicDocx() {
  const text = characteristicRawText();
  if (!text.trim()) { toast('Сначала сгенерируйте характеристику', 'err'); return; }
  try {
    const r = await fetch('/api/v1/analyze/characteristic/docx', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ text }),
    });
    if (r.status === 401) { showLogin(); throw new Error('сессия истекла'); }
    if (!r.ok) {
      let msg = 'HTTP ' + r.status;
      try { msg = (await r.json()).error || msg; } catch { /* не JSON */ }
      throw new Error(msg);
    }
    const name = characteristicStudentName();
    saveCharacteristicBlob(await r.blob(), `Характеристика — ${name}.docx`);
    toast('Документ .docx скачан', 'ok');
  } catch (e) {
    toast('Не удалось скачать .docx: ' + e.message, 'err');
  }
}

async function analyzeCompare() {
  if (!requireModel()) return;
  const a = $('anA').value, b = $('anB').value;
  if (!a || !b) { toast('Выберите двух учеников', 'err'); return; }
  if (a === b) { toast('Выберите разных учеников', 'err'); return; }
  const out = $('anOutput');
  busy(out, 'Модель сравнивает учеников…');
  try {
    const r = await api('/api/v1/analyze/compare', { method: 'POST', body: { a: +a, b: +b } });
    setOutput(out, r.text, r.loop_detected);
  } catch (e) {
    out.className = 'output';
    out.innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
  }
}

async function analyzeOverview() {
  if (!requireModel()) return;
  const out = $('ovAnalysis');
  busy(out, 'Модель анализирует поток…');
  try {
    const r = await api('/api/v1/analyze/overview', { method: 'POST', body: {} });
    setOutput(out, r.text, r.loop_detected);
  } catch (e) {
    out.className = 'output';
    out.innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
  }
}

async function askQuestion() {
  if (!requireModel()) return;
  const sid = $('fqStudent').value;
  const q = $('fqText').value.trim();
  if (!sid || !q) { toast('Нужны ученик и вопрос', 'err'); return; }
  const out = $('fqAnswer');
  busy(out, 'Модель отвечает…');
  try {
    const r = await api('/api/v1/analyze/ask', {
      method: 'POST',
      body: { student_id: +sid, question: q },
    });
    setOutput(out, r.text);
  } catch (e) {
    out.className = 'output';
    out.innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
  }
}

async function askAbout(id) {
  $('fqStudent').value = String(id);
  tab('analyze');
  $('fqText').focus();
}

// ─────────────────────────────── Бенчмарки ───────────────────────────────

const bm = {
  selected: new Set(),
  files: [],
  wasRunning: false,
  detailRun: null,
};

let benchPollTimer = null;

const BM_MODES = { student: 'Разбор ученика', characteristic: 'Характеристика', custom: 'Свой запрос' };
const fmtBm = (v, digits = 1) => (v == null ? '—' : (Math.round(v * 10 ** digits) / 10 ** digits).toString().replace('.', ','));

function bmModeChanged() {
  const mode = $('bmMode').value;
  $('bmStudentBox').style.display = mode === 'custom' ? 'none' : '';
  $('bmPromptBox').style.display = mode === 'custom' ? '' : 'none';
}

function bmToggleModel(id, checked) {
  if (checked) bm.selected.add(id);
  else bm.selected.delete(id);
}

function renderBenchModels() {
  $('bmModels').innerHTML = bm.files.length ? bm.files.map(({ id, size }) => `<label class="check">
      <input type="checkbox" value="${esc(id)}" ${bm.selected.has(id) ? 'checked' : ''} onchange="bmToggleModel(this.value, this.checked)">
      <span><b>${esc(modelName(id))}</b> <span class="muted">${esc(id)} · ${fmtBytes(size)}</span></span>
    </label>`).join('') : '<div class="muted">Нет установленных моделей. Скачайте их во вкладке «Модели».</div>';
}

function renderBenchHistory(runs) {
  if (!runs.length) {
    $('bmHistory').innerHTML = '<div class="empty">Запусков пока нет.</div>';
    return;
  }
  $('bmHistory').innerHTML = `<div class="table-wrap"><table><thead><tr>
    <th>Дата</th><th>Запуск</th><th>Режим</th><th class="num">Готово</th><th class="num">Оценка</th>
    <th class="num">Качество</th><th class="num">Ток/с</th><th class="num">Токенов</th><th></th>
  </tr></thead><tbody>` + runs.map((r) => `<tr>
    <td class="muted" style="white-space:nowrap">${esc(fmtDate(r.created_at))}</td>
    <td><b>${esc(r.title)}</b>${r.status === 'done' && r.errors ? ` <span class="tag tag-r">ошибок: ${r.errors}</span>` : ''}${r.repeats > 1 ? ` <span class="tag" title="Первый прогон — прогрев, метрики — медиана прогретых">×${r.repeats}</span>` : ''}</td>
    <td>${esc(BM_MODES[r.mode] || r.mode)}</td>
    <td class="num">${r.ok} / ${r.total}</td>
    <td class="num">${r.avg_rating != null ? fmtBm(r.avg_rating, 2) : '—'}</td>
    <td class="num">${r.avg_quality != null ? fmtBm(r.avg_quality) + ' %' : '—'}</td>
    <td class="num">${r.avg_tps != null ? fmtBm(r.avg_tps) : '—'}</td>
    <td class="num">${r.tokens != null ? r.tokens : '—'}</td>
    <td style="text-align:right;white-space:nowrap">
      <button class="b b-sm" onclick="openBench(${r.id})">Ответы</button>
      ${can('models') ? `<button class="b b-sm b-r" onclick="deleteBench(${r.id})">Удалить</button>` : ''}
    </td>
  </tr>`).join('') + '</tbody></table></div>';
}

function renderBenchSystem(sys) {
  const box = $('bmSystem');
  if (!box) return;
  if (!sys) {
    box.innerHTML = '<div class="muted">Сведения об окружении недоступны.</div>';
    return;
  }
  const gpus = (sys.gpus || []).length
    ? sys.gpus.map((g) => `${esc(g.name)}${g.memory_mb ? ' · ' + fmtBm(g.memory_mb, 0) + ' МБ' : ''}${g.driver ? ' · драйвер ' + esc(g.driver) : ''}`).join('<br>')
    : '<span class="muted">не используется / не обнаружено</span>';
  const models = (sys.models || []);
  const eng = sys.engine || {};
  const engDevices = (eng.devices || []).length
    ? eng.devices.map((d) => `<code>${esc(d.id || '')}</code> ${esc(d.name || '')}`).join('<br>')
    : '<span class="muted">GPU-устройства не обнаружены (сборка CPU или нет доступа)</span>';
  const engLine = `сборка <b>${esc(eng.installed_variant || eng.variant || '—')}</b>` +
    (eng.variant && eng.installed_variant && eng.variant !== eng.installed_variant ? ` · выбрана ${esc(eng.variant)}` : '') +
    `<br>${engDevices}`;
  const rows = [
    ['Версия приложения', `<b>eduquery ${esc(sys.app_version || '—')}</b>`],
    ['ОС и ядро', `${esc(sys.os || '—')} · ядро ${esc(sys.kernel || '—')} · ${esc(sys.arch || '—')}`],
    ['Процессор', `${esc(sys.cpu_model || '—')} · ${sys.cpu_cores != null ? sys.cpu_cores + ' ядер' : 'ядра ?'} / ${sys.cpu_threads != null ? sys.cpu_threads + ' потоков' : 'потоки ?'}`],
    ['Оперативная память', `${fmtBm(sys.ram_total_mb, 0)} МБ всего · ${fmtBm(sys.ram_available_mb, 0)} МБ свободно`],
    ['GPU (nvidia-smi)', gpus],
    ['Движок llama.cpp', engLine],
    ['Объём на диске', `модели ${fmtBytes(sys.models_total_bytes || 0)} · движок ${fmtBytes(sys.engine_total_bytes || 0)} · RSS сервера ${sys.process_rss_mb != null ? fmtBm(sys.process_rss_mb) + ' МБ' : '—'}`],
  ];
  const modelsHtml = models.length
    ? `<div class="table-wrap" style="margin-top:8px"><table><thead><tr>
        <th>Модель</th><th>Идентификатор</th><th>Квантизация</th><th class="num">Размер</th><th>Проектор</th>
      </tr></thead><tbody>${models.map((m) => `<tr>
        <td><b>${esc(m.name || m.id)}</b></td>
        <td class="mono">${esc(m.id)}</td>
        <td>${esc(m.quantization || '—')}</td>
        <td class="num">${fmtBytes(m.size_bytes || 0)}</td>
        <td>${m.has_mmproj ? '<span class="tag tag-ok">есть</span>' : '—'}</td>
      </tr>`).join('')}</tbody></table></div>`
    : '<div class="muted" style="margin-top:8px">Установленных моделей нет.</div>';
  box.innerHTML = `<div class="table-wrap"><table><tbody>${
    rows.map(([k, v]) => `<tr><td class="muted" style="width:220px">${k}</td><td>${v}</td></tr>`).join('')
  }</tbody></table></div>${modelsHtml}`;
}

function renderBenchPriority(list) {
  const box = $('bmPriority');
  if (!box) return;
  if (!list || !list.length) {
    box.innerHTML = '<div class="empty">Установленных моделей пока нет. Скачайте модель во вкладке «Модели».</div>';
    return;
  }
  box.innerHTML = `<div class="table-wrap"><table><thead><tr>
    <th>Место</th><th>Модель</th><th class="num">Оценка</th><th class="num">Оценок</th>
    <th class="num">Бенчмарков</th><th class="num">Ошибок</th><th class="num">Циклов</th>
    <th class="num">Повторов</th><th class="num">Ток/с</th><th class="num">Приоритет</th>
  </tr></thead><tbody>` + list.map((m) => `<tr>
    <td><b>#${m.rank}</b>${m.recommended ? ' <span class="tag tag-ok">рекомендуемая</span>' : ''}</td>
    <td><b>${esc(m.model_name || m.model_id)}</b>${m.installed ? '' : ' <span class="tag tag-w">не установлена</span>'}
      <div class="muted mono">${esc(m.model_id)}</div></td>
    <td class="num" title="Средняя оценка по звёздам">${m.avg_rating != null ? '★ ' + fmtBm(m.avg_rating, 2) : '—'}</td>
    <td class="num">${m.ratings || 0}</td>
    <td class="num">${m.benchmark_ok || 0} / ${m.benchmark_runs || 0}</td>
    <td class="num">${m.errors || 0}</td>
    <td class="num">${m.loops || 0}</td>
    <td class="num">${m.regenerations || 0}</td>
    <td class="num">${m.avg_tps != null ? fmtBm(m.avg_tps) : '—'}</td>
    <td class="num" title="Средняя оценка с учётом ошибок и зацикливаний"><b>${fmtBm(m.priority_score, 2)}</b></td>
  </tr>`).join('') + '</tbody></table></div>';
}

function renderBenchUsage(usage) {
  if (!usage.length) {
    $('bmUsage').innerHTML = '<div class="empty">Пока нет ни одной генерации.</div>';
    return;
  }
  $('bmUsage').innerHTML = `<table><thead><tr>
    <th>Модель</th><th class="num">Запросов</th><th class="num">Токенов ответа</th>
    <th class="num">Ток/с</th><th class="num">Зацикливаний</th><th class="num">Ошибок</th><th>Последний раз</th>
  </tr></thead><tbody>` + usage.map((u) => `<tr>
    <td><b>${esc(modelName(u.model_id))}</b><div class="muted mono">${esc(u.model_id)}</div></td>
    <td class="num">${u.calls}</td>
    <td class="num">${u.completion_tokens != null ? u.completion_tokens : '—'}</td>
    <td class="num">${u.avg_tps != null ? fmtBm(u.avg_tps) : '—'}</td>
    <td class="num">${u.loops || 0}</td>
    <td class="num">${u.errors || 0}</td>
    <td class="muted" style="white-space:nowrap">${esc(fmtDate(u.last_used))}</td>
  </tr>`).join('') + '</tbody></table>';
}

function renderBenchProgress(st) {
  const tag = $('bmRunningTag');
  if (!st.running) {
    tag.innerHTML = '';
    $('bmProgress').innerHTML = '<div class="muted">Нет активного запуска. Выберите модели и запустите сравнение.</div>';
    return;
  }
  bm.wasRunning = true;
  const p = st.progress || {};
  const total = p.total || 0;
  const done = p.done || 0;
  const pctv = total ? Math.round((done / total) * 100) : 0;
  tag.innerHTML = '<span class="tag tag-w">выполняется</span>';
  $('bmProgress').innerHTML = `<div style="margin-bottom:6px"><b>${esc(p.title || 'Бенчмарк')}</b>
      <span class="muted">· ${esc(BM_MODES[p.mode] || p.mode || '')} · ${esc(fmtDate(p.created_at))}</span></div>
    <div class="bar" style="height:8px"><i style="width:${pctv}%"></i></div>
    <div class="muted" style="margin-top:5px">Готово ${done} из ${total}${p.current ? ` · сейчас: ${esc(p.current)}` : ''}</div>`;
}

function scheduleBenchPoll(delay = 1200) {
  clearTimeout(benchPollTimer);
  benchPollTimer = setTimeout(pollBench, delay);
}

async function pollBench() {
  try {
    const st = await api('/api/v1/benchmarks/status');
    renderBenchProgress(st);
    if (st.running) {
      scheduleBenchPoll(1500);
    } else if (bm.wasRunning) {
      bm.wasRunning = false;
      toast('Бенчмарк завершён', 'ok');
      loadBench();
    }
  } catch {
    scheduleBenchPoll(3000);
  }
}

async function loadBench() {
  try {
    const [models, data, sys] = await Promise.all([
      api('/api/v1/models'),
      api('/api/v1/benchmarks'),
      api('/api/v1/system/info').catch(() => null),
    ]);
    bm.files = (models.files || []).map(pairOf);
    state.models = models.models || [];
    state.activeModel = models.active || '';
    updateActiveLabel();

    const available = bm.files.map((f) => f.id);
    bm.selected = new Set([...bm.selected].filter((id) => available.includes(id)));
    if (!bm.selected.size && available.length) {
      available.slice(0, Math.min(3, available.length)).forEach((id) => bm.selected.add(id));
    }
    renderBenchModels();
    renderBenchSystem(sys);
    renderBenchHistory(data.runs || []);
    renderBenchPriority(data.models_priority || []);
    renderBenchUsage(data.usage || []);
    if (data.running) {
      bm.wasRunning = true;
      await pollBench();
    } else if (!bm.wasRunning) {
      renderBenchProgress({ running: 0 });
    }
  } catch (e) {
    toast('Ошибка бенчмарков: ' + e.message, 'err');
  }
}

async function startBenchmark() {
  const ids = [...bm.selected];
  if (!ids.length) { toast('Выберите хотя бы одну модель', 'err'); return; }
  const mode = $('bmMode').value;
  const repeatsRaw = parseInt($('bmRepeats').value || '1', 10);
  if (!Number.isFinite(repeatsRaw) || repeatsRaw < 1 || repeatsRaw > 5) {
    toast('Прогонов на модель: целое число от 1 до 5', 'err');
    return;
  }
  const facts = $('bmFacts').value.split('\n').map((s) => s.trim()).filter(Boolean);
  const body = {
    mode,
    model_ids: ids,
    title: $('bmTitle').value.trim(),
    repeats: repeatsRaw,
    reference_facts: facts,
  };
  const accel = $('bmAccel') ? $('bmAccel').value : '';
  if (accel === 'cpu') {
    body.params = { gpu_layers: '0', gpu_device: 'none', gpu_split_mode: '', gpu_main: 0, gpu_tensor_split: '' };
  } else if (accel === 'gpu') {
    body.params = { gpu_layers: 'auto', gpu_device: '', gpu_split_mode: '', gpu_main: 0, gpu_tensor_split: '' };
  } else if (accel === 'gpu_all') {
    body.params = { gpu_layers: 'all', gpu_device: '', gpu_split_mode: '', gpu_main: 0, gpu_tensor_split: '' };
  }
  if (mode === 'custom') {
    body.prompt = $('bmPrompt').value.trim();
    if (!body.prompt) { toast('Введите запрос', 'err'); return; }
  } else {
    const sid = $('bmStudent').value;
    if (!sid) { toast('Выберите ученика', 'err'); return; }
    body.student_id = +sid;
  }
  try {
    const r = await api('/api/v1/benchmarks', { method: 'POST', body });
    $('bmMsg').className = 'output';
    $('bmMsg').innerHTML = `<span style="color:var(--ok)">Запуск #${r.id} начат.</span>`;
    $('bmTitle').value = '';
    $('bmFacts').value = '';
    bm.wasRunning = true;
    toast('Сравнение запущено', 'ok');
    await pollBench();
  } catch (e) {
    $('bmMsg').className = 'output';
    $('bmMsg').innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
  }
}

function benchResultCard(r, runId, repeats = 1) {
  const status = r.status === 'ok'
    ? '<span class="tag tag-ok">готово</span>'
    : r.status === 'running'
      ? '<span class="tag tag-w">выполняется</span>'
      : r.status === 'error'
        ? '<span class="tag tag-r">ошибка</span>'
        : '<span class="tag">в очереди</span>';
  const canRate = can('models');
  const stars = canRate
    ? [1, 2, 3, 4, 5].map((n) =>
      `<button class="star ${n <= r.rating ? 'on' : ''}" title="${n} из 5" onclick="rateBench(${r.id}, ${n}, ${runId})" ${r.status === 'running' ? 'disabled' : ''}>★</button>`).join('')
      + (r.rating ? `<button class="b b-sm" style="margin-left:6px" onclick="rateBench(${r.id}, 0, ${runId})">Сбросить</button>` : '')
    : `<span class="bm-static-stars">${'★'.repeat(r.rating || 0)}${'☆'.repeat(5 - (r.rating || 0))}</span>`;
  const regenBtn = canRate
    ? `<button class="b b-sm" onclick="regenBench(${r.id}, ${runId})" ${r.status === 'running' ? 'disabled' : ''}>${r.status === 'running' ? 'Генерируется…' : 'Перегенерировать'}</button>`
    : '';
  const answer = r.status === 'ok'
    ? `<div class="bm-answer md output">${mdToHtml(r.answer) || '<span class="muted">Пустой ответ.</span>'}</div>`
    : r.status === 'error'
      ? `<div class="bm-error">${esc(r.error || 'ошибка генерации')}</div>`
      : `<div class="muted" style="padding:12px 0">${r.status === 'running' ? 'Модель отвечает…' : 'Ожидает очереди.'}</div>`;
  return `<div class="bm-card">
    <div class="bm-card-h">
      <div><b>${esc(r.model_name)}</b><div class="muted mono">${esc(r.model_id)}</div></div>
      <div style="display:flex;gap:4px;flex-wrap:wrap;justify-content:flex-end">
        ${status}${r.regenerations ? `<span class="tag tag-a" title="Ответ перегенерирован">повтор ×${r.regenerations}</span>` : ''}
      </div>
    </div>
    <div class="bm-metrics">
      <span title="Скорость генерации">${r.tokens_per_sec ? fmtBm(r.tokens_per_sec) + ' ток/с' : '—'}</span>
      <span title="Токены запроса / ответа">${r.prompt_tokens} / ${r.completion_tokens} ток.</span>
      <span title="${repeats > 1 ? 'Медиана прогретых прогонов' : 'Время генерации'}">${r.duration_ms ? fmtBm(r.duration_ms / 1000) + ' с' : '—'}${repeats > 1 ? ` <span class="muted">(медиана ${r.runs_count})</span>` : ''}</span>
      ${repeats > 1 && r.first_duration_ms ? `<span title="Первый прогон — прогрев">прогрев ${fmtBm(r.first_duration_ms / 1000)} с</span>` : ''}
      ${r.peak_ram_mb > 0 ? `<span title="Пик RSS процесса llama-server">RAM ${fmtBm(r.peak_ram_mb)} МБ</span>` : ''}
      ${r.quantization ? `<span title="Квантизация модели">${esc(r.quantization)}</span>` : ''}
      ${r.model_size_bytes > 0 ? `<span title="Размер файла модели">${fmtBytes(r.model_size_bytes)}</span>` : ''}
      ${r.quality_pct != null ? `<span class="tag tag-ok" title="Найдено эталонных фактов">качество ${fmtBm(r.quality_pct)} % (${r.matched_facts}/${r.total_facts})</span>` : ''}
      ${r.loop_detected ? '<span class="tag tag-w">зацикливание</span>' : ''}
    </div>
    ${answer}
    <div class="bm-rating"><span class="muted">Оценка:</span> ${stars}<span style="margin-left:auto">${regenBtn}</span></div>
  </div>`;
}

function benchAccelLabel(params) {
  if (!params) return 'llama.cpp: —';
  const layers = params.gpu_layers || 'auto';
  const dev = params.gpu_device || '';
  const parts = [`gpu_layers=${layers}`];
  if (dev) parts.push(`device=${dev}`);
  if (params.gpu_split_mode) parts.push(`split=${params.gpu_split_mode}`);
  if (params.gpu_main) parts.push(`main_gpu=${params.gpu_main}`);
  if (params.gpu_tensor_split) parts.push(`tensor_split=${params.gpu_tensor_split}`);
  return 'llama.cpp: ' + parts.join(', ');
}

function renderBenchDetail(run, results, scroll = true) {
  $('bmDetailPanel').style.display = '';
  $('bmDetailTitle').textContent = `Запуск #${run.id}: ${run.title}`;
  const params = (() => {
    try { return JSON.parse(run.params_json || '{}'); } catch { return {}; }
  })();
  const facts = run.reference_facts || [];
  $('bmDetail').innerHTML = `<div class="bm-meta">
      <span class="tag tag-a">${esc(BM_MODES[run.mode] || run.mode)}</span>
      <span class="muted">${esc(fmtDate(run.created_at))}</span>
      <span class="tag" title="Режим запуска llama-server">${esc(benchAccelLabel(params))}</span>
      <span class="muted">temp ${esc(params.temperature ?? '—')} · top-p ${esc(params.top_p ?? '—')} · max ${esc(params.max_tokens ?? '—')} ток.</span>
      ${run.repeats > 1 ? `<span class="muted" title="Первый прогон — прогрев, метрики — медиана прогретых">прогонов: ${run.repeats}</span>` : ''}
      ${run.error ? `<span class="tag tag-r">${esc(run.error)}</span>` : ''}
    </div>
    ${facts.length ? `<details class="bm-prompt"><summary>Эталонные факты (${facts.length})</summary>
      <ul>${facts.map((f) => `<li>${esc(f)}</li>`).join('')}</ul>
    </details>` : ''}
    <details class="bm-prompt"><summary>Показать запрос целиком</summary>
      <pre class="code">${esc(run.prompt)}</pre>
      ${run.system_prompt ? `<div class="muted" style="margin-top:8px">Системный промпт</div><pre class="code">${esc(run.system_prompt)}</pre>` : ''}
      ${run.example_input ? `<div class="muted" style="margin-top:8px">Пример запроса</div><pre class="code">${esc(run.example_input)}</pre>` : ''}
      ${run.example_answer ? `<div class="muted" style="margin-top:8px">Пример ответа</div><pre class="code">${esc(run.example_answer)}</pre>` : ''}
    </details>
    <div class="bm-grid">${results.map((r) => benchResultCard(r, run.id, run.repeats || 1)).join('')}</div>`;
  if (scroll) $('bmDetailPanel').scrollIntoView({ behavior: 'smooth', block: 'start' });
}

let benchDetailTimer = null;

function scheduleBenchDetailPoll(runId, delay = 1200) {
  clearTimeout(benchDetailTimer);
  benchDetailTimer = setTimeout(async () => {
    try {
      const d = await api('/api/v1/benchmarks/' + runId);
      const results = d.results || [];
      const running = results.some((x) => x.status === 'running');
      if (bm.detailRun === runId) renderBenchDetail(d.run, results, false);
      if (running) scheduleBenchDetailPoll(runId, 1500);
      else loadBench();
    } catch {
      scheduleBenchDetailPoll(runId, 3000);
    }
  }, delay);
}

async function openBench(id) {
  try {
    const d = await api('/api/v1/benchmarks/' + id);
    bm.detailRun = d.run.id;
    const results = d.results || [];
    renderBenchDetail(d.run, results);
    if (results.some((x) => x.status === 'running')) scheduleBenchDetailPoll(id, 1200);
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

function closeBenchDetail() {
  clearTimeout(benchDetailTimer);
  bm.detailRun = null;
  $('bmDetailPanel').style.display = 'none';
}

async function regenBench(resultId, runId) {
  try {
    await api(`/api/v1/benchmarks/results/${resultId}/regenerate`, { method: 'POST' });
    toast('Повторная генерация запущена', 'ok');
    const d = await api('/api/v1/benchmarks/' + runId);
    if (bm.detailRun === runId) {
      renderBenchDetail(d.run, d.results || [], false);
      scheduleBenchDetailPoll(runId, 1200);
    }
    loadBench();
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

async function rateBench(resultId, rating, runId) {
  try {
    await api(`/api/v1/benchmarks/results/${resultId}/rating`, { method: 'POST', body: { rating } });
    const d = await api('/api/v1/benchmarks/' + runId);
    renderBenchDetail(d.run, d.results || []);
    loadBench();
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

function downloadBenchReport(format = 'md') {
  if (!bm.detailRun) { toast('Сначала откройте запуск', 'err'); return; }
  download(`/api/v1/benchmarks/report?run_id=${bm.detailRun}&format=${encodeURIComponent(format)}`);
}

async function deleteBench(id) {
  if (!confirm('Удалить запуск #' + id + ' вместе со всеми ответами?')) return;
  try {
    await api('/api/v1/benchmarks/' + id, { method: 'DELETE' });
    if (bm.detailRun === id) closeBenchDetail();
    toast('Запуск удалён', 'ok');
    loadBench();
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

// ─────────────────────────────── Пользовательские столбцы ───────────────────────────────

const COLUMN_KINDS = { text: 'Текст', number: 'Число', date: 'Дата', select: 'Список' };

async function loadColumns() {
  try {
    const c = await api('/api/v1/columns');
    state.columns = c.columns || [];
    state.columnTemplates = c.templates || [];
    return true;
  } catch (e) {
    toast('Ошибка загрузки столбцов: ' + e.message, 'err');
    return false;
  }
}

function openColumns() {
  if (!can('import')) { toast('Нет прав для изменения столбцов', 'err'); return; }
  resetColumnForm();
  loadColumns().then(() => {
    renderColumnsModal();
    $('mColumns').classList.add('on');
  });
}

function closeColumns() {
  $('mColumns').classList.remove('on');
  resetColumnForm();
  loadStudents();
}

function renderColumnsModal() {
  const tpl = $('colTemplate');
  if (tpl) {
    const cur = tpl.value;
    tpl.innerHTML = (state.columnTemplates || []).map((t) =>
      `<option value="${esc(t.id)}">${esc(t.name)}</option>`).join('');
    if (cur && (state.columnTemplates || []).some((t) => t.id === cur)) tpl.value = cur;
  }
  const box = $('columnsList');
  if (!box) return;
  if (!(state.columns || []).length) {
    box.innerHTML = '<div class="empty">Своих столбцов пока нет. Добавьте столбец ниже или выберите готовый шаблон.</div>';
    return;
  }
  box.innerHTML = `<div class="list table-wrap"><table>
    <thead><tr><th>Столбец</th><th>Тип</th><th>Варианты / по умолчанию</th><th class="num">Позиция</th><th>В таблице</th><th></th></tr></thead>
    <tbody>` + state.columns.map((c) => `<tr>
      <td><b>${esc(c.title)}</b><div class="muted mono">${esc(c.key)}</div></td>
      <td>${esc(COLUMN_KINDS[c.kind] || c.kind)}</td>
      <td>${esc((c.options || []).join(', ') || '—')}${c.default_value ? `<div class="muted">по умолчанию: ${esc(c.default_value)}</div>` : ''}</td>
      <td class="num">${c.position}</td>
      <td>${c.show_in_table ? '<span class="tag tag-ok">да</span>' : '<span class="tag">нет</span>'}</td>
      <td style="text-align:right;white-space:nowrap">
        <button class="b b-sm" onclick="editColumn(${c.id})">Изменить</button>
        <button class="b b-sm b-r" onclick="deleteColumn(${c.id})">Удалить</button>
      </td>
    </tr>`).join('') + '</tbody></table></div>';
}

function columnKindChanged() {
  const box = $('colOptionsBox');
  if (box) box.style.display = $('colKind').value === 'select' ? '' : 'none';
}

function resetColumnForm() {
  state.editColumnId = null;
  if (!$('colTitle')) return;
  $('colTitle').value = '';
  $('colKind').value = 'text';
  $('colOptions').value = '';
  $('colDefault').value = '';
  $('colPos').value = '';
  $('colShow').checked = true;
  $('colFormTitle').textContent = 'Новый столбец';
  $('colSaveBtn').textContent = 'Добавить столбец';
  $('colMsg').textContent = '';
  $('colMsg').className = 'output';
  columnKindChanged();
}

function editColumn(id) {
  const c = (state.columns || []).find((x) => x.id === id);
  if (!c) return;
  state.editColumnId = id;
  $('colTitle').value = c.title || '';
  $('colKind').value = c.kind || 'text';
  $('colOptions').value = (c.options || []).join(', ');
  $('colDefault').value = c.default_value || '';
  $('colPos').value = c.position != null ? c.position : '';
  $('colShow').checked = !!c.show_in_table;
  $('colFormTitle').textContent = 'Изменить столбец: ' + c.title;
  $('colSaveBtn').textContent = 'Сохранить изменения';
  $('colMsg').textContent = '';
  $('colMsg').className = 'output';
  columnKindChanged();
  $('colTitle').focus();
}

async function saveColumn() {
  const title = $('colTitle').value.trim();
  if (!title) { toast('Введите название столбца', 'err'); return; }
  const kind = $('colKind').value;
  const options = $('colOptions').value.split(',').map((x) => x.trim()).filter(Boolean);
  const posRaw = $('colPos').value.trim();
  const body = {
    title,
    kind,
    options: kind === 'select' ? options : [],
    default_value: $('colDefault').value.trim(),
    show_in_table: $('colShow').checked,
  };
  if (posRaw !== '') body.position = Math.round(+posRaw) || 0;
  try {
    if (state.editColumnId) {
      await api('/api/v1/columns/' + state.editColumnId, { method: 'PUT', body });
    } else {
      await api('/api/v1/columns', { method: 'POST', body });
    }
    await loadColumns();
    renderColumnsModal();
    resetColumnForm();
    $('colMsg').innerHTML = '<span style="color:var(--ok)">Столбец сохранён.</span>';
    toast('Столбец сохранён', 'ok');
    if (typeof syncOcrColumns === 'function') syncOcrColumns();
  } catch (e) {
    $('colMsg').className = 'output';
    $('colMsg').innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
  }
}

async function deleteColumn(id) {
  const c = (state.columns || []).find((x) => x.id === id);
  if (!c) return;
  if (!confirm(`Удалить столбец «${c.title}»? Значения этого столбца у учеников тоже будут удалены.`)) return;
  try {
    await api('/api/v1/columns/' + id, { method: 'DELETE' });
    if (state.editColumnId === id) resetColumnForm();
    await loadColumns();
    renderColumnsModal();
    toast('Столбец удалён', 'ok');
    if (typeof syncOcrColumns === 'function') syncOcrColumns();
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

async function applyColumnTemplate() {
  const template = $('colTemplate').value;
  if (!template) return;
  try {
    const r = await api('/api/v1/columns/templates', { method: 'POST', body: { template } });
    state.columns = r.columns || state.columns;
    renderColumnsModal();
    $('colMsg').innerHTML = r.added && r.added.length
      ? `<span style="color:var(--ok)">Добавлено столбцов: ${r.added.length}.</span>`
      : '<span class="muted">Все столбцы этого шаблона уже есть.</span>';
    toast('Шаблон применён', 'ok');
    if (typeof syncOcrColumns === 'function') syncOcrColumns();
  } catch (e) {
    $('colMsg').className = 'output';
    $('colMsg').innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
  }
}

// ─────────────────────────────── Старт ───────────────────────────────

document.addEventListener('DOMContentLoaded', async () => {
  renderAccentSwatches();
  applyAccent(state.accent);
  setTheme(state.theme);
  restoreCatalogCache();

  $('mStudent').addEventListener('click', (e) => {
    if (e.target === $('mStudent')) closeStudent();
  });
  $('mProfile').addEventListener('click', (e) => {
    if (e.target === $('mProfile')) closeProfile();
  });

  ['mUser', 'mPass', 'mSetup', 'mPartials', 'mColumns', 'mNewStudent'].forEach((id) => {
    $(id).addEventListener('click', (e) => { if (e.target === $(id)) $(id).classList.remove('on'); });
  });
  $('mStopDownload').addEventListener('click', (e) => {
    if (e.target === $('mStopDownload')) closeStopDownload();
  });

  $('iPass').addEventListener('keydown', (e) => { if (e.key === 'Enter') doLogin(); });
  $('iUser').addEventListener('keydown', (e) => { if (e.key === 'Enter') $('iPass').focus(); });

  // Если сессия ещё жива (или включён анонимный режим) — сразу в приложение.
  try {
    await api('/api/v1/me');
    await boot();
  } catch { /* не авторизован — показываем форму входа */
    showLogin();
  }
});


// ─────────────────────────────── Фоновые задачи и прогресс ───────────────────────────────

let jobsTimer = null;

function renderTopbar(items) {
  const bar = $('topbar');
  if (!items.length) {
    bar.style.display = 'none';
    document.body.classList.remove('has-topbar');
    return;
  }
  const it = items[0];
  const fill = $('tbFill');
  let text = it.label;
  if (it.total > 0) {
    const p = Math.min(100, Math.round((it.received / it.total) * 100));
    fill.className = '';
    fill.style.width = p + '%';
    text += ` — ${p}% (${fmtBytes(it.received)} / ${fmtBytes(it.total)})`;
  } else {
    fill.className = 'ind';
    fill.style.width = '';
    if (it.received) text += ` — ${fmtBytes(it.received)}`;
  }
  if (items.length > 1) text += ` · ещё задач: ${items.length - 1}`;
  $('tbText').textContent = text;
  bar.style.display = '';
  document.body.classList.add('has-topbar');
}

async function pollJobs() {
  clearTimeout(jobsTimer);
  let eng = null;
  let mod = null;
  try { eng = await api('/api/v1/engine/status'); } catch { /* нет сессии */ }
  try { mod = await api('/api/v1/models/status'); } catch { /* ignore */ }

  const items = [];
  if (eng) {
    state.engine = eng;
    const ins = eng.install || {};
    const running = ins.status === 'running';
    if (running) {
      items.push({ label: 'Установка llama.cpp: ' + (ins.stage || ''), received: ins.received, total: ins.total });
    }
    if (state.prevEngineRunning && !running) {
      if (ins.status === 'done') toast('Движок llama.cpp установлен', 'ok');
      else if (ins.status === 'error') toast('Не удалось установить движок: ' + (ins.error || ''), 'err');
      loadEngine();
      renderSetup();
    }
    state.prevEngineRunning = running;
  }

  let dlFinished = false;
  const nowDl = {};
  ((mod && mod.downloads) || []).forEach((d) => {
    nowDl[d.id] = d.status;
    if (d.status === 'running') {
      items.push({ label: 'Скачивание модели ' + d.name, received: d.received, total: d.total });
    }
    if (state.prevDl[d.id] === 'running' && d.status === 'done') {
      dlFinished = true;
      toast('Модель скачана: ' + d.name, 'ok');
      // Первую скачанную модель сразу делаем активной.
      if (!state.activeModel && can('models')) activateModel(d.id);
    }
    if (state.prevDl[d.id] === 'running' && d.status === 'error') {
      toast('Ошибка скачивания ' + d.name + ': ' + (d.error || ''), 'err');
      dlFinished = true;
    }
    if (state.prevDl[d.id] === 'running' && d.status === 'cancelled') {
      toast('Загрузка остановлена: ' + d.name, 'ok');
      dlFinished = true;
    }
  });
  state.prevDl = nowDl;
  if (dlFinished) { loadModels(); renderSetup(); }

  renderTopbar(items);
  if (items.length) jobsTimer = setTimeout(pollJobs, 1000);
}

// ─────────────────────────────── Движок llama.cpp ───────────────────────────────

async function loadEngine() {
  const box = $('engineBody');
  if (!box) return;
  try {
    const e = await api('/api/v1/engine/status');
    state.engine = e;
    const ins = e.install || {};
    const canManage = can('models');
    const variants = e.variants || [
      { id: 'cpu', name: 'CPU (стандартная сборка)' },
      { id: 'vulkan', name: 'Vulkan (GPU)' },
    ];
    const configured = e.variant || 'cpu';
    const installedVar = e.installed_variant || (e.installed ? configured : '');
    const devices = e.devices || [];
    const devHtml = devices.length
      ? devices.map((d) => `<code>${esc(d.id || 'device')}</code> — ${esc(d.name || '')}`).join('<br>')
      : '<span class="muted">llama-server не видит GPU-устройств (сборка CPU или нет доступа к GPU)</span>';
    updateGpuEngineUi(e);
    const selectHtml = variants.map((v) =>
      `<option value="${esc(v.id)}" ${v.id === configured ? 'selected' : ''}>${esc(v.name)}${v.hint ? ' — ' + esc(v.hint) : ''}</option>`).join('');
    if (e.installed) {
      $('engineTag').innerHTML = '<span class="tag tag-ok">установлен</span>';
      const mismatch = installedVar && configured && installedVar !== configured;
      box.innerHTML = `<div class="muted" style="margin-bottom:6px">Версия: <code>${esc(e.version || 'своя сборка')}</code> · установленная сборка: <b>${esc(installedVar || '—')}</b>. Хранится в ./data/engine.</div>
        ${mismatch ? `<div class="notice">Установлена сборка «${esc(installedVar)}», но выбрана «${esc(configured)}». Переустановите движок, чтобы применить выбор.</div>` : ''}
        <div class="fg"><label>Сборка llama.cpp</label>${canManage ? `<select id="engineVariantSel">${selectHtml}</select>` : `<b>${esc(configured)}</b>`}</div>
        ${canManage ? `<div style="display:flex;gap:8px;flex-wrap:wrap;margin-bottom:8px">
          <button class="b" onclick="saveEngineVariant()">Сохранить выбор</button>
          <button class="b b-p" onclick="installEngine(true)">${mismatch || installedVar !== configured ? 'Переустановить выбранную сборку' : 'Переустановить движок'}</button>
        </div>` : ''}
        <div class="muted" style="margin-bottom:4px">Доступные устройства llama.cpp:</div>
        <div style="margin-bottom:6px">${devHtml}</div>
        ${ins.status === 'running' ? `<div class="busy"><div class="spin"></div>${esc(ins.stage || 'Установка')} — прогресс в полосе сверху</div>` : ''}
        ${ins.status === 'error' ? `<div class="notice">Прошлая попытка не удалась: ${esc(ins.error || '')}</div>` : ''}`;
    } else if (ins.status === 'running') {
      $('engineTag').innerHTML = '<span class="tag tag-w">установка…</span>';
      box.innerHTML = '<div class="busy"><div class="spin"></div>' + esc(ins.stage || 'Установка') + ' — прогресс в полосе сверху</div>';
    } else {
      $('engineTag').innerHTML = '<span class="tag tag-r">не установлен</span>';
      box.innerHTML = `<p class="muted" style="margin-bottom:10px">Для работы ИИ нужен движок llama.cpp (около 25 МБ, скачивается с GitHub). Выберите сборку: CPU подойдёт везде, Vulkan/CUDA — для видеокарты.</p>` +
        `<div class="fg"><label>Сборка llama.cpp</label>${canManage ? `<select id="engineVariantSel">${selectHtml}</select>` : `<b>${esc(configured)}</b>`}</div>` +
        (ins.status === 'error' ? `<div class="notice">Прошлая попытка не удалась: ${esc(ins.error || '')}</div>` : '') +
        (!e.can_download ? '<div class="notice">Загрузка из сети отключена администратором.</div>' : '') +
        (canManage && e.can_download
          ? '<button class="b b-p" onclick="installEngine(false)">Установить llama.cpp</button>'
          : (canManage ? '' : '<div class="muted">Обратитесь к администратору.</div>'));
    }
  } catch (err) {
    box.innerHTML = '<span style="color:var(--bad)">' + esc(err.message) + '</span>';
  }
}

function updateGpuEngineUi(e) {
  const info = $('gpuEngineInfo');
  const dl = $('pGpuDeviceList');
  const eng = (e && e.engine) || e || {};
  if (dl) {
    const opts = ['<option value="none">none — не использовать GPU</option>'];
    ((eng.devices) || []).forEach((d) => {
      if (d.id) opts.push(`<option value="${esc(d.id)}">${esc(d.id)} — ${esc(d.name || '')}</option>`);
    });
    dl.innerHTML = opts.join('');
  }
  if (info && eng) {
    const variant = eng.installed_variant || eng.variant || '—';
    const configured = eng.variant || '—';
    const devices = (eng.devices || []).map((d) => `${d.id || ''} ${d.name || ''}`.trim()).filter(Boolean);
    info.innerHTML = `Сборка: <b>${esc(variant)}</b>${configured !== variant ? ` (выбрана ${esc(configured)})` : ''}<br>` +
      `Устройства: ${devices.length ? devices.map((x) => `<code>${esc(x)}</code>`).join(', ') : '<span class="muted">GPU не обнаружен (CPU или нет доступа)</span>'}`;
  }
}

async function saveEngineVariant() {
  const sel = $('engineVariantSel');
  if (!sel) return;
  try {
    await api('/api/v1/engine/variant', { method: 'POST', body: { variant: sel.value } });
    toast('Выбрана сборка движка: ' + sel.value, 'ok');
    await loadEngine();
    if (state.engine) updateGpuEngineUi(state.engine);
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

async function installEngine(force = false) {
  const sel = $('engineVariantSel');
  const variant = (sel && sel.value) || (state.engine && state.engine.variant) || 'cpu';
  try {
    await api('/api/v1/engine/install', { method: 'POST', body: { variant, force: !!force } });
    toast('Установка движка (' + variant + ') началась', 'ok');
    state.prevEngineRunning = true;
    await pollJobs();
    loadEngine();
    renderSetup();
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

// ─────────────────────────────── Первый запуск ───────────────────────────────

function openSetup() {
  $('mSetup').classList.add('on');
  renderSetup();
}

function closeSetup() {
  state.setupDismissed = true;
  $('mSetup').classList.remove('on');
}

function recommendedModel() {
  return state.catalog.find((c) => c.recommended) || state.catalog.find((c) => c.id === 'qwen2.5-0.5b') || state.catalog[0];
}

function renderSetup() {
  const box = $('setupBody');
  if (!box || !$('mSetup').classList.contains('on')) return;
  const e = state.engine;
  if (!e) return;
  const ins = e.install || {};
  const hasModel = !!state.activeModel || (state.models || []).length > 0;
  const rec = recommendedModel();
  const dl = Object.values(state.prevDl).includes('running');

  const engStep = e.installed
    ? '<span class="tag tag-ok">готово</span>'
    : ins.status === 'running'
      ? '<span class="tag tag-w">идёт установка, прогресс сверху</span>'
      : (e.can_download
          ? '<button class="b b-p" onclick="installEngine()">Установить</button>'
          : '<span class="tag tag-r">загрузка отключена</span>');
  const modStep = hasModel
    ? '<span class="tag tag-ok">готово</span>'
    : dl
      ? '<span class="tag tag-w">скачивается, прогресс сверху</span>'
      : (rec ? `<button class="b b-p" onclick="downloadModel('${esc(rec.id)}')" ${e.installed ? '' : ''}>Скачать ${esc(rec.name)} (${fmtBytes(rec.size_approx)})</button>` : '');

  const allDone = e.installed && hasModel;
  box.innerHTML = `
    <p class="muted">Чтобы ИИ заработал, нужно установить зависимости. Всё скачивается на сервер один раз и хранится в <code>./data</code>.</p>
    <ul class="steps">
      <li><div class="n ${e.installed ? 'ok' : ''}">${e.installed ? '✓' : '1'}</div>
        <div class="grow"><b>Движок llama.cpp</b><div class="muted">Программа, которая запускает модели (~25 МБ, GitHub)</div></div>${engStep}</li>
      <li><div class="n ${hasModel ? 'ok' : ''}">${hasModel ? '✓' : '2'}</div>
        <div class="grow"><b>Языковая модель</b><div class="muted">Можно выбрать другую во вкладке «Модели»</div></div>${modStep}</li>
    </ul>
    ${ins.status === 'error' ? `<div class="notice">Ошибка установки: ${esc(ins.error || '')}</div>` : ''}
    ${allDone ? '<button class="b b-g" onclick="closeSetup()">Всё готово — закрыть</button>' : ''}`;
}

// ─────────────────────────────── Пользователи ───────────────────────────────

const PERM_LABELS = {
  view: 'Просмотр данных',
  analyze: 'Запросы к ИИ',
  import: 'Ученики, оценки, записи и импорт',
  export: 'Скачивание таблиц и фото',
  models: 'Модели, движок, параметры',
  users: 'Управление пользователями',
};

async function loadUsers() {
  try {
    const r = await api('/api/v1/users');
    state.allPerms = r.all_perms || [];
    state.usersCache = r.users || [];
    const lim = (used, l) => (l > 0 ? `${used} / ${l}` : `${used} / ∞`);
    $('usersList').innerHTML = `<table><thead><tr>
      <th>Логин</th><th>Роль</th><th>Права</th><th class="num">ИИ в час</th><th class="num">ИИ за 24 ч</th><th>Вход</th><th></th>
    </tr></thead><tbody>` + state.usersCache.map((u) => `<tr>
      <td><b>${esc(u.username)}</b> ${u.active ? '' : '<span class="tag tag-r">отключён</span>'}</td>
      <td>${u.role === 'admin' ? '<span class="tag tag-a">админ</span>' : 'пользователь'}</td>
      <td>${u.role === 'admin' ? '<span class="muted">все</span>' : (u.perms.map((p) => `<span class="tag">${esc(p)}</span>`).join(' ') || '<span class="muted">нет</span>')}</td>
      <td class="num">${lim(u.used_hour, u.hourly_limit)}</td>
      <td class="num">${lim(u.used_day, u.daily_limit)}</td>
      <td class="muted">${esc(fmtDate(u.last_login))}</td>
      <td style="text-align:right;white-space:nowrap">
        <button class="b b-sm" onclick="openUser(${u.id})">Изменить</button>
        <button class="b b-sm b-r" onclick="deleteUser(${u.id})">Удалить</button>
      </td></tr>`).join('') + '</tbody></table>';
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

function muRoleChanged() {
  $('muPermsBox').style.display = $('muRole').value === 'admin' ? 'none' : '';
}

function openUser(id) {
  const u = id ? (state.usersCache || []).find((x) => x.id === id) : null;
  state.editUserId = u ? u.id : null;
  $('muTitle').textContent = u ? 'Пользователь: ' + u.username : 'Новый пользователь';
  $('muName').value = u ? u.username : '';
  $('muName').disabled = !!u;
  $('muPass').value = '';
  $('muPassLbl').textContent = u ? 'Новый пароль (оставьте пустым, чтобы не менять)' : 'Пароль (минимум 6 символов)';
  $('muRole').value = u ? u.role : 'user';
  const current = u ? u.perms : ['view', 'analyze', 'export'];
  const all = state.allPerms.length ? state.allPerms : Object.keys(PERM_LABELS);
  $('muPerms').innerHTML = all.map((p) =>
    `<label><input type="checkbox" value="${p}" ${current.includes(p) ? 'checked' : ''}> ${esc(PERM_LABELS[p] || p)}</label>`).join('');
  $('muHour').value = u ? u.hourly_limit : 0;
  $('muDay').value = u ? u.daily_limit : 0;
  $('muActive').checked = u ? u.active : true;
  $('muActiveBox').style.display = u ? '' : 'none';
  $('muMsg').textContent = '';
  muRoleChanged();
  $('mUser').classList.add('on');
}

function closeUser() { $('mUser').classList.remove('on'); }

async function saveUser() {
  const perms = Array.from($('muPerms').querySelectorAll('input:checked')).map((i) => i.value);
  const body = {
    role: $('muRole').value,
    perms,
    hourly_limit: Math.max(0, +$('muHour').value || 0),
    daily_limit: Math.max(0, +$('muDay').value || 0),
  };
  try {
    if (state.editUserId) {
      body.active = $('muActive').checked;
      if ($('muPass').value) body.password = $('muPass').value;
      await api('/api/v1/users/' + state.editUserId, { method: 'PUT', body });
    } else {
      body.username = $('muName').value.trim();
      body.password = $('muPass').value;
      await api('/api/v1/users', { method: 'POST', body });
    }
    closeUser();
    toast('Сохранено', 'ok');
    loadUsers();
  } catch (e) {
    $('muMsg').className = 'output';
    $('muMsg').innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
  }
}

async function deleteUser(id) {
  const u = (state.usersCache || []).find((x) => x.id === id);
  if (!u || !confirm('Удалить пользователя ' + u.username + '?')) return;
  try {
    await api('/api/v1/users/' + id, { method: 'DELETE' });
    toast('Удалён', 'ok');
    loadUsers();
  } catch (e) {
    toast('Ошибка: ' + e.message, 'err');
  }
}

// ─────────────────────────────── Смена пароля ───────────────────────────────

function openPass() {
  if (state.me && state.me.anonymous) return;
  $('mpOld').value = ''; $('mpNew').value = ''; $('mpMsg').textContent = '';
  $('mPass').classList.add('on');
}

function closePass() { $('mPass').classList.remove('on'); }

async function savePass() {
  try {
    await api('/api/v1/me/password', {
      method: 'POST',
      body: { old_password: $('mpOld').value, new_password: $('mpNew').value },
    });
    closePass();
    toast('Пароль изменён', 'ok');
  } catch (e) {
    $('mpMsg').className = 'output';
    $('mpMsg').innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
  }
}
