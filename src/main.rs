#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod booster;
mod drivers;
mod logging;
mod wua;

use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, FontId, Id, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, Ui};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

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
const ACCENT: Color32 = Color32::from_rgb(54, 128, 240);
const YELLOW: Color32 = Color32::from_rgb(250, 190, 30);

const TITLE_H: f32 = 40.0;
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
enum Origin { Booster, WindowsUpdate }

impl Origin {
    fn label(self) -> &'static str {
        match self { Self::Booster => "Driver Booster", Self::WindowsUpdate => "Windows Update" }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category { Device, Game }

#[derive(Clone, Copy, PartialEq, Eq)]
enum Icon { Bluetooth, Network, System, Display, Audio, Usb, Input, Printer, Storage, VcOld, VcMid, VcNew, Silverlight, DotNet, DirectX }

/// Определяет категорию, иконку и название подсистемы по названию/классу устройства.
fn classify(title: &str, class: &str) -> (Category, Icon, String) {
    let t = format!("{title} {class}").to_lowercase();
    let c = class.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    if has(&["visual c++", "redistributable", "directx", "silverlight", ".net framework", "physx", "openal"]) {
        let icon = if t.contains("silverlight") { Icon::Silverlight }
            else if t.contains("directx") { Icon::DirectX }
            else if t.contains(".net") { Icon::DotNet }
            else if has(&["2005", "2008"]) { Icon::VcOld }
            else if t.contains("2010") { Icon::VcMid }
            else { Icon::VcNew };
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
}

impl Item {
    fn from_wua(candidate: wua::Candidate) -> Self {
        let (category, icon, group) = classify(&candidate.title, &candidate.class);
        Self {
            id: candidate.id, title: candidate.title, class: candidate.class, vendor: candidate.vendor, date: candidate.date,
            current_version: String::new(), new_version: String::new(), selected: candidate.selected,
            origin: Origin::WindowsUpdate, update: None, category, icon, group, expanded: false,
        }
    }

    fn from_booster(update: booster::DriverUpdate) -> Self {
        let title = if update.name.is_empty() { update.dev_id.clone() } else { update.name.clone() };
        let (category, icon, group) = classify(&title, "");
        Self {
            id: format!("{}|{}", update.dev_id, update.new_version), title, class: String::new(), vendor: String::new(),
            date: update.release_date.clone(), current_version: update.current_version.clone(), new_version: update.new_version.clone(),
            selected: true, origin: Origin::Booster, update: Some(update), category, icon, group, expanded: false,
        }
    }

    fn demo(group: &str, title: &str, icon: Icon, category: Category, current: &str, new: &str, selected: bool) -> Self {
        Self {
            id: format!("demo|{title}"), title: title.to_owned(), class: group.to_owned(), vendor: "Demo".to_owned(), date: new.to_owned(),
            current_version: current.to_owned(), new_version: new.to_owned(), selected, origin: Origin::Booster, update: None,
            category, icon, group: group.to_owned(), expanded: false,
        }
    }
}

fn demo_items() -> Vec<Item> {
    use Category::*; use Icon::*;
    vec![
        Item::demo("Bluetooth", "Intel(R) Wireless Bluetooth(R)", Bluetooth, Device, "31.07.2026", "01.09.2026", true),
        Item::demo("Сетевые адаптеры", "Intel(R) Wi-Fi 6E AX210 160MHz", Network, Device, "29.07.2026", "16.09.2026", true),
        Item::demo("Сетевые адаптеры", "Realtek Gaming 2.5GbE Family Controller", Network, Device, "03.06.2026", "03.06.2026", true),
        Item::demo("Системные устройства", "Intel(R) Management Engine Interface #1", System, Device, "13.01.2026", "30.06.2026", true),
        Item::demo("Game Support", "Microsoft Visual C++ 2008 Redistributable (x86)", VcOld, Game, "9.0.30729", "9.0.30729.4148", true),
        Item::demo("Game Support", "Microsoft Silverlight", Silverlight, Game, "", "5.1.50918.0", false),
        Item::demo("Game Support", "Microsoft Visual C++ 2008 Redistributable (x64)", VcOld, Game, "", "9.0.30729.4148", false),
        Item::demo("Game Support", "Microsoft Visual C++ 2010 Redistributable (x64)", VcMid, Game, "", "10.0.40219.0", false),
        Item::demo("Game Support", "Microsoft Visual C++ 2010 Redistributable (x86)", VcMid, Game, "", "10.0.40219.0", false),
        Item::demo("Game Support", "Microsoft Visual C++ 2013 Redistributable (x64)", VcNew, Game, "", "12.0.40664.0", false),
        Item::demo("Game Support", "Microsoft Visual C++ 2013 Redistributable (x86)", VcNew, Game, "", "12.0.40664.0", false),
        Item::demo("Game Support", "Microsoft .NET Framework 4.8", DotNet, Game, "", "4.8.4084.0", false),
        Item::demo("Game Support", "Microsoft DirectX Runtime", DirectX, Game, "", "9.29.1974", false),
    ]
}

enum Message {
    Scan { drivers: Vec<Item>, installed: usize },
    Log(String),
    Finished { reboot: bool },
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
enum State { Idle, Scanning, Ready, Installing, Done }

#[derive(Clone, Copy, PartialEq)]
enum Screen { Home, List, Work }

struct Menu { target: Option<String>, pos: Pos2, opened: f64 }

enum RowAct { Update, OpenMenu(Pos2) }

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
    list_opened: f64,
    menu: Option<Menu>,
    settings_open: bool,
    toast: Option<(String, f64)>,
    demo: bool,
}

fn data_dir() -> PathBuf {
    std::env::var_os("THODHUB_DATA_DIR").map(PathBuf::from).unwrap_or_else(|| {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("ThodHUB").join("Data").join("thoddriver")
    })
}

fn ignored_path() -> PathBuf { data_dir().join("ignored.txt") }

fn load_ignored() -> Vec<String> {
    std::fs::read_to_string(ignored_path()).map(|s| s.lines().map(str::to_owned).filter(|l| !l.is_empty()).collect()).unwrap_or_default()
}

fn save_ignored(list: &[String]) {
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(ignored_path(), list.join("\n"));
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

fn draw_monitor(p: &Painter, c: Pos2, s: f32, screen: Color32, k: f32) {
    p.rect_filled(Rect::from_center_size(c + vec2(0.0, -3.0 * s), vec2(28.0 * s, 19.0 * s)), 2.5 * s, Color32::from_rgb(52, 70, 98).gamma_multiply(k));
    p.rect_filled(Rect::from_center_size(c + vec2(0.0, -3.0 * s), vec2(24.0 * s, 15.0 * s)), 1.5 * s, screen.gamma_multiply(k));
    p.rect_filled(Rect::from_center_size(c + vec2(0.0, 8.5 * s), vec2(4.0 * s, 4.0 * s)), 0.0, Color32::from_rgb(120, 130, 145).gamma_multiply(k));
    p.rect_filled(Rect::from_center_size(c + vec2(0.0, 11.0 * s), vec2(15.0 * s, 3.0 * s)), 1.5 * s, Color32::from_rgb(150, 158, 170).gamma_multiply(k));
}

fn draw_tile(p: &Painter, c: Pos2, s: f32, fill: Color32, k: f32) {
    p.rect_filled(Rect::from_center_size(c, vec2(32.0 * s, 32.0 * s)), 6.0 * s, fill.gamma_multiply(k));
}

fn draw_infinity(p: &Painter, c: Pos2, s: f32, a: Color32, b: Color32, k: f32) {
    p.circle_stroke(c + vec2(-5.2 * s, 0.0), 5.4 * s, Stroke::new(3.0 * s, a.gamma_multiply(k)));
    p.circle_stroke(c + vec2(5.2 * s, 0.0), 5.4 * s, Stroke::new(3.0 * s, b.gamma_multiply(k)));
}

fn draw_icon(p: &Painter, c: Pos2, size: f32, icon: Icon, k: f32) {
    let s = size / 34.0;
    let white = Color32::WHITE.gamma_multiply(k);
    let pt = |x: f32, y: f32| pos2(c.x + x * s, c.y + y * s);
    match icon {
        Icon::Bluetooth => {
            p.circle_filled(c, 17.0 * s, Color32::from_rgb(20, 120, 250).gamma_multiply(k));
            let pts = vec![pt(-5.0, -5.0), pt(5.0, 5.0), pt(0.0, 9.5), pt(0.0, -9.5), pt(5.0, -5.0), pt(-5.0, 5.0)];
            p.add(Shape::line(pts, Stroke::new(2.0 * s, white)));
        }
        Icon::Network => draw_monitor(p, c, s, Color32::from_rgb(70, 170, 245), k),
        Icon::Display => draw_monitor(p, c, s, Color32::from_rgb(150, 110, 235), k),
        Icon::System => {
            for i in -2..=2 {
                let o = i as f32 * 5.0;
                p.line_segment([pt(o, -15.0), pt(o, 15.0)], Stroke::new(2.0 * s, Color32::from_rgb(150, 160, 175).gamma_multiply(k)));
                p.line_segment([pt(-15.0, o), pt(15.0, o)], Stroke::new(2.0 * s, Color32::from_rgb(150, 160, 175).gamma_multiply(k)));
            }
            p.rect_filled(Rect::from_center_size(c, vec2(22.0 * s, 22.0 * s)), 3.0 * s, Color32::from_rgb(60, 120, 200).gamma_multiply(k));
            p.rect_filled(Rect::from_center_size(c, vec2(11.0 * s, 11.0 * s)), 2.0 * s, Color32::from_rgb(150, 200, 250).gamma_multiply(k));
        }
        Icon::Audio => {
            let body = vec![pt(-11.0, -5.0), pt(-5.0, -5.0), pt(3.0, -11.0), pt(3.0, 11.0), pt(-5.0, 5.0), pt(-11.0, 5.0)];
            p.add(Shape::convex_polygon(body, Color32::from_rgb(205, 210, 220).gamma_multiply(k), Stroke::NONE));
            thick_arc(p, pt(3.0, 0.0), 8.0 * s, -0.9, 1.8, 2.0 * s, Color32::from_rgb(120, 190, 250).gamma_multiply(k));
            thick_arc(p, pt(3.0, 0.0), 13.0 * s, -0.9, 1.8, 2.0 * s, Color32::from_rgb(120, 190, 250).gamma_multiply(k));
        }
        Icon::Usb => {
            let col = Color32::from_rgb(205, 210, 220).gamma_multiply(k);
            let st = Stroke::new(2.2 * s, col);
            p.line_segment([pt(-12.0, 0.0), pt(11.0, 0.0)], st);
            p.circle_filled(pt(-12.0, 0.0), 3.4 * s, col);
            p.add(Shape::line(vec![pt(-3.0, 0.0), pt(1.0, -7.0), pt(7.0, -7.0)], st));
            p.add(Shape::line(vec![pt(0.0, 0.0), pt(4.0, 7.0), pt(7.0, 7.0)], st));
            p.rect_filled(Rect::from_center_size(pt(9.0, -7.0), vec2(5.0 * s, 5.0 * s)), 0.0, col);
            p.circle_filled(pt(9.0, 7.0), 2.8 * s, col);
            p.add(Shape::convex_polygon(vec![pt(11.0, -3.5), pt(16.0, 0.0), pt(11.0, 3.5)], col, Stroke::NONE));
        }
        Icon::Input => {
            p.rect_filled(Rect::from_center_size(c, vec2(18.0 * s, 28.0 * s)), 9.0 * s, Color32::from_rgb(210, 214, 224).gamma_multiply(k));
            p.line_segment([pt(0.0, -14.0), pt(0.0, -3.0)], Stroke::new(1.6 * s, Color32::from_rgb(70, 75, 90).gamma_multiply(k)));
        }
        Icon::Printer => {
            p.rect_filled(Rect::from_center_size(pt(0.0, -6.0), vec2(14.0 * s, 10.0 * s)), 1.0, white);
            p.rect_filled(Rect::from_center_size(pt(0.0, 2.0), vec2(28.0 * s, 12.0 * s)), 3.0 * s, Color32::from_rgb(150, 158, 175).gamma_multiply(k));
            p.rect_filled(Rect::from_center_size(pt(0.0, 9.0), vec2(14.0 * s, 9.0 * s)), 1.0, white);
        }
        Icon::Storage => {
            p.rect_filled(Rect::from_center_size(c, vec2(28.0 * s, 18.0 * s)), 3.0 * s, Color32::from_rgb(150, 158, 175).gamma_multiply(k));
            p.circle_filled(pt(8.0, 4.0), 2.0 * s, GREEN.gamma_multiply(k));
        }
        Icon::VcOld => {
            draw_tile(p, c, s, Color32::from_rgb(244, 244, 244), k);
            draw_infinity(p, c, s, Color32::from_rgb(240, 120, 30), Color32::from_rgb(70, 170, 90), k);
        }
        Icon::VcMid => {
            draw_tile(p, c, s, Color32::from_rgb(105, 62, 165), k);
            draw_infinity(p, c, s, Color32::WHITE, Color32::from_rgb(200, 180, 245), k);
        }
        Icon::VcNew => {
            draw_tile(p, c, s, Color32::from_rgb(96, 46, 150), k);
            let pts = vec![pt(9.0, -9.0), pt(9.0, 9.0), pt(-3.0, 4.0), pt(-8.0, 8.0), pt(-10.0, 6.0), pt(-10.0, -6.0), pt(-8.0, -8.0), pt(-3.0, -4.0), pt(9.0, -9.0)];
            p.add(Shape::line(pts, Stroke::new(2.0 * s, white)));
        }
        Icon::Silverlight => {
            draw_tile(p, c, s, Color32::from_rgb(235, 243, 252), k);
            p.circle_filled(c, 11.0 * s, Color32::from_rgb(90, 170, 235).gamma_multiply(k));
            thick_arc(p, c, 6.0 * s, 0.4, 3.6, 2.4 * s, Color32::WHITE.gamma_multiply(k));
        }
        Icon::DotNet => {
            draw_tile(p, c, s, Color32::from_rgb(88, 60, 190), k);
            text(p, c, Align2::CENTER_CENTER, ".NET", 12.0 * s, Color32::WHITE.gamma_multiply(k));
        }
        Icon::DirectX => {
            draw_tile(p, c, s, Color32::from_rgb(30, 34, 40), k);
            let st = Stroke::new(3.0 * s, Color32::from_rgb(110, 210, 90).gamma_multiply(k));
            p.line_segment([pt(-8.0, -8.0), pt(8.0, 8.0)], st);
            p.line_segment([pt(8.0, -8.0), pt(-8.0, 8.0)], st);
        }
    }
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

fn draw_gear(p: &Painter, c: Pos2, color: Color32) {
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::FRAC_PI_4;
        p.line_segment([pos2(c.x + 6.5 * a.cos(), c.y + 6.5 * a.sin()), pos2(c.x + 9.0 * a.cos(), c.y + 9.0 * a.sin())], Stroke::new(2.6_f32, color));
    }
    p.circle_stroke(c, 6.0, Stroke::new(2.2_f32, color));
    p.circle_filled(c, 2.2, color);
}

fn open_device_manager() -> std::io::Result<()> {
    std::process::Command::new("mmc.exe").arg("devmgmt.msc").spawn().map(|_| ())
}

// ───────────────────────── Логика приложения ─────────────────────────
impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = BG;
        visuals.window_fill = BG;
        visuals.selection.bg_fill = ACCENT;
        visuals.extreme_bg_color = Color32::from_rgb(26, 26, 26);
        cc.egui_ctx.set_visuals(visuals);
        let (tx, rx) = channel();
        let demo = std::env::args().skip(1).any(|a| a == "--demo");
        let mut app = Self {
            state: State::Idle, screen: Screen::Home, tx, rx, candidates: Vec::new(), installed_count: 0, logs: Vec::new(), work_log_start: 0,
            backup: true, restore_point: true, inf_folder: String::new(), reboot: false, source: SourceChoice::Both,
            ignored: load_ignored(), scanned: false, filter: None, list_opened: 0.0, menu: None, settings_open: false, toast: None, demo,
        };
        if demo { app.installed_count = 152; }
        app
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
        self.note(format!("Поиск обновлений: {}.", self.source.label()));
        let tx = self.tx.clone();
        if self.demo {
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(3200));
                let _ = tx.send(Message::Scan { drivers: demo_items(), installed: 152 });
            });
            return;
        }
        let source = self.source;
        thread::spawn(move || {
            let installed = drivers::installed().map(|list| list.len()).unwrap_or(0);
            let mut items = Vec::new();
            let mut errors = Vec::new();
            let mut sources_run = 0;
            if source.includes_windows_update() {
                sources_run += 1;
                match wua::scan() {
                    Ok(drivers) => {
                        let _ = tx.send(Message::Log(format!("Windows Update: найдено обновлений {}.", drivers.len())));
                        items.extend(drivers.into_iter().map(Item::from_wua));
                    }
                    Err(error) => errors.push(format!("Windows Update: {error}")),
                }
            }
            if source.includes_booster() {
                sources_run += 1;
                let devices = booster::collect_installed_devices();
                if devices.is_empty() {
                    errors.push("Driver Booster: не удалось получить список устройств".to_owned());
                } else {
                    match booster::query_updates_checked(&devices, 30) {
                        Ok(updates) => {
                            let _ = tx.send(Message::Log(format!("Driver Booster: устройств {}, найдено обновлений {}.", devices.len(), updates.len())));
                            items.extend(updates.into_iter().map(Item::from_booster));
                        }
                        Err(error) => errors.push(format!("Driver Booster: {error}")),
                    }
                }
            }
            if items.is_empty() && errors.len() == sources_run && sources_run > 0 {
                let _ = tx.send(Message::Failed(errors.join("; ")));
            } else {
                for error in errors { let _ = tx.send(Message::Log(format!("Ошибка: {error}"))); }
                let _ = tx.send(Message::Scan { drivers: items, installed });
            }
        });
    }

    fn install_selected(&mut self) {
        let selected: Vec<Item> = self.candidates.iter().filter(|d| d.selected).cloned().collect();
        self.install_list(selected);
    }

    fn install_list(&mut self, selected: Vec<Item>) {
        if selected.is_empty() { return; }
        self.screen = Screen::Work;
        self.state = State::Installing;
        self.menu = None;
        self.work_log_start = self.logs.len();
        self.note("Установка запущена с правами администратора.".to_owned());
        let tx = self.tx.clone();
        if self.demo {
            thread::spawn(move || {
                for item in selected {
                    let _ = tx.send(Message::Log(format!("Скачивание: {}…", item.title)));
                    thread::sleep(Duration::from_millis(900));
                    let _ = tx.send(Message::Log(format!("{} — установлен", item.title)));
                }
                let _ = tx.send(Message::Finished { reboot: false });
            });
            return;
        }
        let ids: Vec<String> = selected.iter().filter(|d| d.origin == Origin::WindowsUpdate).map(|d| d.id.clone()).collect();
        let updates: Vec<booster::DriverUpdate> = selected.iter().filter_map(|d| d.update.clone()).collect();
        let backup = self.backup;
        let restore_point = self.restore_point;
        let data_dir = data_dir();
        thread::spawn(move || {
            let log = |message: String| { let _ = tx.send(Message::Log(message)); };
            if restore_point { log("Создание точки восстановления…".to_owned()); if let Err(error) = drivers::restore_point() { log(format!("Точка восстановления не создана: {error}")); } }
            if backup { log("Создание резервной копии драйверов…".to_owned()); match drivers::backup_all(&data_dir) { Ok(path) => log(format!("Резервная копия: {path}")), Err(error) => log(format!("Резервная копия не создана: {error}")) } }
            let mut reboot = false;
            if !ids.is_empty() {
                log(format!("Windows Update: установка {} драйверов…", ids.len()));
                let mut progress = |message: String| log(message);
                match wua::install(&ids, &mut progress) {
                    Ok(required) => reboot |= required,
                    Err(error) => log(format!("Ошибка установки Windows Update: {error}")),
                }
            }
            if !updates.is_empty() {
                log(format!("Driver Booster: скачивание и установка {} драйверов…", updates.len()));
                let results = booster::install_updates(&updates, &mut |message| log(message));
                for result in &results {
                    let title = if result.name.is_empty() { &result.dev_id } else { &result.name };
                    match (&result.error, result.install_code) {
                        (Some(error), _) => log(format!("{title} — {error}")),
                        (None, Some(0)) => log(format!("{title} — установлен")),
                        (None, Some(code)) => log(format!("{title} — ошибка установки, код {code}")),
                        (None, None) => log(format!("{title} — скачан, установка не выполнялась")),
                    }
                }
            }
            let _ = tx.send(Message::Finished { reboot });
        });
    }

    fn install_folder(&mut self) {
        let folder = self.inf_folder.trim().to_owned();
        if folder.is_empty() { return; }
        self.screen = Screen::Work;
        self.state = State::Installing;
        self.settings_open = false;
        self.work_log_start = self.logs.len();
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
        if self.demo { return; }
        let tx = self.tx.clone();
        let dir = data_dir();
        thread::spawn(move || match drivers::backup_all(&dir) {
            Ok(path) => { let _ = tx.send(Message::Log(format!("Резервная копия: {path}"))); }
            Err(error) => { let _ = tx.send(Message::Log(format!("Резервная копия не создана: {error}"))); }
        });
    }

    fn open_list(&mut self, now: f64, filter: Option<Category>) {
        self.filter = filter;
        self.list_opened = now;
        self.screen = Screen::List;
    }

    fn poll(&mut self, now: f64) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Message::Scan { mut drivers, installed } => {
                    drivers.retain(|d| !self.ignored.contains(&d.id));
                    self.installed_count = installed;
                    self.note(format!("Найдено обновлений: {}", drivers.len()));
                    self.candidates = drivers;
                    self.scanned = true;
                    self.state = State::Ready;
                    if !self.candidates.is_empty() { self.open_list(now, None); }
                }
                Message::Log(message) => self.note(message),
                Message::Finished { reboot } => { self.reboot = reboot; self.state = State::Done; self.note("Операция завершена.".to_owned()); }
                Message::Failed(error) => {
                    self.note(format!("Ошибка: {error}"));
                    self.show_toast(now, format!("Ошибка: {error}"));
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
        text(&p, tb.center(), Align2::CENTER_CENTER, "ThodDriver", 15.0, Color32::from_rgb(120, 122, 128));

        // кнопки окна
        let bw = 46.0;
        let close = Rect::from_min_size(pos2(tb.right() - bw, tb.top()), vec2(bw, TITLE_H));
        let maxr = close.translate(vec2(-bw, 0.0));
        let minr = maxr.translate(vec2(-bw, 0.0));
        let gear = minr.translate(vec2(-bw, 0.0));
        for (rect, id, kind) in [(minr, "wmin", 0), (maxr, "wmax", 1), (close, "wclose", 2)] {
            let r = ui.interact(rect, Id::new(id), Sense::click());
            let h = ctx.animate_bool_with_time(Id::new(id).with("h"), r.hovered(), 0.12);
            let hover_fill = if kind == 2 { Color32::from_rgb(200, 40, 40) } else { Color32::from_rgb(58, 58, 58) };
            p.rect_filled(rect, 0.0, hover_fill.gamma_multiply(h));
            let c = rect.center();
            let col = Color32::from_rgb(190, 190, 195).lerp_to_gamma(Color32::WHITE, h);
            let st = Stroke::new(1.3_f32, col);
            match kind {
                0 => { p.line_segment([pos2(c.x - 5.0, c.y + 3.0), pos2(c.x + 5.0, c.y + 3.0)], st); }
                1 => {
                    p.line_segment([pos2(c.x - 5.0, c.y - 5.0), pos2(c.x + 5.0, c.y - 5.0)], st);
                    p.line_segment([pos2(c.x + 5.0, c.y - 5.0), pos2(c.x + 5.0, c.y + 5.0)], st);
                    p.line_segment([pos2(c.x + 5.0, c.y + 5.0), pos2(c.x - 5.0, c.y + 5.0)], st);
                    p.line_segment([pos2(c.x - 5.0, c.y + 5.0), pos2(c.x - 5.0, c.y - 5.0)], st);
                }
                _ => {
                    p.line_segment([pos2(c.x - 5.0, c.y - 5.0), pos2(c.x + 5.0, c.y + 5.0)], st);
                    p.line_segment([pos2(c.x + 5.0, c.y - 5.0), pos2(c.x - 5.0, c.y + 5.0)], st);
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

        // шестерёнка (параметры)
        let gr = ui.interact(gear, Id::new("gear"), Sense::click());
        let gh = ctx.animate_bool_with_time(Id::new("gear_h"), gr.hovered(), 0.15);
        p.rect_filled(gear, 0.0, Color32::from_rgb(58, 58, 58).gamma_multiply(gh));
        draw_gear(&p, gear.center(), Color32::from_rgb(190, 190, 195).lerp_to_gamma(Color32::WHITE, gh));
        if gr.clicked() { self.settings_open = !self.settings_open; self.menu = None; }

        // стрелка «назад»
        let can_back = self.screen == Screen::List || (self.screen == Screen::Work && self.state == State::Done);
        if can_back {
            let back = Rect::from_min_size(tb.min, vec2(bw, TITLE_H));
            let r = ui.interact(back, Id::new("back"), Sense::click());
            let h = ctx.animate_bool_with_time(Id::new("back_h"), r.hovered(), 0.12);
            p.rect_filled(back, 0.0, Color32::from_rgb(58, 58, 58).gamma_multiply(h));
            let c = back.center();
            let st = Stroke::new(1.8_f32, Color32::from_rgb(200, 200, 205).lerp_to_gamma(Color32::WHITE, h));
            p.line_segment([pos2(c.x - 8.0, c.y), pos2(c.x + 8.0, c.y)], st);
            p.line_segment([pos2(c.x - 8.0, c.y), pos2(c.x - 3.0, c.y - 5.0)], st);
            p.line_segment([pos2(c.x - 8.0, c.y), pos2(c.x - 3.0, c.y + 5.0)], st);
            if r.clicked() { self.go_home(); }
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

        let (st_text, st_col) = if scanning { ("Идёт поиск…", Color32::from_rgb(110, 170, 255)) }
            else if !self.scanned { ("Не проверено", MUTED) }
            else if self.candidates.is_empty() { ("Актуальны", GREEN) }
            else { ("Устарели", ORANGE) };
        segments(&p, cx, rect.top() + 50.0, 21.0, true, &[
            ("Состояние драйверов: ".to_owned(), TEXT.gamma_multiply(k), false),
            (st_text.to_owned(), st_col.gamma_multiply(k), false),
        ]);
        let last = if self.scanned { "Сегодня" } else { "Никогда" };
        text(&p, pos2(cx, rect.top() + 78.0), Align2::CENTER_CENTER, &format!("Последняя проверка: {last}"), 13.0, MUTED.gamma_multiply(k));

        // кнопка СКАН
        let c = pos2(cx, rect.center().y + 14.0);
        let id = Id::new("scan_btn");
        let can_click = live && !self.busy();
        let resp = ui.interact(Rect::from_center_size(c, vec2(190.0, 190.0)), id, if can_click { Sense::click() } else { Sense::hover() });
        let over = resp.hovered() && can_click;
        let hover = ctx.animate_bool_with_time(id.with("h"), over, 0.2);
        let press = if resp.is_pointer_button_down_on() && can_click { 0.03 } else { 0.0 };
        let s = 1.0 + 0.035 * hover - press;
        if over { ctx.set_cursor_icon(CursorIcon::PointingHand); }
        let t = now as f32;
        let pulse = if scanning { 0.8 } else { 0.5 + 0.5 * (t * 2.2).sin() };
        let glow = if scanning { ACCENT } else { RED };

        p.circle_filled(c, 106.0 * s, Color32::from_rgb(41, 41, 41).gamma_multiply(k));
        for i in 0..16 {
            let f = i as f32 / 16.0;
            let a = (1.0 - f).powi(2) * (0.10 + 0.14 * pulse + 0.12 * hover);
            p.circle_stroke(c, (68.0 + i as f32 * 1.9) * s, Stroke::new(2.0_f32, glow.gamma_multiply(a * k)));
        }
        if scanning {
            for j in 0..3 {
                let ph = (t * 0.55 + j as f32 / 3.0).fract();
                p.circle_stroke(c, (74.0 + ph * 70.0) * s, Stroke::new(2.0_f32, ACCENT.gamma_multiply((1.0 - ph) * 0.45 * k)));
            }
            p.circle_stroke(c, 72.0 * s, Stroke::new(5.0_f32, Color32::from_rgb(58, 62, 72).gamma_multiply(k)));
            thick_arc(&p, c, 72.0 * s, t * 3.2, 1.7, 5.0, ACCENT.gamma_multiply(k));
            thick_arc(&p, c, 72.0 * s, t * 3.2 + std::f32::consts::PI, 0.8, 5.0, Color32::from_rgb(130, 180, 255).gamma_multiply(k));
        } else {
            p.circle_stroke(c, 72.0 * s, Stroke::new(5.0_f32, RED.lerp_to_gamma(RED_HOVER, hover).gamma_multiply(k)));
        }
        p.circle_filled(c, 69.0 * s, Color32::from_rgb(27, 27, 27).gamma_multiply(k));
        if scanning {
            text(&p, c + vec2(0.0, -4.0), Align2::CENTER_CENTER, "ПОИСК", 27.0, TEXT.gamma_multiply(k));
            let dots = ".".repeat(((t * 2.5) as usize) % 4);
            text(&p, c + vec2(0.0, 24.0), Align2::CENTER_CENTER, &dots, 22.0, MUTED.gamma_multiply(k));
        } else {
            text(&p, c, Align2::CENTER_CENTER, "СКАН", 34.0 * (1.0 + 0.05 * hover), TEXT.gamma_multiply(k));
        }
        if resp.clicked() { self.scan(); }

        // боковые кружки
        let off = (rect.width() * 0.22).clamp(190.0, 300.0);
        let dev = self.candidates.iter().filter(|d| d.category == Category::Device).count();
        let game = self.candidates.iter().filter(|d| d.category == Category::Game).count();
        for (i, (cat, label, count)) in [(Category::Device, "Драйверы устройств", dev), (Category::Game, "Игровые компоненты", game)].into_iter().enumerate() {
            let center = pos2(if i == 0 { cx - off } else { cx + off }, c.y);
            let sid = Id::new(("side", i));
            let clickable = live && self.state == State::Ready && count > 0;
            let r = ui.interact(Rect::from_center_size(center + vec2(0.0, 12.0), vec2(150.0, 130.0)), sid, if clickable { Sense::click() } else { Sense::hover() });
            let h = ctx.animate_bool_with_time(sid.with("h"), r.hovered() && clickable, 0.18);
            if r.hovered() && clickable { ctx.set_cursor_icon(CursorIcon::PointingHand); }
            let sc = 1.0 + 0.07 * h;
            p.circle_filled(center, 50.0 * sc, Color32::from_rgb(44, 44, 44).gamma_multiply(k));
            p.circle_filled(center, 41.0 * sc, Color32::from_rgb(58, 58, 58).lerp_to_gamma(Color32::from_rgb(84, 84, 90), h).gamma_multiply(k));
            p.circle_filled(center, 37.0 * sc, Color32::from_rgb(33, 33, 33).gamma_multiply(k));
            if cat == Category::Device { draw_monitor(&p, center + vec2(0.0, 1.0), 1.15 * sc, Color32::from_rgb(150, 152, 158), k) } else { draw_gamepad(&p, center, k) }
            let pop = ease_out_back(ctx.animate_bool_with_time(sid.with("b"), count > 0 && self.scanned, 0.45));
            if pop > 0.01 {
                let bc = center + vec2(28.0, -30.0);
                p.circle_filled(bc, 12.5 * pop, RED.gamma_multiply(k));
                text(&p, bc, Align2::CENTER_CENTER, &count.to_string(), 13.0 * pop, Color32::WHITE.gamma_multiply(k));
            }
            text(&p, center + vec2(0.0, 72.0), Align2::CENTER_CENTER, label, 15.0, Color32::from_rgb(200, 202, 208).lerp_to_gamma(Color32::WHITE, h).gamma_multiply(k));
            if r.clicked() { self.open_list(now, Some(cat)); }
        }

        let hint = if scanning { "Выполняется поиск обновлений драйверов…".to_owned() }
            else if !self.scanned { "Нажмите кнопку СКАН, чтобы проверить состояние драйверов.".to_owned() }
            else if self.candidates.is_empty() { "Все драйверы в актуальном состоянии.".to_owned() }
            else { format!("Найдено обновлений: {}. Нажмите на значок, чтобы открыть список.", self.candidates.len()) };
        text(&p, pos2(cx, rect.bottom() - 70.0), Align2::CENTER_CENTER, &hint, 14.0, Color32::from_rgb(190, 192, 198).gamma_multiply(k));
    }

    // ───────── Экран списка ─────────
    fn draw_list(&mut self, ui: &mut Ui, k: f32, live: bool, now: f64) {
        let ctx = ui.ctx().clone();
        let w = ui.available_width();
        let (head, _) = ui.allocate_exact_size(vec2(w, 100.0), Sense::hover());
        let p = ui.painter().clone();

        let dev = self.candidates.iter().filter(|d| d.category == Category::Device).count();
        let game = self.candidates.iter().filter(|d| d.category == Category::Game).count();
        let ic = pos2(head.left() + 52.0, head.top() + 36.0);
        let empty = self.candidates.is_empty();
        p.circle_filled(ic, 26.0, (if empty { Color32::from_rgb(28, 62, 42) } else { Color32::from_rgb(64, 52, 22) }).gamma_multiply(k));
        p.circle_filled(ic, 17.0, (if empty { GREEN } else { YELLOW }).gamma_multiply(k));
        if empty {
            let st = Stroke::new(2.6_f32, Color32::from_rgb(20, 40, 28).gamma_multiply(k));
            p.line_segment([ic + vec2(-6.0, 0.5), ic + vec2(-1.5, 5.0)], st);
            p.line_segment([ic + vec2(-1.5, 5.0), ic + vec2(7.0, -5.0)], st);
        } else {
            text(&p, ic, Align2::CENTER_CENTER, "!", 22.0, Color32::from_rgb(40, 34, 14).gamma_multiply(k));
        }
        let tx = ic.x + 46.0;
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
        text(&p, pos2(tx, head.top() + 24.0), Align2::LEFT_CENTER, title, 23.0, TEXT.gamma_multiply(k));
        // подзаголовок выравниваем по левому краю: считаем ширину и сдвигаем
        let total: f32 = segs.iter().map(|(s, _, _)| p.layout_no_wrap(s.clone(), FontId::proportional(16.0), Color32::WHITE).size().x).sum();
        segments(&p, tx + total, head.top() + 52.0, 16.0, false, &std::mem::take(&mut segs));

        // «Обновить сейчас» с выпадающим меню
        let selected = self.candidates.iter().filter(|d| d.selected).count();
        let btn = Rect::from_min_size(pos2(head.right() - 24.0 - 190.0, head.top() + 14.0), vec2(190.0, 42.0));
        let main_r = Rect::from_min_max(btn.min, pos2(btn.right() - 42.0, btn.bottom()));
        let arr_r = Rect::from_min_max(pos2(btn.right() - 42.0, btn.top()), btn.max);
        let enabled = live && selected > 0 && !empty;
        let rm = ui.interact(main_r, Id::new("upd_all"), if enabled { Sense::click() } else { Sense::hover() });
        let ra = ui.interact(arr_r, Id::new("upd_arrow"), if live && !empty { Sense::click() } else { Sense::hover() });
        let hm = ctx.animate_bool_with_time(Id::new("upd_all_h"), rm.hovered() && enabled, 0.12);
        let ha = ctx.animate_bool_with_time(Id::new("upd_arrow_h"), ra.hovered() && live, 0.12);
        let base = if selected > 0 { RED } else { Color32::from_rgb(70, 70, 70) };
        let hov = if selected > 0 { RED_HOVER } else { Color32::from_rgb(70, 70, 70) };
        p.rect_filled(main_r, 2.0, base.lerp_to_gamma(hov, hm).gamma_multiply(k));
        p.rect_filled(arr_r, 2.0, base.lerp_to_gamma(hov, ha).gamma_multiply(k));
        p.line_segment([pos2(arr_r.left(), btn.top() + 7.0), pos2(arr_r.left(), btn.bottom() - 7.0)], Stroke::new(1.0_f32, Color32::from_black_alpha(70).gamma_multiply(k)));
        text(&p, main_r.center(), Align2::CENTER_CENTER, "Обновить сейчас", 15.5, Color32::WHITE.gamma_multiply(k));
        chevron_down(&p, arr_r.center(), 5.0, Color32::WHITE.gamma_multiply(k));
        if (rm.hovered() && enabled) || (ra.hovered() && live) { ctx.set_cursor_icon(CursorIcon::PointingHand); }
        if rm.clicked() { self.install_selected(); }
        if ra.clicked() { self.menu = Some(Menu { target: None, pos: pos2(arr_r.right(), arr_r.bottom() + 4.0), opened: now }); }

        // шапка выбора
        let visible: Vec<usize> = (0..self.candidates.len()).filter(|&i| self.filter.map_or(true, |f| self.candidates[i].category == f)).collect();
        let vis_sel = visible.iter().filter(|&&i| self.candidates[i].selected).count();
        let (sel_row, _) = ui.allocate_exact_size(vec2(w, 34.0), Sense::hover());
        let all_checked = !visible.is_empty() && vis_sel == visible.len();
        let cb = checkbox(ui, pos2(sel_row.left() + 33.0, sel_row.center().y), all_checked, k, Id::new("sel_all"), live);
        if cb.clicked() { for &i in &visible { self.candidates[i].selected = !all_checked; } }
        let label = format!("Устарели (всего: {}, выбрано: {})", visible.len(), vis_sel);
        text(&p, pos2(sel_row.left() + 54.0, sel_row.center().y), Align2::LEFT_CENTER, &label, 13.5, Color32::from_rgb(180, 182, 188).gamma_multiply(k));

        // список
        let avail = ui.available_height() - 34.0;
        let opened = self.list_opened;
        let mut act: Option<(usize, RowAct)> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(avail.max(80.0)).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            for (order, &i) in visible.iter().enumerate() {
                if let Some(a) = draw_row(ui, &mut self.candidates[i], order, now, opened, live, k) { act = Some((i, a)); }
                ui.add_space(10.0);
            }
            ui.add_space(6.0);
        });
        match act {
            Some((i, RowAct::Update)) => { let item = self.candidates[i].clone(); self.install_list(vec![item]); }
            Some((i, RowAct::OpenMenu(pos))) => { self.menu = Some(Menu { target: Some(self.candidates[i].id.clone()), pos, opened: now }); }
            None => {}
        }

        let (bottom, _) = ui.allocate_exact_size(vec2(w, 34.0), Sense::hover());
        let uptodate = self.installed_count.saturating_sub(self.candidates.len());
        text(&p, pos2(bottom.left() + 32.0, bottom.center().y), Align2::LEFT_CENTER, &format!("Актуальные ({uptodate})"), 13.5, Color32::from_rgb(190, 192, 198).gamma_multiply(k));
    }

    // ───────── Экран установки ─────────
    fn draw_work(&mut self, ui: &mut Ui, rect: Rect, k: f32, live: bool, now: f64) {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let t = now as f32;
        let c = pos2(rect.center().x, rect.top() + 170.0);
        let done = self.state == State::Done;
        let fin = ctx.animate_bool_with_time(Id::new("work_done"), done, 0.6);
        let col = ACCENT.lerp_to_gamma(GREEN, fin);

        p.circle_filled(c, 82.0, Color32::from_rgb(41, 41, 41).gamma_multiply(k));
        p.circle_stroke(c, 62.0, Stroke::new(6.0_f32, Color32::from_rgb(58, 62, 72).gamma_multiply(k)));
        if !done {
            thick_arc(&p, c, 62.0, t * 3.4, 2.0, 6.0, col.gamma_multiply(k));
            thick_arc(&p, c, 62.0, t * 3.4 + 3.6, 0.9, 6.0, Color32::from_rgb(130, 180, 255).gamma_multiply(k));
            text(&p, c, Align2::CENTER_CENTER, "Установка", 17.0, TEXT.gamma_multiply(k));
        } else {
            thick_arc(&p, c, 62.0, -std::f32::consts::FRAC_PI_2, std::f32::consts::TAU * ease_out_cubic(fin), 6.0, GREEN.gamma_multiply(k));
            let a = ease_out_cubic(((fin - 0.4) / 0.6).clamp(0.0, 1.0));
            let pts = [c + vec2(-20.0, 2.0), c + vec2(-6.0, 16.0), c + vec2(22.0, -14.0)];
            let st = Stroke::new(6.0_f32, GREEN.gamma_multiply(k));
            let f1 = (a * 2.0).min(1.0);
            p.line_segment([pts[0], pts[0].lerp(pts[1], f1)], st);
            if a > 0.5 { p.line_segment([pts[1], pts[1].lerp(pts[2], (a - 0.5) * 2.0)], st); }
        }
        let head = if !done { "Скачивание и установка драйверов…" } else if self.reboot { "Готово. Требуется перезагрузка Windows." } else { "Готово!" };
        text(&p, pos2(c.x, c.y + 116.0), Align2::CENTER_CENTER, head, 20.0, TEXT.gamma_multiply(k));

        let lines: Vec<&String> = self.logs.iter().skip(self.work_log_start).collect();
        let shown = lines.len().min(6);
        for (n, line) in lines[lines.len() - shown..].iter().enumerate() {
            let age = (shown - 1 - n) as f32;
            let a = (1.0 - age * 0.16).max(0.2);
            text(&p, pos2(c.x, c.y + 156.0 + n as f32 * 22.0), Align2::CENTER_CENTER, line, 13.0, Color32::from_rgb(190, 192, 198).gamma_multiply(a * k));
        }
        if done {
            let b = Rect::from_center_size(pos2(c.x, rect.bottom() - 54.0), vec2(190.0, 42.0));
            if flat_button(ui, b, Id::new("work_ok"), "Готово", RED, RED_HOVER, k, live).clicked() { self.go_home(); }
        }
    }

    // ───────── Всплывающие слои ─────────
    fn draw_menu(&mut self, ctx: &egui::Context, now: f64) {
        let Some(menu) = &self.menu else { return };
        let target = menu.target.clone();
        let (pos, opened) = (menu.pos, menu.opened);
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
        let clicked_outside = now - opened > 0.12 && ctx.input(|i| i.pointer.any_click()) && !ctx.input(|i| i.pointer.interact_pos()).map_or(false, |pp| menu_rect.contains(pp));
        if clicked_outside { self.menu = None; return; }
        let Some(n) = chosen else { return };
        self.menu = None;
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
            let (r, _) = ui.allocate_exact_size(vec2(dw, dh), Sense::click());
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
fn draw_row(ui: &mut Ui, d: &mut Item, order: usize, now: f64, opened: f64, live: bool, k_screen: f32) -> Option<RowAct> {
    let ctx = ui.ctx().clone();
    let w = ui.available_width();
    let eid = Id::new(("row", &d.id));
    let expand = ease_out_cubic(ctx.animate_bool_with_time(eid.with("exp"), d.expanded, 0.28));
    let total_h = ROW_H + DETAIL_H * expand;
    let (full, _) = ui.allocate_exact_size(vec2(w, total_h), Sense::hover());

    let t = (((now - opened) as f32 - order as f32 * 0.05) / 0.38).clamp(0.0, 1.0);
    let e = ease_out_cubic(t);
    let k = e * k_screen;
    let rect = Rect::from_min_max(pos2(full.left() + 24.0, full.top() + (1.0 - e) * 18.0), pos2(full.right() - 24.0 - 6.0, full.bottom() + (1.0 - e) * 18.0));
    let main = Rect::from_min_size(rect.min, vec2(rect.width(), ROW_H));
    let p = ui.painter().clone();

    let body = ui.interact(main, eid, if live { Sense::click() } else { Sense::hover() });
    let hv = ctx.animate_bool_with_time(eid.with("hv"), body.hovered() && live, 0.14);
    p.rect_filled(rect, 0.0, ROW.lerp_to_gamma(ROW_HOVER, hv).gamma_multiply(k));

    // выбор
    let cb = checkbox(ui, pos2(main.left() + 24.0, main.center().y), d.selected, k, eid.with("cb"), live);
    if cb.clicked() { d.selected = !d.selected; }
    else if body.clicked() { d.selected = !d.selected; }

    draw_icon(&p, pos2(main.left() + 76.0, main.center().y), 34.0, d.icon, k);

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

    // кнопка «Обновить ▾»
    let btn = Rect::from_min_size(pos2(main.right() - BTN_W, main.top()), vec2(BTN_W, ROW_H));
    let left_r = Rect::from_min_max(btn.min, pos2(btn.left() + BTN_MAIN, btn.bottom()));
    let arr_r = Rect::from_min_max(pos2(btn.left() + BTN_MAIN, btn.top()), btn.max);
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

    // версии
    let vx = btn.left() - 20.0;
    let cur = if d.current_version.is_empty() {
        if d.category == Category::Game { ("Не установлено".to_owned(), ORANGE) } else { ("—".to_owned(), Color32::from_rgb(170, 172, 178)) }
    } else { (d.current_version.clone(), Color32::from_rgb(170, 172, 178)) };
    segments(&p, vx, main.top() + 16.0, 12.5, false, &[("Текущая: ".to_owned(), Color32::from_rgb(150, 154, 162).gamma_multiply(k), false), (cur.0, cur.1.gamma_multiply(k), false)]);
    let avail = if !d.new_version.is_empty() { d.new_version.clone() } else if !d.date.is_empty() { d.date.clone() } else { "—".to_owned() };
    segments(&p, vx, main.top() + 34.0, 12.5, false, &[("Доступна: ".to_owned(), Color32::from_rgb(150, 154, 162).gamma_multiply(k), false), (avail, Color32::from_rgb(205, 208, 215).gamma_multiply(k), true)]);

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

    if rl.clicked() { return Some(RowAct::Update); }
    if ra.clicked() { return Some(RowAct::OpenMenu(pos2(arr_r.right(), arr_r.bottom() + 4.0))); }
    None
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let now = ctx.input(|i| i.time);
        self.poll(now);
        if matches!(self.screen, Screen::Home | Screen::Work) || self.busy() { ctx.request_repaint_after(Duration::from_millis(16)); }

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
                if self.screen == Screen::List || list_t > 0.01 { self.draw_list(ui, ease_out_cubic(list_t), self.screen == Screen::List && !self.settings_open, now); }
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
        self.draw_toast(ctx, now);
    }
}

fn icon() -> Arc<egui::IconData> {
    let size = 32;
    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let pixel = (y * size + x) * 4;
            let (dx, dy) = (x as f32 - 15.5, y as f32 - 15.5);
            let d = (dx * dx + dy * dy).sqrt();
            let color = if d < 11.0 && d > 8.0 { [238, 50, 46, 255] } else if d <= 8.0 { [30, 30, 30, 255] } else { [34, 34, 34, 255] };
            rgba[pixel..pixel + 4].copy_from_slice(&color);
        }
    }
    Arc::new(egui::IconData { rgba, width: size as u32, height: size as u32 })
}

fn main() -> eframe::Result<()> {
    let log_path = logging::init(&data_dir().join("logs"));
    logging::log("Приложение запущено; источник по умолчанию: оба.");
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
