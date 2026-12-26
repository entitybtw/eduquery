# Electronic Zavuch (eduquery)

[Русская версия](README.md)

A local LLM platform for analysing students' academic performance: a Rust web panel, SQLite and
llama.cpp running **on your own server**. Student data never leaves your machine.

- **Tiny image:** the llama.cpp engine and models are **downloaded automatically** on first run.
- One container, no external services, no API keys.
- **Document scanning:** take a photo from a phone or computer; a vision model reads the image
  itself — layout of blocks, headings, logos, emblems, seals and signatures — detects the document
  type, writes a detailed verdict, understands Russian name cases and gender, matches the student
  automatically and attaches the document with the verdict to the student's gallery and portfolio
  without confirmation; if the student is not in the database yet, they can be created right from
  the scan. OCR via `tesseract` is only a partial hint and a fallback for text models.
- **Students and grades:** add or delete students from the UI, enter grades from the table or
  student card, browse the grade journal and see the average grade calculated automatically per
  student, subject and class.
- **Custom table columns:** text, number, date and select fields; column templates for portfolio
  and contacts.
- **Simple mode** and a mobile-friendly UI are on by default for everyday work: students, grades,
  certificate scanning, AI analysis and characteristic, settings; nutrition and complex sections
  are hidden, and the header switch opens full mode.
- **Model statistics are collected automatically:** every AI call writes metrics to
  `usage_metrics`; administrators see the summary by model, source and recent calls in Settings.
- Journal data beyond grades: **absences with reasons, portfolio (certificates, awards, thanks),
  behaviour, school meals** — all of it goes into the AI analysis.
- Student profile: **class, subject groups** (e.g. "English — Group 1", "Computer Science —
  Group 2"), **school, date of birth, address and family background**; subject groups, family
  and custom details appear in the table, student card, search, import/export and AI context.
- **Official characteristic** as a finished document: organisation header from Settings, title,
  coherent official text based on the student's data, director and class teacher signature lines and
  date; downloadable as **DOCX** and TXT, with a paper-like preview. In Settings you can paste an
  example of a finished characteristic or attach a whole document (DOCX, ODT, RTF, HTML, TXT and
  others); the server extracts the text, strips personal data by default (Russian full names,
  initials, patronymics and surnames become `[ФИО]`, birth dates `[ДАТА РОЖДЕНИЯ]`, street addresses
  `[АДРЕС]`; organisations, classes and ordinary event dates stay intact), and you can turn
  anonymisation off. The organisation header is extracted before anonymisation and carried into the
  finished document (and can be edited separately).
- **Benchmarks and model priority:** compare installed models on one student review,
  characteristic or custom prompt; answers side by side, speed, tokens, stars, answer regeneration,
  warm-up runs with median metrics, `llama-server` peak RAM, GGUF quantization, quality scoring by
  reference facts, hardware/environment info, Markdown/JSON measurement reports, an automatic model
  ranking by ratings with a recommended model, and CSV export.
- **Statistics** with charts: grades, absences, portfolio, behaviour, meals, class comparison and
  student rankings.
- Multi-user: accounts in SQLite, per-user permissions and AI request limits.
- Tables in and out: import CSV/JSON, export the table you are looking at.
- Password login and fictional demo data included.

Current version: **0.8.0**. Detailed documentation is in Russian in [`docs/README.md`](docs/README.md).

## Quick start

```bash
git clone <repository-url> eduquery
cd eduquery
./install.sh                 # creates .env with a random admin password
docker compose up -d
```

Open `http://localhost:8080` (port is `WEB_PORT` in `.env`) and log in with the credentials printed
by `install.sh`.

Run a prebuilt image:

```bash
docker run -d --name eduquery -p 8080:8080 -v "$PWD/data:/data" \
  -e EDUQUERY_ADMIN_PASS=choose-a-password <registry>/eduquery:latest
```

## What happens on first run

1. `data/eduquery.db` is created, filled with **fictional demo students** (if empty), and the first
   administrator is created from `EDUQUERY_ADMIN_USER` / `EDUQUERY_ADMIN_PASS`.
2. Baseline custom table columns and the OCR upload folder are created.
3. After login the **"First run"** window offers to install:
   - the **llama.cpp engine** (`llama-server`, ~25 MB from GitHub) — one button;
   - a **language model** — one button downloads the recommended one and activates it.
4. Progress is shown as a **progress bar at the top of the page**. Interrupted downloads resume
   where they stopped.
5. The first AI request loads the model into memory (seconds to minutes); after that it is fast.

You can skip the window ("Later") and install later in the **Models** tab. Internet access to
`github.com` (engine) and `huggingface.co` or a mirror (models) is required. Everything downloaded
is stored in `./data` and survives container rebuilds and updates.

The Docker image already includes `tesseract-ocr`, `tesseract-ocr-rus` and `tesseract-ocr-eng`. For
local runs without Docker, install `tesseract` with the Russian language pack or set its path in
`EDUQUERY_TESSERACT`. When it is unavailable but a vision model with a projector is installed, the
photo is still recognised by the neural network; otherwise the UI explains it and lets you paste
the document text manually.

## How it works

```
 browser ──HTTP──► Electronic Zavuch / eduquery (Rust, axum) ──HTTP localhost──► llama-server (llama.cpp)
                         │                                                        │
                   SQLite + uploads (data/)                                  GGUF model (data/models/)
```

- `eduquery` is the only process you run. After installing the engine from the UI, it starts
  `llama-server` as a child process on `127.0.0.1` with a random port and restarts it when the
  model or context size changes.
- Generation is streamed. If a weak model loops (repeats a line), the answer is cut off and flagged
  with `loop_detected`.
- Context is limited by `n_ctx`; shorten the input or raise the context for long reports.

## Features

| Section | What it does |
|---|---|
| Overview | Summary per class, activity trends |
| Students | Table with grades, absences, portfolio, remarks, meals, school, class, subject groups and custom columns; add/delete students; student card with grade journal and document gallery; add/delete records manually; profile with class and subject groups |
| Scan | Camera/gallery upload, recognition by a vision model from the image itself (layout, logos, seals, signatures), OCR as a partial hint/fallback, document type detection, detailed AI verdict and document data, Russian name case/gender understanding, automatic student match and attachment to the student's gallery and portfolio without confirmation, creating a new student from the scan, scan history, document and photo export |
| Statistics | Charts and counters: grade distribution, grades by subject, absences by reason and month, portfolio by kind and level, praises and remarks, meals, trends, class comparison, top-10 students |
| AI analysis | Student review, official characteristic, compare two students, class overview, free-form question |
| Benchmarks | Compare installed models on one task: answers side by side, tokens/s, duration, loop flag, warm-up repeats with median metrics, peak RAM, quantization, quality by reference facts, hardware info, Markdown/JSON report, 1–5 stars, answer regeneration, model priority ranking with a recommended model, history and CSV |
| Columns | Create and edit custom table columns (`text`, `number`, `date`, `select`), templates, position and table visibility |
| Import | Upload one or several CSV/JSON tables; optionally replace all current data |
| Export | Download the current students table, all activity records, analysis history, benchmarks, the recognised documents table (CSV) and document photos (ZIP) |
| Users | Create accounts, set permissions and AI request limits (admins only) |
| Models | GGUF catalog (including vision models with a projector), download by URL, activation, deletion, resume interrupted downloads |
| Settings | Simple mode, theme and accent; official characteristic example: paste text or attach a document, anonymisation of names, birth dates and addresses with an option to disable it (available in simple mode with `models`); generation parameters, system prompt and few-shot example; model usage statistics and document recognition quality (advanced blocks require `models` and full mode) |

### Document scanning

- On a phone **"Take a photo"** opens the camera and **"Choose a photo"** picks a file. On a
  computer you can choose an image; manual text input is hidden in a collapsible block.
- After choosing a photo the server stores the image in `data/uploads/ocr/`, optionally runs
  `tesseract` and keeps the partial OCR text and heuristic fields. It matches a student by name,
  class, subject groups and school; Russian names are understood with gender and case endings:
  «Виктории Вересаевой» → «Виктория Вересаева».
- Then a model is called automatically: if the installed model has a projector (`mmproj`), the
  photo is sent to the vision model (the active vision model is preferred by default). The model
  analyses the image itself — layout and reading order, headings, logo/emblem, seals, stamps,
  signatures and dates — detects the document type and issuing organisation, writes a detailed
  verdict on the document (3–5 sentences: document type, organisation, student's full name in the
  nominative case, class, event, result, subject, level and date), determines a meaningful
  event/contest/course title and the remaining fields, and returns fields and the full recognised
  text. A document rotated by 90°/180° or tilted is mentally straightened by the model, and text
  under a seal, stamp or signature is read from visible fragments and reconstructed. OCR text is
  not passed to the vision model so it reads the photo on its own. Without a vision model the OCR
  text is used as a partial hint for a text model. The result is stored in `ocr_model_results` and
  metrics go to `usage_metrics` with `source="ocr_scan"`.
- The flow is as simple as possible: take a photo — the model identifies the student, writes a
  verdict and immediately attaches the document to the student's gallery and portfolio. There is no
  checkbox, no "check the data" step and no confirmation; no confidence threshold is required. The
  result card shows the photo, metadata tags, the **"AI verdict"**, the full document text in a
  collapsible block, the status "Document added to gallery and portfolio: <name>" and an
  "Open student" button. If no student is matched automatically, a student selector is shown —
  choosing a student adds the document immediately without a separate button. If the student is not
  in the database yet, the "Student not in the database? Create a new one" form (full name, class,
  school) creates the student with the name in the nominative case and attaches the document to
  their gallery and portfolio immediately.
- Before upload the photo's EXIF orientation is applied, and landscape photos from mobile devices
  and the camera are rotated to a readable portrait orientation — the document reaches recognition,
  gallery and portfolio already upright.
- **The AI verdict is editable** right in the document card: click "Edit", change the text and
  save — the scan and the student's portfolio record are updated.
- The portfolio record gets `details.source = "ocr"`, the verdict/summary (`comment` and
  `details.summary`), title, result, photo, recognised text and a link to the scan. The simplified
  `POST /api/v1/ocr/apply` accepts only `scan_id` and `student_id` and takes fields and summary
  from the stored scan recognition.
- If `tesseract` is missing or fails but a vision model is installed, the scan is kept and
  recognised from the photo. Without a vision model a readable message is shown and the text can
  be pasted and recognised manually.
- The **document gallery** in the student card shows photos and AI verdicts of all scans; the
  portfolio shows an enlarged thumbnail, title, AI verdict and full text. From the gallery you can
  open a scan in the scanner and download the student's documents (CSV) or photos (ZIP).
- **Separate document export:** `documents.csv` is the table of recognised documents with fields,
  summary, text, model and application status; `ocr-images.zip` contains the document photos. Both
  exports accept student filters (`q`, `group` — class) or a specific student (`student_id`).
- **Model statistics** are collected automatically on every AI call. In Settings (with the `models`
  permission) you see overall figures, breakdowns by model, source, model × source pair and recent
  calls; a separate panel shows document recognition quality (calls, errors, JSON rate, speed,
  agreement with the heuristic parser, ratings).

### Students and grades

- The Students table has an **"Add student"** button (permission `import`): full name, class,
  school, grade, e-mail and optional external ID. The student profile can be edited (including the
  **class** and **subject groups** such as "English — Group 1", "Computer Science — Group 2") or
  the student deleted together with their records. Subject groups are shown in the table, student
  card, search, import/export and AI context.
- A grade can be entered from the table ("Grade" button) or from the student card ("Add grade"):
  the modal opens on the "Grade" type, just pick a subject and a grade 2–5. The card has a grade
  journal with date, subject, comment and deletion; the average grade per student, subject and
  class is recalculated automatically and shown in the table ("Avg. grade"), card, overview and
  statistics.
- For the official characteristic, family details are entered in the student profile as fields:
  mother, father, siblings, upbringing/living conditions plus an optional free-text note. They are
  stored in the card and passed to the characteristic prompt.
- In **Settings** you can paste an **example of an official characteristic** or attach a whole
  document (DOCX, ODT, RTF, HTML, TXT, MD, etc.): the server extracts the text and, unless you
  disable anonymisation, replaces personal data (full names, initials, patronymics and surnames →
  `[ФИО]`, birth dates → `[ДАТА РОЖДЕНИЯ]`, street with house/apartment → `[АДРЕС]`; organisations,
  classes and ordinary event dates stay intact). The organisation header is extracted separately
  (and can be edited) and carried into the finished document; the example itself is not sent to the
  model as few-shot, the official style and structure come from the built-in template.

### Model priority

- Benchmarks show a **"Hardware and environment"** panel (version, OS, CPU, memory, GPU,
  installed models with quantization and size). A run can specify 1–5 repeats (for 2–5 the first
  run is a warm-up and metrics are the median of warmed runs) and reference facts (one per line,
  variants separated by `|`) to score answer quality. Each result stores median duration, first
  run, `llama-server` peak RAM, quantization and model file size. A run has **Markdown** and
  **JSON** reports (`GET /api/v1/benchmarks/report`).
- Before a benchmark run, the **"Model priority by ratings"** table shows place, model, average
  star rating, number of ratings, runs, errors, loops, regenerations, speed and priority score. The
  best rated model is marked "recommended".
- Stars in each answer card are saved to the database immediately; the **"Regenerate"** button
  produces a new answer from that model for the same prompt (old rating is reset, new answer and
  metrics are saved, the call goes to `usage_metrics`). The rating also includes document
  recognition scores, so no technical knowledge of models is required.

### Record types

| Type | Fields |
|---|---|
| Homework / test / project (`Домашняя работа`, `Контрольная работа`, `Проект`) | subject, title, date, score / max score, status, minutes |
| Grade (`Оценка`) | subject, grade 2–5, date |
| Absence (`Пропуск`) | date, lessons missed, reason, excused (yes/no), subject |
| Portfolio (`Портфолио`) | title, kind (certificate, award, thanks, diploma…), level (school … international), comment |
| Behaviour (`Поведение`) | category (praise / remark / violation / neutral), comment |
| Meals (`Питание`) | meal (breakfast / lunch), ate or not, payment form (free / reduced / paid) |

All of this is added to the model context section by section; the default system prompt explains
how to treat absences, portfolio levels, behaviour and meals and forbids inventing facts.

### Simple mode and mobile UI

- **Simple mode** is enabled by default for everyone — an ordinary user does not need to deal with
  models, benchmarks and complex statistics. The header has a **"Full mode"** switch; the choice is
  stored in the browser.
- Simple mode keeps **Students**, **Scan**, **AI analysis** and **Settings**: the students table
  is simplified (student, class, average grade, portfolio), with a compact summary above it, an
  "Add student" button, grades and portfolio. Overview, statistics, benchmarks, models, users,
  import/export, columns, **nutrition**, **behaviour**, absences and extra record types are hidden.
  Full mode brings everything back.
- The **"AI analysis"** tab is available in simple mode too: student review, comparison of two
  students, free-form question and the official characteristic with "Profile and family",
  "Download .docx", "Download .txt" and "Copy text" buttons.
- In the student profile, family details are entered in clear fields: mother, father, siblings,
  upbringing/living conditions and an extra free-text note; they appear in the card, AI context and
  official characteristic.
- In **Settings** the official characteristic example remains available in simple mode (with the
  `models` permission); the server anonymises names before saving.
- On narrow screens the navbar wraps into two rows: logo and buttons on top, tabs below with
  horizontal scrolling and automatic scrolling to the active tab; the header stays sticky. Tables
  scroll horizontally, inputs and buttons are larger, and modals take the full screen.

### Model catalog

| Model | Size | Use |
|---|---|---|
| TinyStories 260K / 15M | 1–19 MB | smoke test only |
| Gemma 3 270M Instruct | ~250 MB | bare minimum, weak Russian |
| Qwen2.5 0.5B Instruct | ~490 MB | fast option for weak hardware |
| Llama 3.2 1B Instruct | ~810 MB | reasonable balance |
| Qwen2.5 1.5B Instruct | ~990 MB | best small model, needs ≥ 4 GB RAM |
| Qwen2.5-VL 3B Instruct (vision) | ~1.9 GB + ~845 MB projector | reads photos of certificates and documents, detects type and extracts fields; needs ~4 GB RAM |
| GigaChat 3.1 Lightning (Q4_K_M) | ~6.5 GB | open Russian MoE model (10B total, 1.8B active); needs ≥ 8 GB RAM, set `EDUQUERY_MEMORY_LIMIT=10g` or more |
| GigaChat 3 Lightning (Q6_K) | ~8.8 GB | same family, higher quality; needs ≥ 10 GB RAM, `EDUQUERY_MEMORY_LIMIT=12g` |

The big GigaChat 3 (702B) is not in the catalog: it is a multi-part GGUF of 150+ GB. Any other
**instruct GGUF** can be downloaded by direct link (Models → custom URL). Base models without a
chat template will not work.

## Users, permissions and limits

Accounts live in SQLite. `EDUQUERY_ADMIN_USER` / `EDUQUERY_ADMIN_PASS` only create the **first**
administrator when there are no users; manage accounts in the **Users** tab afterwards (passwords
are Argon2 hashes; everyone can change their own password by clicking their name in the header).

| Permission | Allows |
|---|---|
| `view` | Overview, students, cards, statistics, reading columns and the characteristic example, scan history, benchmarks and models |
| `analyze` | AI requests and document recognition (`/ocr/analyze`) |
| `import` | Import, demo data, create/delete students, journal records and grades, student profile, OCR scan/parse/apply/delete and rating results, editing columns |
| `export` | Download CSV and the document photo archive |
| `models` | Engine, download/activate/delete models, generation parameters, the official characteristic example, model usage statistics, start/rate/regenerate/delete benchmarks |
| `users` | Manage users and write settings |

- Role **admin** has every permission; role **user** has the checked ones.
- **Limits** — maximum AI requests per rolling hour and rolling 24 hours (`0` = unlimited). When a
  limit is hit the API answers `429` with a readable message. The Users tab shows current usage.
- You cannot delete, disable or demote yourself, and the last active admin cannot be removed.

## Tables: import and export

- **Import** (Students tab): one or more `.csv` / `.json` files. Delimiter `,` or `;`, UTF-8 or
  Windows-1251, decimal comma accepted (`8,5`). Tick *replace all current data* to wipe students,
  activities and analyses first. **Download template** gives a CSV with an example row of every
  record type.
- **Columns and values are in Russian** (English aliases are accepted too): `ID ученика`, `ФИО`,
  `Класс`, `Группы по предметам`, `Эл. почта`, `Дата рождения`, `Адрес`, `Семья`, `Школа`,
  `Тип записи`, `Предмет`, `Название`, `Дата`, `Балл`, `Макс. балл`, `Оценка`, `Статус`, `Время, мин`,
  `Пропущено уроков`, `Причина пропуска`, `Уважительная`, `Категория`, `Уровень / оплата`,
  `Комментарий`. `Группы по предметам` are written as `English: Group 1; Computer Science: Group 2`
  (the template shows the format); aliases `group`/`группа`/`class`/`класс` are accepted for the
  class. Custom column headers (title or key) are also read and exported.
- **Export**: *Download table (CSV)* saves exactly the table on screen (current search, class
  filter and sort), including subject groups, school and custom columns; *Download all records* exports every
  record in the same Russian format the importer reads, so a file can be edited in Excel and
  uploaded back. *Download documents (CSV)* and *Download photos (ZIP)* export recognised documents
  and their photos separately. The Analysis tab exports AI analysis history. Files are UTF-8 with
  BOM.
- **Custom columns**: the Columns tab creates columns (`Text`, `Number`, `Date`, `Select`), configures
  select options, default value, position and table visibility. Templates: `default` (baseline,
  seeded on first run), `portfolio` (certificates, olympiads, projects, volunteering), `contacts`
  (parent phone, class teacher, enrollment date).

## Configuration (environment variables / `.env`)

| Variable | Default | Description |
|---|---|---|
| `WEB_PORT` | `8080` | external panel port (compose) |
| `EDUQUERY_ADMIN_USER` | `admin` | login of the first admin (created only on an empty user table) |
| `EDUQUERY_ADMIN_PASS` | `admin` | password of the first admin — **change it!** |
| `EDUQUERY_ALLOW_ANONYMOUS` | `false` | passwordless login (debugging only) |
| `EDUQUERY_N_THREADS` | `0` | CPU threads, 0 = number of cores |
| `EDUQUERY_N_CTX` | `8192` | model context size in tokens |
| `EDUQUERY_ALLOW_REMOTE_DOWNLOAD` | `true` | allow installing the engine and downloading models |
| `EDUQUERY_HF_MIRROR` | — | Hugging Face mirror for catalog downloads (e.g. `https://hf-mirror.com`) |
| `EDUQUERY_ENGINE_VARIANT` | empty | default llama.cpp build: empty/`cpu`, `vulkan`, `cuda-12.8`, `cuda-13.5`, `rocm-10.0`, `sycl-fp16` (UI selection is stored in DB) |
| `EDUQUERY_ENGINE_URL` | — | direct `.tar.gz` link to a llama.cpp release (mirror), skips the GitHub API |
| `EDUQUERY_LLAMA_SERVER` | — | path to your own `llama-server` |
| `EDUQUERY_TESSERACT` | `tesseract` | path to the `tesseract` binary for OCR |
| `EDUQUERY_TESSERACT_LANG` | `rus+eng` | OCR recognition languages |
| `EDUQUERY_MEMORY_LIMIT` | `8g` | container memory limit (compose) |
| `EDUQUERY_DATA_DIR` | `/data` | data directory |
| `RUST_LOG` | `eduquery=info,warn` | log level |

Offline mode: put `llama-server` (with all `.so` files from a llama.cpp release) into
`data/engine/`, GGUF files into `data/models/` and set `EDUQUERY_ALLOW_REMOTE_DOWNLOAD=false`.

## Data and backup

All state lives in `./data`:

```
data/
├── eduquery.db     # users, students, columns, scans, analysis history, settings, sessions
├── models/         # downloaded GGUF files and vision model projectors (*.mmproj.gguf)
├── engine/         # downloaded llama.cpp
└── uploads/ocr/    # scanned document images
```

Back up `data/eduquery.db` (preferably while the container is stopped) and, to keep scan images,
the whole `data/uploads` folder. Update: `docker compose pull && docker compose up -d`.

## API

Auth: `POST /api/v1/login` → cookie or Bearer token. Missing permission → `403`, exceeded AI limit
→ `429`. `POST /api/v1/import` accepts `?mode=replace`.

```
GET  /health                         liveness check (no auth)
POST /api/v1/login | /logout         GET /api/v1/me      POST /api/v1/me/password
GET/POST /api/v1/users               PUT/DELETE /api/v1/users/{id}      (permission: users)
GET  /api/v1/export/students.csv?q=&group=&sort=   /activities.csv   /analyses.csv   (permission: export)
GET  /api/v1/export/documents.csv?student_id=&q=&group=   /ocr-images.zip?…   (permission: export)
GET  /api/v1/usage/stats             model usage statistics (permission: models)
GET  /api/v1/characteristic-example  official characteristic example and header (permission: view)
POST/DELETE /api/v1/characteristic-example   save (anonymises by default, anonymize=false keeps text, optional header)/delete (permission: models)
POST /api/v1/characteristic-example/document  upload a document (DOCX, ODT, RTF, TXT…) as an example (permission: models)
POST /api/v1/analyze/characteristic/docx      download the finished characteristic as DOCX (permission: analyze)
GET  /api/v1/import/template.csv     POST /api/v1/students/{id}/records     DELETE /api/v1/records/{id}   (permission: import)
GET  /api/v1/stats?group=            data for the Statistics tab
GET  /api/v1/engine/status           POST /api/v1/engine/install        (install: models)
GET  /api/v1/overview | /groups      overview; list of classes
GET  /api/v1/students                /{id}  /{id}/context (class and subject_groups)
POST /api/v1/students                create a student (permission: import)
DELETE /api/v1/students/{id}         delete a student (permission: import)
POST /api/v1/students/{id}/profile   edit student profile (permission: import)
POST /api/v1/seed | /import          demo data / CSV/JSON import
GET  /api/v1/models/catalog | /models | /models/status
POST /api/v1/models/download | /download/custom | /activate
DELETE /api/v1/models/{id}
POST /api/v1/generate                free-form generation
POST /api/v1/analyze/student | /compare | /overview | /ask | /characteristic
GET/POST /api/v1/params              generation parameters, system prompt, few-shot example
GET  /api/v1/benchmarks              history, usage metrics and model priority
POST /api/v1/benchmarks              start a comparison (permission: models)
GET  /api/v1/benchmarks/status | /{id}
POST /api/v1/benchmarks/results/{id}/rating       rate 1–5 (permission: models)
POST /api/v1/benchmarks/results/{id}/regenerate   regenerate an answer (permission: models)
DELETE /api/v1/benchmarks/{id}
GET  /api/v1/benchmarks/export.csv   (permission: export)
GET  /api/v1/benchmarks/report?run_id=N&format=md|json   measurement report (permission: export)
GET  /api/v1/system/info             version, OS, CPU, RAM, GPU, models and quantization
GET/POST /api/v1/columns             custom columns; GET for any auth, changes need import
POST /api/v1/columns/templates       apply a column template (permission: import)
PUT/DELETE /api/v1/columns/{id}      update/delete a column (permission: import)
GET  /api/v1/ocr/status              tesseract availability
POST /api/v1/ocr/recognize           upload image and run OCR (permission: import)
POST /api/v1/ocr/analyze             recognise a document with a model (permission: analyze)
POST /api/v1/ocr/parse               parse/edit text (permission: import)
POST /api/v1/ocr/apply               add to portfolio, create a student (new_student), save school/custom value (permission: import)
GET  /api/v1/ocr/history             scan history
GET  /api/v1/ocr/model-stats         per-model document recognition statistics
GET/DELETE /api/v1/ocr/scans/{id}    scan with results; delete (permission: import)
GET  /api/v1/ocr/scans/{id}/image    scan image
POST /api/v1/ocr/results/{id}/rating rate a model result 1–5 (permission: import)
```

See [`docs/API.md`](docs/API.md) for request/response details (in Russian).

## Building from source

```bash
cargo build --release            # ~1 minute, no C++ to compile
EDUQUERY_DATA_DIR=./data ./target/release/eduquery

docker build -t <registry>/eduquery:latest .
```

Requires Rust ≥ 1.80. Layout: `src/llm.rs` — llama-server management, `src/server.rs` — HTTP API
and permissions, `src/models.rs` — catalog and downloads, `src/bench.rs` — benchmarks and usage
journal, `src/sysinfo.rs` — hardware and environment info, `src/ocr.rs` — OCR, vision recognition, parsing and document application, `src/anonymize.rs` —
deterministic anonymisation for the characteristic example, `src/doc_text.rs` — text extraction from
uploaded documents, `src/characteristic.rs` — header extraction, answer cleanup and document
assembly, `src/docx.rs` — DOCX generation, `src/columns.rs` — custom columns,
`src/users.rs` / `auth.rs` — accounts, permissions, limits and sessions, `src/admin_api.rs` —
users, CSV and ZIP export, model usage statistics, engine, `src/students.rs` / `analysis.rs` / `labels.rs` — data, Russian labels
and prompts, `web/assets/app.js`, `stats.js`, `ocr.js` — client logic and scanning, `web/` — the UI.

## Troubleshooting

- **"engine is not installed"** — click *Install* in the First-run window or on the Models tab.
- **"no active model selected"** — download and activate a model in the Models section.
- **Forgot the admin password** — stop the container, delete the `users` rows
  (`sqlite3 data/eduquery.db "DELETE FROM users"`) and start again: the admin from
  `EDUQUERY_ADMIN_*` is recreated.
- **Engine did not download** — check access to github.com (the error is shown in the UI;
  downloads resume after drops, and if the GitHub API is unreachable a pinned llama.cpp version is
  fetched directly). Behind a slow/blocked network set `EDUQUERY_ENGINE_URL` to a mirror; see
  `docker logs eduquery`.
- **Catalog is empty** — log in and press *Refresh* on the Models tab; the catalog is cached in
  `localStorage`, and the network request runs only after authentication. Behind a blocked Hugging
  Face set `EDUQUERY_HF_MIRROR`.
- **Download stopped midway** — open the Models tab: the model is shown as partially downloaded;
  press *Resume* and the `.part` file continues from the current byte offset.
- **Active model is lost after restart** — make sure the GGUF is still in `data/models`; on startup
  the app reconciles files with the database and restores the saved `active_model_id`, otherwise it
  selects the first available GGUF.
- **llama-server exited on startup** — the model file is corrupt / not a GGUF, or there is not
  enough RAM.
- **Model outputs garbage or repeats itself** — use a larger model (1.5B), raise
  `repeat_penalty`/DRY in Parameters, increase the context.
- **HTTP 504 behind a reverse proxy** — AI requests can take minutes (model load + generation).
  eduquery sends a keep-alive space every 10 s while the model works, so default proxy timeouts are
  not hit; if you still get 504, raise `proxy_read_timeout` (nginx) to a few minutes. Note such
  requests always answer `200`; a generation error arrives as `{"error": "..."}` in the body.
- **OCR says tesseract is not installed** — Docker includes it; for local runs install
  `tesseract-ocr` with Russian (`tesseract-ocr-rus`) or set `EDUQUERY_TESSERACT`. When a vision
  model is installed the photo is recognised from the image; otherwise paste the document text
  manually and press "Recognize text".
- **Document recognition by a model does not start** — requires `analyze`, an installed engine and
  at least one installed model; to read photos you need a vision model with a projector
  (`qwen2.5-vl-3b`), otherwise the OCR text is used.
- **No model statistics** — the block is in Settings, visible with the `models` permission in full
  mode; data is collected automatically on every AI call.
- **Slow downloads inside Docker (works on the host)** — MTU mismatch: set `EDUQUERY_MTU` in
  `.env` to your host MTU (`ip link`).
- **Container killed for memory** — raise `EDUQUERY_MEMORY_LIMIT` or use a smaller model.

## License

MIT
