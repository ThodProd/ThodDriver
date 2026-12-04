#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod booster;
mod drivers;
mod logging;
mod wua;

use eframe::egui::{self, Color32, RichText, Vec2};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread;

const ACCENT: Color32 = Color32::from_rgb(54, 118, 232);
const MUTED: Color32 = Color32::from_rgb(118, 123, 133);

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
    /// Исходное обновление Driver Booster (нужно для скачивания и установки).
    update: Option<booster::DriverUpdate>,
}

impl Item {
    fn from_wua(candidate: wua::Candidate) -> Self {
        Self {
            id: candidate.id,
            title: candidate.title,
            class: candidate.class,
            vendor: candidate.vendor,
            date: candidate.date,
            current_version: String::new(),
            new_version: String::new(),
            selected: candidate.selected,
            origin: Origin::WindowsUpdate,
            update: None,
        }
    }

    fn from_booster(update: booster::DriverUpdate) -> Self {
        let title = if update.name.is_empty() { update.dev_id.clone() } else { update.name.clone() };
        Self {
            id: format!("{}|{}", update.dev_id, update.new_version),
            title,
            class: String::new(),
            vendor: String::new(),
            date: update.release_date.clone(),
            current_version: update.current_version.clone(),
            new_version: update.new_version.clone(),
            selected: true,
            origin: Origin::Booster,
            update: Some(update),
        }
    }

    fn meta(&self) -> String {
        let versions = match (self.current_version.is_empty(), self.new_version.is_empty()) {
            (false, false) => format!("{} → {}", self.current_version, self.new_version),
            (false, true) => self.current_version.clone(),
            (true, false) => self.new_version.clone(),
            (true, true) => String::new(),
        };
        [self.class.as_str(), self.vendor.as_str(), self.date.as_str(), versions.as_str(), self.origin.label()]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

enum Message {
    Scan { drivers: Vec<Item>, installed: usize },
    Log(String),
    Finished { reboot: bool },
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
enum State { Idle, Scanning, Ready, Installing, Done }

struct App {
    state: State,
    tx: Sender<Message>,
    rx: Receiver<Message>,
    candidates: Vec<Item>,
    installed_count: usize,
    logs: Vec<String>,
    backup: bool,
    restore_point: bool,
    inf_folder: String,
    reboot: bool,
    source: SourceChoice,
}

fn data_dir() -> PathBuf {
    std::env::var_os("THODHUB_DATA_DIR").map(PathBuf::from).unwrap_or_else(|| {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("ThodHUB").join("Data").join("thoddriver")
    })
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut visuals = egui::Visuals::light();
        visuals.panel_fill = Color32::WHITE;
        visuals.window_fill = Color32::WHITE;
        visuals.selection.bg_fill = ACCENT;
        cc.egui_ctx.set_visuals(visuals);
        let (tx, rx) = channel();
        Self { state: State::Idle, tx, rx, candidates: Vec::new(), installed_count: 0, logs: Vec::new(), backup: true, restore_point: true, inf_folder: String::new(), reboot: false, source: SourceChoice::Both }
    }

    /// Пишет сообщение и в окно журнала, и в диагностический файл.
    fn note(&mut self, message: impl Into<String>) {
        let message = message.into();
        logging::log(&message);
        self.logs.push(message);
    }

    fn scan(&mut self) {
        self.state = State::Scanning; self.candidates.clear();
        self.note(format!("Поиск обновлений: {}.", self.source.label()));
        let source = self.source;
        let tx = self.tx.clone();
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

    fn install(&mut self) {
        let selected: Vec<Item> = self.candidates.iter().filter(|driver| driver.selected).cloned().collect();
        if selected.is_empty() { return; }
        let ids: Vec<String> = selected.iter().filter(|driver| driver.origin == Origin::WindowsUpdate).map(|driver| driver.id.clone()).collect();
        let updates: Vec<booster::DriverUpdate> = selected.iter().filter_map(|driver| driver.update.clone()).collect();
        self.state = State::Installing; self.note("Установка запущена с правами администратора.".to_owned());
        let tx = self.tx.clone(); let backup = self.backup; let restore_point = self.restore_point; let data_dir = data_dir();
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
        let folder = self.inf_folder.trim().to_owned(); if folder.is_empty() { return; }
        self.state = State::Installing; self.note(format!("Установка из папки с INF: {folder}"));
        let tx = self.tx.clone();
        thread::spawn(move || { match drivers::install_inf_folder(&folder) { Ok(output) => { let _ = tx.send(Message::Log(output)); let _ = tx.send(Message::Finished { reboot: false }); }, Err(error) => { let _ = tx.send(Message::Failed(format!("Установка INF: {error}"))); } } });
    }

    fn poll(&mut self) {
        while let Ok(message) = self.rx.try_recv() { match message {
            Message::Scan { drivers, installed } => { self.installed_count = installed; self.note(format!("Найдено обновлений: {}", drivers.len())); self.candidates = drivers; self.state = State::Ready; }
            Message::Log(message) => self.note(message),
            Message::Finished { reboot } => { self.reboot = reboot; self.state = State::Done; self.note("Операция завершена.".to_owned()); }
            Message::Failed(error) => { self.note(format!("Ошибка: {error}")); self.state = State::Ready; }
        }}
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll();
        let busy = matches!(self.state, State::Scanning | State::Installing);
        if busy { ctx.request_repaint_after(std::time::Duration::from_millis(100)); }
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| { ui.vertical(|ui| {
                ui.label(RichText::new("Драйверы").size(28.0).strong());
                let status = match self.state { State::Idle => "Проверьте обновления драйверов.", State::Scanning => "Идёт поиск доступных драйверов…", State::Ready if self.candidates.is_empty() => "Подходящих обновлений не найдено.", State::Ready => "Выберите обновления для установки.", State::Installing => "Скачивание и установка драйверов…", State::Done if self.reboot => "Готово. Требуется перезагрузка Windows.", State::Done => "Готово." };
                ui.label(RichText::new(status).color(MUTED));
            }); ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| { if ui.add_enabled(!busy, egui::Button::new("Проверить обновления").fill(ACCENT).min_size(Vec2::new(180.0, 36.0))).clicked() { self.scan(); } }); });
            ui.add_space(18.0); ui.separator(); ui.add_space(8.0);
            ui.add_enabled_ui(!busy, |ui| { ui.horizontal(|ui| { ui.label("Источник:"); ui.selectable_value(&mut self.source, SourceChoice::Both, "Оба"); ui.selectable_value(&mut self.source, SourceChoice::Booster, "Driver Booster"); ui.selectable_value(&mut self.source, SourceChoice::WindowsUpdate, "Windows Update"); }); });
            ui.add_space(4.0);
            ui.horizontal(|ui| { ui.checkbox(&mut self.restore_point, "Создать точку восстановления"); ui.checkbox(&mut self.backup, "Сохранить резервную копию"); if ui.button("Выбрать все").clicked() { self.candidates.iter_mut().for_each(|driver| driver.selected = true); } if ui.button("Снять выбор").clicked() { self.candidates.iter_mut().for_each(|driver| driver.selected = false); } });
            ui.add_space(8.0);
            egui::ScrollArea::vertical().max_height(290.0).show(ui, |ui| {
                if self.candidates.is_empty() { ui.vertical_centered(|ui| { ui.add_space(64.0); ui.label(RichText::new("После проверки здесь появятся обновления драйверов.").color(MUTED)); }); }
                for driver in &mut self.candidates { ui.group(|ui| { ui.set_min_width(ui.available_width()); ui.horizontal(|ui| { ui.checkbox(&mut driver.selected, ""); ui.vertical(|ui| { ui.label(RichText::new(&driver.title).strong()); ui.label(RichText::new(driver.meta()).color(MUTED)); }); }); }); ui.add_space(4.0); }
            });
            ui.separator(); ui.add_space(8.0);
            ui.horizontal(|ui| { ui.label("Папка с INF:"); ui.add_sized([270.0, 26.0], egui::TextEdit::singleline(&mut self.inf_folder).hint_text("C:\\Drivers")); if ui.add_enabled(!busy && !self.inf_folder.trim().is_empty(), egui::Button::new("Установить из папки")).clicked() { self.install_folder(); } });
            ui.add_space(8.0); let selected = self.candidates.iter().filter(|driver| driver.selected).count(); ui.horizontal(|ui| { ui.label(RichText::new(format!("Установлено драйверов: {}", self.installed_count)).color(MUTED)); ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| { if ui.add_enabled(!busy && selected > 0, egui::Button::new(format!("Установить выбранное ({selected})")).fill(ACCENT).min_size(Vec2::new(210.0, 36.0))).clicked() { self.install(); } }); });
            ui.add_space(8.0);
            if let Some(path) = logging::path() {
                ui.horizontal(|ui| { ui.label(RichText::new(format!("Диагностический журнал: {}", path.display())).small().color(MUTED)); if ui.button("Открыть журнал").clicked() { logging::reveal(true); } if ui.button("Открыть папку").clicked() { logging::reveal(false); } });
            }
            egui::CollapsingHeader::new("Журнал операции").default_open(true).show(ui, |ui| { egui::ScrollArea::vertical().max_height(130.0).show(ui, |ui| { for line in &self.logs { ui.label(RichText::new(line).monospace()); } }); });
        });
    }
}

fn icon() -> Arc<egui::IconData> {
    let size = 32; let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size { for x in 0..size { let pixel = (y * size + x) * 4; let inside = x > 6 && x < 26 && y > 5 && y < 27; let color = if inside { [54, 118, 232, 255] } else { [242, 246, 252, 255] }; rgba[pixel..pixel + 4].copy_from_slice(&color); } }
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
                        logging::log(format!(
                            "Диагностика: {} | {} → {} | {} | {}",
                            update.dev_id, update.current_version, update.new_version, update.release_date, update.download_url
                        ));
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
    let options = eframe::NativeOptions { viewport: egui::ViewportBuilder::default().with_title("ThodDriver").with_inner_size([900.0, 640.0]).with_min_inner_size([720.0, 520.0]).with_icon(icon()), ..Default::default() };
    eframe::run_native("ThodDriver", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
