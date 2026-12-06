#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod booster;
mod drivers;
mod logging;
mod wua;

use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, FontId, Id, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, Ui};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// ───────────────────────── Палитра ─────────────────────────
const BG: Color32 = Color32::from_rgb(34, 34, 34);
const ROW: Color32 = Color32::from_rgb(45, 45, 45);
const ROW_HOVER: Color32 = Color32::from_rgb(54, 54, 54);
const BTN: Color32 = Color32::from_rgb(62, 62, 62);
const BTN_HOVER: Color32 = Color32::from_rgb(80, 80, 80);
const TEXT: Color32 = Color32::from_rgb(238, 238, 238);
const MUTED: Color32 = Color32::from_rgb(150, 154, 162);
const ORANGE: Color32 = Color32::from_rgb(255, 112, 16);
const RED: Color32 = Color32::from_rgb(238, 50, 46);
const RED_HOVER: Color32 = Color32::from_rgb(255, 78, 72);
const GREEN: Color32 = Color32::from_rgb(64, 200, 112);
const GREEN_D: Color32 = Color32::from_rgb(36, 150, 88);
const WORK_C: Color32 = Color32::from_rgb(46, 74, 128);
const FAIL_C: Color32 = Color32::from_rgb(150, 52, 48);
const ACCENT: Color32 = Color32::from_rgb(54, 128, 240);
const YELLOW: Color32 = Color32::from_rgb(250, 190, 30);

const TITLE_H: f32 = 40.0;
const PAD: f32 = 28.0; // единый отступ сетки интерфейса
const ROW_H: f32 = 50.0;
const DETAIL_H: f32 = 72.0;
const BTN_W: f32 = 146.0;
const BTN_MAIN: f32 = 108.0;

// ───────────────────────── Модель данных ─────────────────────────
#[derive(Clone, Copy, PartialEq, Eq)]
enum SourceChoice { Both, Booster, WindowsUpdate }

impl SourceChoice {
    fn label(self) -> &'static str {
        match self { Self::Both => "Оба источника", Self::Booster => "Driver Booster", Self::WindowsUpdate => "Windows Update" }
    }
    fn includes_booster(self) -> bool { matches!(self, Self::Both | Self::Booster) }
    fn includes_windows_update(self) -> bool { matches!(self, Self::Both | Self::WindowsUpdate) }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin { Booster, WindowsUpdate, Installed }

impl Origin {
    fn label(self) -> &'static str {
        match self { Self::Booster => "Driver Booster", Self::WindowsUpdate => "Windows Update", Self::Installed => "Установлен" }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category { Device, Game }

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Icon { Bluetooth, Network, System, Display, Audio, Usb, Input, Printer, Storage, Vc2008, Vc2010, Vc2012, Vc2013, Vc2015, Vc2017, Vc2019, Silverlight, DotNet, DirectX, App }

/// Определяет категорию, иконку и название подсистемы по названию/классу устройства.
fn classify(title: &str, class: &str) -> (Category, Icon, String) {
    let t = format!("{title} {class}").to_lowercase();
    let c = class.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    if has(&["visual c++", "redistributable", "directx", "silverlight", ".net framework", "physx", "openal"]) {
        let icon = if t.contains("silverlight") { Icon::Silverlight }
            else if t.contains("directx") { Icon::DirectX }
            else if t.contains(".net") { Icon::DotNet }
            else if has(&["2005", "2008"]) { Icon::Vc2008 }
            else if t.contains("2010") { Icon::Vc2010 }
            else if t.contains("2012") { Icon::Vc2012 }
            else if t.contains("2013") { Icon::Vc2013 }
            else if t.contains("2015") { Icon::Vc2015 }
            else if t.contains("2017") { Icon::Vc2017 }
            else { Icon::Vc2019 };
        return (Category::Game, icon, "Game Support".to_owned());
    }
    let (icon, group) = if has(&["bluetooth"]) { (Icon::Bluetooth, "Bluetooth") }
        else if c == "net" || has(&["wi-fi", "wifi", "wireless", "ethernet", "network", "gbe", "сетев"]) { (Icon::Network, "Сетевые адаптеры") }
        else if c == "display" || has(&["graphics", "display", "geforce", "radeon", "nvidia", "uhd", "видео"]) { (Icon::Display, "Видеоадаптеры") }
        else if c == "media" || has(&["audio", "sound", "speaker", "realtek high", "звук"]) { (Icon::Audio, "Звуковые устройства") }
        else if c == "usb" || has(&["usb"]) { (Icon::Usb, "USB-контроллеры") }
        else if c == "hidclass" || has(&["mouse", "keyboard", "hid", "мыш", "клав"]) { (Icon::Input, "Устройства ввода") }
        else if has(&["printer", "принтер"]) { (Icon::Printer, "Принтеры") }
        else if has(&["disk", "storage", "nvme", "sata", "raid", "диск"]) { (Icon::Storage, "Дисковые устройства") }
        else { (Icon::System, "Системные устройства") };
    (Category::Device, icon, group.to_owned())
}

#[derive(Clone)]
struct Item {
    id: String,
    title: String,
    class: String,
    vendor: String,
    date: String,
    current_version: String,
    new_version: String,
    selected: bool,
    origin: Origin,
    update: Option<booster::DriverUpdate>,
    category: Category,
    icon: Icon,
    group: String,
    expanded: bool,
    /// Драйвер уже установлен и не имеет доступного обновления.
    actual: bool,
    /// Момент последнего изменения статуса — для вспышки при завершении.
    status_at: f64,
}

impl Item {
    fn from_wua(candidate: wua::Candidate) -> Self {
        let (category, icon, group) = classify(&candidate.title, &candidate.class);
        Self {
            id: candidate.id, title: candidate.title, class: candidate.class, vendor: candidate.vendor, date: candidate.date,
            current_version: String::new(), new_version: String::new(), selected: candidate.selected,
            origin: Origin::WindowsUpdate, update: None, category, icon, group, expanded: false, actual: false, status_at: 0.0,
        }
    }

    fn from_booster(update: booster::DriverUpdate) -> Self {
        let title = if update.name.is_empty() { update.dev_id.clone() } else { update.name.clone() };
        let (category, icon, group) = classify(&title, "");
        Self {
            id: format!("{}|{}", update.dev_id, update.new_version), title, class: String::new(), vendor: String::new(),
            date: update.release_date.clone(), current_version: update.current_version.clone(), new_version: update.new_version.clone(),
            selected: true, origin: Origin::Booster, update: Some(update), category, icon, group, expanded: false, actual: false, status_at: 0.0,
        }
    }

    fn from_device(device: booster::DeviceEntry) -> Self {
        let title = if device.name.is_empty() { device.dev_id.clone() } else { device.name.clone() };
        let (category, icon, group) = classify(&title, "");
        Self {
            id: device.dev_id, title, class: String::new(), vendor: String::new(), date: device.driver_date,
            current_version: device.current_version, new_version: String::new(), selected: false,
            origin: Origin::Installed, update: None, category, icon, group, expanded: false, actual: true, status_at: 0.0,
        }
    }
}

enum Message {
    Scan { token: u64, drivers: Vec<Item>, installed: usize, time: String },
    Progress { token: u64, percent: f32, stage: String },
    UpdateProgress { token: u64, phase: RunPhase, percent: f32, done: u64, total: u64, speed: f64, current: Option<String>, index: usize, count: usize, stalled: bool },
    UpdateStatus { token: u64, id: String, status: RunStatus },
    UpdateDone { token: u64, reboot: bool, failed: usize, canceled: bool },
    Log(String),
    Finished { reboot: bool },
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunStatus { Running, Installed, Restart, Failed }

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunPhase { Download, Install, Failed, Finished }

/// Стадия облачного экрана установки (папка с INF).
#[derive(Clone, Copy, PartialEq)]
enum Stage { Prepare, Download, Install }

struct UpdateSession {
    phase: RunPhase,
    percent: f32,
    speed: f64,
    done_bytes: u64,
    total_bytes: u64,
    index: usize,
    count: usize,
    statuses: HashMap<String, RunStatus>,
    stalled: bool,
    auto_reboot: bool,
    cancel: Arc<AtomicBool>,
    failed: usize,
    reboot: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum State { Idle, Scanning, Ready, Installing, Done }

#[derive(Clone, Copy, PartialEq)]
enum Screen { Home, List, Work }

struct Menu { target: Option<String>, pos: Pos2, opened: f64, anchor: Rect }

enum RowAct { Update, OpenMenu(Pos2, Rect) }

/// Настоящие иконки Windows и приложений, встроенные в исполняемый файл.
struct IconSet { textures: HashMap<Icon, egui::TextureHandle> }

const ICON_ASSETS: &[(Icon, &[u8])] = &[
    (Icon::Bluetooth, include_bytes!("../assets/icons/bluetooth.png")),
    (Icon::Network, include_bytes!("../assets/icons/network.png")),
    (Icon::System, include_bytes!("../assets/icons/system.png")),
    (Icon::Display, include_bytes!("../assets/icons/display.png")),
    (Icon::Audio, include_bytes!("../assets/icons/audio.png")),
    (Icon::Usb, include_bytes!("../assets/icons/usb.png")),
    (Icon::Input, include_bytes!("../assets/icons/input.png")),
    (Icon::Printer, include_bytes!("../assets/icons/printer.png")),
    (Icon::Storage, include_bytes!("../assets/icons/storage.png")),
    (Icon::Vc2008, include_bytes!("../assets/icons/vc2008.png")),
    (Icon::Vc2010, include_bytes!("../assets/icons/vc2010.png")),
    (Icon::Vc2012, include_bytes!("../assets/icons/vc2012.png")),
    (Icon::Vc2013, include_bytes!("../assets/icons/vc2013.png")),
    (Icon::Vc2015, include_bytes!("../assets/icons/vc2015.png")),
    (Icon::Vc2017, include_bytes!("../assets/icons/vc2017.png")),
    (Icon::Vc2019, include_bytes!("../assets/icons/vc2019.png")),
    (Icon::Silverlight, include_bytes!("../assets/icons/silverlight.png")),
    (Icon::DotNet, include_bytes!("../assets/icons/dotnet.png")),
    (Icon::DirectX, include_bytes!("../assets/icons/directx.png")),
    (Icon::App, include_bytes!("../assets/app-icon.png")),
];

impl IconSet {
    fn load(ctx: &egui::Context) -> Self {
        let mut textures = HashMap::new();
        for (icon, bytes) in ICON_ASSETS {
            let Ok(image) = image::load_from_memory(bytes) else { continue };
            let rgba = image.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            let pixels = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
            textures.insert(*icon, ctx.load_texture(format!("icon-{icon:?}"), pixels, egui::TextureOptions::LINEAR));
        }
        Self { textures }
    }

    fn id(&self, icon: Icon) -> Option<egui::TextureId> {
        self.textures.get(&icon).map(|texture| texture.id())
    }
}

/// Рисует готовую иконку в квадрате `size`; никакой ручной графики.
fn draw_icon(p: &Painter, texture: Option<egui::TextureId>, c: Pos2, size: f32, k: f32) {
    if let Some(id) = texture {
        let rect = Rect::from_center_size(c, vec2(size, size));
        p.image(id, rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE.gamma_multiply(k));
    }
}

struct App {
    state: State,
    screen: Screen,
    tx: Sender<Message>,
    rx: Receiver<Message>,
    candidates: Vec<Item>,
    installed_count: usize,
    logs: Vec<String>,
    work_log_start: usize,
    backup: bool,
    restore_point: bool,
    inf_folder: String,
    reboot: bool,
    source: SourceChoice,
    ignored: Vec<String>,
    scanned: bool,
    filter: Option<Category>,
    search: String,
    search_open: bool,
    search_focus: bool,
    last_scan: Option<String>,
    scan_progress: f32,
    scan_target: f32,
    scan_stage: String,
    scan_token: u64,
    scan_cancel: Arc<AtomicBool>,
    list_opened: f64,
    menu: Option<Menu>,
    menu_leave: Option<f64>,
    settings_open: bool,
    toast: Option<(String, f64)>,
    run: Option<UpdateSession>,
    run_token: u64,
    auto_reboot: bool,
    rescan_at: Option<f64>,
    rescanning: bool,
    rescan_started: f64,
    pending_scan: Option<(Vec<Item>, usize, String)>,
    work_total: usize,
    work_done: usize,
    work_progress: f32,
    work_started: Option<f64>,
    work_last_done: f64,
    work_done_at: f64,
    work_stage: Stage,
    icons: IconSet,
    blur_tex: Option<egui::TextureHandle>,
    blur_requested: bool,
}

fn data_dir() -> PathBuf {
    std::env::var_os("THODHUB_DATA_DIR").map(PathBuf::from).unwrap_or_else(|| {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("ThodHUB").join("Data").join("thoddriver")
    })
}

fn ignored_path() -> PathBuf { data_dir().join("ignored.txt") }
fn last_scan_path() -> PathBuf { data_dir().join("last_scan.txt") }

fn load_ignored() -> Vec<String> {
    std::fs::read_to_string(ignored_path()).map(|s| s.lines().map(str::to_owned).filter(|l| !l.is_empty()).collect()).unwrap_or_default()
}

fn save_ignored(list: &[String]) {
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(ignored_path(), list.join("\n"));
}

fn load_last_scan() -> Option<String> {
    std::fs::read_to_string(last_scan_path()).ok().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

/// Локальные дата и время проверки. PowerShell уже используется для сканирования,
/// поэтому один вызов на завершение проверки не влияет на интерфейс.
fn local_timestamp() -> String {
    drivers::powershell("Get-Date -Format 'dd.MM.yyyy HH:mm'").ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(utc_timestamp)
}

fn utc_timestamp() -> String {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let days = seconds.div_euclid(86_400);
    let of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!("{day:02}.{month:02}.{year:04} {:02}:{:02} UTC", of_day / 3600, (of_day % 3600) / 60)
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

// ───────────────────────── Вспомогательная графика ─────────────────────────
fn ease_out_cubic(t: f32) -> f32 { 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3) }

fn ease_out_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let c1 = 1.70158;
    let c3 = c1 + 1.0;
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

fn plural(n: usize, one: &'static str, few: &'static str, many: &'static str) -> &'static str {
    let (m10, m100) = (n % 10, n % 100);
    if m10 == 1 && m100 != 11 { one } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) { few } else { many }
}

fn arc_points(center: Pos2, r: f32, start: f32, sweep: f32) -> Vec<Pos2> {
    let n = ((sweep.abs() * r / 3.0) as usize).max(8);
    (0..=n).map(|i| {
        let a = start + sweep * i as f32 / n as f32;
        pos2(center.x + r * a.cos(), center.y + r * a.sin())
    }).collect()
}

fn thick_arc(p: &Painter, center: Pos2, r: f32, start: f32, sweep: f32, w: f32, color: Color32) {
    let pts = arc_points(center, r, start, sweep);
    if let (Some(a), Some(b)) = (pts.first().copied(), pts.last().copied()) {
        p.circle_filled(a, w / 2.0, color);
        p.circle_filled(b, w / 2.0, color);
    }
    p.add(Shape::line(pts, Stroke::new(w, color)));
}

fn text(p: &Painter, pos: Pos2, anchor: Align2, s: &str, size: f32, color: Color32) -> Rect {
    p.text(pos, anchor, s, FontId::proportional(size), color)
}

/// Рисует подряд несколько цветных кусков текста, выравнивая блок по центру или по правому краю.
fn segments(p: &Painter, anchor_x: f32, y: f32, size: f32, center: bool, segs: &[(String, Color32, bool)]) {
    let galleys: Vec<_> = segs.iter().map(|(s, c, _)| p.layout_no_wrap(s.clone(), FontId::proportional(size), *c)).collect();
    let total: f32 = galleys.iter().map(|g| g.size().x).sum();
    let mut x = if center { anchor_x - total / 2.0 } else { anchor_x - total };
    for (g, (_, c, underline)) in galleys.into_iter().zip(segs.iter()) {
        let (w, h) = (g.size().x, g.size().y);
        p.galley(pos2(x, y - h / 2.0), g, *c);
        if *underline { p.line_segment([pos2(x, y + h / 2.0 - 1.0), pos2(x + w, y + h / 2.0 - 1.0)], Stroke::new(1.0_f32, c.gamma_multiply(0.8))); }
        x += w;
    }
}

fn chevron_down(p: &Painter, c: Pos2, s: f32, color: Color32) {
    let st = Stroke::new(1.8_f32, color);
    p.line_segment([pos2(c.x - s, c.y - s * 0.5), pos2(c.x, c.y + s * 0.5)], st);
    p.line_segment([pos2(c.x, c.y + s * 0.5), pos2(c.x + s, c.y - s * 0.5)], st);
}

/// Иконка монитора для главного экрана (как в предыдущей версии интерфейса).
fn draw_monitor(p: &Painter, c: Pos2, s: f32, screen: Color32, k: f32) {
    p.rect_filled(Rect::from_center_size(c + vec2(0.0, -3.0 * s), vec2(28.0 * s, 19.0 * s)), 2.5 * s, Color32::from_rgb(52, 70, 98).gamma_multiply(k));
    p.rect_filled(Rect::from_center_size(c + vec2(0.0, -3.0 * s), vec2(24.0 * s, 15.0 * s)), 1.5 * s, screen.gamma_multiply(k));
    p.rect_filled(Rect::from_center_size(c + vec2(0.0, 8.5 * s), vec2(4.0 * s, 4.0 * s)), 0.0, Color32::from_rgb(120, 130, 145).gamma_multiply(k));
    p.rect_filled(Rect::from_center_size(c + vec2(0.0, 11.0 * s), vec2(15.0 * s, 3.0 * s)), 1.5 * s, Color32::from_rgb(150, 158, 170).gamma_multiply(k));
}

fn draw_gamepad(p: &Painter, c: Pos2, k: f32) {
    let gray = Color32::from_rgb(150, 152, 158).gamma_multiply(k);
    let dark = Color32::from_rgb(36, 36, 36).gamma_multiply(k);
    p.rect_filled(Rect::from_center_size(c, vec2(36.0, 22.0)), 10.0, gray);
    p.rect_filled(Rect::from_center_size(c + vec2(-9.0, 0.0), vec2(9.0, 3.0)), 1.0, dark);
    p.rect_filled(Rect::from_center_size(c + vec2(-9.0, 0.0), vec2(3.0, 9.0)), 1.0, dark);
    p.circle_filled(c + vec2(8.0, 3.5), 2.4, dark);
    p.circle_filled(c + vec2(12.5, -2.0), 2.4, dark);
}

/// Облачко шапки обновления. Крупное (r ≥ 48) — полная анимация: свечение, комета по кольцу,
/// пакеты данных падают в облако, стрелки «стекают» сквозь него, при установке крутится шестерёнка
/// с искрами, в конце облако зеленеет, расходится волна и рисуется галочка. Маленькое — упрощённое.
fn draw_cloud_badge(p: &Painter, c: Pos2, r: f32, t: f32, k: f32, percent: f32, dl: f32, inst: f32, fin: f32) {
    let rich = r >= 48.0;
    let sc = r / 64.0;
    let col = ACCENT.lerp_to_gamma(GREEN, fin);
    let ring_w = (r * 0.065).max(3.5);
    let ring = r - ring_w - 1.0;
    p.circle_filled(c, r, Color32::from_rgb(36, 40, 50).gamma_multiply(k));
    if rich {
        let glow = 0.6 + 0.4 * (t * 2.0).sin();
        for i in 0..8 {
            let f = i as f32 / 8.0;
            p.circle_stroke(c, r + (3.0 + i as f32 * 2.6) * sc, Stroke::new(2.0_f32, col.gamma_multiply((1.0 - f).powi(2) * 0.15 * glow * k)));
        }
    }
    p.circle_stroke(c, ring, Stroke::new(ring_w, Color32::from_rgb(54, 58, 68).gamma_multiply(k)));
    let prog = if fin > 0.0 { 1.0 } else { percent.clamp(0.0, 1.0) };
    if prog > 0.01 {
        thick_arc(p, c, ring, -std::f32::consts::FRAC_PI_2, std::f32::consts::TAU * prog, ring_w, col.gamma_multiply(k));
        if rich && fin < 0.5 {
            thick_arc(p, c, ring, t * 2.4, 0.5, ring_w * 0.55, Color32::from_rgb(180, 212, 255).gamma_multiply(0.85 * k * (1.0 - fin * 2.0)));
        }
    } else if fin < 0.5 {
        thick_arc(p, c, ring, t * 2.2, 0.9, ring_w, col.gamma_multiply(0.9 * k));
    }
    if fin > 0.01 && fin < 0.999 {
        p.circle_stroke(c, r + fin * 46.0 * sc, Stroke::new(3.0_f32, GREEN.gamma_multiply((1.0 - fin) * 0.6 * k)));
    }

    let s = r * if rich { 0.0108 } else { 0.0098 };
    let bob = (t * 1.8).sin() * (if rich { 3.0 } else { 1.4 }) * sc.max(0.6) * (1.0 - fin);
    let cc = c + vec2(0.0, 15.0 * s + bob);
    let dark = Color32::from_rgb(34, 82, 170).lerp_to_gamma(Color32::from_rgb(28, 120, 70), fin);
    let fill = Color32::from_rgb(70, 140, 248).lerp_to_gamma(GREEN, fin);
    if rich { draw_cloud_shape(p, cc, s, dark.gamma_multiply(k), 3.0 * sc); }
    draw_cloud_shape(p, cc, s, fill.gamma_multiply(k), 0.0);
    if rich {
        thick_arc(p, cc + vec2(8.0 * s, -24.0 * s), 33.0 * s, -2.5, 1.2, 3.0 * s, Color32::from_white_alpha((70.0 * k) as u8));
    }
    let mid = cc + vec2(0.0, -12.0 * s);

    if dl > 0.01 {
        let arrows = if rich { 2 } else { 1 };
        for j in 0..arrows {
            let ph = (t * 0.85 + j as f32 * 0.5).fract();
            let y = -34.0 + ph * 52.0;
            let a = (ph * std::f32::consts::PI).sin().powf(0.7) * dl * k;
            draw_arrow_down(p, pos2(cc.x, cc.y + y * s), s * if rich { 1.2 } else { 1.45 }, Color32::WHITE.gamma_multiply(a));
        }
        if rich {
            let end_y = cc.y - 60.0 * s;
            let start_y = c.y - r - 12.0 * sc;
            for i in 0..12 {
                let x_off = (((i * 7) % 13) as f32 - 6.0) * 6.0 * sc;
                let dur = 1.3 + (i % 5) as f32 * 0.22;
                let ph = (t / dur + i as f32 * 0.37).fract();
                let y = start_y + (end_y - start_y) * ph.powf(1.4);
                let a = (ph * std::f32::consts::PI).sin() * dl * k;
                let pc = Color32::from_rgb(150, 198, 255);
                p.rect_filled(Rect::from_center_size(pos2(c.x + x_off, y), vec2(4.2 * sc, 7.5 * sc)), 1.5, pc.gamma_multiply(a));
                p.line_segment([pos2(c.x + x_off, y - 5.0 * sc), pos2(c.x + x_off, y - 12.0 * sc)], Stroke::new(1.2_f32, pc.gamma_multiply(a * 0.4)));
            }
        }
    }
    if inst > 0.01 {
        draw_gear_r(p, mid, 22.0 * s, t * 1.4, (5.0 * s).max(1.5), Color32::WHITE.gamma_multiply(inst * k));
        if rich {
            for i in 0..10 {
                let ang = i as f32 * 0.628 + t * 0.5;
                let ph = (t * 0.8 + i as f32 * 0.1).fract();
                let rad = (30.0 + ph * 30.0) * s;
                p.circle_filled(mid + vec2(ang.cos(), ang.sin()) * rad, 2.0 * sc, Color32::from_white_alpha((150.0 * (1.0 - ph) * inst * k) as u8));
            }
        }
    }
    if fin > 0.01 {
        let a = ease_out_cubic(((fin - 0.35) / 0.65).clamp(0.0, 1.0));
        let pts = [mid + vec2(-22.0, 0.0) * s, mid + vec2(-7.0, 15.0) * s, mid + vec2(24.0, -16.0) * s];
        let st = Stroke::new((7.0 * s).max(2.6), Color32::WHITE.gamma_multiply(k));
        p.line_segment([pts[0], pts[0].lerp(pts[1], (a * 2.0).min(1.0))], st);
        if a > 0.5 { p.line_segment([pts[1], pts[1].lerp(pts[2], (a - 0.5) * 2.0)], st); }
    }
}

/// Обрезает строку многоточием, чтобы она не выходила за `max_w`.
fn fit_text(p: &Painter, s: &str, size: f32, max_w: f32) -> String {
    let w = |t: &str| p.layout_no_wrap(t.to_owned(), FontId::proportional(size), Color32::WHITE).size().x;
    if w(s) <= max_w { return s.to_owned(); }
    let mut out = s.to_owned();
    while out.chars().count() > 4 {
        out.pop();
        let cand = format!("{}…", out.trim_end());
        if w(&cand) <= max_w { return cand; }
    }
    out
}

/// Крупное облако для экрана установки.
fn draw_cloud_shape(p: &Painter, c: Pos2, s: f32, col: Color32, grow: f32) {
    let g = grow;
    p.rect_filled(Rect::from_min_max(pos2(c.x - 62.0 * s - g, c.y - 6.0 * s - g), pos2(c.x + 62.0 * s + g, c.y + 34.0 * s + g)), 20.0 * s + g, col);
    p.circle_filled(c + vec2(-30.0 * s, -8.0 * s), 28.0 * s + g, col);
    p.circle_filled(c + vec2(8.0 * s, -24.0 * s), 40.0 * s + g, col);
    p.circle_filled(c + vec2(40.0 * s, -6.0 * s), 26.0 * s + g, col);
}

fn draw_arrow_down(p: &Painter, c: Pos2, s: f32, col: Color32) {
    p.line_segment([c + vec2(0.0, -11.0 * s), c + vec2(0.0, 5.0 * s)], Stroke::new(6.0 * s, col));
    p.add(Shape::convex_polygon(vec![c + vec2(-11.0 * s, 2.0 * s), c + vec2(11.0 * s, 2.0 * s), c + vec2(0.0, 15.0 * s)], col, Stroke::NONE));
}

/// Размер в байтах в компактном виде: «12.4 МБ».
fn pretty_size(bytes: u64) -> String {
    let units = ["Б", "КБ", "МБ", "ГБ"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit + 1 < units.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{value:.0} {}", units[unit]) } else { format!("{value:.1} {}", units[unit]) }
}

fn draw_gear_r(p: &Painter, c: Pos2, r: f32, rot: f32, w: f32, color: Color32) {
    for i in 0..8 {
        let a = rot + i as f32 * std::f32::consts::FRAC_PI_4;
        p.line_segment([pos2(c.x + r * 0.72 * a.cos(), c.y + r * 0.72 * a.sin()), pos2(c.x + r * a.cos(), c.y + r * a.sin())], Stroke::new(w, color));
    }
    p.circle_stroke(c, r * 0.62, Stroke::new(w * 0.85, color));
    p.circle_filled(c, r * 0.2, color);
}

/// Настоящее размытие: уменьшаем снимок окна в 4 раза и несколько раз усредняем соседние пиксели.
/// При растягивании на всё окно (линейная фильтрация) получается мягкое «матовое стекло».
fn blur_image(src: &egui::ColorImage) -> egui::ColorImage {
    let f = 4usize;
    let [w, h] = src.size;
    let (sw, sh) = ((w / f).max(1), (h / f).max(1));
    let mut a = vec![[0f32; 3]; sw * sh];
    for y in 0..sh {
        for x in 0..sw {
            let mut acc = [0f32; 3];
            let mut n = 0f32;
            for dy in 0..f {
                for dx in 0..f {
                    let (px, py) = ((x * f + dx).min(w - 1), (y * f + dy).min(h - 1));
                    let c = src.pixels[py * w + px];
                    acc[0] += c.r() as f32;
                    acc[1] += c.g() as f32;
                    acc[2] += c.b() as f32;
                    n += 1.0;
                }
            }
            a[y * sw + x] = [acc[0] / n, acc[1] / n, acc[2] / n];
        }
    }
    let r = 4i32;
    for _ in 0..3 {
        let mut tmp = a.clone();
        for y in 0..sh {
            for x in 0..sw {
                let mut acc = [0f32; 3];
                for d in -r..=r {
                    let xx = (x as i32 + d).clamp(0, sw as i32 - 1) as usize;
                    let v = a[y * sw + xx];
                    acc[0] += v[0]; acc[1] += v[1]; acc[2] += v[2];
                }
                let n = (2 * r + 1) as f32;
                tmp[y * sw + x] = [acc[0] / n, acc[1] / n, acc[2] / n];
            }
        }
        for y in 0..sh {
            for x in 0..sw {
                let mut acc = [0f32; 3];
                for d in -r..=r {
                    let yy = (y as i32 + d).clamp(0, sh as i32 - 1) as usize;
                    let v = tmp[yy * sw + x];
                    acc[0] += v[0]; acc[1] += v[1]; acc[2] += v[2];
                }
                let n = (2 * r + 1) as f32;
                a[y * sw + x] = [acc[0] / n, acc[1] / n, acc[2] / n];
            }
        }
    }
    let pixels: Vec<Color32> = a.iter().map(|v| Color32::from_rgb(v[0] as u8, v[1] as u8, v[2] as u8)).collect();
    egui::ColorImage { size: [sw, sh], pixels }
}

fn matches_search(item: &Item, query: &str) -> bool {
    if query.is_empty() { return true; }
    let haystack = format!("{} {} {} {} {} {}", item.title, item.group, item.class, item.vendor, item.id, item.current_version).to_lowercase();
    haystack.contains(query)
}

/// Анимированная «галочка» в тёмном квадрате.
fn checkbox(ui: &mut Ui, center: Pos2, checked: bool, k: f32, id: Id, live: bool) -> Response {
    let rect = Rect::from_center_size(center, vec2(18.0, 18.0));
    let resp = ui.interact(rect.expand(7.0), id, if live { Sense::click() } else { Sense::hover() });
    let ctx = ui.ctx().clone();
    let hov = ctx.animate_bool_with_time(id.with("h"), resp.hovered() && live, 0.12);
    let t = ctx.animate_bool_with_time(id.with("c"), checked, 0.2);
    let p = ui.painter();
    let border = Color32::from_rgb(112, 114, 120).lerp_to_gamma(Color32::from_rgb(235, 235, 235), hov.max(t * 0.6));
    p.rect_filled(rect, 3.0, border.gamma_multiply(k));
    p.rect_filled(rect.shrink(1.6), 2.0, Color32::from_rgb(30, 30, 30).lerp_to_gamma(Color32::from_rgb(52, 52, 52), t).gamma_multiply(k));
    if t > 0.01 {
        let c = center;
        let pts = [pos2(c.x - 4.2, c.y + 0.2), pos2(c.x - 1.2, c.y + 3.4), pos2(c.x + 4.6, c.y - 3.4)];
        let st = Stroke::new(2.0_f32, TEXT.gamma_multiply(k));
        let first = (t * 2.0).min(1.0);
        p.line_segment([pts[0], pts[0].lerp(pts[1], first)], st);
        if t > 0.5 { p.line_segment([pts[1], pts[1].lerp(pts[2], (t - 0.5) * 2.0)], st); }
    }
    resp
}

/// Плоская кнопка с плавным подсветом.
fn flat_button(ui: &mut Ui, rect: Rect, id: Id, label: &str, fill: Color32, hover: Color32, k: f32, enabled: bool) -> Response {
    let resp = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
    let h = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered() && enabled, 0.12);
    let mut col = fill.lerp_to_gamma(hover, h);
    if resp.is_pointer_button_down_on() && enabled { col = fill; }
    if !enabled { col = Color32::from_rgb(56, 56, 56); }
    let p = ui.painter();
    p.rect_filled(rect, 4.0, col.gamma_multiply(k));
    text(p, rect.center(), Align2::CENTER_CENTER, label, 14.5, (if enabled { Color32::WHITE } else { MUTED }).gamma_multiply(k));
    if resp.hovered() && enabled { ui.ctx().set_cursor_icon(CursorIcon::PointingHand); }
    resp
}

fn open_device_manager() -> std::io::Result<()> {
    std::process::Command::new("mmc.exe").arg("devmgmt.msc").spawn().map(|_| ())
}

// ───────────────────────── Логика приложения ─────────────────────────
impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // системная светлая тема не должна перекрашивать поля ввода и флажки
        cc.egui_ctx.set_theme(egui::ThemePreference::Dark);
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = BG;
        visuals.window_fill = BG;
        visuals.selection.bg_fill = ACCENT;
        visuals.extreme_bg_color = Color32::from_rgb(26, 26, 26);
        visuals.widgets.inactive.bg_fill = Color32::from_rgb(44, 44, 46);
        visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(44, 44, 46);
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(58, 58, 62);
        visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(58, 58, 62);
        cc.egui_ctx.set_visuals(visuals);
        // плавающий скроллбар не отъедает ширину у контента — края строк совпадают с шапкой
        cc.egui_ctx.style_mut(|st| st.spacing.scroll = egui::style::ScrollStyle::floating());
        let (tx, rx) = channel();
        let icons = IconSet::load(&cc.egui_ctx);
        Self {
            state: State::Idle, screen: Screen::Home, tx, rx, candidates: Vec::new(), installed_count: 0, logs: Vec::new(), work_log_start: 0,
            backup: true, restore_point: true, inf_folder: String::new(), reboot: false, source: SourceChoice::Booster,
            ignored: load_ignored(), scanned: false, filter: None, search: String::new(), search_open: false, search_focus: false, last_scan: load_last_scan(),
            scan_progress: 0.0, scan_target: 0.0, scan_stage: String::new(), scan_token: 0, scan_cancel: Arc::new(AtomicBool::new(false)), list_opened: 0.0, menu: None, menu_leave: None,
            settings_open: false, toast: None, run: None, run_token: 0, auto_reboot: false, rescan_at: None,
            rescanning: false, rescan_started: 0.0, pending_scan: None,
            work_total: 0, work_done: 0, work_progress: 0.0, work_started: None, work_last_done: 0.0, work_done_at: 0.0, work_stage: Stage::Prepare,
            icons,
            blur_tex: None, blur_requested: false,
        }
    }

    fn note(&mut self, message: impl Into<String>) {
        let message = message.into();
        logging::log(&message);
        self.logs.push(message);
    }

    fn show_toast(&mut self, now: f64, text: impl Into<String>) { self.toast = Some((text.into(), now)); }

    fn busy(&self) -> bool { matches!(self.state, State::Scanning | State::Installing) }

    fn scan(&mut self) {
        self.state = State::Scanning;
        self.candidates.clear();
        self.search.clear();
        self.search_open = false;
        self.search_focus = false;
        self.menu = None;
        self.menu_leave = None;
        self.note(format!("Поиск обновлений: {}.", self.source.label()));
        self.spawn_scan(Vec::new());
    }

    /// Повторная проверка после установки: список остаётся на месте,
    /// поверх него показывается плашка с радаром (не меньше 2.8 с).
    fn start_rescan(&mut self, now: f64) {
        let installed: Vec<String> = self.candidates.iter()
            .filter(|d| matches!(self.run.as_ref().and_then(|run| run.statuses.get(&d.id)), Some(RunStatus::Installed) | Some(RunStatus::Restart)))
            .map(|d| d.id.clone())
            .collect();
        self.run = None;
        self.rescan_at = None;
        self.rescanning = true;
        self.rescan_started = now;
        self.pending_scan = None;
        self.state = State::Scanning;
        self.menu = None;
        self.menu_leave = None;
        self.note("Повторная проверка драйверов…".to_owned());
        self.spawn_scan(installed);
    }

    /// Применяет результат повторной проверки и показывает счётчики в тосте.
    fn finish_rescan(&mut self, now: f64) {
        let (mut fresh, installed, time) = self.pending_scan.take().unwrap_or_default();
        fresh.retain(|d| !self.ignored.contains(&d.id));
        let outdated = fresh.iter().filter(|d| !d.actual).count();
        let actual = fresh.iter().filter(|d| d.actual).count();
        self.candidates = fresh;
        self.installed_count = installed;
        self.rescanning = false;
        self.state = State::Ready;
        self.scanned = true;
        self.reboot = false;
        self.list_opened = now;
        self.scan_progress = 1.0;
        self.scan_target = 1.0;
        self.scan_stage = "Готово".to_owned();
        self.last_scan = Some(time.clone());
        let _ = std::fs::write(last_scan_path(), &time);
        self.note(format!("Повторная проверка: обновлений {outdated}, актуальных {actual}."));
        let msg = if outdated == 0 {
            "Все драйверы актуальны".to_owned()
        } else {
            format!("Осталось обновлений: {outdated}")
        };
        self.show_toast(now, msg);
    }

    fn spawn_scan(&mut self, exclude: Vec<String>) {
        self.scan_token = self.scan_token.wrapping_add(1);
        let token = self.scan_token;
        // отдельный флаг на каждый запуск: отменённый поток не «оживёт» при новом скане
        self.scan_cancel = Arc::new(AtomicBool::new(false));
        self.scan_progress = 0.02;
        self.scan_target = 0.04;
        self.scan_stage = "Подготовка…".to_owned();
        let tx = self.tx.clone();
        let source = self.source;
        let cancel = self.scan_cancel.clone();
        thread::spawn(move || {
            let stopped = || cancel.load(Ordering::SeqCst);
            let progress = |percent: f32, stage: &str| {
                let _ = tx.send(Message::Progress { token, percent, stage: stage.to_owned() });
            };
            progress(6.0, "Чтение списка установленных устройств…");
            let devices = booster::collect_installed_devices();
            if stopped() { return; }
            let installed = if devices.is_empty() {
                drivers::installed().map(|list| list.len()).unwrap_or(0)
            } else {
                devices.len()
            };
            let _ = tx.send(Message::Log(format!("Устройств в системе: {installed}.")));
            progress(22.0, "Список устройств получен");

            let mut errors = Vec::new();
            let mut sources_run = 0;
            let mut wua_items: Vec<Item> = Vec::new();
            if source.includes_windows_update() {
                sources_run += 1;
                progress(30.0, "Windows Update: поиск обновлений…");
                match wua::scan() {
                    Ok(drivers) => {
                        let _ = tx.send(Message::Log(format!("Windows Update: найдено обновлений {}.", drivers.len())));
                        wua_items = drivers.into_iter().map(Item::from_wua).collect();
                    }
                    Err(error) => errors.push(format!("Windows Update: {error}")),
                }
            }
            if stopped() { return; }

            progress(52.0, "Driver Booster: запрос обновлений…");
            let mut updates: Vec<booster::DriverUpdate> = Vec::new();
            if source.includes_booster() {
                sources_run += 1;
                if devices.is_empty() {
                    errors.push("Driver Booster: не удалось получить список устройств".to_owned());
                } else {
                    match booster::query_updates_checked(&devices, 30) {
                        Ok(found) => {
                            let _ = tx.send(Message::Log(format!("Driver Booster: устройств {}, найдено обновлений {}.", devices.len(), found.len())));
                            updates = found;
                        }
                        Err(error) => errors.push(format!("Driver Booster: {error}")),
                    }
                }
            }
            if stopped() { return; }

            progress(82.0, "Сопоставление установленных драйверов…");
            let mut actual_items: Vec<Item> = devices.iter().filter(|device| {
                let booster_covers = updates.iter().any(|update| {
                    update.dev_id.eq_ignore_ascii_case(&device.dev_id)
                        || device.hardware_ids.iter().any(|hardware| update.dev_id.eq_ignore_ascii_case(hardware))
                });
                let wua_covers = wua_items.iter().any(|item| item.title.eq_ignore_ascii_case(&device.name));
                !booster_covers && !wua_covers
            }).map(|device| Item::from_device(device.clone())).collect();
            actual_items.sort_by(|left, right| {
                left.group.cmp(&right.group).then_with(|| left.title.to_lowercase().cmp(&right.title.to_lowercase()))
            });
            if stopped() { return; }

            let had_updates = !updates.is_empty() || !wua_items.is_empty();
            let mut items: Vec<Item> = wua_items;
            items.extend(updates.into_iter().map(Item::from_booster));
            items.extend(actual_items);
            items.retain(|d| !exclude.contains(&d.id));
            progress(94.0, "Формирование списка…");
            let time = local_timestamp();
            if errors.len() == sources_run && sources_run > 0 && !had_updates {
                let _ = tx.send(Message::Failed(errors.join("; ")));
            } else {
                for error in errors { let _ = tx.send(Message::Log(format!("Ошибка: {error}"))); }
                let _ = tx.send(Message::Scan { token, drivers: items, installed, time });
            }
        });
    }

    /// Повторное нажатие на СКАН во время поиска просто отменяет проверку.
    fn cancel_scan(&mut self, now: f64) {
        if self.state != State::Scanning { return; }
        self.scan_cancel.store(true, Ordering::SeqCst);
        self.scan_token = self.scan_token.wrapping_add(1);
        self.state = State::Idle;
        self.scanned = false;
        self.candidates.clear();
        self.scan_progress = 0.0;
        self.scan_target = 0.0;
        self.scan_stage = "Проверка отменена".to_owned();
        self.note("Проверка отменена пользователем.".to_owned());
        self.show_toast(now, "Проверка отменена");
    }

    fn install_selected(&mut self) {
        let selected: Vec<Item> = self.candidates.iter().filter(|d| d.selected && !d.actual).cloned().collect();
        self.install_list(selected);
    }

    /// Красная кнопка «Отмена» во время скачивания/установки.
    fn stop_update(&mut self, now: f64) {
        if let Some(run) = &self.run { run.cancel.store(true, Ordering::SeqCst); }
        self.run_token = self.run_token.wrapping_add(1);
        self.run = None;
        self.rescan_at = None;
        self.state = State::Ready;
        self.note("Обновление остановлено пользователем.".to_owned());
        self.show_toast(now, "Обновление остановлено");
    }

    fn reboot_now(&mut self, now: f64) {
        self.note("Перезагрузка компьютера по запросу пользователя.".to_owned());
        self.show_toast(now, "Перезагрузка компьютера…");
        let _ = std::process::Command::new("shutdown").args(["/r", "/t", "0"]).spawn();
    }

    fn install_list(&mut self, selected: Vec<Item>) {
        if selected.is_empty() { return; }
        self.screen = Screen::List;
        self.state = State::Installing;
        self.menu = None;
        self.menu_leave = None;
        self.search_open = false;
        self.search.clear();
        self.rescan_at = None;
        self.work_log_start = self.logs.len();
        self.work_stage = Stage::Prepare;
        self.run_token = self.run_token.wrapping_add(1);
        let token = self.run_token;
        let cancel = Arc::new(AtomicBool::new(false));
        let count = selected.len();
        self.run = Some(UpdateSession {
            phase: RunPhase::Download,
            percent: 0.0,
            speed: 0.0,
            done_bytes: 0,
            total_bytes: 0,
            index: 0,
            count,
            statuses: HashMap::new(),
            stalled: false,
            auto_reboot: self.auto_reboot,
            cancel: cancel.clone(),
            failed: 0,
            reboot: false,
        });
        self.note(format!("Пакетное обновление: выбрано {count} {}.", plural(count, "драйвер", "драйвера", "драйверов")));
        let tx = self.tx.clone();
        let wua_ids: Vec<(String, String)> = selected.iter().filter(|d| d.origin == Origin::WindowsUpdate).map(|d| (d.id.clone(), d.title.clone())).collect();
        let updates: Vec<(String, booster::DriverUpdate)> = selected.iter().filter_map(|d| d.update.clone().map(|update| (d.id.clone(), update))).collect();
        let backup = self.backup;
        let restore_point = self.restore_point;
        let data_dir = data_dir();
        thread::spawn(move || {
            let total = updates.len() + wua_ids.len();
            let stopped = || cancel.load(Ordering::SeqCst);
            if restore_point {
                let _ = tx.send(Message::Log("Создание точки восстановления…".to_owned()));
                if let Err(error) = drivers::restore_point() { let _ = tx.send(Message::Log(format!("Точка восстановления не создана: {error}"))); }
            }
            if backup {
                let _ = tx.send(Message::Log("Создание резервной копии драйверов…".to_owned()));
                match drivers::backup_all(&data_dir) {
                    Ok(path) => { let _ = tx.send(Message::Log(format!("Резервная копия: {path}"))); }
                    Err(error) => { let _ = tx.send(Message::Log(format!("Резервная копия не создана: {error}"))); }
                }
            }
            let mut reboot = false;
            let mut failed = 0usize;
            let mut done = 0usize;
            let download_dir = data_dir.join("Download");
            // Прогресс скачивания считаем по байтам, а не по числу драйверов:
            // иначе один крупный медленный пакет держит общий процент у нуля.
            let planned_bytes: u64 = updates.iter().map(|(_, update)| booster::download_size_hint(update).unwrap_or(0)).sum();
            let download_share = if total > 0 { updates.len() as f32 / total as f32 } else if updates.is_empty() { 0.0 } else { 1.0 };
            let mut downloaded_base: u64 = 0;
            let byte_percent = |base: u64, written: u64| -> f32 {
                if planned_bytes > 0 {
                    let total_written = (base + written).min(planned_bytes);
                    (total_written as f64 / planned_bytes as f64) as f32 * download_share
                } else {
                    0.0
                }
            };

            for (id, update) in updates.iter() {
                if stopped() { break; }
                let title = if update.name.is_empty() { update.dev_id.clone() } else { update.name.clone() };
                let expected = booster::download_size_hint(update).unwrap_or(0);
                let _ = tx.send(Message::UpdateStatus { token, id: id.clone(), status: RunStatus::Running });
                let start_percent = if planned_bytes > 0 {
                    byte_percent(downloaded_base, 0)
                } else {
                    done as f32 / total.max(1) as f32
                };
                let _ = tx.send(Message::UpdateProgress {
                    token, phase: RunPhase::Download, percent: start_percent.clamp(0.0, 1.0),
                    done: downloaded_base, total: planned_bytes, speed: 0.0, current: Some(id.clone()), index: done + 1, count: total, stalled: false,
                });
                let _ = tx.send(Message::Log(format!("Скачивание: {title}…")));
                let outcome = booster::download_driver_ex(update, &download_dir, 300, Some(cancel.as_ref()), &mut |p| {
                    let percent = if planned_bytes > 0 {
                        byte_percent(downloaded_base, p.written)
                    } else {
                        let frac = if p.total > 0 { p.written as f32 / p.total as f32 } else { 0.0 };
                        (done as f32 + frac) / total.max(1) as f32
                    };
                    let _ = tx.send(Message::UpdateProgress {
                        token, phase: RunPhase::Download, percent: percent.clamp(0.0, 1.0),
                        done: downloaded_base + p.written, total: planned_bytes.max(p.total),
                        speed: p.speed, current: Some(id.clone()), index: done + 1, count: total, stalled: p.stalled,
                    });
                });
                if stopped() { break; }
                match outcome {
                    booster::DownloadOutcome::Done(path) => {
                        downloaded_base += expected;
                        let _ = tx.send(Message::Log(format!("Скачано: {}", path.display())));
                        let install_percent = if planned_bytes > 0 {
                            byte_percent(downloaded_base, 0)
                        } else {
                            done as f32 / total.max(1) as f32
                        };
                        let _ = tx.send(Message::UpdateProgress {
                            token, phase: RunPhase::Install, percent: install_percent.clamp(0.0, 1.0),
                            done: downloaded_base, total: planned_bytes, speed: 0.0, current: Some(id.clone()), index: done + 1, count: total, stalled: false,
                        });
                        let code = booster::install_driver(&path, true, 600);
                        let need_reboot = code == 3010 || code == 1641;
                        if code == 0 || need_reboot {
                            reboot |= need_reboot;
                            let _ = tx.send(Message::UpdateStatus { token, id: id.clone(), status: if need_reboot { RunStatus::Restart } else { RunStatus::Installed } });
                            let _ = tx.send(Message::Log(format!("{title} — {}", if need_reboot { "требуется перезагрузка" } else { "установлен" })));
                        } else {
                            failed += 1;
                            let _ = tx.send(Message::UpdateStatus { token, id: id.clone(), status: RunStatus::Failed });
                            let _ = tx.send(Message::Log(format!("{title} — ошибка установки, код {code}")));
                        }
                    }
                    booster::DownloadOutcome::Cancelled => break,
                    booster::DownloadOutcome::Failed(message) => {
                        failed += 1;
                        let _ = tx.send(Message::UpdateStatus { token, id: id.clone(), status: RunStatus::Failed });
                        let _ = tx.send(Message::Log(format!("{title} — не удалось скачать: {message}")));
                    }
                }
                done += 1;
                let tail_percent = if planned_bytes > 0 {
                    byte_percent(downloaded_base, 0)
                } else {
                    (done as f32 / total.max(1) as f32).clamp(0.0, 1.0)
                };
                let _ = tx.send(Message::UpdateProgress {
                    token, phase: RunPhase::Install, percent: tail_percent.clamp(0.0, 1.0),
                    done: downloaded_base, total: planned_bytes.max(done as u64), speed: 0.0, current: None, index: done, count: total, stalled: false,
                });
            }

            for (id, title) in wua_ids.iter() {
                if stopped() { break; }
                let _ = tx.send(Message::UpdateStatus { token, id: id.clone(), status: RunStatus::Running });
                let _ = tx.send(Message::UpdateProgress {
                    token, phase: RunPhase::Install, percent: done as f32 / total.max(1) as f32,
                    done: done as u64, total: total as u64, speed: 0.0, current: Some(id.clone()), index: done + 1, count: total, stalled: false,
                });
                let result = {
                    let mut progress = |message: String| { let _ = tx.send(Message::Log(message)); };
                    wua::install(std::slice::from_ref(id), &mut progress)
                };
                match result {
                    Ok(required) => {
                        reboot |= required;
                        let _ = tx.send(Message::UpdateStatus { token, id: id.clone(), status: if required { RunStatus::Restart } else { RunStatus::Installed } });
                        let _ = tx.send(Message::Log(format!("{title} — {}", if required { "требуется перезагрузка" } else { "установлен" })));
                    }
                    Err(error) => {
                        failed += 1;
                        let _ = tx.send(Message::UpdateStatus { token, id: id.clone(), status: RunStatus::Failed });
                        let _ = tx.send(Message::Log(format!("{title} — ошибка: {error}")));
                    }
                }
                done += 1;
                let _ = tx.send(Message::UpdateProgress {
                    token, phase: RunPhase::Install, percent: (done as f32 / total.max(1) as f32).clamp(0.0, 1.0),
                    done: done as u64, total: total as u64, speed: 0.0, current: None, index: done, count: total, stalled: false,
                });
            }

            let canceled = stopped();
            let _ = tx.send(Message::UpdateDone { token, reboot, failed, canceled });
        });
    }

    fn install_folder(&mut self) {
        let folder = self.inf_folder.trim().to_owned();
        if folder.is_empty() { return; }
        self.screen = Screen::Work;
        self.state = State::Installing;
        self.settings_open = false;
        self.work_log_start = self.logs.len();
        self.reset_work(1);
        self.note(format!("Установка из папки с INF: {folder}"));
        let tx = self.tx.clone();
        thread::spawn(move || {
            match drivers::install_inf_folder(&folder) {
                Ok(output) => { let _ = tx.send(Message::Log(output)); let _ = tx.send(Message::Finished { reboot: false }); }
                Err(error) => { let _ = tx.send(Message::Failed(format!("Установка INF: {error}"))); }
            }
        });
    }

    fn backup_now(&mut self, now: f64) {
        self.show_toast(now, "Создание резервной копии драйверов…");
        let tx = self.tx.clone();
        let dir = data_dir();
        thread::spawn(move || match drivers::backup_all(&dir) {
            Ok(path) => { let _ = tx.send(Message::Log(format!("Резервная копия: {path}"))); }
            Err(error) => { let _ = tx.send(Message::Log(format!("Резервная копия не создана: {error}"))); }
        });
    }

    fn reset_work(&mut self, total: usize) {
        self.work_total = total;
        self.work_done = 0;
        self.work_progress = 0.0;
        self.work_started = None;
        self.work_last_done = 0.0;
        self.work_stage = Stage::Prepare;
    }

    /// Следит за сообщениями журнала на облачном экране: стадия и счётчик шагов.
    fn track_work(&mut self, msg: &str, now: f64) {
        let l = msg.to_lowercase();
        if l.contains("качив") { self.work_stage = Stage::Download; }
        else if l.contains("становк") || l.contains("установлен") { self.work_stage = Stage::Install; }
        else if l.contains("точк") || l.contains("резервн") { self.work_stage = Stage::Prepare; }
        if l.contains("готово") || l.contains("завершен") { self.work_last_done = now; }
    }

    fn open_list(&mut self, now: f64, filter: Option<Category>) {
        self.filter = filter;
        self.list_opened = now;
        self.screen = Screen::List;
    }

    fn poll(&mut self, now: f64) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Message::Progress { token, percent, stage } => {
                    if token != self.scan_token { continue; }
                    self.scan_target = (percent / 100.0).clamp(0.0, 1.0);
                    self.scan_stage = stage;
                }
                Message::Scan { token, mut drivers, installed, time } => {
                    if token != self.scan_token { continue; }
                    drivers.retain(|d| !self.ignored.contains(&d.id));
                    if self.rescanning {
                        self.pending_scan = Some((drivers, installed, time));
                        continue;
                    }
                    self.installed_count = installed;
                    let outdated = drivers.iter().filter(|d| !d.actual).count();
                    let actual = drivers.iter().filter(|d| d.actual).count();
                    self.note(format!("Найдено обновлений: {outdated}; актуальных драйверов: {actual}."));
                    self.note(format!("Последняя проверка: {time}"));
                    self.last_scan = Some(time.clone());
                    if let Some(parent) = last_scan_path().parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let _ = std::fs::write(last_scan_path(), &time);
                    self.candidates = drivers;
                    self.scanned = true;
                    self.state = State::Ready;
                    self.run = None;
                    self.rescan_at = None;
                    self.reboot = false;
                    self.scan_progress = 1.0;
                    self.scan_target = 1.0;
                    self.scan_stage = "Готово".to_owned();
                    self.open_list(now, None);
                }
                Message::UpdateProgress { token, phase, percent, done, total, speed, current, index, count, stalled } => {
                    if token != self.run_token { continue; }
                    if let Some(run) = &mut self.run {
                        run.phase = phase;
                        run.percent = percent.clamp(0.0, 1.0);
                        run.speed = speed;
                        run.done_bytes = done;
                        run.total_bytes = total;
                        run.index = index;
                        run.count = count;
                        run.stalled = stalled;
                        if current.is_some() { run.statuses.insert(current.unwrap(), RunStatus::Running); }
                    }
                }
                Message::UpdateStatus { token, id, status } => {
                    if token != self.run_token { continue; }
                    if let Some(run) = &mut self.run { run.statuses.insert(id.clone(), status); }
                    if let Some(d) = self.candidates.iter_mut().find(|d| d.id == id) {
                        d.status_at = now;
                        if matches!(status, RunStatus::Installed | RunStatus::Restart) {
                            d.selected = false;
                            if !d.new_version.is_empty() { d.current_version = d.new_version.clone(); }
                        }
                    }
                }
                Message::UpdateDone { token, reboot, failed, canceled } => {
                    if token != self.run_token { continue; }
                    self.state = State::Ready;
                    self.reboot = reboot;
                    let auto = self.auto_reboot;
                    if let Some(run) = &mut self.run {
                        run.phase = if failed > 0 { RunPhase::Failed } else { RunPhase::Finished };
                        run.percent = 1.0;
                        run.reboot = reboot;
                        run.failed = failed;
                    }
                    if canceled {
                        self.run = None;
                        self.note("Обновление остановлено.".to_owned());
                        self.show_toast(now, "Обновление остановлено");
                    } else if failed > 0 {
                        self.note(format!("Обновление завершено с ошибками: {failed}."));
                        self.show_toast(now, format!("Не удалось обновить: {failed}"));
                    } else if reboot {
                        self.note("Все выбранные драйверы установлены; требуется перезагрузка.".to_owned());
                        if auto { self.reboot_now(now); }
                    } else {
                        self.note("Все выбранные драйверы установлены. Быстрая повторная проверка…".to_owned());
                        self.rescan_at = Some(now + 1.6);
                    }
                }
                Message::Log(message) => {
                    if self.state == State::Installing { self.track_work(&message, now); }
                    self.note(message);
                }
                Message::Finished { reboot } => {
                    self.reboot = reboot;
                    self.state = State::Done;
                    self.work_done = self.work_total.max(1);
                    self.work_done_at = now;
                    self.note("Операция завершена.".to_owned());
                }
                Message::Failed(error) => {
                    self.note(format!("Ошибка: {error}"));
                    self.show_toast(now, format!("Ошибка: {error}"));
                    self.rescanning = false;
                    self.pending_scan = None;
                    self.state = if self.scanned { State::Ready } else { State::Idle };
                    if self.screen == Screen::Work { self.screen = if self.candidates.is_empty() { Screen::Home } else { Screen::List }; }
                }
            }
        }
    }

    // ───────── Заголовок окна ─────────
    fn title_bar(&mut self, ui: &mut Ui, tb: Rect) {
        let ctx = ui.ctx().clone();
        let drag = ui.interact(tb, Id::new("titlebar"), Sense::click_and_drag());
        if drag.drag_started() { ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag); }
        if drag.double_clicked() {
            let max = ctx.input(|i| i.viewport().maximized).unwrap_or(false);
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
        }
        let p = ui.painter().clone();
        p.rect_filled(tb, 0.0, Color32::from_rgb(38, 38, 38));
        // тонкая линия-разделитель под заголовком
        p.line_segment([pos2(tb.left(), tb.bottom() - 0.5), pos2(tb.right(), tb.bottom() - 0.5)], Stroke::new(1.0_f32, Color32::from_rgb(48, 48, 48)));

        // Единая сетка: кнопки окна и шестерёнка в одинаковых ячейках,
        // значки одного габарита и выровнены по пикселям.
        const BW: f32 = 48.0;
        let cell_h = tb.height() - 1.0;
        let cell = |n: usize| Rect::from_min_size(pos2(tb.right() - BW * (n as f32 + 1.0), tb.top()), vec2(BW, cell_h));
        let center_of = |r: Rect| pos2(r.center().x.floor() + 0.5, r.center().y.floor() + 0.5);
        let idle = Color32::from_rgb(176, 178, 184);
        for (n, id, kind) in [(0usize, "wclose", 2), (1, "wmax", 1), (2, "wmin", 0)] {
            let rect = cell(n);
            let r = ui.interact(rect, Id::new(id), Sense::click());
            let h = ctx.animate_bool_with_time(Id::new(id).with("h"), r.hovered(), 0.12);
            let hover_fill = if kind == 2 { Color32::from_rgb(200, 40, 40) } else { Color32::from_rgb(58, 58, 58) };
            p.rect_filled(rect, 0.0, hover_fill.gamma_multiply(h));
            let c = center_of(rect);
            let st = Stroke::new(1.4_f32, idle.lerp_to_gamma(Color32::WHITE, h));
            let a = 5.0;
            match kind {
                0 => { p.line_segment([pos2(c.x - a, c.y), pos2(c.x + a, c.y)], st); }
                1 => {
                    let (l, rr, t, b) = (c.x - a, c.x + a, c.y - a, c.y + a);
                    p.line_segment([pos2(l, t), pos2(rr, t)], st);
                    p.line_segment([pos2(rr, t), pos2(rr, b)], st);
                    p.line_segment([pos2(rr, b), pos2(l, b)], st);
                    p.line_segment([pos2(l, b), pos2(l, t)], st);
                }
                _ => {
                    p.line_segment([pos2(c.x - a, c.y - a), pos2(c.x + a, c.y + a)], st);
                    p.line_segment([pos2(c.x + a, c.y - a), pos2(c.x - a, c.y + a)], st);
                }
            }
            if r.clicked() {
                match kind {
                    0 => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
                    1 => { let m = ctx.input(|i| i.viewport().maximized).unwrap_or(false); ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!m)); }
                    _ => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                }
            }
        }

        // шестерёнка (параметры) — такая же ячейка, как и кнопки окна
        let gear = cell(3);
        let gr = ui.interact(gear, Id::new("gear"), Sense::click());
        let gh = ctx.animate_bool_with_time(Id::new("gear_h"), gr.hovered(), 0.15);
        p.rect_filled(gear, 0.0, Color32::from_rgb(58, 58, 58).gamma_multiply(gh));
        draw_gear_r(&p, center_of(gear), 6.6, 0.0, 1.7, idle.lerp_to_gamma(Color32::WHITE, gh));
        if gr.clicked() { self.settings_open = !self.settings_open; self.menu = None; self.menu_leave = None; }

        // логотип, название и стрелка «назад»
        let mut left = tb.left() + 12.0;
        let can_back = (self.screen == Screen::List && !matches!(self.run.as_ref().map(|run| run.phase), Some(RunPhase::Download) | Some(RunPhase::Install)))
            || (self.screen == Screen::Work && self.state == State::Done);
        if can_back {
            let back = Rect::from_min_size(pos2(left, tb.top() + 6.0), vec2(32.0, TITLE_H - 12.0));
            let r = ui.interact(back, Id::new("back"), Sense::click());
            let h = ctx.animate_bool_with_time(Id::new("back_h"), r.hovered(), 0.12);
            p.rect_filled(back, 4.0, Color32::from_rgb(58, 58, 58).gamma_multiply(h));
            let c = back.center();
            let st = Stroke::new(1.8_f32, Color32::from_rgb(200, 200, 205).lerp_to_gamma(Color32::WHITE, h));
            p.line_segment([pos2(c.x - 8.0, c.y), pos2(c.x + 8.0, c.y)], st);
            p.line_segment([pos2(c.x - 8.0, c.y), pos2(c.x - 3.0, c.y - 5.0)], st);
            p.line_segment([pos2(c.x - 8.0, c.y), pos2(c.x - 3.0, c.y + 5.0)], st);
            if r.clicked() { self.go_home(); }
            left += 40.0;
        }
        draw_icon(&p, self.icons.id(Icon::App), pos2(left + 11.0, tb.center().y), 23.0, 1.0);
        let name = text(&p, pos2(left + 30.0, tb.center().y), Align2::LEFT_CENTER, "ThodDriver", 14.5, TEXT);
        let ver = text(&p, pos2(name.right() + 7.0, tb.center().y + 0.5), Align2::LEFT_CENTER, env!("CARGO_PKG_VERSION"), 11.0, Color32::from_rgb(125, 128, 135));
        // центральная подпись показывается только если помещается между левой группой и кнопками окна
        let sub = "Драйверы устройств и игровые компоненты";
        let sw = p.layout_no_wrap(sub.to_owned(), FontId::proportional(12.0), Color32::WHITE).size().x;
        if tb.center().x - sw / 2.0 > ver.right() + 24.0 && tb.center().x + sw / 2.0 < gear.left() - 24.0 {
            text(&p, tb.center(), Align2::CENTER_CENTER, sub, 12.0, Color32::from_rgb(130, 132, 138));
        }
    }

    fn go_home(&mut self) {
        if self.screen == Screen::Work && self.state == State::Done {
            self.candidates.clear();
            self.scanned = false;
            self.state = State::Idle;
        }
        self.screen = Screen::Home;
        self.filter = None;
        self.menu = None;
    }

    // ───────── Главный экран ─────────
    fn draw_home(&mut self, ui: &mut Ui, rect: Rect, k: f32, dx: f32, live: bool, now: f64) {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let rect = rect.translate(vec2(dx, 0.0));
        let cx = rect.center().x;
        let scanning = self.state == State::Scanning;

        let outdated = self.candidates.iter().filter(|d| !d.actual).count();
        let actual = self.candidates.iter().filter(|d| d.actual).count();
        let (st_text, st_col) = if scanning { ("Идёт поиск…", Color32::from_rgb(255, 150, 80)) }
            else if !self.scanned { ("Не проверено", MUTED) }
            else if outdated == 0 { ("Актуальны", GREEN) }
            else { ("Устарели", ORANGE) };
        segments(&p, cx, rect.top() + 50.0, 21.0, true, &[
            ("Состояние драйверов: ".to_owned(), TEXT.gamma_multiply(k), false),
            (st_text.to_owned(), st_col.gamma_multiply(k), false),
        ]);
        let last = self.last_scan.as_deref().unwrap_or("Никогда");
        text(&p, pos2(cx, rect.top() + 78.0), Align2::CENTER_CENTER, &format!("Последняя проверка: {last}"), 13.0, MUTED.gamma_multiply(k));

        // кнопка СКАН
        let c = pos2(cx, rect.center().y + 14.0);
        let id = Id::new("scan_btn");
        // во время поиска кнопка остаётся кликабельной: повторное нажатие отменяет проверку
        let can_click = live && self.state != State::Installing;
        let resp = ui.interact(Rect::from_center_size(c, vec2(190.0, 190.0)), id, if can_click { Sense::click() } else { Sense::hover() });
        let over = resp.hovered() && can_click;
        let hover = ctx.animate_bool_with_time(id.with("h"), over, 0.2);
        let press = if resp.is_pointer_button_down_on() && can_click { 0.03 } else { 0.0 };
        let s = 1.0 + 0.035 * hover - press;
        if over { ctx.set_cursor_icon(CursorIcon::PointingHand); }
        let t = now as f32;
        let pulse = if scanning { 0.8 } else { 0.5 + 0.5 * (t * 2.2).sin() };
        let glow = if scanning { ORANGE } else { RED };
        let progress = self.scan_progress.clamp(0.0, 1.0);

        p.circle_filled(c, 106.0 * s, Color32::from_rgb(41, 41, 41).gamma_multiply(k));
        for i in 0..16 {
            let f = i as f32 / 16.0;
            let a = (1.0 - f).powi(2) * (0.10 + 0.14 * pulse + 0.12 * hover);
            p.circle_stroke(c, (68.0 + i as f32 * 1.9) * s, Stroke::new(2.0_f32, glow.gamma_multiply(a * k)));
        }
        if scanning {
            for j in 0..3 {
                let ph = (t * 0.55 + j as f32 / 3.0).fract();
                p.circle_stroke(c, (74.0 + ph * 70.0) * s, Stroke::new(2.0_f32, ORANGE.gamma_multiply((1.0 - ph) * 0.45 * k)));
            }
            p.circle_stroke(c, 72.0 * s, Stroke::new(7.0_f32, Color32::from_rgb(58, 62, 72).gamma_multiply(k)));
            if progress > 0.001 {
                thick_arc(&p, c, 72.0 * s, -std::f32::consts::FRAC_PI_2, std::f32::consts::TAU * progress, 7.0, RED.gamma_multiply(k));
                thick_arc(&p, c, 72.0 * s, -std::f32::consts::FRAC_PI_2, std::f32::consts::TAU * progress, 2.0, Color32::from_rgb(255, 175, 130).gamma_multiply(k));
            }
        } else {
            p.circle_stroke(c, 72.0 * s, Stroke::new(5.0_f32, RED.lerp_to_gamma(RED_HOVER, hover).gamma_multiply(k)));
        }
        p.circle_filled(c, 69.0 * s, Color32::from_rgb(27, 27, 27).gamma_multiply(k));
        if scanning {
            let percent = (progress * 100.0).round() as i32;
            text(&p, c + vec2(0.0, -6.0), Align2::CENTER_CENTER, &format!("{percent}%"), 31.0, TEXT.gamma_multiply(k));
            if over {
                text(&p, c + vec2(0.0, 25.0), Align2::CENTER_CENTER, "ОТМЕНА", 11.5, ORANGE.gamma_multiply(k));
            } else {
                text(&p, c + vec2(0.0, 25.0), Align2::CENTER_CENTER, "ПОИСК", 11.5, Color32::from_rgb(180, 182, 188).gamma_multiply(k));
            }
        } else {
            text(&p, c, Align2::CENTER_CENTER, "СКАН", 34.0 * (1.0 + 0.05 * hover), TEXT.gamma_multiply(k));
        }
        if resp.clicked() {
            if scanning { self.cancel_scan(now); }
            else if !self.busy() { self.scan(); }
        }

        // боковые кружки
        let off = (rect.width() * 0.22).clamp(190.0, 300.0);
        let dev = self.candidates.iter().filter(|d| !d.actual && d.category == Category::Device).count();
        let game = self.candidates.iter().filter(|d| !d.actual && d.category == Category::Game).count();
        for (i, (cat, label, count)) in [(Category::Device, "Драйверы устройств", dev), (Category::Game, "Игровые компоненты", game)].into_iter().enumerate() {
            let center = pos2(if i == 0 { cx - off } else { cx + off }, c.y);
            let sid = Id::new(("side", i));
            let clickable = live && self.state == State::Ready && self.scanned && (count > 0 || actual > 0);
            let r = ui.interact(Rect::from_center_size(center + vec2(0.0, 12.0), vec2(150.0, 130.0)), sid, if clickable { Sense::click() } else { Sense::hover() });
            let h = ctx.animate_bool_with_time(sid.with("h"), r.hovered() && clickable, 0.18);
            if r.hovered() && clickable { ctx.set_cursor_icon(CursorIcon::PointingHand); }
            let sc = 1.0 + 0.07 * h;
            p.circle_filled(center, 50.0 * sc, Color32::from_rgb(44, 44, 44).gamma_multiply(k));
            p.circle_filled(center, 41.0 * sc, Color32::from_rgb(58, 58, 58).lerp_to_gamma(Color32::from_rgb(84, 84, 90), h).gamma_multiply(k));
            p.circle_filled(center, 37.0 * sc, Color32::from_rgb(33, 33, 33).gamma_multiply(k));
            if cat == Category::Device {
                draw_monitor(&p, center + vec2(0.0, 1.0), 1.15 * sc, Color32::from_rgb(150, 152, 158), k);
            } else {
                draw_gamepad(&p, center, k);
            }
            let pop = ease_out_back(ctx.animate_bool_with_time(sid.with("b"), count > 0 && self.scanned, 0.45));
            if pop > 0.01 {
                let bc = center + vec2(28.0, -30.0);
                p.circle_filled(bc, 12.5 * pop, RED.gamma_multiply(k));
                text(&p, bc, Align2::CENTER_CENTER, &count.to_string(), 13.0 * pop, Color32::WHITE.gamma_multiply(k));
            }
            text(&p, center + vec2(0.0, 72.0), Align2::CENTER_CENTER, label, 15.0, Color32::from_rgb(200, 202, 208).lerp_to_gamma(Color32::WHITE, h).gamma_multiply(k));
            if r.clicked() { self.open_list(now, Some(cat)); }
        }

        let hint = if scanning {
            if self.scan_stage.is_empty() { "Выполняется поиск обновлений драйверов…".to_owned() } else { self.scan_stage.clone() }
        } else if !self.scanned { "Нажмите кнопку СКАН, чтобы проверить состояние драйверов.".to_owned() }
        else if outdated == 0 { format!("Все драйверы актуальны. В списке: {actual} установленных драйверов.") }
        else { format!("Найдено обновлений: {outdated} из {} драйверов. Нажмите на значок, чтобы открыть список.", outdated + actual) };
        text(&p, pos2(cx, rect.bottom() - 70.0), Align2::CENTER_CENTER, &hint, 14.0, Color32::from_rgb(190, 192, 198).gamma_multiply(k));
    }

    // ───────── Экран списка ─────────
    fn draw_list(&mut self, ui: &mut Ui, k: f32, live: bool, now: f64) {
        let ctx = ui.ctx().clone();
        let w = ui.available_width();
        let phase = self.run.as_ref().map(|run| run.phase);
        let running = matches!(phase, Some(RunPhase::Download) | Some(RunPhase::Install));
        let head_target = if running { 176.0 } else { 96.0 };
        let head_h = ctx.animate_value_with_time(Id::new("run_head_h"), head_target, 0.35);
        let (head, _) = ui.allocate_exact_size(vec2(w, head_h), Sense::hover());
        let p = ui.painter().clone();
        // одна сетка для шапки, строки «выбрать все», строк списка и нижней панели
        let (gl, gr) = (head.left() + PAD, head.right() - PAD);
        let mid = head.top() + 48.0;

        let dev = self.candidates.iter().filter(|d| !d.actual && d.category == Category::Device).count();
        let game = self.candidates.iter().filter(|d| !d.actual && d.category == Category::Game).count();
        let outdated_total = dev + game;
        let actual_total = self.candidates.iter().filter(|d| d.actual).count();
        let ui_live = live && !running && !self.rescanning;

        if phase.is_some() {
            self.draw_run_header(ui, head, k, live, now);
        } else {
        let ic = pos2(gl + 26.0, mid);
        let empty = outdated_total == 0;
        p.circle_filled(ic, 26.0, (if empty { Color32::from_rgb(28, 62, 42) } else { Color32::from_rgb(64, 52, 22) }).gamma_multiply(k));
        p.circle_filled(ic, 17.0, (if empty { GREEN } else { YELLOW }).gamma_multiply(k));
        if empty {
            let st = Stroke::new(2.6_f32, Color32::from_rgb(20, 40, 28).gamma_multiply(k));
            p.line_segment([ic + vec2(-6.0, 0.5), ic + vec2(-1.5, 5.0)], st);
            p.line_segment([ic + vec2(-1.5, 5.0), ic + vec2(7.0, -5.0)], st);
        } else {
            text(&p, ic + vec2(0.0, 0.5), Align2::CENTER_CENTER, "!", 22.0, Color32::from_rgb(40, 34, 14).gamma_multiply(k));
        }
        let tx = gl + 72.0;
        let (title, mut segs) = if empty {
            ("Всё в порядке!", vec![("Все драйверы и компоненты актуальны".to_owned(), Color32::from_rgb(200, 202, 208).gamma_multiply(k), false)])
        } else {
            let mut s: Vec<(String, Color32, bool)> = Vec::new();
            let body = Color32::from_rgb(200, 202, 208).gamma_multiply(k);
            if dev > 0 {
                s.push((dev.to_string(), RED.gamma_multiply(k), false));
                s.push((format!(" {} {}", if dev % 10 == 1 && dev % 100 != 11 { "устаревший" } else { "устаревших" }, plural(dev, "драйвер", "драйвера", "драйверов")), body, false));
            }
            if dev > 0 && game > 0 { s.push((" и ".to_owned(), body, false)); }
            if game > 0 {
                s.push((game.to_string(), RED.gamma_multiply(k), false));
                s.push((format!(" {} {}", if game % 10 == 1 && game % 100 != 11 { "игровой" } else { "игровых" }, plural(game, "компонент", "компонента", "компонентов")), body, false));
            }
            ("Внимание!", s)
        };
        text(&p, pos2(tx, mid - 13.0), Align2::LEFT_CENTER, title, 22.0, TEXT.gamma_multiply(k));
        let total: f32 = segs.iter().map(|(s, _, _)| p.layout_no_wrap(s.clone(), FontId::proportional(15.0), Color32::WHITE).size().x).sum();
        segments(&p, tx + total, mid + 14.0, 15.0, false, &std::mem::take(&mut segs));

        // «Обновить сейчас» — правый край точно по сетке, по центру шапки
        let selected = self.candidates.iter().filter(|d| !d.actual && d.selected).count();
        let btn = Rect::from_min_size(pos2(gr - 196.0, mid - 21.0), vec2(196.0, 42.0));
        let main_r = Rect::from_min_max(btn.min, pos2(btn.right() - 40.0, btn.bottom()));
        let arr_r = Rect::from_min_max(pos2(btn.right() - 40.0, btn.top()), btn.max);
        let enabled = live && selected > 0 && !empty;
        let rm = ui.interact(main_r, Id::new("upd_all"), if enabled { Sense::click() } else { Sense::hover() });
        let ra = ui.interact(arr_r, Id::new("upd_arrow"), if live { Sense::click() } else { Sense::hover() });
        let hm = ctx.animate_bool_with_time(Id::new("upd_all_h"), rm.hovered() && enabled, 0.12);
        let ha = ctx.animate_bool_with_time(Id::new("upd_arrow_h"), ra.hovered() && live, 0.12);
        let base = if selected > 0 { RED } else { Color32::from_rgb(70, 70, 70) };
        let hov = if selected > 0 { RED_HOVER } else { Color32::from_rgb(70, 70, 70) };
        p.rect_filled(main_r, 2.0, base.lerp_to_gamma(hov, hm).gamma_multiply(k));
        p.rect_filled(arr_r, 2.0, base.lerp_to_gamma(hov, ha).gamma_multiply(k));
        p.line_segment([pos2(arr_r.left(), btn.top() + 7.0), pos2(arr_r.left(), btn.bottom() - 7.0)], Stroke::new(1.0_f32, Color32::from_black_alpha(70).gamma_multiply(k)));
        // подпись центрируем по кликабельной части слева от стрелки,
        // иначе она упирается в разделитель и кажется сдвинутой вправо
        text(&p, pos2(main_r.center().x, main_r.center().y), Align2::CENTER_CENTER, "Обновить сейчас", 15.5, Color32::WHITE.gamma_multiply(k));
        chevron_down(&p, arr_r.center(), 5.0, Color32::WHITE.gamma_multiply(k));
        if (rm.hovered() && enabled) || (ra.hovered() && live) { ctx.set_cursor_icon(CursorIcon::PointingHand); }
        if rm.clicked() { self.install_selected(); }
        if ra.clicked() {
            if self.menu.as_ref().map_or(false, |menu| menu.target.is_none()) {
                self.menu = None;
                self.menu_leave = None;
            } else {
                self.menu = Some(Menu { target: None, pos: pos2(arr_r.right(), arr_r.bottom() + 4.0), opened: now, anchor: arr_r });
                self.menu_leave = None;
            }
        }

        // поиск: лупа слева от красной кнопки, строка выезжает влево
        if self.search_open && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.search_open = false;
            self.search.clear();
        }
        let mag_rect = Rect::from_center_size(pos2(btn.left() - 8.0 - 17.0, btn.center().y), vec2(34.0, 34.0));
        let mr = ui.interact(mag_rect, Id::new("search_toggle"), Sense::click());
        let mh = ctx.animate_bool_with_time(Id::new("search_toggle_h"), mr.hovered(), 0.12);
        let mo = ctx.animate_bool_with_time(Id::new("search_toggle_o"), self.search_open, 0.18);
        p.rect_filled(mag_rect, 6.0, Color32::from_rgb(44, 44, 46).lerp_to_gamma(Color32::from_rgb(62, 62, 66), mh.max(mo * 0.7)).gamma_multiply(k));
        let mag_col = MUTED.lerp_to_gamma(TEXT, mh.max(mo)).gamma_multiply(k);
        let mag = mag_rect.center() + vec2(-0.5, -0.5);
        p.circle_stroke(mag, 5.8, Stroke::new(1.7_f32, mag_col));
        p.line_segment([mag + vec2(4.4, 4.4), mag + vec2(9.2, 9.2)], Stroke::new(1.7_f32, mag_col));
        if mr.hovered() { ctx.set_cursor_icon(CursorIcon::PointingHand); }
        if mr.clicked() {
            self.search_open = !self.search_open;
            self.search_focus = self.search_open;
            if !self.search_open { self.search.clear(); }
        }

        let slide = ctx.animate_bool_with_time(Id::new("search_slide"), self.search_open, 0.22);
        if slide > 0.01 {
            // ширина ограничена свободным местом между заголовком и лупой
            let avail = (mag_rect.left() - 8.0 - (tx + 300.0)).max(120.0);
            let full_w = 320.0f32.min(avail);
            let width = (full_w * slide).max(1.0);
            let search_rect = Rect::from_min_size(pos2(mag_rect.left() - 8.0 - width, mag_rect.center().y - 17.0), vec2(width, 34.0));
            p.rect_filled(search_rect, 6.0, Color32::from_rgb(36, 36, 38).gamma_multiply(k));
            p.rect_stroke(search_rect, 6.0, Stroke::new(1.0_f32, Color32::from_rgb(66, 66, 70).gamma_multiply(k)));
            if slide > 0.55 {
                let clear_w = if self.search.is_empty() { 0.0 } else { 28.0 };
                let edit_rect = Rect::from_min_size(pos2(search_rect.left() + 12.0, search_rect.top() + 7.0), vec2((search_rect.width() - 20.0 - clear_w).max(20.0), 20.0));
                let resp = ui.put(edit_rect, egui::TextEdit::singleline(&mut self.search)
                    .id(Id::new("search_edit"))
                    .frame(false)
                    .hint_text("Поиск драйверов")
                    .desired_width(edit_rect.width())
                    .text_color(TEXT)
                    .font(FontId::proportional(13.0)));
                if self.search_focus {
                    resp.request_focus();
                    self.search_focus = false;
                }
                if !self.search.is_empty() {
                    let clear = Rect::from_center_size(pos2(search_rect.right() - 16.0, search_rect.center().y), vec2(22.0, 22.0));
                    let cr = ui.interact(clear, Id::new("search_clear"), Sense::click());
                    let ch = ctx.animate_bool_with_time(Id::new("search_clear_h"), cr.hovered(), 0.12);
                    let col = MUTED.lerp_to_gamma(TEXT, ch).gamma_multiply(k);
                    p.line_segment([clear.center() + vec2(-4.0, -4.0), clear.center() + vec2(4.0, 4.0)], Stroke::new(1.6_f32, col));
                    p.line_segment([clear.center() + vec2(4.0, -4.0), clear.center() + vec2(-4.0, 4.0)], Stroke::new(1.6_f32, col));
                    if cr.clicked() { self.search.clear(); }
                }
            }
        }
        // TextEdit внутри `put` сдвигает курсор родителя; возвращаем его к концу шапки,
        // чтобы появление поиска не дёргало список.
        ui.advance_cursor_after_rect(head);
        }

        // шапка выбора
        let query = self.search.trim().to_lowercase();
        let visible: Vec<usize> = (0..self.candidates.len()).filter(|&i| {
            let item = &self.candidates[i];
            !item.actual && self.filter.map_or(true, |f| item.category == f) && matches_search(item, &query)
        }).collect();
        let vis_sel = visible.iter().filter(|&&i| self.candidates[i].selected).count();
        let (sel_row, _) = ui.allocate_exact_size(vec2(w, 36.0), Sense::hover());
        let all_checked = !visible.is_empty() && vis_sel == visible.len();
        let cb = checkbox(ui, pos2(gl + 24.0, sel_row.center().y), all_checked, k, Id::new("sel_all"), ui_live);
        if cb.clicked() { for &i in &visible { self.candidates[i].selected = !all_checked; } }
        let label = if running {
            "Обновление выполняется…".to_owned()
        } else if query.is_empty() {
            format!("Устарели (всего: {}, выбрано: {})", visible.len(), vis_sel)
        } else {
            format!("Устарели: найдено {} из {}", visible.len(), outdated_total)
        };
        text(&p, pos2(gl + 45.0, sel_row.center().y), Align2::LEFT_CENTER, &label, 13.5, Color32::from_rgb(180, 182, 188).gamma_multiply(k));

        // список: сначала обновления, ниже все актуальные драйверы
        // небольшой отступ снизу, чтобы последняя строка не прилипала к краю окна
        let avail = ui.available_height() - 36.0;
        let opened = self.list_opened;
        let work_label = match self.work_stage { Stage::Download => "Скачивание…", Stage::Install => "Установка…", Stage::Prepare => "Подготовка…" };
        let mut act: Option<(usize, RowAct)> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(avail.max(80.0)).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            for (order, &i) in visible.iter().enumerate() {
                let texture = self.icons.id(self.candidates[i].icon);
                let status = if phase == Some(RunPhase::Failed) { None } else { self.run.as_ref().and_then(|run| run.statuses.get(&self.candidates[i].id).copied()) };
                if let Some(a) = draw_row(ui, &mut self.candidates[i], texture, order, now, opened, ui_live, k, gl, gr, status, running, work_label) { act = Some((i, a)); }
                ui.add_space(10.0);
            }
            if visible.is_empty() && !query.is_empty() {
                let (r, _) = ui.allocate_exact_size(vec2(w, 42.0), Sense::hover());
                text(ui.painter(), r.center(), Align2::CENTER_CENTER, "Среди устаревших драйверов ничего не найдено", 13.5, MUTED);
            }

            let actual_visible: Vec<usize> = (0..self.candidates.len()).filter(|&i| {
                let item = &self.candidates[i];
                item.actual && self.filter.map_or(true, |f| item.category == f) && matches_search(item, &query)
            }).collect();
            if actual_total > 0 && self.filter != Some(Category::Game) {
                ui.add_space(10.0);
                let (header, _) = ui.allocate_exact_size(vec2(w, 34.0), Sense::hover());
                let label = if query.is_empty() {
                    format!("Актуальные ({actual_total} из {})", self.installed_count.max(actual_total))
                } else {
                    format!("Актуальные: найдено {} из {actual_total}", actual_visible.len())
                };
                text(ui.painter(), pos2(gl, header.center().y), Align2::LEFT_CENTER, &label, 13.5, Color32::from_rgb(190, 192, 198).gamma_multiply(k));
                ui.add_space(4.0);
                for (order, &i) in actual_visible.iter().enumerate() {
                    let texture = self.icons.id(self.candidates[i].icon);
                    if let Some(a) = draw_row(ui, &mut self.candidates[i], texture, visible.len() + order, now, opened, ui_live, k, gl, gr, None, running, work_label) { act = Some((i, a)); }
                    ui.add_space(10.0);
                }
                if actual_visible.is_empty() && !query.is_empty() {
                    let (r, _) = ui.allocate_exact_size(vec2(w, 42.0), Sense::hover());
                    text(ui.painter(), r.center(), Align2::CENTER_CENTER, "Среди актуальных драйверов ничего не найдено", 13.5, MUTED);
                }
            }
            // запас под последней строкой при прокрутке до конца
            ui.add_space(20.0);
        });

        // нижняя панель: сколько драйверов уже актуально
        let (bottom, _) = ui.allocate_exact_size(vec2(w, 36.0), Sense::hover());
        let uptodate = self.installed_count.saturating_sub(outdated_total);
        text(&p, pos2(gl, bottom.center().y), Align2::LEFT_CENTER, &format!("Актуальные ({uptodate})"), 13.5, Color32::from_rgb(190, 192, 198).gamma_multiply(k));
        match act {
            Some((i, RowAct::Update)) => {
                if !self.candidates[i].actual {
                    let item = self.candidates[i].clone();
                    self.install_list(vec![item]);
                }
            }
            Some((i, RowAct::OpenMenu(pos, anchor))) => {
                let id = self.candidates[i].id.clone();
                if self.menu.as_ref().map_or(false, |menu| menu.target.as_deref() == Some(id.as_str())) {
                    self.menu = None;
                    self.menu_leave = None;
                } else {
                    self.menu = Some(Menu { target: Some(id), pos, opened: now, anchor });
                    self.menu_leave = None;
                }
            }
            None => {}
        }
    }

    // ───────── Шапка пакетного обновления ─────────
    fn draw_run_header(&mut self, ui: &mut Ui, head: Rect, k: f32, live: bool, now: f64) {
        let Some(run) = self.run.as_ref() else { return };
        let phase = run.phase;
        let percent = run.percent.clamp(0.0, 1.0);
        let speed = run.speed;
        let done_bytes = run.done_bytes;
        let total_bytes = run.total_bytes;
        let stalled = run.stalled;
        let index = run.index;
        let count = run.count;
        let statuses = run.statuses.clone();
        let reboot = run.reboot;
        let p = ui.painter().clone();
        let ctx = ui.ctx().clone();
        let t = now as f32;
        let active = matches!(phase, RunPhase::Download | RunPhase::Install);
        // та же сетка, что и у обычной шапки, списка и строк: тексты не прыгают между режимами
        let (gl, gr) = (head.left() + PAD, head.right() - PAD);
        let br = if active { 62.0 } else { 34.0 };
        let ic = pos2(gl + br, head.top() + if active { 88.0 } else { 48.0 });
        let tx = gl + 2.0 * br + 22.0;
        let fin = ctx.animate_bool_with_time(Id::new("run_fin"), phase == RunPhase::Finished, 0.6);
        let dl = ctx.animate_bool_with_time(Id::new("run_dl"), phase == RunPhase::Download, 0.3);
        let inst = ctx.animate_bool_with_time(Id::new("run_inst"), phase == RunPhase::Install, 0.3);

        match phase {
            RunPhase::Download | RunPhase::Install => {
                draw_cloud_badge(&p, ic, br, t, k, percent, dl, inst, 0.0);
                let title = if phase == RunPhase::Download {
                    format!("Скачивание… ({}%)", (percent * 100.0).round() as i32)
                } else {
                    format!("Установка… ({}%)", (percent * 100.0).round() as i32)
                };
                text(&p, pos2(tx, head.top() + 52.0), Align2::LEFT_CENTER, &title, 22.0, TEXT.gamma_multiply(k));
                let subtitle = if phase == RunPhase::Download {
                    let speed_text = format!("{}/с", pretty_size(speed.max(0.0) as u64));
                    let size_text = if total_bytes > 0 {
                        format!("{} / {}", pretty_size(done_bytes), pretty_size(total_bytes))
                    } else {
                        pretty_size(done_bytes)
                    };
                    if stalled {
                        format!("Соединение прервано, повторяю…   ·   {size_text}")
                    } else {
                        format!("{speed_text}   ·   {size_text}")
                    }
                } else {
                    format!("Установлено {index} из {count}")
                };
                let subtitle = fit_text(&p, &subtitle, 14.0, (gr - 176.0 - 24.0 - tx).max(160.0));
                text(&p, pos2(tx, head.top() + 82.0), Align2::LEFT_CENTER, &subtitle, 14.0, MUTED.gamma_multiply(k));

                let stop = Rect::from_min_size(pos2(gr - 176.0, head.top() + 47.0), vec2(176.0, 40.0));
                let bar = Rect::from_min_max(pos2(tx, head.top() + 112.0), pos2(stop.left() - 24.0, head.top() + 120.0));
                p.rect_filled(bar, 4.0, Color32::from_rgb(58, 58, 62).gamma_multiply(k));
                let fill = (bar.width() * percent).max(0.0);
                if fill > 0.5 {
                    p.rect_filled(Rect::from_min_size(bar.min, vec2(fill, bar.height())), 4.0, RED.gamma_multiply(k));
                    p.rect_filled(Rect::from_min_size(bar.min + vec2(0.0, 1.0), vec2(fill.max(1.0), 2.0)), 1.0, Color32::from_rgb(255, 158, 130).gamma_multiply(k * 0.8));
                }

                let cb = checkbox(ui, pos2(tx + 9.0, head.top() + 148.0), self.auto_reboot, k, Id::new("auto_reboot"), live);
                if cb.clicked() {
                    self.auto_reboot = !self.auto_reboot;
                    if let Some(run) = &mut self.run { run.auto_reboot = self.auto_reboot; }
                }
                text(&p, pos2(tx + 28.0, head.top() + 148.0), Align2::LEFT_CENTER, "Автоматически перезагрузить компьютер", 13.0, Color32::from_rgb(190, 192, 198).gamma_multiply(k));
                if flat_button(ui, stop, Id::new("run_stop"), "Остановить", RED, RED_HOVER, k, live).clicked() {
                    self.stop_update(now);
                }
            }
            RunPhase::Finished => {
                draw_cloud_badge(&p, ic, 34.0, t, k, 1.0, 0.0, 0.0, fin.max(0.001));
                let title = if reboot { "Установка завершена" } else { "Всё обновлено!" };
                text(&p, pos2(tx, head.top() + 35.0), Align2::LEFT_CENTER, title, 22.0, TEXT.gamma_multiply(k));
                let subtitle = if reboot {
                    "Требуется перезагрузка компьютера, чтобы применить изменения."
                } else {
                    "Все выбранные драйверы установлены. Идёт повторная проверка…"
                };
                let sub_w = (if reboot { gr - 190.0 - 24.0 } else { gr }) - tx;
                let subtitle = fit_text(&p, subtitle, 14.0, sub_w.max(160.0));
                text(&p, pos2(tx, head.top() + 62.0), Align2::LEFT_CENTER, &subtitle, 14.0, MUTED.gamma_multiply(k));
                if reboot {
                    let btn = Rect::from_min_size(pos2(gr - 190.0, head.top() + 27.0), vec2(190.0, 42.0));
                    let glow = 0.5 + 0.5 * (t * 2.6).sin();
                    p.rect_filled(btn.expand(5.0 + 5.0 * glow), 9.0, Color32::from_rgba_unmultiplied(238, 50, 46, (20.0 + 56.0 * glow) as u8).gamma_multiply(k));
                    if flat_button(ui, btn, Id::new("run_reboot"), "Перезагрузить", RED, RED_HOVER, k, live).clicked() {
                        self.reboot_now(now);
                    }
                }
            }
            RunPhase::Failed => {
                let fic = pos2(gl + 34.0, ic.y);
                p.circle_filled(fic, 26.0, Color32::from_rgb(64, 52, 22).gamma_multiply(k));
                p.circle_filled(fic, 17.0, ORANGE.gamma_multiply(k));
                text(&p, fic + vec2(0.0, 0.5), Align2::CENTER_CENTER, "!", 22.0, Color32::from_rgb(40, 34, 14).gamma_multiply(k));
                text(&p, pos2(tx, head.top() + 35.0), Align2::LEFT_CENTER, "Ошибка обновления!", 22.0, TEXT.gamma_multiply(k));
                let done = |id: &str| matches!(statuses.get(id), Some(RunStatus::Installed) | Some(RunStatus::Restart));
                let remain_dev = self.candidates.iter().filter(|d| !d.actual && d.category == Category::Device && !done(&d.id)).count();
                let remain_game = self.candidates.iter().filter(|d| !d.actual && d.category == Category::Game && !done(&d.id)).count();
                let body = Color32::from_rgb(200, 202, 208).gamma_multiply(k);
                let mut segs: Vec<(String, Color32, bool)> = Vec::new();
                if remain_dev > 0 {
                    segs.push((remain_dev.to_string(), RED.gamma_multiply(k), false));
                    segs.push((format!(" {} {}", if remain_dev % 10 == 1 && remain_dev % 100 != 11 { "устаревший" } else { "устаревших" }, plural(remain_dev, "драйвер", "драйвера", "драйверов")), body, false));
                }
                if remain_dev > 0 && remain_game > 0 { segs.push((" и ".to_owned(), body, false)); }
                if remain_game > 0 {
                    segs.push((remain_game.to_string(), RED.gamma_multiply(k), false));
                    segs.push((format!(" {} {}", if remain_game % 10 == 1 && remain_game % 100 != 11 { "игровой" } else { "игровых" }, plural(remain_game, "компонент", "компонента", "компонентов")), body, false));
                }
                if segs.is_empty() { segs.push(("Повторите попытку обновления.".to_owned(), body, false)); }
                let total: f32 = segs.iter().map(|(s, _, _)| p.layout_no_wrap(s.clone(), FontId::proportional(15.0), Color32::WHITE).size().x).sum();
                segments(&p, tx + total, head.top() + 62.0, 15.0, false, &segs);
                let btn = Rect::from_min_size(pos2(gr - 190.0, head.top() + 27.0), vec2(190.0, 42.0));
                if flat_button(ui, btn, Id::new("run_retry"), "Обновить сейчас", RED, RED_HOVER, k, live).clicked() {
                    self.run = None;
                    self.state = State::Ready;
                    self.install_selected();
                }
            }
        }
        if live && (active || (phase == RunPhase::Finished && reboot)) { ui.ctx().request_repaint_after(Duration::from_millis(32)); }
    }

    // ───────── Экран установки ─────────
    fn draw_work(&mut self, ui: &mut Ui, rect: Rect, k: f32, live: bool, now: f64) {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let t = now as f32;
        let done = self.state == State::Done;
        let started = *self.work_started.get_or_insert(now);

        // плавный прогресс: растёт по факту завершённых шагов и «ползёт» между ними
        let total = self.work_total.max(1) as f32;
        let base = (self.work_done as f32 / total).min(1.0);
        let since = (now - self.work_last_done.max(started)) as f32;
        let creep = (1.0 / total) * 0.85 * (1.0 - (-since / 5.0).exp());
        let target = if done { 1.0 } else { (base + creep).min(0.97) };
        let dt = ctx.input(|i| i.stable_dt).min(0.05);
        self.work_progress += (target - self.work_progress) * (1.0 - (-dt * 4.0).exp());
        if done && 1.0 - self.work_progress < 0.002 { self.work_progress = 1.0; }
        let prog = self.work_progress.clamp(0.0, 1.0);

        // раскладка: всё по центру одной колонкой, размеры подстраиваются под высоту окна
        let sc = (rect.height() / 600.0).clamp(0.72, 1.0);
        let ring_d = 224.0 * sc;
        let stack_h = ring_d + 250.0;
        let top = rect.top() + ((rect.height() - stack_h) / 2.0).max(8.0);
        let cx = rect.center().x;
        let c = pos2(cx, top + ring_d / 2.0);
        let rr = ring_d / 2.0 - 12.0 * sc;
        let fin = ctx.animate_bool_with_time(Id::new("work_done"), done, 0.6);
        let col = ACCENT.lerp_to_gamma(GREEN, fin);
        let ring_w = 7.0 * sc;

        // подложка, мягкое свечение, дорожка и дуга прогресса
        p.circle_filled(c, ring_d / 2.0, Color32::from_rgb(41, 41, 41).gamma_multiply(k));
        let glow = 0.6 + 0.4 * (t * 2.0).sin();
        for i in 0..10 {
            let f = i as f32 / 10.0;
            p.circle_stroke(c, rr + 6.0 * sc + i as f32 * 2.4 * sc, Stroke::new(2.0_f32, col.gamma_multiply((1.0 - f).powi(2) * 0.14 * glow * k)));
        }
        p.circle_stroke(c, rr, Stroke::new(ring_w, Color32::from_rgb(58, 62, 72).gamma_multiply(k)));
        if prog > 0.002 { thick_arc(&p, c, rr, -std::f32::consts::FRAC_PI_2, std::f32::consts::TAU * prog, ring_w, col.gamma_multiply(k)); }
        if !done {
            // «комета» бежит по кольцу и показывает, что процесс жив
            thick_arc(&p, c, rr, t * 2.4, 0.5, ring_w * 0.55, Color32::from_rgb(170, 205, 255).gamma_multiply(0.85 * k));
        }

        // облако
        let cs = sc * 0.82;
        let bob = (t * 2.0).sin() * 3.0 * sc * (1.0 - fin);
        let cc = c + vec2(0.0, 15.0 * cs + bob);
        let dark = Color32::from_rgb(34, 82, 170).lerp_to_gamma(Color32::from_rgb(28, 120, 70), fin);
        let fill = Color32::from_rgb(58, 128, 240).lerp_to_gamma(GREEN, fin);
        draw_cloud_shape(&p, cc, cs, dark.gamma_multiply(k), 3.0 * cs);
        draw_cloud_shape(&p, cc, cs, fill.gamma_multiply(k), 0.0);
        // световой блик на верхней кромке
        thick_arc(&p, cc + vec2(8.0 * cs, -24.0 * cs), 33.0 * cs, -2.5, 1.2, 3.0 * cs, Color32::from_white_alpha((70.0 * k) as u8));

        let stage = self.work_stage;
        let dl = ctx.animate_bool_with_time(Id::new("st_dl"), stage == Stage::Download && !done, 0.3) * (1.0 - fin);
        let inst = ctx.animate_bool_with_time(Id::new("st_in"), stage == Stage::Install && !done, 0.3) * (1.0 - fin);
        let prep = ctx.animate_bool_with_time(Id::new("st_pr"), stage == Stage::Prepare && !done, 0.3) * (1.0 - fin);
        let mid_c = cc + vec2(0.0, -12.0 * cs);

        if dl > 0.01 {
            // стрелки «стекают» сквозь облако, сверху в него падают пакеты данных
            for j in 0..2 {
                let ph = (t * 0.85 + j as f32 * 0.5).fract();
                let y = -34.0 + ph * 52.0;
                draw_arrow_down(&p, pos2(cc.x, cc.y + y * cs), cs, Color32::WHITE.gamma_multiply((ph * std::f32::consts::PI).sin() * dl * k));
            }
            let end_y = cc.y - 62.0 * cs;
            let start_y = c.y - rr + 4.0 * sc;
            for i in 0..18 {
                let x_off = (((i * 7) % 13) as f32 - 6.0) * 7.5 * sc;
                let dur = 1.5 + (i % 5) as f32 * 0.25;
                let ph = (t / dur + i as f32 * 0.37).fract();
                let y = start_y + (end_y - start_y) * ph.powf(1.4);
                let a = (ph * std::f32::consts::PI).sin() * dl * k;
                let r = Rect::from_center_size(pos2(cx + x_off, y), vec2(4.5 * sc, 8.0 * sc));
                p.rect_filled(r, 1.5, Color32::from_rgb(150, 198, 255).gamma_multiply(a));
                p.line_segment([pos2(cx + x_off, y - 5.0 * sc), pos2(cx + x_off, y - 12.0 * sc)], Stroke::new(1.2_f32, Color32::from_rgb(150, 198, 255).gamma_multiply(a * 0.4)));
            }
        }
        if inst > 0.01 {
            // вращающаяся шестерёнка и искры вокруг неё
            draw_gear_r(&p, mid_c, 22.0 * cs, t * 1.6, 5.0 * cs, Color32::WHITE.gamma_multiply(inst * k));
            for i in 0..10 {
                let ang = i as f32 * 0.628 + t * 0.5;
                let ph = (t * 0.8 + i as f32 * 0.1).fract();
                let rad = (30.0 + ph * 30.0) * cs;
                p.circle_filled(mid_c + vec2(ang.cos(), ang.sin()) * rad, 2.2 * cs, Color32::from_white_alpha((150.0 * (1.0 - ph) * inst * k) as u8));
            }
        }
        if prep > 0.01 {
            for i in 0..3 {
                let y = (t * 5.0 - i as f32 * 0.8).sin() * 5.0 * cs;
                p.circle_filled(mid_c + vec2((i as f32 - 1.0) * 15.0 * cs, y), 4.2 * cs, Color32::WHITE.gamma_multiply(prep * k));
            }
        }
        if fin > 0.01 {
            // галочка рисуется поверх зелёного облака + салют из частиц
            let a = ease_out_cubic(((fin - 0.35) / 0.65).clamp(0.0, 1.0));
            let pts = [mid_c + vec2(-22.0, 0.0) * cs, mid_c + vec2(-7.0, 15.0) * cs, mid_c + vec2(24.0, -16.0) * cs];
            let st = Stroke::new(7.0 * cs, Color32::WHITE.gamma_multiply(k));
            let f1 = (a * 2.0).min(1.0);
            p.line_segment([pts[0], pts[0].lerp(pts[1], f1)], st);
            if a > 0.5 { p.line_segment([pts[1], pts[1].lerp(pts[2], (a - 0.5) * 2.0)], st); }
            let el = (now - self.work_done_at) as f32;
            if done && el < 1.5 {
                let f = el / 1.5;
                p.circle_stroke(c, rr + el * 120.0, Stroke::new(3.0_f32, GREEN.gamma_multiply((1.0 - f) * 0.6 * k)));
                for i in 0..24 {
                    let ang = i as f32 * std::f32::consts::TAU / 24.0 + (i % 3) as f32 * 0.08;
                    let dist = rr * (0.5 + 0.95 * ease_out_cubic(f)) + (i % 4) as f32 * 6.0;
                    let colp = [GREEN, Color32::WHITE, YELLOW][i % 3];
                    p.circle_filled(c + vec2(ang.cos(), ang.sin()) * dist, (1.5 + 3.0 * (1.0 - f)) * sc, colp.gamma_multiply((1.0 - f) * k));
                }
            }
        }

        // тексты: размеры те же, что и в остальной программе (22 / 14 / 13)
        let y_head = c.y + ring_d / 2.0 + 30.0;
        let max_w = (rect.width() - 2.0 * PAD).min(520.0);
        let head = if done { "Готово!" } else {
            match stage { Stage::Prepare => "Подготовка…", Stage::Download => "Скачивание драйверов", Stage::Install => "Установка драйверов" }
        };
        text(&p, pos2(cx, y_head), Align2::CENTER_CENTER, head, 22.0, TEXT.gamma_multiply(k));
        let sub = if done {
            if self.reboot { "Требуется перезагрузка Windows.".to_owned() } else { "Все выбранные операции выполнены.".to_owned() }
        } else {
            self.logs.iter().skip(self.work_log_start).last().cloned().unwrap_or_else(|| "Не выключайте компьютер до завершения.".to_owned())
        };
        let sub = fit_text(&p, &sub, 14.0, max_w);
        text(&p, pos2(cx, y_head + 28.0), Align2::CENTER_CENTER, &sub, 14.0, MUTED.gamma_multiply(k));

        // полоса прогресса со счётчиками
        let bw = max_w;
        let bar = Rect::from_center_size(pos2(cx, y_head + 62.0), vec2(bw, 6.0));
        p.rect_filled(bar, 3.0, Color32::from_rgb(58, 58, 60).gamma_multiply(k));
        let fw = (bw * prog).max(if prog > 0.002 { 6.0 } else { 0.0 });
        if fw > 0.0 {
            p.rect_filled(Rect::from_min_size(bar.min, vec2(fw, 6.0)), 3.0, col.gamma_multiply(k));
            if !done {
                let ph = (t * 0.6).fract();
                let l = (bar.left() + (fw + 40.0) * ph - 40.0).max(bar.left());
                let r = (bar.left() + (fw + 40.0) * ph).min(bar.left() + fw);
                if r - l > 1.0 { p.rect_filled(Rect::from_min_max(pos2(l, bar.top()), pos2(r, bar.bottom())), 3.0, Color32::from_white_alpha((60.0 * k) as u8)); }
            }
        }
        let shown_done = if done { self.work_total.max(1) } else { self.work_done };
        text(&p, pos2(bar.left(), bar.bottom() + 16.0), Align2::LEFT_CENTER, &format!("Выполнено: {} из {}", shown_done, self.work_total.max(1)), 13.0, MUTED.gamma_multiply(k));
        text(&p, pos2(bar.right(), bar.bottom() + 16.0), Align2::RIGHT_CENTER, &format!("{} %", (prog * 100.0).round() as i32), 13.0, TEXT.gamma_multiply(k));

        // журнал (или кнопка после завершения)
        let log_top = bar.bottom() + 40.0;
        if !done {
            let panel = Rect::from_min_size(pos2(bar.left(), log_top), vec2(bw, 92.0));
            p.rect_filled(panel, 6.0, ROW.gamma_multiply(k));
            let lines: Vec<&String> = self.logs.iter().skip(self.work_log_start).collect();
            let shown = lines.len().min(4);
            for (n, line) in lines[lines.len() - shown..].iter().enumerate() {
                let age = (shown - 1 - n) as f32;
                let a = (1.0 - age * 0.22).max(0.25);
                let s = fit_text(&p, line, 12.5, bw - 28.0);
                text(&p, pos2(panel.left() + 14.0, panel.top() + 17.0 + n as f32 * 20.0), Align2::LEFT_CENTER, &s, 12.5, Color32::from_rgb(190, 192, 198).gamma_multiply(a * k));
            }
        } else {
            let b = Rect::from_center_size(pos2(cx, log_top + 30.0), vec2(196.0, 42.0));
            if flat_button(ui, b, Id::new("work_ok"), "Готово", RED, RED_HOVER, k, live).clicked() { self.go_home(); }
        }
    }

    // ───────── Всплывающие слои ─────────
    fn draw_menu(&mut self, ctx: &egui::Context, now: f64) {
        let Some(menu) = &self.menu else { return };
        let target = menu.target.clone();
        let (pos, opened, anchor) = (menu.pos, menu.opened, menu.anchor);
        let expanded = target.as_ref().and_then(|id| self.candidates.iter().find(|d| &d.id == id)).map(|d| d.expanded).unwrap_or(false);
        let labels: Vec<&str> = if target.is_some() {
            vec![if expanded { "Скрыть подробности" } else { "Подробности" }, "Откатить", "Удалить", "Игнорировать", "Резервная копия"]
        } else {
            vec!["Выбрать все", "Снять выбор", "Установить из папки…", "Параметры"]
        };
        let (mw, ih, pad) = (210.0, 34.0, 6.0);
        let mh = labels.len() as f32 * ih + pad * 2.0;
        let screen = ctx.screen_rect();
        let a = ease_out_cubic(((now - opened) as f32 / 0.16).clamp(0.0, 1.0));
        let mut top = pos.y;
        if top + mh > screen.bottom() - 8.0 { top = (pos.y - mh - ROW_H - 4.0).max(TITLE_H); }
        let origin = pos2((pos.x - mw).max(8.0), top + (1.0 - a) * -8.0);
        let mut chosen: Option<usize> = None;
        let area = egui::Area::new(Id::new("ctx_menu")).order(egui::Order::Foreground).fixed_pos(origin).show(ctx, |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(mw, mh), Sense::hover());
            let p = ui.painter();
            p.rect_filled(r.translate(vec2(0.0, 3.0)).expand(1.0), 8.0, Color32::from_black_alpha((90.0 * a) as u8));
            p.rect_filled(r.expand(1.0), 7.0, Color32::from_rgb(86, 86, 90).gamma_multiply(a));
            p.rect_filled(r, 6.0, Color32::from_rgb(46, 46, 48).gamma_multiply(a));
            for (n, label) in labels.iter().enumerate() {
                let ir = Rect::from_min_size(pos2(r.left() + pad, r.top() + pad + n as f32 * ih), vec2(mw - pad * 2.0, ih));
                let resp = ui.interact(ir, Id::new(("menu_item", n)), Sense::click());
                let h = ui.ctx().animate_bool_with_time(Id::new(("menu_item_h", n)), resp.hovered(), 0.1);
                ui.painter().rect_filled(ir, 4.0, Color32::from_rgb(70, 70, 74).gamma_multiply(h * a));
                text(ui.painter(), pos2(ir.left() + 12.0, ir.center().y), Align2::LEFT_CENTER, label, 14.5, Color32::from_rgb(225, 225, 228).gamma_multiply(a));
                if resp.hovered() { ui.ctx().set_cursor_icon(CursorIcon::PointingHand); }
                if resp.clicked() { chosen = Some(n); }
            }
        });
        let menu_rect = area.response.rect;
        let pointer = ctx.input(|i| i.pointer.interact_pos());
        let inside = pointer.map_or(false, |pp| menu_rect.contains(pp) || anchor.contains(pp));
        let clicked_outside = now - opened > 0.12
            && ctx.input(|i| i.pointer.any_click())
            && !pointer.map_or(false, |pp| menu_rect.contains(pp));
        if clicked_outside { self.menu = None; self.menu_leave = None; return; }
        // если курсор ушёл и с кнопки, и с меню — закрываем через короткую паузу
        if inside {
            self.menu_leave = None;
        } else if let Some(left_at) = self.menu_leave {
            if now - left_at > 0.35 { self.menu = None; self.menu_leave = None; return; }
        } else if now - opened > 0.4 {
            self.menu_leave = Some(now);
        }
        let Some(n) = chosen else { return };
        self.menu = None;
        self.menu_leave = None;
        match target {
            Some(id) => match n {
                0 => { if let Some(d) = self.candidates.iter_mut().find(|d| d.id == id) { d.expanded = !d.expanded; } }
                1 => match open_device_manager() {
                    Ok(()) => self.show_toast(now, "Диспетчер устройств: устройство → Свойства → Драйвер → Откатить"),
                    Err(e) => self.show_toast(now, format!("Не удалось открыть диспетчер устройств: {e}")),
                },
                2 => match open_device_manager() {
                    Ok(()) => self.show_toast(now, "Диспетчер устройств: выберите устройство → Удалить устройство"),
                    Err(e) => self.show_toast(now, format!("Не удалось открыть диспетчер устройств: {e}")),
                },
                3 => {
                    let name = self.candidates.iter().find(|d| d.id == id).map(|d| d.title.clone()).unwrap_or_default();
                    self.ignored.push(id.clone());
                    save_ignored(&self.ignored);
                    self.candidates.retain(|d| d.id != id);
                    self.show_toast(now, format!("Скрыто: {name}. Вернуть можно в параметрах."));
                }
                _ => self.backup_now(now),
            },
            None => match n {
                0 => self.candidates.iter_mut().for_each(|d| d.selected = true),
                1 => self.candidates.iter_mut().for_each(|d| d.selected = false),
                _ => self.settings_open = true,
            },
        }
    }

    fn draw_settings(&mut self, ctx: &egui::Context, now: f64) {
        let a = ctx.animate_bool_with_time(Id::new("settings_anim"), self.settings_open, 0.2);
        if a < 0.01 { return; }
        let screen = ctx.screen_rect();
        let busy = self.busy();
        let k = a;
        let mut close = false;
        egui::Area::new(Id::new("settings_dim")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
            let (r, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(r, 0.0, Color32::from_black_alpha((150.0 * a) as u8));
            if resp.clicked() && self.settings_open { close = true; }
        });
        let (dw, dh) = (540.0f32.min(screen.width() - 24.0), 400.0f32);
        let origin = pos2(screen.center().x - dw / 2.0, screen.center().y - dh / 2.0 + (1.0 - a) * 16.0);
        egui::Area::new(Id::new("settings_dialog")).order(egui::Order::Tooltip).fixed_pos(origin).show(ctx, |ui| {
            // фон диалога не должен перехватывать клики у кнопок внутри него
            let (r, _) = ui.allocate_exact_size(vec2(dw, dh), Sense::hover());
            let p = ui.painter().clone();
            p.rect_filled(r.expand(1.0), 10.0, Color32::from_rgb(80, 80, 84).gamma_multiply(k));
            p.rect_filled(r, 9.0, Color32::from_rgb(40, 40, 42).gamma_multiply(k));
            let l = r.left() + 24.0;
            text(&p, pos2(l, r.top() + 30.0), Align2::LEFT_CENTER, "Параметры", 21.0, TEXT.gamma_multiply(k));

            text(&p, pos2(l, r.top() + 72.0), Align2::LEFT_CENTER, "Источник драйверов", 13.5, MUTED.gamma_multiply(k));
            for (n, (choice, label)) in [(SourceChoice::Both, "Оба"), (SourceChoice::Booster, "Driver Booster"), (SourceChoice::WindowsUpdate, "Windows Update")].into_iter().enumerate() {
                let br = Rect::from_min_size(pos2(l + n as f32 * 160.0, r.top() + 88.0), vec2(150.0, 32.0));
                let sel = self.source == choice;
                if flat_button(ui, br, Id::new(("src", n)), label, if sel { ACCENT } else { BTN }, if sel { ACCENT } else { BTN_HOVER }, k, !busy).clicked() { self.source = choice; }
            }

            let cb1 = checkbox(ui, pos2(l + 9.0, r.top() + 150.0), self.restore_point, k, Id::new("cb_restore"), true);
            text(&p, pos2(l + 28.0, r.top() + 150.0), Align2::LEFT_CENTER, "Создавать точку восстановления", 14.5, TEXT.gamma_multiply(k));
            if cb1.clicked() { self.restore_point = !self.restore_point; }
            let cb2 = checkbox(ui, pos2(l + 9.0, r.top() + 182.0), self.backup, k, Id::new("cb_backup"), true);
            text(&p, pos2(l + 28.0, r.top() + 182.0), Align2::LEFT_CENTER, "Сохранять резервную копию драйверов", 14.5, TEXT.gamma_multiply(k));
            if cb2.clicked() { self.backup = !self.backup; }

            text(&p, pos2(l, r.top() + 224.0), Align2::LEFT_CENTER, "Установить из папки с INF", 13.5, MUTED.gamma_multiply(k));
            let te = Rect::from_min_size(pos2(l, r.top() + 240.0), vec2(dw - 48.0 - 150.0, 32.0));
            ui.put(te, egui::TextEdit::singleline(&mut self.inf_folder).hint_text("C:\\Drivers").desired_width(te.width()));
            let ib = Rect::from_min_size(pos2(te.right() + 10.0, te.top()), vec2(140.0, 32.0));
            if flat_button(ui, ib, Id::new("inf_go"), "Установить", ACCENT, Color32::from_rgb(80, 150, 255), k, !busy && !self.inf_folder.trim().is_empty()).clicked() { self.install_folder(); }

            let b1 = Rect::from_min_size(pos2(l, r.top() + 292.0), vec2(150.0, 32.0));
            if flat_button(ui, b1, Id::new("log_open"), "Открыть журнал", BTN, BTN_HOVER, k, true).clicked() { logging::reveal(true); }
            let b2 = Rect::from_min_size(pos2(l + 160.0, r.top() + 292.0), vec2(150.0, 32.0));
            if flat_button(ui, b2, Id::new("log_dir"), "Папка журнала", BTN, BTN_HOVER, k, true).clicked() { logging::reveal(false); }
            let b3 = Rect::from_min_size(pos2(l + 320.0, r.top() + 292.0), vec2(dw - 48.0 - 320.0, 32.0));
            if flat_button(ui, b3, Id::new("ign_reset"), &format!("Сбросить скрытые ({})", self.ignored.len()), BTN, BTN_HOVER, k, !self.ignored.is_empty()).clicked() {
                self.ignored.clear();
                save_ignored(&self.ignored);
                self.toast = Some(("Скрытые драйверы возвращены. Запустите проверку заново.".to_owned(), now));
            }

            let cl = Rect::from_min_size(pos2(r.right() - 24.0 - 130.0, r.bottom() - 54.0), vec2(130.0, 36.0));
            if flat_button(ui, cl, Id::new("set_close"), "Закрыть", RED, RED_HOVER, k, true).clicked() { close = true; }
        });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) { close = true; }
        if close { self.settings_open = false; }
    }

    fn draw_rescan(&mut self, ctx: &egui::Context, now: f64) {
        let a = ctx.animate_bool_with_time(Id::new("rescan_a"), self.rescanning, 0.35);
        if a < 0.01 {
            if !self.rescanning { self.blur_tex = None; self.blur_requested = false; }
            return;
        }
        let blur_a = ctx.animate_bool_with_time(Id::new("rescan_blur_a"), self.blur_tex.is_some(), 0.4);
        let blur_id = self.blur_tex.as_ref().map(|t| t.id());
        let screen = ctx.screen_rect();
        let body = Rect::from_min_max(pos2(screen.left(), screen.top() + TITLE_H), screen.max);
        egui::Area::new(Id::new("rescan_dim")).order(egui::Order::Foreground).fixed_pos(body.min).show(ctx, |ui| {
            let (r, _) = ui.allocate_exact_size(body.size(), Sense::click_and_drag());
            let p = ui.painter();
            if let Some(id) = blur_id {
                // размытая копия окна (без заголовка) плавно проявляется под затемнением
                let uv = Rect::from_min_max(pos2(0.0, TITLE_H / screen.height()), pos2(1.0, 1.0));
                p.image(id, r, uv, Color32::WHITE.gamma_multiply(a * blur_a));
            }
            p.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(14, 14, 16, ((196.0 - 96.0 * blur_a) * a) as u8));
            for i in 0..12 {
                p.circle_filled(r.center(), 340.0 - i as f32 * 22.0, ACCENT.gamma_multiply(0.018 * a));
            }
        });
        let (cw, ch) = (380.0f32, 392.0f32);
        let origin = pos2(body.center().x - cw / 2.0, body.center().y - ch / 2.0 + (1.0 - ease_out_back(a)) * 26.0);
        let el = (now - self.rescan_started) as f32;
        let t = now as f32;
        let ready = self.pending_scan.is_some();
        let k = a;
        egui::Area::new(Id::new("rescan_card")).order(egui::Order::Tooltip).fixed_pos(origin).show(ctx, |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(cw, ch), Sense::click());
            let p = ui.painter().clone();
            p.rect_filled(r.translate(vec2(0.0, 6.0)).expand(2.0), 16.0, Color32::from_black_alpha((90.0 * k) as u8));
            p.rect_filled(r.expand(1.0), 15.0, Color32::from_rgb(80, 80, 86).gamma_multiply(k));
            p.rect_filled(r, 14.0, Color32::from_rgb(38, 38, 41).gamma_multiply(k));

            // радар
            let c = pos2(r.center().x, r.top() + 112.0);
            let rad = 68.0;
            p.circle_filled(c, rad + 6.0, Color32::from_rgb(30, 32, 38).gamma_multiply(k));
            for f in [1.0f32, 0.66, 0.33] { p.circle_stroke(c, rad * f, Stroke::new(1.2_f32, ACCENT.gamma_multiply(0.35 * k))); }
            p.line_segment([c - vec2(rad, 0.0), c + vec2(rad, 0.0)], Stroke::new(1.0_f32, ACCENT.gamma_multiply(0.22 * k)));
            p.line_segment([c - vec2(0.0, rad), c + vec2(0.0, rad)], Stroke::new(1.0_f32, ACCENT.gamma_multiply(0.22 * k)));
            let sweep = t * 2.6;
            for i in 0..22 {
                let a0 = sweep - i as f32 * 0.075;
                let a1 = a0 - 0.075;
                let al = (1.0 - i as f32 / 22.0).powi(2) * 0.38 * k;
                let p1 = c + vec2(a0.cos(), a0.sin()) * rad;
                let p2 = c + vec2(a1.cos(), a1.sin()) * rad;
                p.add(Shape::convex_polygon(vec![c, p1, p2], ACCENT.gamma_multiply(al), Stroke::NONE));
            }
            p.line_segment([c, c + vec2(sweep.cos(), sweep.sin()) * rad], Stroke::new(2.0_f32, Color32::from_rgb(150, 200, 255).gamma_multiply(k)));
            // «устройства» вспыхивают, когда луч проходит мимо
            for (n, (ang, dist)) in [(0.6f32, 0.45f32), (1.9, 0.75), (2.8, 0.55), (3.9, 0.82), (4.6, 0.38), (5.5, 0.68)].into_iter().enumerate() {
                let diff = (sweep - ang).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
                let al = (1.0 - diff).powi(3);
                let bp = c + vec2(ang.cos(), ang.sin()) * rad * dist;
                let col = if n % 2 == 0 { GREEN } else { Color32::from_rgb(150, 200, 255) };
                p.circle_filled(bp, 5.5, col.gamma_multiply(0.25 * al * k));
                p.circle_filled(bp, 2.8, col.gamma_multiply((0.25 + 0.75 * al) * k));
            }
            p.circle_filled(c, 3.5, Color32::WHITE.gamma_multiply(k));

            text(&p, pos2(r.center().x, r.top() + 216.0), Align2::CENTER_CENTER, "Повторная проверка", 20.0, TEXT.gamma_multiply(k));
            text(&p, pos2(r.center().x, r.top() + 242.0), Align2::CENTER_CENTER, "Проверяем, что установилось, и ищем остальное…", 13.0, MUTED.gamma_multiply(k));

            let items = ["Устройства", "Сеть и Bluetooth", "Системные компоненты", "Игровые компоненты"];
            for (i, label) in items.iter().enumerate() {
                let start = i as f32 * 0.55;
                let mut done = el >= start + 0.7;
                if i == 3 { done = done && ready; }
                let vis = ((el - start + 0.2) / 0.3).clamp(0.0, 1.0) * k;
                let y = r.top() + 282.0 + i as f32 * 26.0;
                let x = r.left() + 74.0;
                if done {
                    let st = Stroke::new(2.2_f32, GREEN.gamma_multiply(vis));
                    p.line_segment([pos2(x - 5.0, y + 0.5), pos2(x - 1.5, y + 4.0)], st);
                    p.line_segment([pos2(x - 1.5, y + 4.0), pos2(x + 5.5, y - 4.0)], st);
                } else {
                    p.circle_stroke(pos2(x, y), 6.0, Stroke::new(2.0_f32, Color32::from_white_alpha((40.0 * vis) as u8)));
                    thick_arc(&p, pos2(x, y), 6.0, t * 6.0 + i as f32, 1.5, 2.0, Color32::from_rgb(150, 200, 255).gamma_multiply(vis));
                }
                text(&p, pos2(x + 20.0, y), Align2::LEFT_CENTER, label, 14.0, (if done { TEXT } else { MUTED }).gamma_multiply(vis));
            }
        });
        ctx.request_repaint_after(Duration::from_millis(16));
    }

    fn draw_toast(&mut self, ctx: &egui::Context, now: f64) {
        let Some((msg, at)) = self.toast.clone() else { return };
        let age = (now - at) as f32;
        if age > 4.2 { self.toast = None; return; }
        let a = (age / 0.25).min(1.0) * ((4.2 - age) / 0.4).clamp(0.0, 1.0);
        let screen = ctx.screen_rect();
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::new("toast")));
        let g = p.layout_no_wrap(msg, FontId::proportional(14.5), TEXT.gamma_multiply(a));
        let size = g.size() + vec2(36.0, 20.0);
        let rect = Rect::from_center_size(pos2(screen.center().x, screen.bottom() - 50.0 - (1.0 - ease_out_cubic(a)) * -10.0), size);
        p.rect_filled(rect.translate(vec2(0.0, 3.0)), 8.0, Color32::from_black_alpha((80.0 * a) as u8));
        p.rect_filled(rect, 8.0, Color32::from_rgb(58, 58, 62).gamma_multiply(a));
        p.galley(rect.min + vec2(18.0, 10.0), g, TEXT);
        ctx.request_repaint();
    }
}

/// Рисует одну строку списка. Возвращает действие, если на строке нажали кнопку.
fn draw_row(ui: &mut Ui, d: &mut Item, texture: Option<egui::TextureId>, order: usize, now: f64, opened: f64, live: bool, k_screen: f32, gl: f32, gr: f32, status: Option<RunStatus>, running: bool, work_label: &str) -> Option<RowAct> {
    let ctx = ui.ctx().clone();
    let w = ui.available_width();
    let eid = Id::new(("row", &d.id));
    let expand = ease_out_cubic(ctx.animate_bool_with_time(eid.with("exp"), d.expanded, 0.28));
    let total_h = ROW_H + DETAIL_H * expand;
    let (full, _) = ui.allocate_exact_size(vec2(w, total_h), Sense::hover());

    let t = (((now - opened) as f32 - order as f32 * 0.05) / 0.38).clamp(0.0, 1.0);
    let e = ease_out_cubic(t);
    let k = e * k_screen;
    let off = (1.0 - e) * 18.0;
    let rect = Rect::from_min_max(pos2(gl, full.top() + off), pos2(gr, full.bottom() + off));
    let main = Rect::from_min_size(rect.min, vec2(rect.width(), ROW_H));
    let p = ui.painter().clone();
    let row_idle = live && !running && status.is_none();

    let body = ui.interact(main, eid, if row_idle { Sense::click() } else { Sense::hover() });
    let hv = ctx.animate_bool_with_time(eid.with("hv"), body.hovered() && row_idle, 0.14);
    p.rect_filled(rect, 0.0, ROW.lerp_to_gamma(ROW_HOVER, hv).gamma_multiply(k));

    // выбор: актуальные драйверы не устанавливаются, поэтому вместо флажка — галочка
    if d.actual {
        let c = pos2(main.left() + 24.0, main.center().y);
        let col = Color32::from_rgb(92, 190, 130).gamma_multiply(k);
        p.circle_stroke(c, 8.0, Stroke::new(1.4_f32, col));
        p.line_segment([c + vec2(-4.0, 0.0), c + vec2(-1.0, 3.2)], Stroke::new(1.8_f32, col));
        p.line_segment([c + vec2(-1.0, 3.2), c + vec2(4.6, -3.4)], Stroke::new(1.8_f32, col));
    } else {
        let cb = checkbox(ui, pos2(main.left() + 24.0, main.center().y), d.selected, k, eid.with("cb"), row_idle);
        if cb.clicked() { d.selected = !d.selected; }
        else if body.clicked() { d.selected = !d.selected; }
    }

    draw_icon(&p, texture, pos2(main.left() + 76.0, main.center().y), 32.0, k);

    let tx = main.left() + 112.0;
    let r1 = text(&p, pos2(tx, main.top() + 17.0), Align2::LEFT_CENTER, &d.group, 15.5, TEXT.gamma_multiply(k));
    if d.category == Category::Game {
        let tag = Rect::from_min_size(pos2(r1.right() + 8.0, main.top() + 10.5), vec2(40.0, 13.0));
        p.rect_filled(tag, 2.0, Color32::from_rgb(230, 44, 44).gamma_multiply(k));
        text(&p, tag.center(), Align2::CENTER_CENTER, "GAME", 9.5, Color32::WHITE.gamma_multiply(k));
    }
    let name_max = (main.right() - BTN_W - 230.0 - tx).max(120.0);
    let mut name = d.title.clone();
    while name.chars().count() > 8 && p.layout_no_wrap(name.clone(), FontId::proportional(12.5), Color32::WHITE).size().x > name_max {
        name.pop();
        if p.layout_no_wrap(format!("{name}…"), FontId::proportional(12.5), Color32::WHITE).size().x <= name_max { name.push('…'); break; }
    }
    text(&p, pos2(tx, main.top() + 35.0), Align2::LEFT_CENTER, &name, 12.5, Color32::from_rgb(172, 175, 182).gamma_multiply(k));

    // кнопка «Обновить ▾» превращается в статус: «Скачивание…» → зелёное «Установлено»
    let tt = now as f32;
    let btn = Rect::from_min_size(pos2(main.right() - BTN_W, main.top()), vec2(BTN_W, ROW_H));
    let left_r = Rect::from_min_max(btn.min, pos2(btn.left() + BTN_MAIN, btn.bottom()));
    let arr_r = Rect::from_min_max(pos2(btn.left() + BTN_MAIN, btn.top()), btn.max);
    let mut action: Option<RowAct> = None;

    if d.actual {
        p.rect_filled(left_r, 0.0, BTN.gamma_multiply(k));
        p.rect_filled(arr_r, 0.0, BTN.gamma_multiply(k));
        p.line_segment([pos2(arr_r.left(), btn.top() + 12.0), pos2(arr_r.left(), btn.bottom() - 12.0)], Stroke::new(1.0_f32, Color32::from_rgb(34, 34, 34).gamma_multiply(k)));
        text(&p, left_r.center(), Align2::CENTER_CENTER, "Актуален", 14.5, Color32::from_rgb(140, 190, 160).gamma_multiply(k));
        chevron_down(&p, arr_r.center(), 4.5, Color32::from_rgb(225, 225, 225).gamma_multiply(k));
        let ra = ui.interact(arr_r, eid.with("arr"), if live { Sense::click() } else { Sense::hover() });
        if ra.hovered() && live { ctx.set_cursor_icon(CursorIcon::PointingHand); }
        if ra.clicked() { action = Some(RowAct::OpenMenu(pos2(arr_r.right(), arr_r.bottom() + 4.0), arr_r)); }
    } else if let Some(st) = status {
        let inst = ctx.animate_bool_with_time(eid.with("inst"), matches!(st, RunStatus::Installed | RunStatus::Restart), 0.5);
        let work = ctx.animate_bool_with_time(eid.with("work"), st == RunStatus::Running, 0.25);
        let fail = ctx.animate_bool_with_time(eid.with("fail"), st == RunStatus::Failed, 0.25);
        let ov = inst.max(work).max(fail);
        let ko = ov * k;
        let status_col = match st {
            RunStatus::Installed => GREEN_D,
            RunStatus::Restart => Color32::from_rgb(176, 118, 26),
            RunStatus::Failed => FAIL_C,
            RunStatus::Running => WORK_C,
        };
        p.rect_filled(btn, 0.0, status_col.gamma_multiply(ko));
        let cy = btn.center().y;
        match st {
            RunStatus::Installed | RunStatus::Restart => {
                let flash = if d.status_at > 0.0 { (1.0 - (now - d.status_at) as f32 / 0.8).clamp(0.0, 1.0) } else { 0.0 };
                p.rect_filled(btn, 0.0, Color32::from_white_alpha((70.0 * flash * k) as u8));
                if st == RunStatus::Installed {
                    let a = ease_out_cubic(inst);
                    let cx0 = btn.left() + 22.0;
                    let pts = [pos2(cx0 - 6.0, cy + 0.5), pos2(cx0 - 2.0, cy + 4.5), pos2(cx0 + 6.0, cy - 4.5)];
                    let stk = Stroke::new(2.4_f32, Color32::WHITE.gamma_multiply(ko));
                    p.line_segment([pts[0], pts[0].lerp(pts[1], (a * 2.0).min(1.0))], stk);
                    if a > 0.5 { p.line_segment([pts[1], pts[1].lerp(pts[2], (a - 0.5) * 2.0)], stk); }
                } else {
                    let mark = pos2(btn.left() + 22.0, cy);
                    thick_arc(&p, mark, 7.0, -2.4, 4.6, 2.0, Color32::WHITE.gamma_multiply(ko));
                    p.line_segment([mark + vec2(4.0, -6.5), mark + vec2(7.6, -5.0)], Stroke::new(1.8_f32, Color32::WHITE.gamma_multiply(ko)));
                    p.line_segment([mark + vec2(7.6, -5.0), mark + vec2(6.0, -1.6)], Stroke::new(1.8_f32, Color32::WHITE.gamma_multiply(ko)));
                }
                let label = if st == RunStatus::Installed { "Установлено" } else { "Перезагрузка" };
                text(&p, pos2(btn.center().x + 12.0, cy), Align2::CENTER_CENTER, label, 13.5, Color32::WHITE.gamma_multiply(ko));
            }
            RunStatus::Failed => {
                p.circle_filled(pos2(btn.left() + 22.0, cy), 9.0, Color32::WHITE.gamma_multiply(ko));
                text(&p, pos2(btn.left() + 22.0, cy + 0.5), Align2::CENTER_CENTER, "!", 13.0, FAIL_C.gamma_multiply(ko));
                text(&p, pos2(btn.center().x + 12.0, cy), Align2::CENTER_CENTER, "Повторить", 13.5, Color32::WHITE.gamma_multiply(ko));
                let rr = ui.interact(btn, eid.with("retry"), if live && !running { Sense::click() } else { Sense::hover() });
                if rr.hovered() && live && !running { ctx.set_cursor_icon(CursorIcon::PointingHand); }
                if rr.clicked() && live && !running { action = Some(RowAct::Update); }
            }
            RunStatus::Running => {
                let sc = pos2(btn.left() + 22.0, cy);
                p.circle_stroke(sc, 8.0, Stroke::new(2.2_f32, Color32::from_white_alpha((60.0 * ko) as u8)));
                thick_arc(&p, sc, 8.0, tt * 5.0, 1.6, 2.2, Color32::WHITE.gamma_multiply(ko));
                text(&p, pos2(btn.center().x + 12.0, cy), Align2::CENTER_CENTER, work_label, 13.5, Color32::WHITE.gamma_multiply(ko));
            }
        }
    } else if running {
        p.rect_filled(btn, 0.0, BTN.gamma_multiply(k * 0.7));
        text(&p, btn.center(), Align2::CENTER_CENTER, "Ожидание", 13.0, MUTED.gamma_multiply(k));
    } else {
        let rl = ui.interact(left_r, eid.with("upd"), if live { Sense::click() } else { Sense::hover() });
        let ra = ui.interact(arr_r, eid.with("arr"), if live { Sense::click() } else { Sense::hover() });
        let hl = ctx.animate_bool_with_time(eid.with("hl"), rl.hovered() && live, 0.12);
        let ha = ctx.animate_bool_with_time(eid.with("ha"), ra.hovered() && live, 0.12);
        p.rect_filled(left_r, 0.0, BTN.lerp_to_gamma(BTN_HOVER, hl).gamma_multiply(k));
        p.rect_filled(arr_r, 0.0, BTN.lerp_to_gamma(BTN_HOVER, ha).gamma_multiply(k));
        p.line_segment([pos2(arr_r.left(), btn.top() + 12.0), pos2(arr_r.left(), btn.bottom() - 12.0)], Stroke::new(1.0_f32, Color32::from_rgb(34, 34, 34).gamma_multiply(k)));
        text(&p, left_r.center(), Align2::CENTER_CENTER, "Обновить", 14.5, Color32::from_rgb(235, 235, 235).gamma_multiply(k));
        chevron_down(&p, arr_r.center(), 4.5, Color32::from_rgb(225, 225, 225).gamma_multiply(k));
        if (rl.hovered() || ra.hovered()) && live { ctx.set_cursor_icon(CursorIcon::PointingHand); }
        if rl.clicked() { action = Some(RowAct::Update); }
        else if ra.clicked() { action = Some(RowAct::OpenMenu(pos2(arr_r.right(), arr_r.bottom() + 4.0), arr_r)); }
    }

    // версии
    let vx = btn.left() - 20.0;
    let muted = Color32::from_rgb(150, 154, 162).gamma_multiply(k);
    let done = matches!(status, Some(RunStatus::Installed) | Some(RunStatus::Restart));
    if done {
        let ver = if !d.new_version.is_empty() { d.new_version.clone() } else if !d.date.is_empty() { d.date.clone() } else { "—".to_owned() };
        segments(&p, vx, main.top() + 16.0, 12.5, false, &[("Текущая: ".to_owned(), muted, false), (ver, GREEN.gamma_multiply(k), false)]);
        segments(&p, vx, main.top() + 34.0, 12.5, false, &[("Последняя версия".to_owned(), GREEN.gamma_multiply(k * 0.85), false)]);
    } else if d.actual {
        let cur = if d.current_version.is_empty() { "—".to_owned() } else { d.current_version.clone() };
        segments(&p, vx, main.top() + 16.0, 12.5, false, &[("Текущая: ".to_owned(), muted, false), (cur, Color32::from_rgb(170, 172, 178).gamma_multiply(k), false)]);
        let (label, value) = if !d.date.is_empty() { ("Дата выпуска: ".to_owned(), d.date.clone()) } else { ("Обновление: ".to_owned(), "не требуется".to_owned()) };
        segments(&p, vx, main.top() + 34.0, 12.5, false, &[(label, muted, false), (value, Color32::from_rgb(205, 208, 215).gamma_multiply(k), false)]);
    } else {
        let cur = if d.current_version.is_empty() {
            if d.category == Category::Game { ("Не установлено".to_owned(), ORANGE) } else { ("—".to_owned(), Color32::from_rgb(170, 172, 178)) }
        } else { (d.current_version.clone(), Color32::from_rgb(170, 172, 178)) };
        segments(&p, vx, main.top() + 16.0, 12.5, false, &[("Текущая: ".to_owned(), muted, false), (cur.0, cur.1.gamma_multiply(k), false)]);
        let avail = if !d.new_version.is_empty() { d.new_version.clone() } else if !d.date.is_empty() { d.date.clone() } else { "—".to_owned() };
        segments(&p, vx, main.top() + 34.0, 12.5, false, &[("Доступна: ".to_owned(), muted, false), (avail, Color32::from_rgb(205, 208, 215).gamma_multiply(k), true)]);
    }

    // подробности
    if expand > 0.02 {
        let a = expand * k;
        let y0 = main.bottom() + 6.0;
        p.line_segment([pos2(main.left() + 16.0, main.bottom()), pos2(main.right() - 16.0, main.bottom())], Stroke::new(1.0_f32, Color32::from_rgb(64, 64, 64).gamma_multiply(a)));
        let mut id_text = d.id.clone();
        if id_text.chars().count() > 56 { id_text = format!("{}…", id_text.chars().take(56).collect::<String>()); }
        let vendor = if d.vendor.is_empty() { "—".to_owned() } else { d.vendor.clone() };
        let date = if d.date.is_empty() { "—".to_owned() } else { d.date.clone() };
        let (ident_label, ident_value) = if d.class.is_empty() {
            ("Идентификатор", id_text)
        } else {
            ("Класс", d.class.clone())
        };
        let rows = [("Источник", d.origin.label().to_owned()), ("Дата выпуска", date), ("Производитель", vendor), (ident_label, ident_value)];
        for (n, (label, value)) in rows.iter().enumerate() {
            let col = n % 2;
            let row = n / 2;
            let x = main.left() + 112.0 + col as f32 * ((main.width() - 150.0) / 2.0);
            let y = y0 + 16.0 + row as f32 * 26.0;
            let g1 = p.layout_no_wrap(format!("{label}: "), FontId::proportional(12.5), MUTED.gamma_multiply(a));
            let w1 = g1.size().x;
            p.galley(pos2(x, y - g1.size().y / 2.0), g1, MUTED);
            text(&p, pos2(x + w1, y), Align2::LEFT_CENTER, value, 12.5, TEXT.gamma_multiply(a));
        }
    }

    action
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let now = ctx.input(|i| i.time);
        self.poll(now);
        if let Some(at) = self.rescan_at {
            if self.screen != Screen::List {
                self.rescan_at = None;
            } else if now >= at && !self.busy() {
                self.start_rescan(now);
            }
        }
        if self.rescanning && self.pending_scan.is_some() && now - self.rescan_started >= 2.8 {
            self.finish_rescan(now);
        }
        // реальное размытие фона: снимок окна в начале повторной проверки → размытие на CPU → текстура
        if self.rescanning && !self.blur_requested {
            self.blur_requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
        }
        let shot: Option<Arc<egui::ColorImage>> = ctx.input(|i| i.events.iter().filter_map(|e| {
            if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None }
        }).last());
        if let Some(img) = shot {
            if self.rescanning && self.blur_tex.is_none() {
                self.blur_tex = Some(ctx.load_texture("rescan-blur", blur_image(&img), egui::TextureOptions::LINEAR));
            }
        }
        // плавно подтягиваем индикатор к последнему полученному проценту
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        let delta = self.scan_target - self.scan_progress;
        if delta.abs() > 0.0005 {
            self.scan_progress += delta * (dt * 7.0).min(1.0);
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            self.scan_progress = self.scan_target;
        }
        if matches!(self.screen, Screen::Home | Screen::Work) || self.busy() || self.rescanning || self.rescan_at.is_some() { ctx.request_repaint_after(Duration::from_millis(16)); }
        if self.menu.is_some() { ctx.request_repaint_after(Duration::from_millis(30)); }

        let list_t = ctx.animate_bool_with_time(Id::new("scr_list"), self.screen == Screen::List, 0.35);
        let work_t = ctx.animate_bool_with_time(Id::new("scr_work"), self.screen == Screen::Work, 0.35);
        let home_k = (1.0 - list_t.max(work_t)).clamp(0.0, 1.0);

        egui::CentralPanel::default().frame(egui::Frame::default().fill(BG)).show(ctx, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let w = ui.available_width();
            let (tb, _) = ui.allocate_exact_size(vec2(w, TITLE_H), Sense::hover());
            self.title_bar(ui, tb);
            let body_h = ui.available_height();

            if self.screen == Screen::List || list_t > 0.01 {
                if self.screen == Screen::List || list_t > 0.01 { self.draw_list(ui, ease_out_cubic(list_t), self.screen == Screen::List && !self.settings_open && !self.rescanning, now); }
            } else {
                let (body, _) = ui.allocate_exact_size(vec2(w, body_h), Sense::hover());
                if home_k > 0.01 && self.screen != Screen::Work {
                    self.draw_home(ui, body, home_k, -(1.0 - home_k) * 30.0, self.screen == Screen::Home && !self.settings_open, now);
                }
                if self.screen == Screen::Work || work_t > 0.01 {
                    self.draw_work(ui, body, ease_out_cubic(work_t), self.screen == Screen::Work && !self.settings_open, now);
                }
            }
        });

        self.draw_menu(ctx, now);
        self.draw_settings(ctx, now);
        self.draw_rescan(ctx, now);
        self.draw_toast(ctx, now);
    }
}

fn icon() -> Arc<egui::IconData> {
    match image::load_from_memory(include_bytes!("../assets/app-icon.png")) {
        Ok(image) => {
            let rgba = image.to_rgba8();
            let (width, height) = (rgba.width(), rgba.height());
            Arc::new(egui::IconData { rgba: rgba.into_raw(), width, height })
        }
        Err(_) => Arc::new(egui::IconData { rgba: vec![0; 32 * 32 * 4], width: 32, height: 32 }),
    }
}

fn main() -> eframe::Result<()> {
    let log_path = logging::init(&data_dir().join("logs"));
    logging::log("Приложение запущено; источник по умолчанию: Driver Booster.");
    if std::env::args().skip(1).any(|argument| argument == "--diagnose") {
        logging::log(format!("Режим диагностики Driver Booster; журнал: {}", log_path.display()));
        let devices = booster::collect_installed_devices();
        if devices.is_empty() {
            logging::log("Диагностика: список устройств пуст.");
        } else {
            match booster::query_updates_checked(&devices, 30) {
                Ok(updates) => {
                    logging::log(format!("Диагностика завершена: обновлений {}.", updates.len()));
                    for update in &updates {
                        logging::log(format!("Диагностика: {} | {} → {} | {} | {}", update.dev_id, update.current_version, update.new_version, update.release_date, update.download_url));
                    }
                    if let Some(first) = updates.first() {
                        logging::log(format!("Диагностика: проверка скачивания «{}»…", first.name));
                        let dir = data_dir().join("diagnose-download");
                        match booster::download_driver(first, &dir, 120) {
                            Some(path) => logging::log(format!("Диагностика: скачано {}", path.display())),
                            None => logging::log("Диагностика: скачивание не удалось (подробности выше)."),
                        }
                    }
                }
                Err(error) => logging::log(format!("Диагностика: ошибка запроса: {error}")),
            }
        }
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ThodDriver")
            .with_inner_size([1000.0, 680.0])
            .with_min_inner_size([820.0, 560.0])
            .with_decorations(false)
            .with_icon(icon()),
        ..Default::default()
    };
    eframe::run_native("ThodDriver", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
