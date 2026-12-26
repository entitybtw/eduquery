# API

Базовый префикс — `/api/v1`. Сервер по умолчанию слушает `http://localhost:8080`.
Формат — JSON, кроме импорта (CSV/JSON) и экспорта (CSV и ZIP).

## Авторизация

```http
POST /api/v1/login
Content-Type: application/json

{"username": "admin", "password": "..."}
```

Ответ: `{"status":"ok","token":"..."}` и cookie `eq_token` (`HttpOnly`, `SameSite=Lax`).
Дальше можно передавать cookie или заголовок:

```http
Authorization: Bearer <token>
```

`POST /api/v1/logout` завершает сессию. `GET /api/v1/me` возвращает учётную запись, права,
активную модель и текущее использование лимитов.

Коды: `400` — некорректный запрос, `401` — нет сессии, `403` — нет права, `404` — объект не найден,
`409` — конфликт (бенчмарк уже идёт, запуск нельзя удалить), `429` — превышен лимит ИИ,
`500` — внутренняя ошибка. Ошибки: `{"error":"текст"}`.

## Права

| Право | Что разрешает |
|---|---|
| `view` | обзор, ученики, статистика, чтение столбцов и примера характеристики, истории сканов, статистики OCR и бенчмарков |
| `analyze` | запросы к ИИ и распознавание документа моделью (`/ocr/analyze`) |
| `import` | импорт, демо-данные, создание/удаление учеников, добавление записей и оценок, профиль ученика, сканирование/разбор/применение/удаление сканов и оценка результатов OCR, изменение столбцов |
| `export` | скачивание CSV и архива фотографий документов |
| `models` | движок, модели, параметры, пример официальной характеристики, статистика использования моделей (`/usage/stats`), запуск/оценка/перегенерация/удаление бенчмарков |
| `users` | пользователи и запись настроек |

Роль `admin` имеет все права.

## Ученики

```
GET    /api/v1/students?q=&group=&sort=
POST   /api/v1/students                    # создать ученика (право import)
GET    /api/v1/students/{id}
DELETE /api/v1/students/{id}               # удалить ученика и его записи (право import)
GET    /api/v1/students/{id}/context      # текстовый контекст для ИИ
POST   /api/v1/students/{id}/profile      # право import
POST   /api/v1/students/{id}/records      # право import
DELETE /api/v1/records/{id}               # право import
GET    /api/v1/groups
GET    /api/v1/overview
GET    /api/v1/stats?group=
```

`sort`: пусто / `name` / `ratio` / `ratio_asc` / `activities` / `recent`.
`q` ищет по ФИО, ID, классу, группам по предметам, школе, e-mail и семье; `group` фильтрует по
классу (значение `students.group_name`). `GET /api/v1/groups` возвращает список классов.

Класс ученика хранится в поле `group_name` (имя сохранено для совместимости API/БД), в
интерфейсе, промптах и CSV он называется «Класс». Группы по предметам приходят отдельным
массивом `subject_groups`:

```json
"subject_groups": [
  {"subject": "Английский язык", "group_name": "Группа 1"},
  {"subject": "Информатика", "group_name": "Группа 2"}
]
```

`POST /api/v1/students` принимает `full_name` (обязательно), `group_name` (алиасы `group`,
`класс`, `группа`), `subject_groups` (алиасы `группы_по_предметам`, `предметные_группы`; можно
передать JSON-строкой вида `Английский язык: Группа 1; Информатика: Группа 2`), `school`,
`email`, `grade` (1–11), `birth_date`, `address`, `family`, `custom` и необязательный
`external_id`; если ID не указан, генерируется свободный `AUTO-…`.
Ответ: `{"status":"ok","id":51,"student":{…}}`.
`DELETE /api/v1/students/{id}` удаляет ученика вместе с активностями, анализами, группами по
предметам и значениями столбцов; его сканы остаются в истории без привязки к ученику.

Профиль (все поля необязательны; пустая строка очищает текстовое поле):

```json
{
  "full_name": "Иван Петров",
  "group_name": "7А",
  "school": "МБОУ «Школа № 12 г. Примерска»",
  "email": "student@example.invalid",
  "grade": 7,
  "birth_date": "2012-05-01",
  "address": "г. Примерск, ул. Школьная, д. 1",
  "family": "Полная семья. Мать, отец, младшая сестра.",
  "subject_groups": [
    {"subject": "Английский язык", "group_name": "Группа 1"}
  ],
  "custom": {"klassnyy_rukovoditel": "Петрова М. И."}
}
```

`subject_groups` заменяет весь список групп по предметам ученика (пустой массив очищает группы;
если поле не передано, группы не меняются). В списке и карточке ученик содержит `group_name`
(класс), `subject_groups`, `school`, `custom` (объект «ключ столбца → значение») и
`custom_titles` (объект «ключ → название столбца»). Ключи столбцов передаются в `custom` при
сохранении профиля и импорте.

`GET /api/v1/students/{id}` дополнительно возвращает `documents` — сканы с фотографиями этого
ученика (до 200, новые сверху) для галереи в карточке: `id`, `created_at`, `original_filename`,
`image_url`, `mime`, `size_bytes`, `ocr_text_preview`, `fields`, `applied`,
`applied_activity_id`, `auto_applied`, `last_model_id`, `status`.

Запись журнала (`ImportRow`): `kind`, `occurred_at`, `subject`, `title`, `score`, `max_score`,
`grade`, `status`, `duration_min`, `amount`, `reason`, `excused`, `category`, `level`,
`comment`. Обязательные поля зависят от `kind`; подробнее — [`DATA.md`](DATA.md).

## Пользовательские столбцы

```
GET    /api/v1/columns               # список столбцов и шаблонов
POST   /api/v1/columns               # создать столбец (право import)
POST   /api/v1/columns/templates     # применить шаблон (право import)
PUT    /api/v1/columns/{id}          # изменить столбец (право import)
DELETE /api/v1/columns/{id}          # удалить столбец и его значения (право import)
```

Столбец:

```json
{
  "title": "Наставник",
  "kind": "select",
  "options": ["Петрова М. И.", "Сидоров А. А."],
  "default_value": "",
  "position": 4,
  "show_in_table": true
}
```

`kind`: `text`, `number`, `date`, `select`. `GET /api/v1/columns` возвращает
`{"columns":[…],"templates":[…]}`; шаблоны: `default` (применяется при первом запуске),
`portfolio`, `contacts`. `POST /api/v1/columns/templates` принимает `{"template":"portfolio"}` и
возвращает `added` и обновлённый список `columns`.

## OCR, распознавание документов и сканы

```
GET    /api/v1/ocr/status                 # доступность tesseract и vision-модели
POST   /api/v1/ocr/recognize              # multipart, поле file (право import)
POST   /api/v1/ocr/analyze                # распознать документ моделью (право analyze)
POST   /api/v1/ocr/parse                  # {"text":"…","scan_id":1} (право import)
POST   /api/v1/ocr/apply                  # добавить в портфолио (право import)
GET    /api/v1/ocr/history                # история сканов
GET    /api/v1/ocr/model-stats            # статистика распознавания по моделям
GET    /api/v1/ocr/scans/{id}             # скан и результаты моделей
POST   /api/v1/ocr/scans/{id}/verdict     # {"summary":"…"} изменить вердикт (право import)
DELETE /api/v1/ocr/scans/{id}             # удалить скан и результаты (право import)
GET    /api/v1/ocr/scans/{id}/image       # изображение скана
POST   /api/v1/ocr/results/{id}/rating    # {"rating":1..5}, 0 — сброс (право import)
```

`/ocr/status` → `{"available":true,"binary":"tesseract","lang":"rus+eng","version":"tesseract 5…",
"vision_available":true,"vision_model":"qwen2.5-vl-3b"}` или `{"available":false,"message":"…",
"vision_available":…,"vision_model":…}`. `vision_model` — установленная vision-модель с
проектором, если она есть.

`/ocr/recognize` принимает JPG, PNG, WEBP, BMP, TIFF или GIF до 25 МБ, сохраняет изображение в
`uploads/ocr/`, создаёт скан и возвращает:

```json
{
  "status": "ok",
  "scan_id": 1,
  "text": "…",
  "fields": {"doc_type":"Грамота","title":"…","summary":"…","student_name":"Иван Петров","school":"…",
             "group_name":"7А","level":"Школьный","result":"1 место",
             "subject":"Математика","date":"2025-05-12","comment":"","category":"Грамота"},
  "parser_fields": {…},
  "match": {"student_id":25,"full_name":"Иван Петров","group_name":"7А",
            "school":"","confidence":1.0},
  "image_url": "/api/v1/ocr/scans/1/image",
  "ocr_error": null,
  "vision_available": true
}
```

Если `tesseract` недоступен и vision-модели с проектором нет, ответ — `503` с понятным `error`
(файл не сохраняется). Если vision-модель есть, скан сохраняется с пустым `text`,
`ocr_error` содержит причину, а `vision_available=true` — фотографию распознает модель.
`/ocr/parse` разбирает исправленный текст и при наличии `scan_id` обновляет текст и
`parser_fields` в том же скане.

`/ocr/analyze` (право `analyze`) — основная точка распознавания документа после загрузки фото:

```json
{
  "scan_id": 1,
  "text": "необязательный исправленный текст",
  "model_id": "qwen2.5-vl-3b",
  "auto_apply": true,
  "student_id": null,
  "update_school": false,
  "params": {}
}
```

Можно передать `text` без `scan_id` — тогда скан создаётся автоматически. Модель выбирается так:
явный `model_id` → vision-модель с проектором (активная в приоритете) → активная/первая
установленная. Если у выбранной модели есть проектор и у скана есть фото, изображение
отправляется в `image_url` (data URL) **без текста OCR** — vision-модель сама читает фотографию:
расположение и порядок блоков, заголовки, логотипы/эмблемы/гербы, печати, штампы, подписи и
даты. Иначе модели передаётся частичный текст OCR как подсказка. Системный промпт — отдельная
инструкция извлечения JSON-полей (общий промпт анализа и few-shot не используются); помимо
полей документа модель возвращает `summary` — подробный связный вердикт на 3–5 предложений
(тип документа, организация, ФИО ученика в именительном падеже, класс, событие,
результат, предмет, уровень, дата), а также осмысленный `title` события/конкурса/курса (общие
заголовки «Грамота», «Награждается» и обрывки фраз отбрасываются). ФИО нормализуется в
именительный падеж с учётом рода (`normalize_person_name_to_nominative`: «Виктории
Вересаевой» → «Виктория Вересаева»). `temperature = 0.1`, `max_tokens` в диапазоне 1024–3072.
Поля ИИ сливаются с эвристическим разбором (для vision-модели приоритет у ИИ; если вердикт или
заголовок не заполнены, подставляются значения по полям, а при отсутствии ФИО ученика в
вердикте оно дописывается в скобках); `recognized_text` сохраняется в полях и тексте скана.

Ответ (вызов синхронный, с keep-alive):

```json
{
  "status": "ok",
  "scan_id": 1,
  "result_id": 7,
  "model_id": "qwen2.5-vl-3b",
  "model_name": "Qwen2.5-VL 3B Instruct",
  "used_vision": true,
  "text": "…",
  "recognized_text": "…",
  "fields": {…},
  "parser_fields": {…},
  "match": {…},
  "auto_applied": true,
  "applied": true,
  "applied_activity_id": 512,
  "student_id": 25,
  "student_name": "Иван Петров",
  "apply_error": null,
  "parse_ok": true,
  "agreement": 0.8
}
```

Результат сохраняется в `ocr_model_results` (`used_vision`, `parse_ok`, `agreement`, токены,
скорость, время, `loop_detected`), метрики пишутся в `usage_metrics` с `source="ocr_scan"`.
При `auto_apply=true` (по умолчанию) документ сразу привязывается к найденному ученику
(`match`, без порога уверенности) или к явно переданному `student_id`: запись добавляется в
портфолио с вердиктом/сводкой и фото, документ попадает в галерею ученика; скан получает
`auto_applied=1`, `last_model_id`, `applied_activity_id`, результат помечается `used=1`.
Повторное применение уже применённого скана автоматически не выполняется. Если ученик не
определён, интерфейс показывает выбор ученика — выбор сразу вызывает `/ocr/apply`.

`/ocr/apply`:

```json
{
  "scan_id": 1,
  "student_id": 25
}
```

Для интерфейса достаточно `scan_id` и `student_id`: поля и вердикт берутся из сохранённого
распознавания скана (`fields_json`). Если ученика нет в базе, вместо `student_id` можно передать
`new_student` — он будет создан с нормализованным ФИО и сразу получит документ:

```json
{
  "scan_id": 1,
  "new_student": {
    "full_name": "Вересаевой Виктории",
    "group_name": "7А",
    "school": "Школа № 12"
  }
}
```

Ответ в этом случае содержит `"created_student": true`. Прежний формат с явным `fields`,
`update_school`, `custom` и `used_result_id` тоже поддерживается:

```json
{
  "scan_id": 1,
  "student_id": 25,
  "fields": {"doc_type":"Грамота","title":"Олимпиада по математике","summary":"…",
             "school":"…","level":"Школьный","result":"1 место","subject":"Математика",
             "date":"2025-05-12","comment":"…","category":"Грамота"},
  "update_school": true,
  "custom": {"nastavnik": "Петрова М. И."},
  "used_result_id": 3
}
```

Создаёт запись портфолио: `comment` = вердикт/сводка документа, `details.source="ocr"`,
`details.summary`, `details.title`, `details.scan_id`, `details.image_url` и `details.photo`
при наличии скана с фото, `recognized_text`, `raw_text`; при `update_school` обновляет школу
ученика, записывает `custom` в пользовательские столбцы, помечает скан применённым и выбранный
результат модели `used=1`. Ответ:
`{"status":"ok","activity_id":…,"student_id":…,"student_name":"…","summary":"…","created_student":false}`.

`/ocr/history` → `{"scans":[…]}` (последние 100): `id`, `created_at`, `original_filename`,
`ocr_text_preview`, `fields`, `student_id`, `student_name`, `applied`, `auto_applied`,
`last_model_id`, `status`, `results_total`, `results_ok`, `avg_agreement`, `has_image`.

`POST /api/v1/ocr/scans/{id}/verdict` (право `import`) принимает `{"summary":"новый вердикт"}` и
обновляет `summary` в `fields_json` скана, в использованном результате модели и в записи
портфолио (`comment` и `details.summary`), если скан уже применён. Пустой вердикт → `400`.
Ответ: `{"status":"ok","scan_id":1,"summary":"…","activity_id":512}`.

`GET /api/v1/ocr/scans/{id}` → `{"scan":{…},"results":[…]}`; `scan` содержит `id`, `created_at`,
`updated_at`, `original_filename`, `image_url`, `mime`, `size_bytes`, `ocr_text`, `fields`,
`parser_fields`, `student_id`, `student_name`, `applied`, `applied_activity_id`,
`auto_applied`, `last_model_id`, `status`, `error`.

`/ocr/model-stats` → `{"models":[…]}`: `model_id`, `model_name`, `calls`, `ok`, `errors`,
`parse_rate`, `avg_duration_ms`, `avg_tps`, `avg_agreement`, `avg_rating`, `used_count`,
`completion_tokens`, `loops`, `last_used`.

## Импорт и экспорт

```
POST /api/v1/import?mode=replace    # Content-Type: text/csv или application/json
GET  /api/v1/import/template.csv
GET  /api/v1/export/students.csv?q=&group=&sort=
GET  /api/v1/export/activities.csv
GET  /api/v1/export/analyses.csv
GET  /api/v1/export/documents.csv?student_id=&q=&group=
GET  /api/v1/export/ocr-images.zip?student_id=&q=&group=
GET  /api/v1/benchmarks/export.csv
GET  /api/v1/benchmarks/report?run_id=N&format=md|json
GET  /api/v1/system/info
```

Экспорт требует `export` (включая `benchmarks/report`). `GET /api/v1/system/info` доступен
любому авторизованному пользователю с правом `view` и возвращает версию приложения, ОС, ядро,
архитектуру, процессор, ядра/потоки, RAM, RSS процесса, GPU (если доступен `nvidia-smi`),
блок `engine` (`installed`, `variant`, `variant_from_env`, `installed_variant`, `devices` из
`llama-server --list-devices`, `loaded`), установленные модели с квантизацией/размером и объём
каталогов моделей и движка. CSV — UTF-8 с BOM, разделитель `;`, десятичная запятая. CSV — UTF-8 с BOM, разделитель `;`, десятичная запятая.
Шаблон импорта доступен с правом `import`. В экспорт учеников и шаблон импорта входят колонки
`Класс`, `Группы по предметам`, `Школа` и все пользовательские столбцы; при импорте заголовки пользовательских столбцов
сопоставляются по названию или ключу.

`documents.csv` — таблица распознанных документов отдельно от фотографий: `№ скана`, `Дата`,
`Файл`, `Ученик`, `ID ученика`, `Класс`, `Тип документа`, `Название`, `Сводка`, `Уровень`,
`Результат`, `Предмет`, `Дата документа`, `Школа`, `Класс из документа`, `Распознанный текст`,
`OCR-текст`, `Модель`, `Vision-модель`, `Применён`, `Автоприменение`, `Запись портфолио`,
`Статус`, `Ошибка`, `Есть фото`.

`ocr-images.zip` — архив фотографий документов (метод store, без сжатия), имена файлов
`<номер скана>-<имя файла>`. Оба экспорта поддерживают фильтры: `student_id` — конкретный ученик,
`q` — поиск по ФИО, имени файла, OCR-тексту и полям, `group` — класс ученика.

## Модели и движок

```
GET  /api/v1/models/catalog
GET  /api/v1/models
GET  /api/v1/models/status
POST /api/v1/models/download          {"id":"qwen2.5-0.5b"}
POST /api/v1/models/download/custom   {"id":"my-model","name":"Моя модель","url":"https://…/model.gguf"}
POST /api/v1/models/download/cancel   {"id":"qwen2.5-0.5b"}
POST /api/v1/models/activate          {"id":"qwen2.5-0.5b"}
DELETE /api/v1/models/{id}
DELETE /api/v1/models/{id}/partial
GET  /api/v1/engine/status
POST /api/v1/engine/install      # {"variant":"vulkan","force":true} — необязательные поля
POST /api/v1/engine/variant      # {"variant":"vulkan"} — сохранить выбор сборки в БД
```

`GET /api/v1/models` возвращает `models`, `files` (`[[id, size], …]`), `mmproj` (id моделей, у
которых на диске есть проектор), `partials` (`[[id, size], …]`), `active` (путь), `loaded`,
`downloads`.

`GET /api/v1/engine/status` возвращает `installed`, `version` (имя архива), `installed_variant`
(`cpu`, `vulkan`, `cuda-12.8`, …, `custom` для `EDUQUERY_LLAMA_SERVER`), `variant` (выбранная
сборка: настройка `engine_variant` в БД или `EDUQUERY_ENGINE_VARIANT`), `variant_from_env`,
`variants` (список поддерживаемых сборок), `devices` (массив `{id,name}` из
`llama-server --list-devices`), `can_download`, `install` (`status`, `stage`, `received`,
`total`, `error`).

`POST /api/v1/engine/install` (право `models`) принимает необязательный JSON
`{"variant":"vulkan","force":true}`. Если `variant` указан, он сохраняется как `engine_variant`.
Без `force` при уже установленной той же сборке возвращается `already_installed`; при смене
сборки или `force=true` движок переустанавливается атомарно (через staging-каталог, старые
файлы заменяются, запущенный `llama-server` останавливается). Прогресс — в `install` и полосе
сверху. `POST /api/v1/engine/variant` (право `models`) сохраняет выбранную сборку без установки.

`GET /api/v1/models/catalog` дополнительно отдаёт для записей каталога `vision` (булево),
`mmproj_size_approx` и `total_size_approx` (модель + проектор).

Для vision-моделей каталога (`qwen2.5-vl-3b`) загрузка скачивает основной GGUF
`<id>.gguf` и проектор `<id>.mmproj.gguf` (каждый со своим `.part`). `phase` в прогрессе
загрузки: `model` / `mmproj` / `done`.

Загрузка идёт в фоне. `status`: `running` / `done` / `error` / `cancelled`. Прогресс:
`{"id","name","received","total","status","error","file","url","phase"}`.

`POST /api/v1/models/download/cancel` останавливает загрузку, сохраняя `.gguf.part`.
Обработчик ждёт до 5 секунд, пока задача действительно завершится, и отвечает `409`,
если загрузка уже не выполняется. `DELETE /api/v1/models/{id}/partial` удаляет только
недокачанный файл; готовая модель не затрагивается. `DELETE /api/v1/models/{id}` во время
активной загрузки возвращает `409`.

Своя ссылка (`download/custom`) сохраняется в настройках как `download_url:<id>` и
`download_name:<id>`, поэтому после перезапуска такую загрузку тоже можно продолжить.

## Генерация и анализ

Распознавание документа моделью (`/ocr/analyze`) описано выше в разделе «OCR, распознавание
документов и сканы»: требует `analyze`, использует отдельный системный промпт извлечения
JSON-полей и сохраняет результат в `ocr_model_results`. Если у модели есть проектор,
`/ocr/analyze` передаёт изображение vision-модели без текста OCR; иначе используется текст OCR.

```
POST /api/v1/generate
POST /api/v1/analyze/student
POST /api/v1/analyze/compare
POST /api/v1/analyze/overview
POST /api/v1/analyze/ask
POST /api/v1/analyze/characteristic
POST /api/v1/analyze/characteristic/docx
GET  /api/v1/params
POST /api/v1/params
```

`POST /api/v1/generate`:

```json
{
  "model_id": "qwen2.5-0.5b",
  "system": "необязательная системная инструкция",
  "prompt": "текст запроса",
  "messages": [{"role": "user", "content": "текст"}],
  "params": {
    "temperature": 0.7,
    "top_p": 0.9,
    "top_k": 40,
    "repeat_penalty": 1.1,
    "dry_multiplier": 0.8,
    "max_tokens": 1024,
    "n_ctx": 8192,
    "n_threads": 0,
    "gpu_layers": "auto",
    "gpu_device": "",
    "gpu_split_mode": "",
    "gpu_main": 0,
    "gpu_tensor_split": "",
    "seed": 0,
    "system_prompt": "правила",
    "example_input": "пример запроса",
    "example_answer": "пример ответа"
  }
}
```

`prompt` и `messages` взаимозаменяемы; `messages` имеет приоритет. `model_id` необязателен —
берётся активная модель. Параметры из запроса переопределяют сохранённые, но пустые
`system_prompt` / `example_*` не затирают сохранённые значения.

Параметры llama.cpp (`gpu_layers`, `gpu_device`, `gpu_split_mode`, `gpu_main`,
`gpu_tensor_split`) сохраняются в `gen_params` и передаются в `llama-server`:
`gpu_layers` — `auto` (по умолчанию, без флага), `all`/`0`/число → `-ngl`;
`gpu_device` → `--device` (`none` отключает GPU); `gpu_split_mode` → `--split-mode`;
`gpu_main` > 0 → `--main-gpu`; `gpu_tensor_split` → `--tensor-split`. Старое сохранённое JSON
без этих полей читается со значениями по умолчанию. Некорректные значения отклоняются `400`.
При изменении параметров запуска следующий запрос перезапускает `llama-server`.

Ответ:

```json
{
  "text": "…",
  "prompt_tokens": 512,
  "completion_tokens": 300,
  "tokens_per_sec": 21.4,
  "loop_detected": false,
  "duration_ms": 14000
}
```

Анализ:

| Маршрут | Тело |
|---|---|
| `/analyze/student` | `{"student_id":1,"focus":"…","model_id":"…","params":{…}}` |
| `/analyze/compare` | `{"a":1,"b":2,"model_id":"…","params":{…}}` |
| `/analyze/overview` | `{"model_id":"…","params":{…}}` |
| `/analyze/ask` | `{"student_id":1,"question":"…","model_id":"…","params":{…}}` |
| `/analyze/characteristic` | `{"student_id":1,"model_id":"…","params":{…}}` |

Все анализаторы требуют `analyze` и возвращают тот же объект, что `generate`. Результаты с
`student_id` сохраняются в `analyses`; каждая успешная генерация пишет `usage_metrics`.

`/analyze/characteristic` — отдельный сценарий: системная инструкция
`CHARACTERISTIC_SYSTEM_PROMPT`, компактный контекст `render_characteristic_context`, ограничение
`temperature <= 0.4` и `top_p <= 0.9`; пример характеристики и общие `example_input`/`example_answer`
модели не передаются. Модель пишет только основную часть, а `text` в ответе — уже полный
документ: шапка организации из настройки `characteristic_header` (или выделенная из примера),
заголовок, очищенный ответ модели, подписи директора и классного руководителя и дата.

`POST /api/v1/analyze/characteristic/docx` (право `analyze`) принимает `{"text":"…"}` — готовый
текст характеристики (как `text` из предыдущего ответа) — и возвращает файл DOCX
(`Content-Type: application/vnd.openxmlformats-officedocument.wordprocessingml.document`,
`Content-Disposition: attachment; filename="characteristic.docx"`). Оформление: Times New Roman,
шапка и заголовок по центру, основной текст по ширине с красной строкой, подписи слева. Пустой
текст — `400`.

## Пример официальной характеристики

```
GET    /api/v1/characteristic-example             # право view
POST   /api/v1/characteristic-example             # право models, JSON {"text":"…","anonymize":true,"header":"…"}
POST   /api/v1/characteristic-example/document    # право models, multipart: file, anonymize, header
DELETE /api/v1/characteristic-example             # право models
```

`GET` возвращает `{"text":"…","header":"…"}` — сохранённый пример и шапку организации (или
пустые строки). `header` — реквизиты учреждения до строки «Характеристика» из исходного примера;
она не обезличивается, хранится в настройке `characteristic_header` и переносится в готовый
документ. Если настройка не сохранена, шапка вычисляется из сохранённого примера.

`POST` принимает образец готовой характеристики в поле `text`, необязательное поле `header`
(если не передано, шапка выделяется из текста до обезличивания) и `anonymize` (по умолчанию
`true`). При обезличивании сервер заменяет русские ФИО в разных падежах и родах, инициалы,
отчества и фамилии → `[ФИО]`; даты рождения при явном маркере (`дата рождения`, `родился/родилась`,
`года рождения`, `г.р.`) → `[ДАТА РОЖДЕНИЯ]`; улицу с домом/квартирой → `[АДРЕС]`. Названия
организаций, классы вида `8В`, обычные даты событий и слова не затрагиваются. С `anonymize: false`
текст сохраняется как есть (в ответе `"anonymized": false`). Результат сохраняется в настройке
`characteristic_example`, шапка — в `characteristic_header`; ответ:

```json
{"status": "ok", "text": "Характеристика на [ФИО], ученика 7А класса…",
 "header": "УПРАВЛЕНИЕ ОБРАЗОВАНИЯ ГОРОДА ПРИМЕРСКА\n…",
 "anonymized": true, "replacements": 3,
 "name_replacements": 2, "birth_date_replacements": 1, "address_replacements": 0}
```

`POST /api/v1/characteristic-example/document` принимает `multipart/form-data`: поле `file` —
документ целиком (DOCX, ODT, RTF, HTML, TXT, MD, CSV, JSON, XML и др. текстовые форматы в
UTF-8, UTF-16 или Windows-1251, до 25 МБ), необязательные поля `anonymize` (`true` по
умолчанию) и `header` (если не передан, шапка выделяется из извлечённого текста). Сервер
извлекает текст, применяет то же обезличивание и сохранение, а в ответ добавляет
`"source": "<имя файла>"`; в ответе также `text`, `header`, `anonymized` и разбивка замен.
Старый `.doc` и PDF не поддерживаются (`400` с подсказкой пересохранить документ), слишком
большой файл — `413`, пустой документ или файл без текста — `400`.

Пустой текст — `400`. `DELETE` удаляет сохранённый пример и шапку (`{"status": "ok"}`), после
чего характеристика собирается без шапки. Сохранённый пример **не передаётся модели как
few-shot** (малые модели копируют его факты); стиль и структуру задаёт встроенная инструкция
характеристики, а из примера берётся только шапка организации.

## Бенчмарки

```
GET    /api/v1/benchmarks
POST   /api/v1/benchmarks
GET    /api/v1/benchmarks/status
GET    /api/v1/benchmarks/{id}
POST   /api/v1/benchmarks/results/{id}/rating      {"rating":1..5}   # 0 — сброс
POST   /api/v1/benchmarks/results/{id}/regenerate  # перегенерировать ответ (право models)
DELETE /api/v1/benchmarks/{id}
GET    /api/v1/benchmarks/export.csv
GET    /api/v1/benchmarks/report?run_id=N&format=md|json   # право export
```

Запуск (право `models`):

```json
{
  "mode": "student",
  "student_id": 1,
  "title": "Сравнение на разборе",
  "prompt": "",
  "model_ids": ["qwen2.5-0.5b", "llama-3.2-1b"],
  "system_prompt": "необязательно",
  "example_input": "необязательно",
  "example_answer": "необязательно",
  "params": {},
  "repeats": 1,
  "reference_facts": ["Иван Петров|Петров Иван", "1 место|первое место"]
}
```

`mode`: `student` (полный разбор), `characteristic` (официальная характеристика), `custom`
(свой `prompt`). `params` может переопределять параметры llama.cpp на время запуска: например,
`{"gpu_layers":"0","gpu_device":"none"}` — принудительный CPU, `{"gpu_layers":"auto","gpu_device":""}`
или `{"gpu_layers":"all","gpu_device":""}` — GPU (нужна сборка движка с Vulkan/CUDA). Эти
переопределения сохраняются в `params_json` запуска, попадают в отчёт и в интерфейсе
показываются в метаданных запуска; так можно сравнивать одни и те же модели на CPU и GPU. Если `system_prompt` / `example_*` не переданы, берутся сохранённые настройки.
Для `characteristic` используется отдельная системная инструкция `CHARACTERISTIC_SYSTEM_PROMPT`,
компактный контекст и та же сборка полного документа (шапка, заголовок, подписи, дата), что и в
`/analyze/characteristic`; `temperature` ограничивается до `0.4`, `top_p` — до `0.9`, а примеры
`example_input`/`example_answer` очищаются и модели не отправляются. Один запуск — до 12
моделей, только установленные файлы. Второй одновременный запуск — `409`.
`repeats` (1–5): при значении больше 1 первый вызов — прогрев, метрики (`duration_ms`,
`tokens_per_sec`, токены) считаются медианой прогретых, `first_duration_ms` хранит первый
прогон, `runs_count` — число замеров без прогрева. `reference_facts` — массив строк-фактов;
варианты одного факта разделяются `|`; сравнение без учёта регистра/пунктуации (`ё` → `е`),
качество `quality_pct = matched_facts / total_facts × 100`. Каждый вызов пишет метрики в
`usage_metrics` с `source="benchmark"`.

`GET /api/v1/benchmarks` возвращает:

```json
{
  "running": 0,
  "runs": [
    {"id":1,"created_at":"…","finished_at":"…","status":"done","mode":"student",
     "title":"…","student_id":1,"total":2,"ok":2,"errors":0,
     "avg_rating":4.5,"avg_tps":18.2,"tokens":640,"repeats":1,"avg_quality":null}
  ],
  "usage": [
    {"model_id":"qwen2.5-0.5b","calls":12,"prompt_tokens":5000,
     "completion_tokens":3000,"avg_tps":19.1,"loops":0,"errors":0,"last_used":"…"}
  ],
  "models_priority": [
    {"rank":1,"recommended":true,"model_id":"qwen2.5-1.5b",
     "model_name":"Qwen2.5 1.5B Instruct","installed":true,
     "priority_score":4.9,"avg_rating":5.0,"ratings":3,
     "benchmark_avg_rating":5.0,"ocr_avg_rating":null,
     "benchmark_runs":6,"benchmark_ok":6,"ocr_calls":0,
     "errors":0,"loops":0,"regenerations":1,"avg_tps":9.4,"last_at":"…"}
  ]
}
```

`models_priority` — автоматический рейтинг моделей по звёздам из бенчмарков и распознавания
документов (`avg_rating`, `ratings`), с учётом ошибок, зацикливаний и повторов
(`priority_score`); лучшая оценённая модель получает `recommended=true`.

`GET /api/v1/benchmarks/status`:

```json
{"running":1,"progress":{"run_id":1,"title":"…","mode":"student",
 "created_at":"…","total":2,"done":1,"current":"Llama 3.2 1B"}}
```

`GET /api/v1/benchmarks/{id}` возвращает `run` (включая `repeats` и массив `reference_facts`) и
`results`: `id`, `model_id`, `model_name`, `status`, `error`, `answer`, `prompt_tokens`,
`completion_tokens`, `tokens_per_sec`, `duration_ms`, `loop_detected`, `rating`, `created_at`,
`regenerations`, `updated_at`, `runs_count`, `first_duration_ms`, `peak_ram_mb`, `quality_pct`,
`matched_facts`, `total_facts`, `quantization`, `model_size_bytes`.

`GET /api/v1/benchmarks/report?run_id=N&format=md|json` (право `export`) отдаёт готовый отчёт
для замеров: оборудование и окружение, установленные модели, параметры запуска, эталонные факты,
таблицу результатов и ответы моделей. `format=md` (по умолчанию) возвращает
`text/markdown` с `Content-Disposition` для скачивания; `format=json` — JSON
(`generated_at`, `run`, `results`, `system`).

`POST /api/v1/benchmarks/results/{id}/regenerate` запускает повторную генерацию одного ответа в
фоне (одновременно допустима одна перегенерация; во время неё ответ имеет статус `running`,
старая оценка сбрасывается). Используются промпт, системная инструкция и примеры из
сохранённого запуска; для `characteristic` пустая или общая системная инструкция заменяется на
`CHARACTERISTIC_SYSTEM_PROMPT`, примеры очищаются, а документ собирается заново по текущим
данным ученика и шапке организации. После завершения обновляются ответ, метрики, `regenerations`,
`updated_at`, а вызов пишется в `usage_metrics` с `source="benchmark"`. При перегенерации
используются сохранённые `repeats` и `reference_facts`, метрики и качество пересчитываются.
Оценка обновляет `rating`
и сразу учитывается в `models_priority`.

## Пользователи, настройки и статистика моделей

```
GET/POST      /api/v1/users
PUT/DELETE    /api/v1/users/{id}
POST          /api/v1/me/password
GET/POST      /api/v1/params
GET           /api/v1/characteristic-example
POST          /api/v1/characteristic-example/document
GET/POST      /api/v1/settings/{key}
GET           /api/v1/usage/stats
GET           /api/v1/system/info
POST          /api/v1/seed
GET           /health
```

`/users` требует `users`; `/settings/{key}` читается всем, записывается с `users`; демо-данные —
`import`. `/health` публичен и возвращает `{"status":"ok"}`.

`GET /api/v1/usage/stats` требует `models` и собирает статистику автоматически из
`usage_metrics` (все вызовы ИИ: генерация, бенчмарки, распознавание документов, анализы):

```json
{
  "overall": {"calls": 12, "ok": 11, "errors": 1, "prompt_tokens": 5000,
              "completion_tokens": 3000, "total_tokens": 8000,
              "avg_duration_ms": 12000.0, "avg_tps": 19.1, "loops": 0, "last_at": "…"},
  "by_model": [{"model_id":"qwen2.5-1.5b","model_name":"Qwen2.5 1.5B Instruct",
                "calls":12,"ok":11,"errors":1,"prompt_tokens":5000,
                "completion_tokens":3000,"total_tokens":8000,
                "avg_duration_ms":12000.0,"avg_tps":19.1,"loops":0,"last_at":"…"}],
  "by_source": [{"source":"ocr_scan","calls":3,"ok":3,"errors":0,
                 "prompt_tokens":1200,"completion_tokens":400,"total_tokens":1600,
                 "avg_duration_ms":8000.0,"avg_tps":20.0,"loops":0,"last_at":"…"}],
  "by_pair": [{"model_id":"qwen2.5-1.5b","model_name":"Qwen2.5 1.5B Instruct",
               "source":"ocr_scan","calls":3,"ok":3,"errors":0,
               "prompt_tokens":1200,"completion_tokens":400,"total_tokens":1600,
               "avg_duration_ms":8000.0,"avg_tps":20.0,"loops":0,"last_at":"…"}],
  "recent": [{"id":12,"created_at":"…","model_id":"qwen2.5-1.5b",
              "model_name":"Qwen2.5 1.5B Instruct","source":"ocr_scan",
              "prompt_tokens":400,"completion_tokens":150,"duration_ms":7000,
              "tokens_per_sec":21.4,"loop_detected":false,"ok":true,"error":""}]
}
```

`recent` содержит последние 100 записей.

## Долгие запросы

Запросы к ИИ могут длиться минуты. Сервер отвечает `200` и периодически отправляет пробелы, чтобы
прокси не срабатывал по таймауту. Клиент должен дождаться конца тела и затем разобрать JSON.
