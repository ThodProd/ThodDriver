//! Driver Booster: поиск, скачивание и установка драйверов через сервер Driver Booster.
//!
//! Полный порт `driver_booster_module.py` на Rust. Каждая функция исходного
//! модуля сохранена:
//!   * `collect_installed_devices` — сбор устройств через WMI/CIM (с запасным `wmic`);
//!   * `encode_request` / `query_updates` / `parse_response` — запрос к `worker.php`;
//!   * `download_driver` — скачивание файла драйвера;
//!   * `_default_installer` / `install_driver` — установка через `dbinst.exe`;
//!   * `update_drivers` — полный конвейер «поиск → скачивание → установка».
//!
//! Протокол `worker.php` восстановлен по реальным логам установленного Driver
//! Booster (`Logs/Scan/<дата>.log`) и проверен живым запросом:
//!   * POST JSON, обязательно сжатый gzip (`Content-Encoding: gzip`);
//!   * тело: `{"map":[{"m":MD5(h),"h":h} ...],"applist":{},"retrytimes":0,
//!     "extend":0,"timeout":30,"user":{...},"list":{MD5(device_id):{hid,vern,date}}}`;
//!   * ответ тоже gzip-JSON: `{"count":-1,"list":{...}}`, где `list` — обновления;
//!   * файл драйвера лежит по адресу `http://www.cd4o.com/drivers/<url>`.
#![allow(dead_code)]

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// ---------------------------------------------------------------------------
// Configuration (matches local layout of the program)
// ---------------------------------------------------------------------------
pub const INSTALL_DIR: &str = r"C:\Program Files (x86)\IObit\Driver Booster";
pub const WORKER_URL: &str = "https://s1.driverboosterscan.com/worker.php";
pub const DOWNLOAD_BASE: &str = "http://www.cd4o.com/drivers/";
const USER_AGENT: &str = "Driver Booster/8.0.1.166";
/// Версия базы Driver Booster, которую присылает настоящий сканер.
const DB_VERSION: &str = "8.0.1.166";
/// Сколько устройств отправлять за один запрос. Тело сжимается gzip, поэтому
/// ограничение в основном страховка от слишком больших пакетов.
const DEVICES_PER_REQUEST: usize = 120;

fn install_dir() -> PathBuf {
    PathBuf::from(INSTALL_DIR)
}

fn scan_config() -> PathBuf {
    install_dir().join("ScanData").join("config.ini")
}

fn download_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("IObit")
        .join("Driver Booster")
        .join("Download")
}

fn dbinst_x64() -> PathBuf {
    install_dir().join("DpInst").join("x64").join("dbinst.exe")
}

fn dbinst_x86() -> PathBuf {
    install_dir().join("DpInst").join("x86").join("dbinst.exe")
}

// ---------------------------------------------------------------------------
// Data model
// ---------------------------------------------------------------------------
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DeviceEntry {
    /// e.g. "HDAUDIO\\FUNC_01&VEN_10DE&DEV_00AF"
    #[serde(default)]
    pub dev_id: String,
    /// short id / pair as used in the log, e.g. "172/10"
    #[serde(default)]
    pub drv_id: String,
    /// human-readable name
    #[serde(default)]
    pub name: String,
    /// installed driver version, e.g. "30.100.2413.49"
    #[serde(default)]
    pub current_version: String,
    /// installed driver date, e.g. "2024-03-29"
    #[serde(default)]
    pub driver_date: String,
    /// e.g. "33554432"
    #[serde(default)]
    pub os: String,
    /// e.g. "56624859"
    #[serde(default)]
    pub app_os: String,
    /// HardwareID values reported by Windows (used for the server `map`).
    #[serde(default)]
    pub hardware_ids: Vec<String>,
    /// CompatibleID values reported by Windows (used for the server `map`).
    #[serde(default)]
    pub compatible_ids: Vec<String>,
}

impl DeviceEntry {
    fn new(dev_id: String, name: String, current_version: String) -> Self {
        Self {
            dev_id,
            drv_id: String::new(),
            name,
            current_version,
            driver_date: String::new(),
            os: String::new(),
            app_os: String::new(),
            hardware_ids: Vec::new(),
            compatible_ids: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DriverUpdate {
    pub name: String,
    pub dev_id: String,
    pub current_version: String,
    pub new_version: String,
    pub release_date: String,
    pub download_url: String,
    pub hash_key: String,
    /// Raw server item kept for forward-compat
    pub raw: serde_json::Value,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct UpdateResult {
    pub name: String,
    pub dev_id: String,
    pub current_version: String,
    pub new_version: String,
    pub downloaded: Option<String>,
    pub install_code: Option<i32>,
    pub error: Option<String>,
}

/// Живой прогресс скачивания одного пакета.
#[derive(Debug, Clone, Copy, Default)]
pub struct DownloadProgress {
    pub written: u64,
    pub total: u64,
    pub speed: f64,
    /// Сервер не отдаёт данные: соединение переподключается или ждёт ответа.
    pub stalled: bool,
}

/// Итог скачивания: готовый файл, отмена пользователем или ошибка.
#[derive(Debug)]
pub enum DownloadOutcome {
    Done(PathBuf),
    Cancelled,
    Failed(String),
}

/// События пакетного обновления для интерфейса.
#[derive(Debug, Clone)]
pub enum UpdateEvent {
    Download { index: usize, total: usize, progress: DownloadProgress },
    Downloaded { index: usize },
    Installing { index: usize },
    Installed { index: usize, code: i32, reboot: bool },
    Failed { index: usize, message: String },
}

// ---------------------------------------------------------------------------
// 1. Scan: collect installed devices/drivers
// ---------------------------------------------------------------------------
#[derive(Debug, Deserialize)]
struct PnpRow {
    // Win32_PnPEntity / Win32_PnPSignedDriver use "DeviceID" (capital ID).
    #[serde(rename = "DeviceID", alias = "DeviceId")]
    device_id: Option<String>,
    #[serde(rename = "Name", alias = "DeviceName")]
    name: Option<String>,
    #[serde(rename = "DriverVersion")]
    driver_version: Option<String>,
    #[serde(rename = "DriverDate")]
    driver_date: Option<String>,
    #[serde(rename = "HardwareID")]
    hardware_ids: Option<Vec<Option<String>>>,
    #[serde(rename = "CompatibleID")]
    compatible_ids: Option<Vec<Option<String>>>,
}

/// Enumerate installed devices via WMI (Windows).
///
/// Primary source: `Win32_PnPSignedDriver` (реальные версии и даты драйверов)
/// плюс `Win32_PnPEntity` (HardwareID/CompatibleID). Fallback: `wmic ... /format:csv`,
/// exactly like the Python module's `wmi` / `wmic` pair.
pub fn collect_installed_devices() -> Vec<DeviceEntry> {
    let mut devices = collect_via_cim();
    if devices.is_empty() {
        crate::logging::log("[booster] CIM вернул пустой список, пробую wmic");
        devices = collect_via_wmic();
    }
    crate::logging::log(format!("[booster] собрано устройств: {}", devices.len()));
    for device in devices.iter().take(500) {
        crate::logging::log(format!(
            "[booster]   device: {} | {} | {} | {} | hw={} compat={}",
            device.dev_id,
            device.name,
            device.current_version,
            device.driver_date,
            device.hardware_ids.len(),
            device.compatible_ids.len()
        ));
    }
    devices
}

fn collect_via_cim() -> Vec<DeviceEntry> {
    let script = r#"$pnp=@{}; Get-CimInstance Win32_PnPEntity | Where-Object { $_.DeviceID } | ForEach-Object { $pnp[$_.DeviceID]=$_ }; ConvertTo-Json -Depth 4 -InputObject @(Get-CimInstance Win32_PnPSignedDriver | Where-Object { $_.DeviceID -and $_.DriverVersion } | ForEach-Object { $p=$pnp[$_.DeviceID]; $name=''; if ($_.DeviceName) { $name=$_.DeviceName } elseif ($p) { $name=$p.Name }; $date=''; if ($_.DriverDate) { $date=([datetime]$_.DriverDate).ToString('yyyy-MM-dd') }; [pscustomobject]@{ DeviceID=$_.DeviceID; Name=$name; DriverVersion=$_.DriverVersion; DriverDate=$date; HardwareID=@($p.HardwareID | Where-Object { $_ }); CompatibleID=@($p.CompatibleID | Where-Object { $_ }) } })"#;
    let output = match crate::drivers::powershell(script) {
        Ok(output) => output,
        Err(error) => {
            crate::logging::log(format!("[booster] CIM failed: {error}"));
            return Vec::new();
        }
    };
    let output = output.trim();
    if output.is_empty() || output == "null" {
        crate::logging::log("[booster] CIM: пустой JSON");
        return Vec::new();
    }
    let rows: Vec<PnpRow> = match serde_json::from_str(output) {
        Ok(rows) => rows,
        Err(error) => match serde_json::from_str::<PnpRow>(output) {
            Ok(row) => vec![row],
            Err(_) => {
                crate::logging::log(format!("[booster] CIM: JSON не разобран: {error}"));
                return Vec::new();
            }
        },
    };
    crate::logging::log(format!("[booster] CIM devices: {}", rows.len()));
    rows.into_iter()
        .map(|row| {
            let mut device = DeviceEntry::new(
                row.device_id.unwrap_or_default().trim().to_owned(),
                row.name.unwrap_or_default().trim().to_owned(),
                row.driver_version.unwrap_or_default().trim().to_owned(),
            );
            device.driver_date = row.driver_date.unwrap_or_default().trim().to_owned();
            device.hardware_ids = clean_ids(row.hardware_ids.unwrap_or_default());
            device.compatible_ids = clean_ids(row.compatible_ids.unwrap_or_default());            device
        })
        .filter(|device| !device.dev_id.is_empty())
        .collect()
}

fn clean_ids(ids: Vec<Option<String>>) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.into_iter()
        .flatten()
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty())
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

fn collect_via_wmic() -> Vec<DeviceEntry> {
    let output = Command::new("wmic")
        .args(["path", "Win32_PnPEntity", "get", "Name,DeviceID", "/format:csv"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let output = match output {
        Ok(output) if output.status.success() => output,
        Ok(output) => {
            crate::logging::log(format!("[booster] wmic exit: {:?}", output.status.code()));
            return Vec::new();
        }
        Err(error) => {
            crate::logging::log(format!("[booster] wmic failed: {error}"));
            return Vec::new();
        }
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut devices = Vec::new();
    for line in text.split('\n').skip(1) {
        let parts: Vec<&str> = line.split(',').map(|part| part.trim()).collect();
        if parts.len() >= 3 {
            devices.push(DeviceEntry::new(parts[1].to_owned(), parts[2].to_owned(), String::new()));
        }
    }
    crate::logging::log(format!("[booster] wmic devices: {}", devices.len()));
    devices
}

// ---------------------------------------------------------------------------
// 2. Query: ask worker.php for updates
// ---------------------------------------------------------------------------
#[derive(Debug, Serialize)]
struct MapEntry {
    /// uppercase MD5 of `h`
    m: String,
    /// hardware / compatible id as reported by Windows
    h: String,
}

#[derive(Debug, Serialize)]
struct ListEntry {
    /// indexes into `map` for this device
    hid: Vec<usize>,
    /// packed driver version: major<<48 | minor<<32 | build<<16 | revision
    vern: u64,
    /// packed driver date: year<<16 | month<<8 | day
    date: u64,
}

#[derive(Debug, Serialize)]
struct ScanPayload {
    map: Vec<MapEntry>,
    applist: BTreeMap<String, String>,
    retrytimes: u32,
    extend: u32,
    timeout: u64,
    user: serde_json::Value,
    list: BTreeMap<String, ListEntry>,
}

fn md5_hex(text: &str) -> String {
    hex_digest(Md5::digest(text.as_bytes()))
}

fn hex_digest(bytes: impl AsRef<[u8]>) -> String {
    let bytes = bytes.as_ref();
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push_str(&format!("{byte:02X}"));
    }
    output
}

fn pack_version(version: &str) -> u64 {
    let mut parts = [0u64; 4];
    for (index, part) in version.trim().split('.').take(4).enumerate() {
        parts[index] = part.trim().parse::<u64>().unwrap_or(0).min(0xFFFF);
    }
    (parts[0] << 48) | (parts[1] << 32) | (parts[2] << 16) | parts[3]
}

fn unpack_version(value: u64) -> String {
    if value == 0 {
        return String::new();
    }
    format!(
        "{}.{}.{}.{}",
        (value >> 48) & 0xFFFF,
        (value >> 32) & 0xFFFF,
        (value >> 16) & 0xFFFF,
        value & 0xFFFF
    )
}

fn pack_date(value: &str) -> u64 {
    let value = value.split_whitespace().next().unwrap_or("");
    let parts: Vec<&str> = value.split(['-', '/', '.']).collect();
    if parts.len() < 3 {
        return 0;
    }
    let (year, month, day) = if parts[0].len() == 4 {
        (parts[0], parts[1], parts[2])
    } else {
        (parts[2], parts[0], parts[1])
    };
    let year = year.parse::<u64>().unwrap_or(0).min(0xFFFF);
    let month = month.parse::<u64>().unwrap_or(0).min(0xFF);
    let day = day.parse::<u64>().unwrap_or(0).min(0xFF);
    (year << 16) | (month << 8) | day
}

fn unpack_date(value: u64) -> String {
    if value == 0 {
        return String::new();
    }
    format!(
        "{}-{:02}-{:02}",
        (value >> 16) & 0xFFFF,
        (value >> 8) & 0xFF,
        value & 0xFF
    )
}

fn version_parts(version: &str) -> Option<Vec<u64>> {
    let version = version.trim();
    if version.is_empty() {
        return None;
    }
    let parts: Option<Vec<u64>> = version
        .split('.')
        .map(|part| part.trim().parse::<u64>().ok())
        .collect();
    parts.filter(|parts| !parts.is_empty())
}

/// Server returns candidates for a hardware ID, including older builds. Keep
/// only versions that are actually newer than the installed driver.
fn is_newer_version(candidate: &str, current: &str) -> bool {
    let (Some(candidate), Some(current)) = (version_parts(candidate), version_parts(current)) else {
        return true;
    };
    let length = candidate.len().max(current.len());
    for index in 0..length {
        let new = candidate.get(index).copied().unwrap_or(0);
        let old = current.get(index).copied().unwrap_or(0);
        if new != old {
            return new > old;
        }
    }
    false
}

fn user_info() -> serde_json::Value {
    serde_json::json!({
        "dbversion": DB_VERSION,
        "regtype": 3,
        "drvflag": 768,
        "vendor": "(C)",
        "buildnum": 26300,
        "producttype": 1,
        "suitemask": 256,
        "chassis": 255,
        "whql": 33554432,
        "osid": 33554432
    })
}

/// Build the verified `worker.php` payload for a group of devices.
///
/// `map` contains every HardwareID and the first two CompatibleID values.
/// `list` links each device (MD5 of its DeviceID) to the `map` indexes,
/// packed driver version and packed driver date — exactly what Driver Booster
/// itself sends.
fn build_payload(devices: &[DeviceEntry], timeout_secs: u64) -> ScanPayload {
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut map: Vec<MapEntry> = Vec::new();
    let mut list: BTreeMap<String, ListEntry> = BTreeMap::new();

    for device in devices {
        let mut hid = Vec::new();
        let ids = device
            .hardware_ids
            .iter()
            .chain(device.compatible_ids.iter().take(2));
        for id in ids {
            let id = id.trim();
            if id.is_empty() {
                continue;
            }
            let entry = *index.entry(id.to_owned()).or_insert_with(|| {
                let entry = map.len();
                map.push(MapEntry { m: md5_hex(id), h: id.to_owned() });
                entry
            });
            if !hid.contains(&entry) {
                hid.push(entry);
            }
        }

        if device.dev_id.is_empty() || device.current_version.is_empty() {
            continue;
        }
        list.insert(
            md5_hex(&device.dev_id),
            ListEntry {
                hid,
                vern: pack_version(&device.current_version),
                date: pack_date(&device.driver_date),
            },
        );
    }

    ScanPayload {
        map,
        applist: BTreeMap::new(),
        retrytimes: 0,
        extend: 0,
        timeout: timeout_secs.max(1),
        user: user_info(),
        list,
    }
}

/// Build the JSON payload sent to worker.php.
///
/// The original Python module base64-encoded `{"l":[...]}`; the live Driver
/// Booster protocol uses the verified gzip JSON above instead.
pub fn encode_request(devices: &[DeviceEntry]) -> String {
    serde_json::to_string(&build_payload(devices, 30)).unwrap_or_default()
}

fn gzip(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).map_err(|error| error.to_string())?;
    encoder.finish().map_err(|error| error.to_string())
}

fn gunzip(data: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = GzDecoder::new(data);
    let mut output = Vec::new();
    decoder.read_to_end(&mut output).ok().map(|_| output)
}

fn agent(timeout_secs: u64) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(timeout_secs.min(30)))
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent(USER_AGENT)
        .build()
}

/// Send the payload to the Driver Booster server and parse the response.
///
/// Keeps the Python contract: a failed request yields an empty list.
pub fn query_updates(devices: &[DeviceEntry], timeout_secs: u64) -> Vec<DriverUpdate> {
    match query_updates_checked(devices, timeout_secs) {
        Ok(updates) => updates,
        Err(error) => {
            eprintln!("[query_updates] request failed: {error}");
            Vec::new()
        }
    }
}

/// Same request as [`query_updates`], but returns the transport error so the UI
/// can show it instead of silently reporting "no updates".
pub fn query_updates_checked(devices: &[DeviceEntry], timeout_secs: u64) -> Result<Vec<DriverUpdate>, String> {
    if devices.is_empty() {
        crate::logging::log("[booster] запрос пропущен: список устройств пуст");
        return Ok(Vec::new());
    }

    let total_chunks = (devices.len() + DEVICES_PER_REQUEST - 1) / DEVICES_PER_REQUEST;
    let mut updates: Vec<DriverUpdate> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for (chunk_index, chunk) in devices.chunks(DEVICES_PER_REQUEST).enumerate() {
        let payload = build_payload(chunk, timeout_secs);
        let json = serde_json::to_string(&payload).map_err(|error| {
            crate::logging::log(format!("[booster] payload serialization failed: {error}"));
            error.to_string()
        })?;
        let compressed = gzip(json.as_bytes())?;
        crate::logging::log(format!(
            "[booster] chunk {}/{}: devices={} map={} list={} json={} gzip={}",
            chunk_index + 1,
            total_chunks,
            chunk.len(),
            payload.map.len(),
            payload.list.len(),
            json.len(),
            compressed.len()
        ));

        let response = match agent(timeout_secs)
            .post(WORKER_URL)
            .set("Content-Type", "application/json")
            .set("Content-Encoding", "gzip")
            .send_bytes(&compressed)
        {
            Ok(response) => response,
            Err(ureq::Error::Status(code, response)) => {
                let mut body = String::new();
                let _ = response.into_reader().read_to_string(&mut body);
                crate::logging::log(format!(
                    "[booster] request failed: HTTP {code}; body: {}",
                    body.chars().take(2000).collect::<String>()
                ));
                return Err(format!("HTTP {code}: {body}"));
            }
            Err(error) => {
                crate::logging::log(format!("[booster] request failed: {error} | debug: {error:?}"));
                return Err(error.to_string());
            }
        };

        let status = response.status();
        let content_encoding = response.header("content-encoding").unwrap_or("").to_owned();
        let content_type = response.header("content-type").unwrap_or("").to_owned();
        let mut headers = String::new();
        for name in response.headers_names() {
            let values = response.all(&name).join(", ");
            headers.push_str(&format!("{name}: {values}; "));
        }
        crate::logging::log(format!(
            "[booster] response HTTP {status}; content-type: {content_type}; content-encoding: {content_encoding}; headers: {headers}"
        ));

        let mut bytes = Vec::new();
        if let Err(error) = response.into_reader().read_to_end(&mut bytes) {
            crate::logging::log(format!("[booster] response read failed: {error}"));
            return Err(error.to_string());
        }
        crate::logging::log(format!("[booster] response bytes: {}", bytes.len()));

        let decoded = if bytes.starts_with(&[0x1f, 0x8b]) || content_encoding.to_ascii_lowercase().contains("gzip") {
            match gunzip(&bytes) {
                Some(decoded) => decoded,
                None => {
                    crate::logging::log("[booster] response: не удалось распаковать gzip");
                    bytes
                }
            }
        } else {
            bytes
        };
        let body = String::from_utf8_lossy(&decoded).to_string();
        if body.is_empty() {
            crate::logging::log("[booster] response body: <empty>");
        } else {
            crate::logging::log(format!(
                "[booster] response body ({} bytes):\n{}",
                body.len(),
                body.chars().take(20_000).collect::<String>()
            ));
        }

        let parsed = parse_response_with_devices(&body, chunk);
        crate::logging::log(format!("[booster] chunk {} candidates: {}", chunk_index + 1, parsed.len()));
        for update in parsed {
            if !is_newer_version(&update.new_version, &update.current_version) {
                crate::logging::log(format!(
                    "[booster] skip (not newer): {} | {} → {}",
                    update.dev_id, update.current_version, update.new_version
                ));
                continue;
            }
            let identity = if update.download_url.is_empty() {
                format!("{}|{}", update.dev_id, update.new_version)
            } else {
                update.download_url.clone()
            };
            if seen.insert(identity) {
                updates.push(update);
            }
        }
    }

    crate::logging::log(format!("[booster] total updates: {}", updates.len()));
    Ok(updates)
}

/// Parse the server response into `DriverUpdate` objects.
///
/// Supports the verified gzip/plain JSON schema `{"list":{...}}` and the old
/// reconstructed `{"l":[...]}` / array form.
pub fn parse_response(body: &str) -> Vec<DriverUpdate> {
    parse_response_with_devices(body, &[])
}

fn parse_response_with_devices(body: &str, devices: &[DeviceEntry]) -> Vec<DriverUpdate> {
    let body = body.trim();
    if body.is_empty() {
        return Vec::new();
    }

    // Try plain JSON first, then base64-encoded JSON.
    let parsed = serde_json::from_str::<serde_json::Value>(body).or_else(|_| {
        let bytes = base64_decode(body).unwrap_or_default();
        serde_json::from_str::<serde_json::Value>(&String::from_utf8_lossy(&bytes))
    });
    let object = match parsed {
        Ok(object) => object,
        Err(error) => {
            crate::logging::log(format!("[booster] response JSON parse failed: {error}"));
            return Vec::new();
        }
    };

    let lookup: HashMap<String, &DeviceEntry> = devices
        .iter()
        .map(|device| (md5_hex(&device.dev_id), device))
        .collect();

    let mut updates = Vec::new();
    if let Some(list) = object.get("list").and_then(|value| value.as_object()) {
        if let Some(count) = object.get("count") {
            crate::logging::log(format!("[booster] server count: {count}"));
        }
        for (key, item) in list {
            if !item.is_object() {
                continue;
            }
            updates.push(update_from_server_item(key, item, &lookup));
        }
    } else {
        let items = match &object {
            serde_json::Value::Object(map) => map.get("l").and_then(|value| value.as_array()).cloned().unwrap_or_default(),
            serde_json::Value::Array(items) => items.clone(),
            _ => Vec::new(),
        };
        for item in items.iter().filter(|item| item.is_object()) {
            updates.push(update_from_server_item("", item, &lookup));
        }
    }

    crate::logging::log(format!("[booster] parsed updates: {}", updates.len()));
    for update in &updates {
        crate::logging::log(format!(
            "[booster] item: {} | {} → {} | {} | {}",
            update.dev_id, update.current_version, update.new_version, update.release_date, update.download_url
        ));
    }
    updates
}

fn update_from_server_item(key: &str, item: &serde_json::Value, lookup: &HashMap<String, &DeviceEntry>) -> DriverUpdate {
    let name = field_str(item, &["drv_name", "n", "name"]);
    let dev_id = field_str(item, &["mid", "d", "dev"]);
    let current_version = lookup
        .get(key)
        .map(|device| device.current_version.clone())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| field_str(item, &["cv", "current"]));
    let new_version = field_u64(item, &["inf_version"])
        .map(unpack_version)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| field_str(item, &["v", "version"]));
    let release_date = field_u64(item, &["inf_date"])
        .map(unpack_date)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| field_str(item, &["date", "d"]));
    let raw_url = field_str(item, &["url", "u"]);
    let download_url = if raw_url.is_empty() {
        String::new()
    } else if raw_url.starts_with("http://") || raw_url.starts_with("https://") {
        raw_url
    } else {
        format!("{DOWNLOAD_BASE}{}", raw_url.trim_start_matches('/'))
    };
    let hash_key = field_str(item, &["drv_md5", "h", "hash"]);

    DriverUpdate {
        name,
        dev_id,
        current_version,
        new_version,
        release_date,
        download_url,
        hash_key,
        raw: item.clone(),
    }
}

fn field_str(item: &serde_json::Value, keys: &[&str]) -> String {
    for key in keys {
        if let Some(value) = item.get(*key) {
            if value.is_null() {
                continue;
            }
            return match value {
                serde_json::Value::String(text) => text.clone(),
                other => other.to_string(),
            };
        }
    }
    String::new()
}

fn field_u64(item: &serde_json::Value, keys: &[&str]) -> Option<u64> {
    for key in keys {
        let Some(value) = item.get(*key) else { continue };
        match value {
            serde_json::Value::String(text) => {
                if let Ok(number) = text.trim().parse::<u64>() {
                    return Some(number);
                }
            }
            serde_json::Value::Number(number) => {
                if let Some(value) = number.as_u64() {
                    return Some(value);
                }
            }
            _ => {}
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 3. Download: fetch the driver file
// ---------------------------------------------------------------------------
/// Download the driver file for a given update. Returns the local path.
pub fn download_driver(update: &DriverUpdate, dest_dir: &Path, timeout_secs: u64) -> Option<PathBuf> {
    match download_driver_ex(update, dest_dir, timeout_secs, None, &mut |_| {}) {
        DownloadOutcome::Done(path) => Some(path),
        _ => None,
    }
}

/// Download with live byte/speed updates for the UI.
pub fn download_driver_with_progress(
    update: &DriverUpdate,
    dest_dir: &Path,
    timeout_secs: u64,
    on_progress: &mut dyn FnMut(DownloadProgress),
) -> Option<PathBuf> {
    match download_driver_ex(update, dest_dir, timeout_secs, None, on_progress) {
        DownloadOutcome::Done(path) => Some(path),
        _ => None,
    }
}

/// Полный размер пакета из метаданных сервера (`drv_filesize` / `dbxfilesize`).
pub fn download_size_hint(update: &DriverUpdate) -> Option<u64> {
    for key in ["drv_filesize", "dbxfilesize"] {
        if let Some(value) = update.raw.get(key) {
            let parsed = match value {
                serde_json::Value::String(text) => text.parse::<u64>().ok(),
                serde_json::Value::Number(number) => number.as_u64(),
                _ => None,
            };
            if let Some(size) = parsed {
                if size > 0 {
                    return Some(size);
                }
            }
        }
    }
    None
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| if ch.is_control() || "<>:\"/\\|?*".contains(ch) { '_' } else { ch })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').to_owned();
    if cleaned.is_empty() { "driver.dbx".to_owned() } else { cleaned }
}

fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.map(|flag| flag.load(Ordering::SeqCst)).unwrap_or(false)
}

fn response_length(response: &ureq::Response) -> u64 {
    response.header("content-length").and_then(|value| value.parse::<u64>().ok()).unwrap_or(0)
}

fn hash_into(file: &mut File, length: u64, hasher: &mut Md5) -> std::io::Result<()> {
    file.seek(SeekFrom::Start(0))?;
    let mut left = length;
    let mut buffer = [0u8; 64 * 1024];
    while left > 0 {
        let want = left.min(buffer.len() as u64) as usize;
        let read = file.read(&mut buffer[..want])?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        left -= read as u64;
    }
    Ok(())
}

fn file_md5(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut hasher = Md5::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => hasher.update(&buffer[..read]),
            Err(_) => return None,
        }
    }
    Some(hex_digest(hasher.finalize()))
}

fn md5_matches(path: &Path, expected_md5: &str) -> bool {
    if expected_md5.len() != 32 {
        return true;
    }
    file_md5(path).map(|actual| actual == expected_md5).unwrap_or(false)
}

/// Скачивание с докачкой (HTTP Range), повторами при обрыве и отменой.
///
/// Сервер `cd4o.com` часто отдаёт файл рывками и обрывает соединение, поэтому
/// один `read` с общим таймаутом оставлял интерфейс на нуле на несколько минут.
/// Здесь каждая попытка имеет свой таймаут, недокачанный файл сохраняется, а
/// следующая попытка продолжает с места обрыва.
pub fn download_driver_ex(
    update: &DriverUpdate,
    dest_dir: &Path,
    _timeout_secs: u64,
    cancel: Option<&AtomicBool>,
    on_progress: &mut dyn FnMut(DownloadProgress),
) -> DownloadOutcome {
    if update.download_url.is_empty() {
        crate::logging::log("[booster] download skipped: download_url пуст");
        return DownloadOutcome::Failed("пустой адрес загрузки".to_owned());
    }
    if std::fs::create_dir_all(dest_dir).is_err() {
        let message = format!("не создана папка {}", dest_dir.display());
        crate::logging::log(format!("[booster] download: {message}"));
        return DownloadOutcome::Failed(message);
    }
    let raw_name = update.download_url.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let base_name = if raw_name.is_empty() {
        if update.name.is_empty() { update.dev_id.clone() } else { update.name.clone() }
    } else {
        raw_name.to_owned()
    };
    let dest = dest_dir.join(sanitize_filename(&base_name));
    let expected = download_size_hint(update).unwrap_or(0);
    let expected_md5 = update.hash_key.trim().to_ascii_uppercase();
    crate::logging::log(format!(
        "[booster] download: {} -> {} (ожидаемый размер: {})",
        update.download_url,
        dest.display(),
        if expected > 0 { format!("{expected} байт") } else { "неизвестен".to_owned() }
    ));

    // Если файл уже скачан полностью в прошлый раз — не тратим трафик.
    if expected > 0 {
        if let Ok(meta) = std::fs::metadata(&dest) {
            if meta.len() == expected {
                if md5_matches(&dest, &expected_md5) {
                    crate::logging::log(format!("[booster] download: файл уже скачан {}", dest.display()));
                    on_progress(DownloadProgress { written: expected, total: expected, speed: 0.0, stalled: false });
                    return DownloadOutcome::Done(dest);
                }
                crate::logging::log("[booster] download: файл повреждён, скачиваю заново");
                let _ = std::fs::remove_file(&dest);
            } else if meta.len() > expected {
                crate::logging::log(format!(
                    "[booster] download: файл длиннее ожидаемого ({} > {expected}), удаляю",
                    meta.len()
                ));
                let _ = std::fs::remove_file(&dest);
            }
        }
    }

    let mut file = match OpenOptions::new().create(true).read(true).write(true).open(&dest) {
        Ok(file) => file,
        Err(error) => {
            let message = format!("не открыт файл {}: {error}", dest.display());
            crate::logging::log(format!("[booster] download failed: {message}"));
            return DownloadOutcome::Failed(message);
        }
    };
    let mut written = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let mut hasher = Md5::new();
    if written > 0 {
        if let Err(error) = hash_into(&mut file, written, &mut hasher) {
            crate::logging::log(format!("[booster] download: не удалось перечитать частичный файл: {error}"));
            let _ = file.set_len(0);
            written = 0;
            hasher = Md5::new();
        }
    }
    if let Err(error) = file.seek(SeekFrom::End(0)) {
        let message = format!("не удалось перейти в конец файла: {error}");
        crate::logging::log(format!("[booster] download failed: {message}"));
        return DownloadOutcome::Failed(message);
    }
    on_progress(DownloadProgress { written, total: expected, speed: 0.0, stalled: false });

    const MAX_ATTEMPTS: u32 = 400;
    const MAX_STALLED: u32 = 12;
    let mut total = expected;
    let mut last_error = String::new();
    let mut last_report = Instant::now();
    let mut last_bytes = written;
    let mut finished = false;
    let mut attempt = 0u32;
    let mut stalled_streak = 0u32;

    while attempt < MAX_ATTEMPTS {
        if is_cancelled(cancel) {
            let _ = file.flush();
            crate::logging::log("[booster] download cancelled пользователем");
            return DownloadOutcome::Cancelled;
        }
        if stalled_streak > 0 {
            let wait_ms = (stalled_streak as u64 * 700).min(5000);
            std::thread::sleep(Duration::from_millis(wait_ms));
        }
        attempt += 1;
        let attempt_start = written;

        let request = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(20))
            .timeout_read(Duration::from_secs(20))
            .user_agent(USER_AGENT)
            .build()
            .get(&update.download_url);
        let request = if written > 0 { request.set("Range", &format!("bytes={written}-")) } else { request };
        let response = match request.call() {
            Ok(response) => response,
            Err(error) => {
                last_error = format!("{error}");
                crate::logging::log(format!("[booster] download attempt {attempt}: {error}"));
                on_progress(DownloadProgress { written, total, speed: 0.0, stalled: true });
                if written > attempt_start { stalled_streak = 0; } else { stalled_streak += 1; }
                if stalled_streak >= MAX_STALLED { break; }
                continue;
            }
        };

        let status = response.status();
        let received = response_length(&response);
        if status == 206 {
            if received > 0 {
                total = written + received;
            }
        } else if status == 200 {
            if written > 0 {
                crate::logging::log("[booster] download: сервер не поддержал докачку, начинаю файл заново");
                let _ = file.set_len(0);
                let _ = file.seek(SeekFrom::Start(0));
                written = 0;
                last_bytes = 0;
                hasher = Md5::new();
            }
            total = if received > 0 { received } else { expected };
        } else {
            last_error = format!("HTTP {status}");
            crate::logging::log(format!("[booster] download attempt {attempt}: HTTP {status}"));
            on_progress(DownloadProgress { written, total, speed: 0.0, stalled: true });
            if written > attempt_start { stalled_streak = 0; } else { stalled_streak += 1; }
            if stalled_streak >= MAX_STALLED { break; }
            continue;
        }
        if total == 0 {
            total = expected.max(written);
        }
        crate::logging::log(format!(
            "[booster] download HTTP {status}; length: {:?}; принято ранее: {written}; всего: {total}",
            response.header("content-length")
        ));
        on_progress(DownloadProgress { written, total, speed: 0.0, stalled: false });

        let mut reader = response.into_reader();
        let mut buffer = [0u8; 64 * 1024];
        let mut interrupted: Option<String> = None;
        loop {
            if is_cancelled(cancel) {
                let _ = file.flush();
                crate::logging::log("[booster] download cancelled пользователем");
                return DownloadOutcome::Cancelled;
            }
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    if let Err(error) = file.write_all(&buffer[..read]) {
                        let message = if error.raw_os_error() == Some(112) {
                            "на диске недостаточно места для скачивания драйвера".to_owned()
                        } else {
                            format!("ошибка записи на диск: {error}")
                        };
                        crate::logging::log(format!("[booster] download write failed: {message}"));
                        let _ = file.flush();
                        let _ = std::fs::remove_file(&dest);
                        return DownloadOutcome::Failed(message);
                    }
                    hasher.update(&buffer[..read]);
                    written += read as u64;
                    if last_report.elapsed() >= Duration::from_millis(180) {
                        let elapsed = last_report.elapsed().as_secs_f64().max(0.001);
                        let speed = written.saturating_sub(last_bytes) as f64 / elapsed;
                        on_progress(DownloadProgress { written, total, speed, stalled: false });
                        last_report = Instant::now();
                        last_bytes = written;
                    }
                }
                Err(error) => {
                    interrupted = Some(error.to_string());
                    break;
                }
            }
        }
        if let Some(error) = interrupted {
            last_error = error;
            crate::logging::log(format!("[booster] download attempt {attempt} interrupted: {last_error}"));
            on_progress(DownloadProgress { written, total, speed: 0.0, stalled: true });
            if expected > 0 && written >= expected {
                finished = true;
                break;
            }
            if written > attempt_start { stalled_streak = 0; } else { stalled_streak += 1; }
            if stalled_streak >= MAX_STALLED { break; }
            continue;
        }
        if expected > 0 && written < expected {
            last_error = format!("получено {written} из {expected} байт");
            crate::logging::log(format!("[booster] download short read: {last_error}, продолжаю"));
            on_progress(DownloadProgress { written, total, speed: 0.0, stalled: true });
            if written > attempt_start { stalled_streak = 0; } else { stalled_streak += 1; }
            if stalled_streak >= MAX_STALLED { break; }
            continue;
        }
        finished = true;
        break;
    }

    let _ = file.flush();
    drop(file);

    if !finished {
        let message = if last_error.is_empty() { "сервер не отдал файл драйвера".to_owned() } else { last_error };
        crate::logging::log(format!(
            "[booster] download failed after {attempt} attempt(s): {message}; получено {written} байт"
        ));
        if written == 0 {
            let _ = std::fs::remove_file(&dest);
        }
        return DownloadOutcome::Failed(message);
    }

    if written == 0 {
        crate::logging::log("[booster] download failed: сервер вернул пустой файл");
        let _ = std::fs::remove_file(&dest);
        return DownloadOutcome::Failed("сервер вернул пустой файл".to_owned());
    }

    let actual_md5 = hex_digest(hasher.finalize());
    if expected > 0 && expected != written {
        crate::logging::log(format!(
            "[booster] download size mismatch: expected {expected}, got {written}; удаляю файл"
        ));
        let _ = std::fs::remove_file(&dest);
        return DownloadOutcome::Failed(format!("размер не совпал: получено {written} из {expected} байт"));
    }
    if expected_md5.len() == 32 && actual_md5 != expected_md5 {
        crate::logging::log(format!(
            "[booster] download MD5 mismatch: expected {expected_md5}, got {actual_md5}; удаляю файл"
        ));
        let _ = std::fs::remove_file(&dest);
        return DownloadOutcome::Failed("контрольная сумма файла не совпала".to_owned());
    }
    if expected_md5.len() == 32 {
        crate::logging::log(format!("[booster] download MD5 verified: {actual_md5}"));
    }
    crate::logging::log(format!("[booster] download complete: {written} bytes -> {}", dest.display()));
    on_progress(DownloadProgress { written, total: total.max(written), speed: 0.0, stalled: false });
    DownloadOutcome::Done(dest)
}

// ---------------------------------------------------------------------------
// 4. Install: run the DpInst installer
// ---------------------------------------------------------------------------
/// Pick x64 or x86 dbinst.exe based on current bitness.
pub fn default_installer() -> PathBuf {
    let x64 = dbinst_x64();
    let x86 = dbinst_x86();
    if cfg!(target_pointer_width = "64") && x64.exists() {
        x64
    } else {
        x86
    }
}

/// Install a downloaded driver with dbinst.exe.
///
/// Returns the process exit code (0 = success); for `wait_for_completion=false`
/// returns the process id (same contract as the Python module).
pub fn install_driver(driver_path: &Path, wait_for_completion: bool, timeout_secs: u64) -> i32 {
    let installer = default_installer();
    crate::logging::log(format!("[booster] install: {} {driver_path:?}", installer.display()));
    if !installer.exists() {
        crate::logging::log(format!("[booster] installer not found: {}", installer.display()));
        eprintln!("[install_driver] installer not found: {}", installer.display());
        if let Some(code) = install_extracted(driver_path) {
            return code;
        }
        return 2;
    }

    let mut command = Command::new(&installer);
    command.args(["/q", "/s"]).arg(driver_path).creation_flags(CREATE_NO_WINDOW);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    crate::logging::log(format!("[booster] install command: {command:?}"));

    if !wait_for_completion {
        return match command.spawn() {
            Ok(process) => {
                crate::logging::log(format!("[booster] install started, pid {}", process.id()));
                process.id() as i32
            }
            Err(error) => {
                crate::logging::log(format!("[booster] install failed: {error}"));
                eprintln!("[install_driver] failed: {error}");
                1
            }
        };
    }

    let mut process = match command.spawn() {
        Ok(process) => process,
        Err(error) => {
            crate::logging::log(format!("[booster] install failed: {error}"));
            eprintln!("[install_driver] failed: {error}");
            return 1;
        }
    };
    let started = Instant::now();
    loop {
        match process.try_wait() {
            Ok(Some(status)) => {
                let code = status.code().unwrap_or(1);
                crate::logging::log(format!("[booster] install exit code: {code}"));
                if code != 0 {
                    if let Some(fallback) = install_extracted(driver_path) {
                        crate::logging::log(format!("[booster] fallback install (extract + pnputil) exit code: {fallback}"));
                        return fallback;
                    }
                }
                return code;
            }
            Ok(None) => {
                if started.elapsed() > Duration::from_secs(timeout_secs) {
                    crate::logging::log(format!("[booster] install timeout after {timeout_secs}s, killing process"));
                    let _ = process.kill();
                    let _ = process.wait();
                    return 1;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) => {
                crate::logging::log(format!("[booster] install failed: {error}"));
                eprintln!("[install_driver] failed: {error}");
                return 1;
            }
        }
    }
}

/// `.dbx`/`.dbz` — это 7z-архивы. Если `dbinst.exe` не смог установить пакет,
/// распаковываем его встроенным в Windows `tar.exe` (libarchive) и ставим INF
/// через `pnputil`. Это резервный путь: основной способ (`dbinst.exe`) сохранён.
fn install_extracted(driver_path: &Path) -> Option<i32> {
    if !is_7z_archive(driver_path) {
        return None;
    }
    let temp = std::env::temp_dir().join(format!("thoddriver-driver-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp);
    if let Err(error) = std::fs::create_dir_all(&temp) {
        crate::logging::log(format!("[booster] fallback install: не создана папка {}: {error}", temp.display()));
        return None;
    }
    crate::logging::log(format!("[booster] fallback install: распаковка {} -> {}", driver_path.display(), temp.display()));
    let status = Command::new("tar")
        .arg("-xf")
        .arg(driver_path)
        .arg("-C")
        .arg(&temp)
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    match status {
        Ok(status) if status.success() => {}
        Ok(status) => {
            crate::logging::log(format!("[booster] fallback install: tar exit {:?}", status.code()));
            let _ = std::fs::remove_dir_all(&temp);
            return None;
        }
        Err(error) => {
            crate::logging::log(format!("[booster] fallback install: tar failed: {error}"));
            let _ = std::fs::remove_dir_all(&temp);
            return None;
        }
    }

    let pattern = format!("{}\\*.inf", temp.display());
    crate::logging::log(format!("[booster] fallback install: pnputil /add-driver {pattern} /subdirs /install"));
    let output = Command::new("pnputil")
        .args(["/add-driver", &pattern, "/subdirs", "/install"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let code = match output {
        Ok(output) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            crate::logging::log(format!(
                "[booster] fallback install: pnputil exit {:?}; stdout: {}; stderr: {}",
                output.status.code(),
                stdout.trim(),
                stderr.trim()
            ));
            output.status.code().unwrap_or(1)
        }
        Err(error) => {
            crate::logging::log(format!("[booster] fallback install: pnputil failed: {error}"));
            1
        }
    };
    let _ = std::fs::remove_dir_all(&temp);
    Some(code)
}

fn is_7z_archive(path: &Path) -> bool {
    let mut header = [0u8; 6];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .map(|_| header == [0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c])
        .unwrap_or(false)
}
// ---------------------------------------------------------------------------
// 5. High-level orchestrator: query -> download -> install
// ---------------------------------------------------------------------------
/// Download (and optionally install) the given updates, reporting progress.
pub fn install_updates(updates: &[DriverUpdate], log: &mut dyn FnMut(String)) -> Vec<UpdateResult> {
    run_updates(updates, true, log)
}

/// Download every update and install it when `install` is true.
pub fn run_updates(updates: &[DriverUpdate], install: bool, log: &mut dyn FnMut(String)) -> Vec<UpdateResult> {
    run_updates_with(updates, install, log, &mut |_| {})
}

/// Download/install with granular events for the batch UI.
pub fn run_updates_with(
    updates: &[DriverUpdate],
    install: bool,
    log: &mut dyn FnMut(String),
    event: &mut dyn FnMut(UpdateEvent),
) -> Vec<UpdateResult> {
    let mut results = Vec::with_capacity(updates.len());
    let total = updates.len();
    for (index, update) in updates.iter().enumerate() {
        let mut record = UpdateResult {
            name: update.name.clone(),
            dev_id: update.dev_id.clone(),
            current_version: update.current_version.clone(),
            new_version: update.new_version.clone(),
            ..Default::default()
        };
        let label = if update.name.is_empty() { update.dev_id.clone() } else { update.name.clone() };
        log(format!("Скачивание: {label}…"));
        let path = download_driver_with_progress(update, &download_dir(), 300, &mut |progress| {
            event(UpdateEvent::Download { index, total, progress });
        });
        match path {
            Some(path) => {
                record.downloaded = Some(path.display().to_string());
                event(UpdateEvent::Downloaded { index });
                log(format!("Скачано: {}", path.display()));
                if install {
                    event(UpdateEvent::Installing { index });
                    let code = install_driver(&path, true, 600);
                    record.install_code = Some(code);
                    let reboot = code == 3010 || code == 1641;
                    event(UpdateEvent::Installed { index, code, reboot });
                    log(format!("Установка завершена, код {code}{}", if reboot { " (требуется перезагрузка)" } else { "" }));
                }
            }
            None => {
                record.error = Some("не удалось скачать файл драйвера".to_owned());
                event(UpdateEvent::Failed { index, message: record.error.clone().unwrap_or_default() });
                log(format!("Не удалось скачать: {}", record.name));
            }
        }
        results.push(record);
    }
    results
}

/// Full pipeline. Returns a list of per-driver result dicts.
pub fn update_drivers(devices: Option<Vec<DeviceEntry>>, install: bool) -> Vec<UpdateResult> {
    let devices = devices.unwrap_or_else(collect_installed_devices);
    let updates = query_updates(&devices, 30);
    run_updates(&updates, install, &mut |message| eprintln!("{message}"))
}

// ---------------------------------------------------------------------------
// base64 (kept dependency-free, mirrors Python's base64 module for this use)
// ---------------------------------------------------------------------------
const BASE64_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut output = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        output.push(BASE64_ALPHABET[(triple >> 18) as usize & 63] as char);
        output.push(BASE64_ALPHABET[(triple >> 12) as usize & 63] as char);
        output.push(if chunk.len() > 1 { BASE64_ALPHABET[(triple >> 6) as usize & 63] as char } else { '=' });
        output.push(if chunk.len() > 2 { BASE64_ALPHABET[triple as usize & 63] as char } else { '=' });
    }
    output
}

pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut output = Vec::with_capacity(text.len() / 4 * 3);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for &byte in text.as_bytes() {
        if byte == b'=' {
            break;
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        } as u32;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push((buffer >> bits) as u8);
            buffer &= (1u32 << bits) - 1;
        }
    }
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrip() {
        for sample in ["", "{\"l\":[]}", "eyJsIjpbXX0=", "драйвер"] {
            let encoded = base64_encode(sample.as_bytes());
            let decoded = base64_decode(&encoded).unwrap();
            assert_eq!(String::from_utf8(decoded).unwrap(), sample);
        }
        assert_eq!(base64_encode(b"{\"l\":[]}"), "eyJsIjpbXX0=");
    }

    #[test]
    fn packs_versions_and_dates_like_driver_booster() {
        assert_eq!(pack_version("30.100.2413.49"), 0x001E_0064_096D_0031);
        assert_eq!(unpack_version(0x001E_0064_096D_0031), "30.100.2413.49");
        assert_eq!(pack_version("10.0.26100.9549"), 0x000A_0000_65F4_254D);
        assert_eq!(pack_date("2024-03-29"), 0x07E8_031D);
        assert_eq!(pack_date("03/29/2024 10:00:00"), 0x07E8_031D);
        assert_eq!(unpack_date(0x07E8_031D), "2024-03-29");
    }

    #[test]
    fn hashes_uppercase_md5() {
        assert_eq!(md5_hex("SAMSUNG_FLASH_DRIVE_FIT_1"), "E7FFB1B9B388CB06501BE307DC6EBE70");
        assert_eq!(md5_hex(r"USB\VID_1A86&PID_7523&REV_0264"), "7FE6959331FDF0A8B9497D63D9453461");
    }

    #[test]
    fn builds_verified_payload() {
        let mut device = DeviceEntry::new(
            r"USB\VID_1A86&PID_7523&REV_0264".to_owned(),
            "USB Serial".to_owned(),
            "1.2.3.4".to_owned(),
        );
        device.driver_date = "2024-03-29".to_owned();
        device.hardware_ids = vec![r"USB\VID_1A86&PID_7523&REV_0264".to_owned()];

        let payload = build_payload(&[device], 30);
        assert_eq!(payload.map.len(), 1);
        assert_eq!(payload.map[0].m, "7FE6959331FDF0A8B9497D63D9453461");
        assert_eq!(payload.list.len(), 1);

        let key = md5_hex(r"USB\VID_1A86&PID_7523&REV_0264");
        let entry = payload.list.get(&key).unwrap();
        assert_eq!(entry.hid, vec![0]);
        assert_eq!(entry.vern, pack_version("1.2.3.4"));
        assert_eq!(entry.date, pack_date("2024-03-29"));

        let json = encode_request(&[DeviceEntry::new("A".into(), String::new(), "1.0".into())]);
        assert!(json.contains("\"map\""));
        assert!(json.contains("\"list\""));
        assert!(json.contains("\"retrytimes\":0"));
    }

    #[test]
    fn parses_verified_response() {
        let device = DeviceEntry::new(
            r"PCI\VEN_8086&DEV_2725&SUBSYS_00248086".to_owned(),
            "Intel Wi-Fi".to_owned(),
            "24.70.0.4".to_owned(),
        );
        let key = md5_hex(&device.dev_id);
        let body = format!(
            r#"{{"count":-1,"list":{{"{key}":{{"mid":"PCI\\VEN_8086&DEV_2725&SUBSYS_00248086","drv_name":"Intel(R) Wi-Fi 6E AX210","inf_version":"6755743038439426","inf_date":"132778256","url":"cargo/aa/bb/cc.dbx","drv_md5":"AABB"}}}}}}"#
        );
        let updates = parse_response_with_devices(&body, &[device]);
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].name, "Intel(R) Wi-Fi 6E AX210");
        assert_eq!(updates[0].current_version, "24.70.0.4");
        assert_eq!(updates[0].new_version, "24.80.0.2");
        assert_eq!(updates[0].release_date, "2026-09-16");
        assert_eq!(updates[0].download_url, "http://www.cd4o.com/drivers/cargo/aa/bb/cc.dbx");
    }

    #[test]
    fn filters_older_versions() {
        assert!(is_newer_version("24.80.0.2", "24.70.0.4"));
        assert!(is_newer_version("1125.31.603.2026", "1125.31.50.603"));
        assert!(!is_newer_version("4.92.0.0", "4.92.0.0"));
        assert!(!is_newer_version("1.2.2020.1225", "10.0.26100.9711"));
        assert!(!is_newer_version("9.0.0.0", "10.0.26100.9711"));
        assert!(is_newer_version("1.0", ""));
    }

    #[test]
    fn parses_legacy_response() {
        let plain = r#"{"l":[{"n":"Video","d":"PCI\\VEN_10DE","cv":"1.0","v":"2.0","date":"2026-01-01","u":"https://example.com/a.cab","h":"abc"}]}"#;
        let updates = parse_response(plain);
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].name, "Video");
        assert_eq!(updates[0].dev_id, "PCI\\VEN_10DE");
        assert_eq!(updates[0].new_version, "2.0");
        assert_eq!(updates[0].download_url, "https://example.com/a.cab");

        let encoded = base64_encode(plain.as_bytes());
        assert_eq!(parse_response(&encoded).len(), 1);
    }
}
