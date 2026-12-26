//! Сведения об оборудовании и окружении для отчётов и бенчмарков.
//!
//! Всё собирается локально из `/proc` и `/etc/os-release`; внешние сервисы не
//! используются. GPU определяется только если в системе есть `nvidia-smi`
//! (в CPU-контейнере его обычно нет).

use axum::{extract::State, Json};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use crate::server::AppState;

/// Собрать сведения об окружении и установленных моделях.
pub fn collect(state: &AppState) -> Value {
    let (ram_total_mb, ram_available_mb) = meminfo_mb();
    let (cpu_model, cpu_cores, cpu_threads) = cpu_info();
    let models = installed_models(state);
    let models_dir_bytes = dir_size_gguf(&state.data_dir.join("models"));
    let engine_dir_bytes = dir_size(&state.data_dir.join("engine"));
    let (engine_variant, variant_from_env) = crate::admin_api::configured_variant(state);
    json!({
        "app_version": env!("CARGO_PKG_VERSION"),
        "os": os_name(),
        "kernel": read_trim("/proc/sys/kernel/osrelease").unwrap_or_default(),
        "arch": std::env::consts::ARCH,
        "cpu_model": cpu_model,
        "cpu_cores": cpu_cores,
        "cpu_threads": cpu_threads,
        "ram_total_mb": ram_total_mb,
        "ram_available_mb": ram_available_mb,
        "process_rss_mb": process_rss_mb(),
        "gpus": nvidia_gpus(),
        "engine": {
            "installed": state.engine.installed(),
            "variant": engine_variant,
            "variant_from_env": variant_from_env,
            "installed_variant": state.engine.installed_variant(),
            "devices": state.engine.devices(),
            "loaded": state.engine.loaded_models(),
        },
        "models": models,
        "models_total_bytes": models_dir_bytes,
        "engine_total_bytes": engine_dir_bytes,
    })
}

/// `GET /api/v1/system/info` — версия, ОС, процессор, память, GPU и модели.
pub async fn system_info(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(collect(&state))
}

fn installed_models(state: &AppState) -> Vec<Value> {
    state
        .store
        .list_files()
        .into_iter()
        .map(|(id, size)| {
            let path = state.store.path_for(&id);
            let quantization = crate::models::gguf_quantization(&path).unwrap_or_default();
            let has_mmproj = state.store.has_mmproj(&id);
            json!({
                "id": id,
                "name": crate::models::catalog_entry(&id)
                    .map(|c| c.name.to_string())
                    .unwrap_or_else(|| id.clone()),
                "size_bytes": size,
                "quantization": quantization,
                "has_mmproj": has_mmproj,
            })
        })
        .collect()
}

fn read_trim(path: &str) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn os_name() -> String {
    if let Ok(text) = std::fs::read_to_string("/etc/os-release") {
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("PRETTY_NAME=") {
                let name = rest.trim().trim_matches('"').trim_matches('\'');
                if !name.is_empty() {
                    return name.to_string();
                }
            }
        }
    }
    std::env::consts::OS.to_string()
}

fn meminfo_mb() -> (Option<f64>, Option<f64>) {
    let Ok(text) = std::fs::read_to_string("/proc/meminfo") else {
        return (None, None);
    };
    let mut total = None;
    let mut avail = None;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let key = parts.next().unwrap_or("");
        let kb: Option<f64> = parts.next().and_then(|v| v.parse().ok());
        match key {
            "MemTotal:" => total = kb.map(|v| (v / 1024.0 * 10.0).round() / 10.0),
            "MemAvailable:" => avail = kb.map(|v| (v / 1024.0 * 10.0).round() / 10.0),
            _ => {}
        }
    }
    (total, avail)
}

fn process_rss_mb() -> Option<f64> {
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = text.lines().find(|l| l.starts_with("VmRSS:"))?;
    let kb: f64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some((kb / 1024.0 * 10.0).round() / 10.0)
}

fn cpu_info() -> (Option<String>, Option<u32>, Option<u32>) {
    let Ok(text) = std::fs::read_to_string("/proc/cpuinfo") else {
        let threads = std::thread::available_parallelism().ok().map(|n| n.get() as u32);
        return (None, None, threads);
    };
    let mut model = None;
    let mut threads = 0u32;
    let mut physical_ids: HashSet<String> = HashSet::new();
    let mut cur_phys = String::new();
    let mut cur_core = String::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "processor" => {
                if threads > 0 {
                    record_core(&mut physical_ids, &cur_phys, &cur_core);
                }
                threads += 1;
                cur_phys.clear();
                cur_core.clear();
            }
            "model name" if model.is_none() => model = Some(value.to_string()),
            "physical id" => cur_phys = value.to_string(),
            "core id" => cur_core = value.to_string(),
            _ => {}
        }
    }
    record_core(&mut physical_ids, &cur_phys, &cur_core);
    let cores = if physical_ids.is_empty() {
        None
    } else {
        Some(physical_ids.len() as u32)
    };
    let threads = if threads == 0 {
        std::thread::available_parallelism().ok().map(|n| n.get() as u32)
    } else {
        Some(threads)
    };
    (model, cores, threads)
}

fn record_core(set: &mut HashSet<String>, phys: &str, core: &str) {
    if !core.is_empty() {
        set.insert(format!("{phys}:{core}"));
    }
}

fn nvidia_gpus() -> Vec<Value> {
    let Ok(out) = std::process::Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,memory.total,driver_version",
            "--format=csv,noheader,nounits",
        ])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
            if parts.is_empty() || parts[0].is_empty() {
                return None;
            }
            Some(json!({
                "name": parts.first().copied().unwrap_or(""),
                "memory_mb": parts.get(1).and_then(|v| v.parse::<f64>().ok()),
                "driver": parts.get(2).copied().unwrap_or(""),
            }))
        })
        .collect()
}

fn dir_size(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for e in entries.flatten() {
        let p = e.path();
        if let Ok(meta) = e.metadata() {
            if meta.is_file() {
                total = total.saturating_add(meta.len());
            } else if meta.is_dir() {
                total = total.saturating_add(dir_size(&p));
            }
        }
    }
    total
}

fn dir_size_gguf(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for e in entries.flatten() {
        let p = e.path();
        if let Ok(meta) = e.metadata() {
            if meta.is_file() && p.extension().and_then(|s| s.to_str()) == Some("gguf") {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}
