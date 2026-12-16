#![cfg_attr(not(test), windows_subsystem = "windows")]

use anyhow::{ensure, Context as _, Result};
use eframe::egui::{self, Color32, RichText, Vec2};
use liwo::{
    bootstrap::{self, Bundle, Outcome, Progress},
    desktop, game_setup,
    location::{self, Location},
    pack,
};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
        Arc,
    },
    time::{Duration, Instant},
};

const COMPACT: Vec2 = Vec2::new(366., 57.);
const WITH_DETAILS: Vec2 = Vec2::new(366., 190.);
const FOLDER_WINDOW: Vec2 = Vec2::new(420., 156.);
const ACCENT: Color32 = Color32::from_rgb(108, 225, 176);
const EMBEDDED_LAUNCHER: Option<Bundle<'static>> =
    include!(concat!(env!("OUT_DIR"), "/embedded_liwo.rs"));

use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST},
    UI::WindowsAndMessaging::{GetWindowRect, IsIconic, SetWindowPos, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER},
};

fn centered_origin(screen: RECT, width: i32, height: i32) -> (i32, i32) {
    (screen.left + (screen.right - screen.left - width).max(0) / 2,
     screen.top + (screen.bottom - screen.top - height).max(0) / 2)
}

// Both rectangles use native screen coordinates, including the frame and DPI scaling.
fn center_on_resize(hwnd: HWND, last: &mut Option<(i32,i32)>) {
    unsafe {
        let mut rect = RECT::default();
        if hwnd.0 == 0 || IsIconic(hwnd).as_bool() || !GetWindowRect(hwnd, &mut rect).as_bool() { return; }
        let size = (rect.right - rect.left, rect.bottom - rect.top);
        if *last == Some(size) || size.0 <= 0 || size.1 <= 0 { return; }
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if !GetMonitorInfoW(monitor, &mut info).as_bool() { return; }
        let (x,y) = centered_origin(info.rcMonitor, size.0, size.1);
        if (rect.left,rect.top) == (x,y) || SetWindowPos(hwnd, HWND(0), x,y,0,0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE).as_bool() {
            *last = Some(size);
        }
    }
}

#[test]
fn secondary_monitor_can_have_negative_coordinates() {
    let screen = RECT { left: -1920, top: -100, right: 0, bottom: 980 };
    assert_eq!(centered_origin(screen, 366, 190), (-1143, 345));
}

#[test]
fn native_window_centered_after_each_resize() {
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP};
    unsafe {
        let hwnd = CreateWindowExW(Default::default(), windows::core::w!("STATIC"), windows::core::w!(""), WS_POPUP, 0,0,420,156,None,None,None,None);
        assert_ne!(hwnd.0,0);
        let mut last = None;
        for (w,h) in [(420,156),(366,57),(366,190),(366,57),(549,285)] {
            assert!(SetWindowPos(hwnd, HWND(0),0,0,w,h,SWP_NOZORDER | SWP_NOACTIVATE).as_bool());
            center_on_resize(hwnd, &mut last);
            let mut r = RECT::default();
            assert!(GetWindowRect(hwnd,&mut r).as_bool());
            let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            assert!(GetMonitorInfoW(MonitorFromWindow(hwnd,MONITOR_DEFAULTTONEAREST),&mut info).as_bool());
            let m=info.rcMonitor;
            assert!((r.left+r.right-m.left-m.right).abs() <= 1);
            assert!((r.top+r.bottom-m.top-m.bottom).abs() <= 1);
        }
        let _ = DestroyWindow(hwnd);
    }
}

enum Event {
    Incident(serde_json::Value), Upload(bool),
    Progress(Progress),
    Moved(PathBuf),
    Finished(Result<Outcome>),
}

struct App {
    centered_size: Option<(i32,i32)>,
    profile: PathBuf,
    location: Option<Location>,
    selected: Option<PathBuf>,
    found: Vec<PathBuf>,
    desktop_shortcut: bool,
    setup_icon: Option<egui::TextureHandle>,
    relocate_to: Option<PathBuf>,
    setup_error: Option<String>,
    message: String,
    detail: String,
    show_details: bool,
    progress: Option<f32>,
    incident:Option<serde_json::Value>,agree:bool,
    error: bool,
    can_skip: bool,
    installed: bool,
    close_at: Option<Instant>,
    receiver: Option<Receiver<Event>>,
    local_only: Arc<AtomicBool>,
}

impl App {
    fn start(&mut self, ctx: &egui::Context) {
        liwo::session::updater_start();
        let (tx, rx) = mpsc::channel();
        self.receiver = Some(rx);
        self.local_only = Arc::new(AtomicBool::new(false));
        self.error = false;
        self.close_at = None;
        self.can_skip = true;
        self.installed =
            self.relocate_to.is_none() && game_setup::installed_for_play(&self.profile);
        self.message = if self.relocate_to.is_some() {
            "Переношу сборку LiWo"
        } else {
            "Проверяю обновления"
        }
        .into();
        self.detail.clear();
        if self.show_details {
            self.show_details = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(COMPACT));
        }
        self.progress = None;
        let (mut profile, local_only, ctx) =
            (self.profile.clone(), self.local_only.clone(), ctx.clone());
        let location = self.location.clone();
        let destination = self.relocate_to.clone();
        std::thread::spawn(move || {
            let mut paint=std::time::Instant::now()-std::time::Duration::from_secs(1);
            let mut progress = |phase| {
                if matches!(&phase, Progress::Game{fraction,..}|Progress::Downloading{fraction,..} if *fraction>0. && *fraction<1.) && paint.elapsed().as_millis()<100 {return;}
                paint=std::time::Instant::now();
                let _ = tx.send(Event::Progress(phase));
                ctx.request_repaint();
            };
            let result = (|| {
                let exe = std::env::current_exe()?;
                let program_layout = liwo::paths::inno_program_installation(&exe);
                if program_layout {
                    location::check_program_data(
                        exe.parent().context("Папка LiWoUpdater")?,
                        destination.as_deref().unwrap_or(&profile),
                    )?;
                }
                if let Some(target) = destination {
                    location
                        .as_ref()
                        .context("Нет управляемого пути установки")?
                        .relocate(&profile, &target, &local_only, |fraction| {
                            progress(Progress::Game {
                                message: "Переношу установку LiWo".into(),
                                fraction,
                                installed: false,
                            });
                        })?;
                    profile = target;
                    let _ = tx.send(Event::Moved(profile.clone()));
                }
                let entry = if let Some(location) = &location {
                    let preference = location.current()?;
                    ensure!(
                        preference.directory == profile,
                        "Папка сборки изменилась. Откройте LiWoUpdater заново"
                    );
                    let entry = if program_layout {
                        exe
                    } else {
                        location.install_updater(&profile, &exe)?
                    };
                    if preference.desktop_shortcut {
                        if let Err(error) = desktop::install_shortcut(&entry) {
                            let _ = liwo::common::write(
                                &profile.join("shortcut-error.log"),
                                format!("{error:#}").as_bytes(),
                            );
                        }
                    }
                    Some(entry)
                } else {
                    None
                };
                bootstrap::run(
                    &profile,
                    EMBEDDED_LAUNCHER,
                    entry.as_deref(),
                    &local_only,
                    progress,
                )
            })();
            if let Err(ref err)=result {
                if !err.to_string().to_lowercase().contains("отмен"){
                    if let Some(mut s)=liwo::session::updater_failed(&profile){
                        liwo::telemetry::detect(&mut s,&format!("{err:?}"));s.store(&profile);
                        let _=tx.send(Event::Incident(liwo::telemetry::payload(&s)));
                    }
                }
            }
            let _ = tx.send(Event::Finished(result));
            ctx.request_repaint();
        });
    }

    fn setup_location(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        let (Some(location), Some(selected)) = (&self.location, &mut self.selected) else {
            return;
        };
        let muted = Color32::from_rgb(161, 179, 194);
        ui.spacing_mut().item_spacing = Vec2::new(8., 5.);
        ui.visuals_mut().override_text_color = Some(Color32::from_rgb(227, 236, 244));
        ui.horizontal(|ui| {
            if let Some(icon) = &self.setup_icon {
                ui.image((icon.id(), Vec2::splat(22.)));
            }
            ui.label(RichText::new(if self.found.contains(selected) { "Сборка найдена" } else { "Папка сборки" }).size(17.).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.link(RichText::new("По умолчанию").color(ACCENT)).clicked() {
                    match location.download_folder(&self.profile, &location.default) {
                        Ok(path) => { *selected = path; self.setup_error = None; }
                        Err(e) => self.setup_error = Some(format!("{e:#}")),
                    }
                }
                if self.found.len() > 1 || (!self.found.is_empty() && !self.found.contains(selected)) {
                    if ui.link("Найденные").on_hover_text("Следующая найденная папка LiWo").clicked() {
                        let idx = self.found.iter().position(|p| p == selected).map_or(0, |i| (i+1) % self.found.len());
                        *selected = self.found[idx].clone();
                        self.setup_error = None;
                    }
                }
            });
        });
        let path = selected.display().to_string();
        let short = if path.chars().count() > 42 {
            format!("{}…{}", path.chars().take(12).collect::<String>(),
                path.chars().skip(path.chars().count()-27).collect::<String>())
        } else { path.clone() };
        egui::Frame::new()
            .fill(Color32::from_rgb(23, 37, 51))
            .corner_radius(5.)
            .inner_margin(egui::Margin::symmetric(7, 4))
            .show(ui, |ui| {
                ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 24.),
                    egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new("Обзор…").min_size(Vec2::new(68.,24.))
                        .fill(Color32::from_rgb(47, 66, 83))).clicked() {
                        match desktop::choose_path(
                            desktop::window_handle(frame),
                            true,
                            "Папка сборки LiWo",
                        ) {
                            Ok(Some(target)) => {
                                match location.download_folder(&self.profile, &target) {
                                    Ok(target) => {
                                        if location.existing(&target) && !self.found.contains(&target) {
                                            self.found.push(target.clone());
                                        }
                                        *selected = target;
                                        self.setup_error = None;
                                    }
                                    Err(error) => self.setup_error = Some(format!("{error:#}")),
                                }
                            }
                            Ok(None) => {}
                            Err(error) => self.setup_error = Some(format!("{error:#}")),
                        }
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(&short).truncate())
                            .on_hover_text(&path);
                    });
                });
            });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.desktop_shortcut, "Ярлык на рабочем столе");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(bytes) = location::available_bytes(selected) {
                    ui.label(RichText::new(format!("Свободно {:.1} ГБ", bytes as f64 / 1024_f64.powi(3))).size(12.).color(muted));
                }
            });
        });
        if let Some(error) = &self.setup_error {
            ui.add(
                egui::Label::new(RichText::new(error).size(12.).color(Color32::LIGHT_RED))
                    .truncate(),
            )
            .on_hover_text(error);
        }
        if self.setup_error.is_none() && !selected.exists() {
            ui.label(RichText::new("Папка создастся при скачивании").size(12.).color(muted));
        }
        let mut start = false;
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
            ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 32.), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let download = egui::Button::new(
                    RichText::new(if self.found.contains(selected) { "Использовать" } else { "Скачать" }).size(15.).strong().color(Color32::from_rgb(13, 21, 31)),
                )
                .min_size(Vec2::new(138., 32.)).corner_radius(5.).fill(ACCENT);
                if ui
                    .add_enabled(self.setup_error.is_none(), download)
                    .clicked()
                {
                    match location.select(&self.profile, selected, self.desktop_shortcut) {
                        Ok(()) => {
                            self.profile = selected.clone();
                            self.setup_error = None;
                            start = true;
                        }
                        Err(error) => self.setup_error = Some(format!("{error:#}")),
                    }
                }
                if ui.add(egui::Button::new(RichText::new("Отмена").color(muted)).frame(false).min_size(Vec2::new(74., 30.))).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        });
        if start {
            self.selected = None;
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Decorations(false));
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Title("LiWo Updater".into()));
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::InnerSize(COMPACT));
            self.start(ui.ctx());
        }
    }

    fn skip(&mut self) {
        self.local_only.store(true, Ordering::Relaxed);
        self.can_skip = false;
        self.progress = None;
        self.message = if self.relocate_to.is_some() {
            "Отменяю перенос"
        } else if self.installed {
            "Открываю установленную версию"
        } else {
            "Отменяю подготовку"
        }
        .into();
    }

    fn events(&mut self) {
        loop {
            let Some(receiver) = &self.receiver else {
                break;
            };
            let event = match receiver.try_recv() {
                Ok(event) => event,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.receiver = None;
                    self.can_skip = false;
                    self.error = true;
                    self.message = "Проверка обновления завершилась с ошибкой".into();
                    break;
                }
            };
            match event {
                Event::Moved(profile) => {
                    self.profile = profile;
                    self.relocate_to = None;
                    self.installed = game_setup::installed_for_play(&self.profile);
                }
                Event::Progress(Progress::Checking) => {
                    if !self.local_only.load(Ordering::Relaxed) {
                        self.message = "Проверяю лаунчер и сборку…".into();
                        self.progress = None;
                    }
                }
                Event::Progress(Progress::Downloading { version, fraction }) => {
                    if !self.local_only.load(Ordering::Relaxed) {
                        self.message = version;
                        self.progress = Some(fraction);
                    }
                }
                Event::Progress(Progress::Game {
                    message,
                    fraction,
                    installed,
                }) => {
                    if !self.local_only.load(Ordering::Relaxed) {
                        self.installed = installed;
                        self.message = message;
                        self.progress = (fraction > 0.).then_some(fraction);
                    }
                }
                Event::Progress(Progress::Launching { version, fallback }) => {
                    self.can_skip = false;
                    self.progress = None;
                    self.message = if fallback {
                        format!("Возвращаю рабочую версию LiWo {version}")
                    } else {
                        format!("Открываю LiWo {version}")
                    };
                }
                Event::Incident(p)=>{self.incident=Some(p);self.agree=false;}
                Event::Upload(ok)=>{self.receiver=None;self.message=if ok{"Отчёт принят. Установка прервана"}else{"Не удалось отправить отчёт"}.into();}
                Event::Finished(result) => {
                    self.receiver = None;
                    self.can_skip = false;
                    self.progress = None;
                    match result {
                        Ok(Outcome::AlreadyRunning) => {
                            self.message = "LiWo или проверка обновлений уже запущены".into();
                            self.close_at = Some(Instant::now() + Duration::from_secs(2));
                        }
                        Ok(Outcome::Started { version, fallback }) => {
                            self.message = if fallback {
                                format!("Восстановлена рабочая версия LiWo {version}")
                            } else {
                                format!("LiWo {version} открыт")
                            };
                            self.close_at = Some(Instant::now());
                        }
                        Err(error) => {
                            self.error = true;
                            self.message = if self.relocate_to.is_some() {
                                "Перенос не завершён"
                            } else {
                                "Подготовка не завершена"
                            }
                            .into();
                            self.detail = format!("{error:#}");
                        }
                    }
                }
            }
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        center_on_resize(desktop::window_handle(frame), &mut self.centered_size);
        self.events();
        if self.incident.is_some() && self.error {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(500.,500.)));
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.heading("Ошибка обновления LiWo");
                ui.label("Отправить один отчёт, чтобы помочь исправить сбой?");
                ui.separator();
                ui.label(liwo::telemetry::PRIVACY);
                ui.label(liwo::telemetry::EXTRA);ui.label(liwo::telemetry::EXCLUDED);
                ui.small(liwo::telemetry::RETENTION);
                if let Some(p)=&self.incident{
                    egui::ScrollArea::vertical().max_height(66.).show(ui,|ui|{
                        ui.label(liwo::telemetry::summary(p));
                    });
                }
                ui.checkbox(&mut self.agree,"Согласен отправить только этот отчёт");
                ui.horizontal(|ui|{
                    let cancel=ui.button("Не отправлять").clicked()||ctx.input(|i|i.key_pressed(egui::Key::Escape));
                    let send=ui.add_enabled(self.agree,egui::Button::new("Отправить")).clicked();
                    if cancel||send{
                        let body=self.incident.take().unwrap();self.agree=false;
                        self.show_details=true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(WITH_DETAILS));
                        if send && !cancel{
                            let (tx,rx)=mpsc::channel();self.receiver=Some(rx);
                            self.message="Отправляю отчёт…".into();
                            let ctx=ctx.clone();
                            std::thread::spawn(move||{let _=tx.send(Event::Upload(liwo::telemetry::send(&body)));ctx.request_repaint();});
                        }
                    }
                });
            });
            return;
        }
        if let Some(deadline) = self.close_at {
            if let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
                ctx.request_repaint_after(remaining);
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        let close_requested = ctx.input(|input| input.viewport().close_requested());
        let escape =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if self.receiver.is_some() {
            if close_requested {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            if (close_requested || escape) && self.can_skip {
                self.skip();
            }
        } else if escape {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(13, 21, 31))
                    .inner_margin(egui::Margin::symmetric(10, 7)),
            )
            .show(ctx, |ui| {
                if self.selected.is_some() {
                    self.setup_location(ui, frame);
                    return;
                }
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), 24.),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        if self.can_skip {
                            let (label, hint) = if self.installed {
                                ("Пропустить", "Запустить без обновления")
                            } else {
                                ("Отмена", "Отменить подготовку")
                            };
                            if ui.button(label).on_hover_text(hint).clicked() {
                                self.skip();
                            }
                        } else if self.error {
                            if ui.button("Повторить").clicked() {
                                self.start(ctx);
                            }
                            if !self.detail.is_empty()
                                && ui
                                    .link(if self.show_details {
                                        "Скрыть"
                                    } else {
                                        "Детали"
                                    })
                                    .clicked()
                            {
                                self.show_details = !self.show_details;
                                let size = if self.show_details {
                                    WITH_DETAILS
                                } else {
                                    COMPACT
                                };
                                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
                            }
                        }
                        if let Some(fraction) = self.progress {
                            ui.label(
                                RichText::new(format!("{:.0}%", fraction * 100.)).color(ACCENT),
                            );
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let status = ui.add_sized(
                                [ui.available_width(), 24.],
                                egui::Label::new(&self.message)
                                    .truncate()
                                    .sense(egui::Sense::drag()),
                            );
                            if status.drag_started_by(egui::PointerButton::Primary) {
                                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                            }
                        });
                    },
                );
                ui.add_space(4.);
                let (track, _) = ui
                    .allocate_exact_size(Vec2::new(ui.available_width(), 3.), egui::Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(track, 1., Color32::from_rgb(38, 51, 66));
                if let Some(fraction) = self.progress {
                    let fill = egui::Rect::from_min_size(
                        track.min,
                        Vec2::new(track.width() * fraction, track.height()),
                    );
                    painter.rect_filled(fill, 1., ACCENT);
                } else if self.receiver.is_some() {
                    let time = ctx.input(|input| input.time);
                    let cycle = (time * 1.5).rem_euclid(2.) as f32;
                    let x = track.left() + (track.width() * 0.76) * (1. - (cycle - 1.).abs());
                    let fill = egui::Rect::from_min_size(
                        egui::pos2(x, track.top()),
                        Vec2::new(track.width() * 0.24, track.height()),
                    );
                    painter.rect_filled(fill, 1., ACCENT);
                    ctx.request_repaint_after(Duration::from_millis(33));
                }
                if self.show_details {
                    ui.add_space(6.);
                    egui::ScrollArea::vertical()
                        .max_height(125.)
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(&self.detail)
                                    .size(12.)
                                    .color(Color32::from_rgb(200, 203, 207)),
                            );
                        });
                }
            });
    }
}

fn first_download_folder(profile: &std::path::Path, managed: bool, moving: bool) -> Option<PathBuf> {
    (managed && !moving && pack::current(profile).is_none()).then(|| profile.to_owned())
}

#[test]
fn ask_before_download_only_for_fresh_managed_profile() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    assert_eq!(first_download_folder(path, true, false).as_deref(), Some(path));
    assert!(first_download_folder(path, false, false).is_none());
    assert!(first_download_folder(path, true, true).is_none());
    let defaults: serde_json::Value = serde_json::from_str(include_str!("../../assets/defaults.json")).unwrap();
    let state = serde_json::json!({"release":defaults["bootstrap"],"files":{}});
    std::fs::write(path.join("installed.json"), state.to_string()).unwrap();
    assert!(first_download_folder(path, true, false).is_none());
}

fn main() -> Result<()> {
    liwo::session::begin();
    let inno_preview = liwo::paths::uses_inno_preview();
    if std::env::args_os().any(|arg| arg == "--register-inno-installation") {
        let exe = std::env::current_exe()?;
        let directory = exe.parent().context("Папка LiWoUpdater")?;
        let desktop_shortcut = std::env::args_os().any(|arg| arg == "--desktop-shortcut");
        let location = Location::from_local_app_data()?;
        if liwo::paths::inno_program_installation(&exe) {
            location.register_inno_program(directory, desktop_shortcut)?;
        } else {
            location.register_inno(directory, desktop_shortcut)?;
        }
        if desktop_shortcut {
            if let Err(error) = desktop::install_shortcut(&exe) {
                liwo::common::write(
                    &location.current()?.directory.join("shortcut-error.log"),
                    format!("{error:#}").as_bytes(),
                )?;
            }
        }
        return Ok(());
    }
    if let Some(pid) = liwo::paths::after_pid() {
        liwo::paths::wait_for_exit(pid);
    }
    let profile_override = std::env::args_os()
        .skip_while(|arg| arg != "--profile")
        .nth(1);
    let location = profile_override
        .is_none()
        .then(Location::from_local_app_data)
        .transpose()?;
    let relocate_to = std::env::args_os()
        .skip_while(|arg| arg != "--move-to")
        .nth(1)
        .map(PathBuf::from);
    let (profile, desktop_shortcut) = match &location {
        Some(location) => {
            let preference = location.current()?;
            (preference.directory, preference.desktop_shortcut)
        }
        None => (
            std::path::absolute(PathBuf::from(profile_override.unwrap()))?,
            false,
        ),
    };
    let mut selected = first_download_folder(&profile, location.is_some() && !inno_preview, relocate_to.is_some());
    let found = if selected.is_some() {
        let exe = std::env::current_exe()?;
        location.as_ref().unwrap().discover(exe.parent())
    } else { Vec::new() };
    if let Some(first) = found.first() { selected = Some(first.clone()); }
    if let (Some(loc), Some(path)) = (&location, &selected) {
        if let Ok(folder) = loc.download_folder(&profile, path) { selected = Some(folder); }
    }
    let icon = image::load_from_memory(include_bytes!("../../assets/launcher.ico"))?.into_rgba8();
    let setup_pixels = selected.as_ref().map(|_| {
        egui::ColorImage::from_rgba_unmultiplied(
            [icon.width() as usize, icon.height() as usize],
            icon.as_raw(),
        )
    });
    let options = eframe::NativeOptions {
        centered: true,
        persist_window: false,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(if selected.is_some() {
                FOLDER_WINDOW
            } else {
                COMPACT
            })
            .with_title("LiWo Updater")
            .with_decorations(selected.is_some())
            .with_resizable(false)
            .with_icon(egui::IconData {
                width: icon.width(),
                height: icon.height(),
                rgba: icon.into_raw(),
            }),
        ..Default::default()
    };
    eframe::run_native(
        "LiWo Updater",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            let mut app = App {
                centered_size: None,
                profile,
                location,
                selected,
                found,
                setup_icon: setup_pixels.map(|pixels| {
                    cc.egui_ctx
                        .load_texture("folder-icon", pixels, egui::TextureOptions::LINEAR)
                }),
                desktop_shortcut,
                relocate_to,
                setup_error: None,
                message: String::new(),
                detail: String::new(),
                show_details: false,
                progress: None,
                incident:None,agree:false,
                error: false,
                can_skip: false,
                installed: false,
                close_at: None,
                receiver: None,
                local_only: Arc::new(AtomicBool::new(false)),
            };
            if app.selected.is_none() {
                app.start(&cc.egui_ctx);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| anyhow::anyhow!("{error}"))
}
