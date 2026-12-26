//! Каталог GGUF-моделей: встроенный список, загрузка по URL, обслуживание файлов.

use anyhow::{anyhow, bail, Context, Result};
use futures_util::StreamExt;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Предопределённая модель из каталога.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub url: &'static str,
    /// Примерный размер файла в байтах.
    pub size_approx: u64,
    pub params: &'static str,
    /// Минимальная память для комфортной работы.
    pub min_ram_mb: u32,
    pub recommended: bool,
    /// Модель умеет работать с изображениями (нужен проектор mmproj).
    #[serde(default)]
    pub vision: bool,
    /// Ссылка на проектор для vision-модели.
    #[serde(skip)]
    pub mmproj_url: Option<&'static str>,
    /// Примерный размер проектора в байтах.
    #[serde(skip)]
    pub mmproj_size_approx: u64,
}

/// Встроенный каталог: от совсем крошечных моделей до 1.5B.
pub const CATALOG: &[CatalogEntry] = &[
    CatalogEntry {
        id: "stories260k",
        name: "TinyStories 260K",
        description: "Минимальная модель (~1 МБ). Только для проверки связки: пишет короткие истории, на русском отвечает слабо.",
        url: "https://huggingface.co/ggml-org/models/resolve/main/tinyllamas/stories260K.gguf",
        size_approx: 1_185_376,
        params: "≈0.26M",
        min_ram_mb: 64,
        recommended: false,
        vision: false,
        mmproj_url: None,
        mmproj_size_approx: 0,
    },
    CatalogEntry {
        id: "stories15m",
        name: "TinyStories 15M",
        description: "Крошечная обучаемая модель (~19 МБ). Быстрая, помещается в любой контейнер, но качество — игрушечное.",
        url: "https://huggingface.co/ggml-org/models/resolve/main/tinyllamas/stories15M-q4_0.gguf",
        size_approx: 19_077_344,
        params: "≈15M",
        min_ram_mb: 128,
        recommended: false,
        vision: false,
        mmproj_url: None,
        mmproj_size_approx: 0,
    },
    CatalogEntry {
        id: "gemma3-270m",
        name: "Gemma 3 270M Instruct",
        description: "Маленькая instruct-модель (~250 МБ) с chat-шаблоном. Работает по-русски, отвечает кратко.",
        url: "https://huggingface.co/unsloth/gemma-3-270m-it-GGUF/resolve/main/gemma-3-270m-it-Q4_K_M.gguf",
        size_approx: 253_115_424,
        params: "≈270M",
        min_ram_mb: 512,
        recommended: true,
        vision: false,
        mmproj_url: None,
        mmproj_size_approx: 0,
    },
    CatalogEntry {
        id: "qwen2.5-0.5b",
        name: "Qwen2.5 0.5B Instruct",
        description: "Компактная универсальная модель (~490 МБ). Хороший баланс скорости и качества, уверенно работает по-русски.",
        url: "https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/resolve/main/qwen2.5-0.5b-instruct-q4_k_m.gguf",
        size_approx: 491_400_032,
        params: "≈0.5B",
        min_ram_mb: 1024,
        recommended: true,
        vision: false,
        mmproj_url: None,
        mmproj_size_approx: 0,
    },
    CatalogEntry {
        id: "llama3.2-1b",
        name: "Llama 3.2 1B Instruct",
        description: "Модель на 1 миллиард параметров (~800 МБ). Заметно качественнее мелких, подходит для развёрнутого анализа учеников.",
        url: "https://huggingface.co/unsloth/Llama-3.2-1B-Instruct-GGUF/resolve/main/Llama-3.2-1B-Instruct-Q4_K_M.gguf",
        size_approx: 807_694_368,
        params: "≈1.1B",
        min_ram_mb: 2048,
        recommended: true,
        vision: false,
        mmproj_url: None,
        mmproj_size_approx: 0,
    },
    CatalogEntry {
        id: "qwen2.5-1.5b",
        name: "Qwen2.5 1.5B Instruct",
        description: "Самая качественная модель в каталоге (~990 МБ). Медленнее, но даёт связные развёрнутые ответы по-русски.",
        url: "https://huggingface.co/bartowski/Qwen2.5-1.5B-Instruct-GGUF/resolve/main/Qwen2.5-1.5B-Instruct-Q4_K_M.gguf",
        size_approx: 986_048_768,
        params: "≈1.5B",
        min_ram_mb: 3072,
        recommended: false,
        vision: false,
        mmproj_url: None,
        mmproj_size_approx: 0,
    },
    CatalogEntry {
        id: "gigachat3-lightning",
        name: "GigaChat 3 Lightning (Q6_K)",
        description: "Открытая русскоязычная модель Сбера GigaChat 3 Lightning (MoE, 10B параметров, активных ≈1.8B) от ai-sage, квантование Q6_K (~8.8 ГБ). Сильный русский язык, быстрая за счёт MoE. Нужно ≥10 ГБ свободной RAM (поднимите EDUQUERY_MEMORY_LIMIT до 12g).",
        url: "https://huggingface.co/ai-sage/GigaChat3-10B-A1.8B-GGUF/resolve/main/GigaChat3-10B-A1.8B-q6_k.gguf",
        size_approx: 8_782_240_064,
        params: "10B (A1.8B)",
        min_ram_mb: 10240,
        recommended: false,
        vision: false,
        mmproj_url: None,
        mmproj_size_approx: 0,
    },
    CatalogEntry {
        id: "gigachat3.1-lightning",
        name: "GigaChat 3.1 Lightning (Q4_K_M)",
        description: "Обновлённая GigaChat 3.1 Lightning (MoE, 10B параметров, активных ≈1.8B) от ai-sage, компактное квантование Q4_K_M (~6.5 ГБ). Лучший вариант из GigaChat для сервера с 8–12 ГБ RAM (EDUQUERY_MEMORY_LIMIT не меньше 10g).",
        url: "https://huggingface.co/ai-sage/GigaChat3.1-10B-A1.8B-GGUF/resolve/main/GigaChat3.1-10B-A1.8B-q4_K_M.gguf",
        size_approx: 6_474_702_976,
        params: "10B (A1.8B)",
        min_ram_mb: 8192,
        recommended: false,
        vision: false,
        mmproj_url: None,
        mmproj_size_approx: 0,
    },
    CatalogEntry {
        id: "qwen2.5-vl-3b",
        name: "Qwen2.5-VL 3B Instruct",
        description: "Мультимодальная vision-модель (~1,9 ГБ + проектор ~845 МБ). Читает фотографии грамот и документов, определяет тип документа и извлекает поля. Нужно около 4 ГБ RAM.",
        url: "https://huggingface.co/ggml-org/Qwen2.5-VL-3B-Instruct-GGUF/resolve/main/Qwen2.5-VL-3B-Instruct-Q4_K_M.gguf",
        size_approx: 1_930_000_000,
        params: "≈3B (vision)",
        min_ram_mb: 4096,
        recommended: true,
        vision: true,
        mmproj_url: Some("https://huggingface.co/ggml-org/Qwen2.5-VL-3B-Instruct-GGUF/resolve/main/mmproj-Qwen2.5-VL-3B-Instruct-Q8_0.gguf"),
        mmproj_size_approx: 845_000_000,
    },
];

/// Найти запись каталога по id.
pub fn catalog_entry(id: &str) -> Option<&'static CatalogEntry> {
    CATALOG.iter().find(|e| e.id == id)
}

/// Является ли модель из каталога vision-моделью.
pub fn is_vision(id: &str) -> bool {
    catalog_entry(id).map(|e| e.vision).unwrap_or(false)
}

/// Каталог для API: к записям добавляются сведения о проекторе и общем размере.
pub fn catalog_json() -> Vec<serde_json::Value> {
    CATALOG
        .iter()
        .map(|e| {
            let total = e.size_approx.saturating_add(e.mmproj_size_approx);
            let mut v = serde_json::to_value(e).unwrap_or_else(|_| serde_json::json!({}));
            if let Some(obj) = v.as_object_mut() {
                obj.insert("vision".into(), serde_json::json!(e.vision));
                obj.insert("mmproj_size_approx".into(), serde_json::json!(e.mmproj_size_approx));
                obj.insert("total_size_approx".into(), serde_json::json!(total));
            }
            v
        })
        .collect()
}

/// Кандидаты зеркал для произвольной ссылки Hugging Face.
pub fn candidate_urls_for(url: &str) -> Vec<String> {
    let mut urls: Vec<String> = Vec::new();
    let rest = url.strip_prefix("https://huggingface.co/");
    if let Ok(mirror) = std::env::var("EDUQUERY_HF_MIRROR") {
        let mirror = mirror.trim().trim_end_matches('/');
        if !mirror.is_empty() {
            if let Some(rest) = rest {
                urls.push(format!("{mirror}/{rest}"));
            }
        }
    }
    urls.push(url.to_string());
    if let Some(rest) = rest {
        let fallback = format!("https://hf-mirror.com/{rest}");
        if !urls.iter().any(|u| u == &fallback) {
            urls.push(fallback);
        }
    }
    urls.dedup();
    urls
}

/// Откуда скачивать модель: основной адрес Hugging Face, зеркало из
/// `EDUQUERY_HF_MIRROR` (если задано) и публичное зеркало hf-mirror.com.
/// Порядок: сначала настроенное зеркало, затем оригинал, затем запасное.
pub fn candidate_urls(entry: &CatalogEntry) -> Vec<String> {
    candidate_urls_for(entry.url)
}

/// Зарегистрированная в БД модель.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelRecord {
    pub id: String,
    pub name: String,
    pub file_path: String,
    pub size_bytes: i64,
    pub sha256: String,
    pub params_json: String,
    pub source: String,
    pub created_at: String,
}

/// Менеджер файлов моделей: скачивание, проверка, удаление.
pub struct ModelStore {
    dir: PathBuf,
    /// Активные загрузки (id -> прогресс), чтобы не качать дважды.
    downloads: Arc<Mutex<Vec<DownloadState>>>,
    /// Токены отмены активных загрузок.
    cancels: Arc<Mutex<HashMap<String, CancellationToken>>>,
}

/// Снимает токен отмены при любом завершении загрузки — успехе, ошибке или остановке.
struct CancelGuard {
    cancels: Arc<Mutex<HashMap<String, CancellationToken>>>,
    id: String,
}

impl Drop for CancelGuard {
    fn drop(&mut self) {
        self.cancels.lock().unwrap().remove(&self.id);
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DownloadState {
    pub id: String,
    pub name: String,
    pub received: u64,
    pub total: u64,
    pub status: String,
    pub error: Option<String>,
    pub file: Option<String>,
    /// Текущее зеркало (для диагностики).
    pub url: Option<String>,
    /// Что качается сейчас: model | mmproj.
    pub phase: String,
}

impl ModelStore {
    pub fn new(dir: PathBuf) -> Self {
        std::fs::create_dir_all(&dir).ok();
        Self {
            dir,
            downloads: Arc::new(Mutex::new(Vec::new())),
            cancels: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Путь файла модели по id (без проверки существования).
    pub fn path_for(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.gguf"))
    }

    /// Путь проектора vision-модели (mmproj).
    pub fn path_mmproj_for(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.mmproj.gguf"))
    }

    /// Есть ли у скачанной модели проектор для изображений.
    pub fn has_mmproj(&self, id: &str) -> bool {
        self.path_mmproj_for(id).exists()
    }

    /// Список скачанных файлов.
    pub fn list_files(&self) -> Vec<(String, u64)> {
        let mut out = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for e in entries.flatten() {
                let p = e.path();
                let fname = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if fname.ends_with(".mmproj.gguf") {
                    continue; // проектор — часть vision-модели, а не отдельная модель
                }
                if p.extension().and_then(|s| s.to_str()) == Some("gguf") {
                    let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                    let name = p
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_default();
                    out.push((name, size));
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Недокачанные модели (`.gguf.part`): их можно продолжить, не начиная заново.
    pub fn partials(&self) -> Vec<(String, u64)> {
        let mut map: HashMap<String, u64> = HashMap::new();
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for e in entries.flatten() {
                let p = e.path();
                let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                let id = if let Some(id) = name.strip_suffix(".mmproj.gguf.part") {
                    Some(id)
                } else if let Some(id) = name.strip_suffix(".gguf.part") {
                    if name.ends_with(".mmproj.gguf.part") { None } else { Some(id) }
                } else {
                    None
                };
                if let Some(id) = id {
                    let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                    *map.entry(id.to_string()).or_insert(0) += size;
                }
            }
        }
        let mut out: Vec<(String, u64)> = map.into_iter().collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Сверить файлы на диске и таблицу `models`:
    /// найденные GGUF регистрируются, записи без файла удаляются.
    pub fn reconcile(&self, db: &crate::db::Db) -> Result<()> {
        let conn = db.conn();
        for (id, size) in self.list_files() {
            let known: Option<String> = conn
                .query_row("SELECT id FROM models WHERE id = ?1", [&id], |r| r.get(0))
                .optional()?;
            if known.is_none() {
                let path = self.path_for(&id).to_string_lossy().to_string();
                conn.execute(
                    "INSERT INTO models(id, name, file_path, size_bytes, sha256, params_json, source)
                     VALUES (?1, ?1, ?2, ?3, '', '{}', 'local')",
                    rusqlite::params![id, path, size],
                )?;
            }
        }
        let rows: Vec<(String, String)> = {
            let mut stmt = conn.prepare("SELECT id, file_path FROM models")?;
            let it = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            it.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (id, path) in rows {
            if !Path::new(&path).exists() {
                conn.execute("DELETE FROM models WHERE id = ?1", [&id])?;
            }
        }
        Ok(())
    }

    /// Удалить файл модели.
    pub fn delete(&self, id: &str) -> Result<()> {
        if self.is_running(id) {
            bail!("сначала остановите загрузку модели");
        }
        for path in [
            self.path_for(id),
            self.path_mmproj_for(id),
            self.dir.join(format!("{id}.gguf.part")),
            self.dir.join(format!("{id}.mmproj.gguf.part")),
        ] {
            if path.exists() {
                std::fs::remove_file(&path)
                    .with_context(|| format!("не удалось удалить {}", path.display()))?;
            }
        }
        Ok(())
    }

    /// Удалить только недокачанный файл, не трогая готовую модель.
    pub fn delete_partial(&self, id: &str) -> Result<bool> {
        if self.is_running(id) {
            bail!("сначала остановите загрузку модели");
        }
        let mut existed = false;
        for part in [
            self.dir.join(format!("{id}.gguf.part")),
            self.dir.join(format!("{id}.mmproj.gguf.part")),
        ] {
            if part.exists() {
                existed = true;
                std::fs::remove_file(&part)
                    .with_context(|| format!("не удалось удалить {}", part.display()))?;
            }
        }
        self.downloads.lock().unwrap().retain(|d| d.id != id);
        Ok(existed)
    }

    /// Остановить активную загрузку. Файл `.gguf.part` остаётся на диске.
    pub fn cancel(&self, id: &str) -> bool {
        let token = self.cancels.lock().unwrap().get(id).cloned();
        match token {
            Some(t) => {
                t.cancel();
                true
            }
            None => false,
        }
    }

    /// Идёт ли сейчас загрузка этого id.
    pub fn is_running(&self, id: &str) -> bool {
        self.cancels.lock().unwrap().contains_key(id)
    }

    pub fn downloads(&self) -> Vec<DownloadState> {
        self.downloads.lock().unwrap().clone()
    }

    fn update_download(&self, id: &str, f: impl FnOnce(&mut DownloadState)) {
        let mut list = self.downloads.lock().unwrap();
        if let Some(d) = list.iter_mut().find(|d| d.id == id) {
            f(d);
        }
    }

    fn mark_cancelled(&self, id: &str) {
        self.update_download(id, |d| {
            d.status = "cancelled".into();
            d.error = None;
        });
    }

    fn cancelled_error(&self, id: &str) -> anyhow::Error {
        self.mark_cancelled(id);
        anyhow!("загрузка остановлена")
    }

    /// Скачать модель в файл `<id>.gguf`, а для vision-модели — ещё и проектор
    /// `<id>.mmproj.gguf`. Недокачанные `.part` сохраняются между попытками:
    /// скачивание продолжается с места обрыва (HTTP Range).
    pub async fn download(
        &self,
        id: &str,
        name: &str,
        urls: &[String],
        expected_size: Option<u64>,
        mmproj_urls: &[String],
        mmproj_expected_size: u64,
    ) -> Result<PathBuf> {
        let target = self.path_for(id);
        let mm_target = self.path_mmproj_for(id);
        let need_mmproj = !mmproj_urls.is_empty() && !mm_target.exists();
        if target.exists() && !need_mmproj {
            self.update_download(id, |d| {
                d.status = "done".into();
                d.file = Some(target.to_string_lossy().to_string());
            });
            return Ok(target);
        }
        if urls.is_empty() && !target.exists() {
            bail!("нет ссылки для скачивания модели");
        }
        if self.is_running(id) {
            bail!("модель уже скачивается");
        }

        let tmp = target.with_extension("gguf.part");
        let mm_tmp = self.dir.join(format!("{id}.mmproj.gguf.part"));
        let token = CancellationToken::new();
        {
            let mut list = self.downloads.lock().unwrap();
            list.retain(|d| d.id != id);
            let (phase, partial) = if !target.exists() {
                ("model", std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0))
            } else {
                ("mmproj", std::fs::metadata(&mm_tmp).map(|m| m.len()).unwrap_or(0))
            };
            list.push(DownloadState {
                id: id.to_string(),
                name: name.to_string(),
                received: partial,
                total: if phase == "mmproj" { mmproj_expected_size } else { 0 },
                status: "running".into(),
                error: None,
                file: None,
                url: if phase == "model" { urls.first().cloned() } else { mmproj_urls.first().cloned() },
                phase: phase.into(),
            });
            self.cancels
                .lock()
                .unwrap()
                .insert(id.to_string(), token.clone());
        }
        let _guard = CancelGuard {
            cancels: self.cancels.clone(),
            id: id.to_string(),
        };

        let client = reqwest::Client::builder()
            .user_agent(concat!("eduquery/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(60 * 60))
            .build()
            .context("не удалось создать HTTP-клиент")?;

        if !target.exists() {
            self.update_download(id, |d| d.phase = "model".into());
            self.download_file(&client, id, &target, &tmp, urls, expected_size, "модель", &token)
                .await?;
        }
        if need_mmproj {
            self.update_download(id, |d| {
                d.phase = "mmproj".into();
                d.received = std::fs::metadata(&mm_tmp).map(|m| m.len()).unwrap_or(0);
                d.total = mmproj_expected_size;
                d.error = None;
            });
            self.download_file(
                &client,
                id,
                &mm_target,
                &mm_tmp,
                mmproj_urls,
                Some(mmproj_expected_size),
                "проектор изображений",
                &token,
            )
            .await?;
        }

        let size = tokio::fs::metadata(&target).await.map(|m| m.len()).unwrap_or(0);
        self.update_download(id, |d| {
            d.status = "done".into();
            d.file = Some(target.to_string_lossy().to_string());
            d.received = size;
            d.total = size;
            d.phase = "done".into();
        });
        tracing::info!("модель {id} скачана ({size} байт)");
        Ok(target)
    }

    /// Скачать один файл (модель или проектор) с проверкой GGUF и докачкой.
    async fn download_file(
        &self,
        client: &reqwest::Client,
        id: &str,
        target: &Path,
        tmp: &Path,
        urls: &[String],
        expected_size: Option<u64>,
        what: &str,
        token: &CancellationToken,
    ) -> Result<()> {
        if urls.is_empty() {
            bail!("нет ссылки для скачивания: {what}");
        }
        let mut last_err: Option<anyhow::Error> = None;
        // Несколько кругов по зеркалам: сеть может моргнуть на любом из них.
        for round in 0..3u32 {
            if token.is_cancelled() {
                return Err(self.cancelled_error(id));
            }
            for url in urls {
                if token.is_cancelled() {
                    return Err(self.cancelled_error(id));
                }
                self.update_download(id, |d| {
                    d.status = "running".into();
                    d.error = None;
                    d.url = Some(url.clone());
                });
                match self.download_one(client, url, tmp, id, token).await {
                    Ok(()) => {
                        // Проверяем GGUF-магию — иначе на диск попадёт HTML-страница.
                        let mut magic = [0u8; 4];
                        {
                            use tokio::io::AsyncReadExt;
                            let mut f = tokio::fs::File::open(tmp)
                                .await
                                .context("ошибка чтения скачанного файла")?;
                            let _ = f.read_exact(&mut magic).await;
                        }
                        if &magic != b"GGUF" {
                            let _ = tokio::fs::remove_file(tmp).await;
                            let msg = format!(
                                "скачанный файл ({what}) не является GGUF (возможно, ссылка устарела)"
                            );
                            self.update_download(id, |d| {
                                d.status = "error".into();
                                d.error = Some(msg.clone());
                            });
                            bail!("{msg}");
                        }

                        let size = tokio::fs::metadata(tmp).await.map(|m| m.len()).unwrap_or(0);
                        if let Some(expected) = expected_size.filter(|s| *s > 0) {
                            if size * 10 < expected * 9 {
                                let _ = tokio::fs::remove_file(tmp).await;
                                let msg = format!(
                                    "файл ({what}) слишком мал: {size} байт вместо ожидаемых ~{expected}; ссылка могла устареть"
                                );
                                self.update_download(id, |d| {
                                    d.status = "error".into();
                                    d.error = Some(msg.clone());
                                });
                                bail!("{msg}");
                            }
                        }

                        tokio::fs::rename(tmp, target)
                            .await
                            .with_context(|| format!("не удалось переместить {}", tmp.display()))?;
                        self.update_download(id, |d| {
                            d.received = size;
                            d.total = size;
                        });
                        tracing::info!("{what} {id} скачана ({size} байт)");
                        return Ok(());
                    }
                    Err(e) => {
                        if token.is_cancelled() {
                            return Err(self.cancelled_error(id));
                        }
                        tracing::warn!("не удалось скачать {what} {id} с {url}: {e:#}");
                        let msg = format!("{e:#}");
                        last_err = Some(e);
                        self.update_download(id, |d| d.error = Some(msg));
                    }
                }
            }
            if round < 2 {
                let pause = Duration::from_secs(2 * (round as u64 + 1));
                self.update_download(id, |d| {
                    d.status = "running".into();
                    d.error = Some("обрыв связи, повторяю попытку…".into());
                });
                tokio::select! {
                    _ = token.cancelled() => return Err(self.cancelled_error(id)),
                    _ = tokio::time::sleep(pause) => {}
                }
            }
        }

        let msg = last_err
            .map(|e| format!("{e:#}"))
            .unwrap_or_else(|| format!("не удалось скачать {what}"));
        self.update_download(id, |d| {
            d.status = "error".into();
            d.error = Some(msg.clone());
        });
        Err(anyhow!(msg).context(format!("не удалось скачать {what}")))
    }

    /// Одна попытка скачивания с докачкой. Не удаляет `.part` при обрыве.
    async fn download_one(
        &self,
        client: &reqwest::Client,
        url: &str,
        dest: &Path,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<()> {
        use tokio::io::AsyncWriteExt;

        if cancel.is_cancelled() {
            bail!("загрузка остановлена");
        }
        let have = tokio::fs::metadata(dest).await.map(|m| m.len()).unwrap_or(0);
        let mut req = client.get(url);
        if have > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
        }
        let resp = tokio::select! {
            _ = cancel.cancelled() => bail!("загрузка остановлена"),
            r = req.send() => r.with_context(|| format!("не удалось подключиться к {url}"))?,
        };
        let status = resp.status();
        if status.as_u16() == 416 {
            return Ok(()); // файл уже скачан целиком
        }
        if !status.is_success() {
            bail!("{url}: HTTP {status}");
        }

        let resumed = status.as_u16() == 206;
        let total = if resumed {
            resp.headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.rsplit('/').next())
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0)
        } else {
            resp.content_length().unwrap_or(0)
        };
        let mut received = if resumed { have } else { 0 };
        let mut file = if resumed && have > 0 {
            tokio::fs::OpenOptions::new().append(true).open(dest).await?
        } else {
            tokio::fs::File::create(dest).await?
        };

        self.update_download(id, |d| {
            d.received = received;
            d.total = total;
        });

        let mut stream = resp.bytes_stream();
        loop {
            let next = tokio::select! {
                _ = cancel.cancelled() => bail!("загрузка остановлена"),
                next = tokio::time::timeout(Duration::from_secs(60), stream.next()) => {
                    next.map_err(|_| anyhow!("таймаут: нет данных 60 секунд"))?
                }
            };
            let Some(chunk) = next else { break };
            let chunk = chunk?;
            file.write_all(&chunk).await.context("ошибка записи файла модели")?;
            received += chunk.len() as u64;
            self.update_download(id, |d| d.received = received);
        }
        file.flush().await.context("ошибка сброса файла модели")?;
        drop(file);

        if total > 0 && received < total {
            bail!("соединение оборвалось: получено {received} из {total} байт");
        }
        Ok(())
    }

    /// sha256 файла.
    pub fn sha256(path: &Path) -> Result<String> {
        use sha2::{Digest, Sha256};
        use std::io::Read;
        let mut f = std::fs::File::open(path)
            .with_context(|| format!("не удалось прочитать {}", path.display()))?;
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        Ok(format!("{:x}", h.finalize()))
    }
}

/// Квантизация основного файла GGUF по метаданным `general.file_type`.
/// Возвращает `None`, если файл не читается или не является GGUF.
pub fn gguf_quantization(path: &Path) -> Option<String> {
    use std::io::BufReader;
    let file = std::fs::File::open(path).ok()?;
    let ft = read_gguf_file_type(BufReader::new(file)).ok()?;
    Some(gguf_file_type_name(ft))
}

/// Человекочитаемое имя типа файла GGUF (как в llama.cpp).
pub fn gguf_file_type_name(ft: u32) -> String {
    let name = match ft {
        0 => "F32",
        1 => "F16",
        2 => "Q4_0",
        3 => "Q4_1",
        7 => "Q8_0",
        8 => "Q5_0",
        9 => "Q5_1",
        10 => "Q2_K",
        11 => "Q3_K_S",
        12 => "Q3_K_M",
        13 => "Q3_K_L",
        14 => "Q4_K_S",
        15 => "Q4_K_M",
        16 => "Q5_K_S",
        17 => "Q5_K_M",
        18 => "Q6_K",
        19 => "IQ2_XXS",
        20 => "IQ2_XS",
        21 => "Q2_K_S",
        22 => "IQ3_XS",
        23 => "IQ3_XXS",
        24 => "IQ1_S",
        25 => "IQ4_NL",
        26 => "IQ3_S",
        27 => "IQ3_M",
        28 => "IQ2_S",
        29 => "IQ2_M",
        30 => "IQ4_XS",
        31 => "IQ1_M",
        32 => "BF16",
        33 => "Q4_0_4_4",
        34 => "Q4_0_4_8",
        35 => "Q4_0_8_8",
        36 => "TQ1_0",
        37 => "TQ2_0",
        38 => "IQ4_NL_4_4",
        39 => "IQ4_NL_4_8",
        40 => "IQ4_NL_8_8",
        41 => "MXFP4_MOE",
        other => return format!("file_type={other}"),
    };
    name.to_string()
}

fn read_gguf_file_type<R: std::io::Read + std::io::Seek>(mut r: R) -> Result<u32> {
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic).context("не удалось прочитать сигнатуру GGUF")?;
    if &magic != b"GGUF" {
        bail!("файл не является GGUF");
    }
    let _version = read_le_u32(&mut r)?;
    let _tensor_count = read_le_u64(&mut r)?;
    let kv_count = read_le_u64(&mut r)?;
    if kv_count > 1_000_000 {
        bail!("некорректное число метаданных GGUF");
    }
    for _ in 0..kv_count {
        let key_len = read_le_u64(&mut r)?;
        if key_len > 1024 * 1024 {
            bail!("слишком длинный ключ метаданных GGUF");
        }
        let mut key_buf = vec![0u8; key_len as usize];
        r.read_exact(&mut key_buf)?;
        let key = String::from_utf8_lossy(&key_buf);
        let value_type = read_le_u32(&mut r)?;
        if key == "general.file_type" {
            return match value_type {
                4 | 5 => read_le_u32(&mut r),
                10 | 11 => Ok(read_le_u64(&mut r)? as u32),
                _ => {
                    skip_gguf_value(&mut r, value_type, 0)?;
                    bail!("general.file_type имеет неожиданный тип {value_type}");
                }
            };
        }
        skip_gguf_value(&mut r, value_type, 0)?;
    }
    bail!("в метаданных GGUF нет general.file_type")
}

fn read_le_u32<R: std::io::Read>(r: &mut R) -> Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn read_le_u64<R: std::io::Read>(r: &mut R) -> Result<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

fn skip_gguf_bytes<R: std::io::Seek>(r: &mut R, n: u64) -> Result<()> {
    use std::io::SeekFrom;
    let n = i64::try_from(n).map_err(|_| anyhow!("слишком большое значение GGUF"))?;
    r.seek(SeekFrom::Current(n))?;
    Ok(())
}

fn skip_gguf_value<R: std::io::Read + std::io::Seek>(
    r: &mut R,
    value_type: u32,
    depth: u32,
) -> Result<()> {
    if depth > 8 {
        bail!("слишком глубокая вложенность метаданных GGUF");
    }
    match value_type {
        0 | 1 | 7 => skip_gguf_bytes(r, 1),
        2 | 3 => skip_gguf_bytes(r, 2),
        4 | 5 | 6 => skip_gguf_bytes(r, 4),
        8 => {
            let len = read_le_u64(r)?;
            skip_gguf_bytes(r, len)
        }
        9 => {
            let elem_type = read_le_u32(r)?;
            let count = read_le_u64(r)?;
            let fixed = match elem_type {
                0 | 1 | 7 => 1u64,
                2 | 3 => 2,
                4 | 5 | 6 => 4,
                10 | 11 | 12 => 8,
                _ => 0,
            };
            if fixed > 0 {
                let total = count
                    .checked_mul(fixed)
                    .ok_or_else(|| anyhow!("переполнение размера массива GGUF"))?;
                skip_gguf_bytes(r, total)
            } else {
                if count > 5_000_000 {
                    bail!("слишком большой массив метаданных GGUF");
                }
                for _ in 0..count {
                    skip_gguf_value(r, elem_type, depth + 1)?;
                }
                Ok(())
            }
        }
        10 | 11 | 12 => skip_gguf_bytes(r, 8),
        other => bail!("неизвестный тип значения GGUF: {other}"),
    }
}

#[cfg(test)]
mod gguf_tests {
    use super::*;
    use std::io::Cursor;

    fn key(out: &mut Vec<u8>, k: &str, ty: u32) {
        out.extend_from_slice(&(k.len() as u64).to_le_bytes());
        out.extend_from_slice(k.as_bytes());
        out.extend_from_slice(&ty.to_le_bytes());
    }

    #[test]
    fn reads_file_type_after_other_metadata() {
        let mut data = Vec::new();
        data.extend_from_slice(b"GGUF");
        data.extend_from_slice(&3u32.to_le_bytes());
        data.extend_from_slice(&0u64.to_le_bytes());
        data.extend_from_slice(&3u64.to_le_bytes());

        key(&mut data, "general.architecture", 8);
        data.extend_from_slice(&5u64.to_le_bytes());
        data.extend_from_slice(b"llama");

        key(&mut data, "tokenizer.ggml.scores", 9);
        data.extend_from_slice(&6u32.to_le_bytes()); // f32
        data.extend_from_slice(&2u64.to_le_bytes());
        data.extend_from_slice(&1.0f32.to_le_bytes());
        data.extend_from_slice(&2.0f32.to_le_bytes());

        key(&mut data, "general.file_type", 4);
        data.extend_from_slice(&15u32.to_le_bytes());

        let ft = read_gguf_file_type(Cursor::new(data)).unwrap();
        assert_eq!(ft, 15);
        assert_eq!(gguf_file_type_name(ft), "Q4_K_M");
        assert_eq!(gguf_file_type_name(7), "Q8_0");
        assert_eq!(gguf_file_type_name(999), "file_type=999");
    }
}
