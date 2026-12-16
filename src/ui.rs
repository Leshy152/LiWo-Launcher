use crate::{
    art::Icon, auth, common::*, desktop, game, links, pack, season, settings, updater,
};
use chrono::{Datelike, Local};
use eframe::egui::{self, Align, Color32, Context, Frame, Layout, Margin, RichText, Ui, Vec2};

use serde_json::{json, Value};
use settings::{Lights, Settings};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
        Arc, OnceLock,
    },
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

const BG: Color32 = Color32::from_rgb(16, 24, 26);
const CARD: Color32 = Color32::from_rgb(24, 35, 37);
const BORDER: Color32 = Color32::from_rgb(46, 65, 70);
const ACCENT: Color32 = Color32::from_rgb(68, 235, 187);
const TEXT: Color32 = Color32::from_rgb(237, 248, 245);
const MUTED: Color32 = Color32::from_rgb(167, 194, 193);
const SELECTED: Color32 = Color32::from_rgb(27, 70, 65);
const MINT_BUTTON: Color32 = Color32::from_rgb(108, 225, 176);

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Home,
    Releases,
    Rules,
    Links,
    Settings,
}
#[derive(Clone, Copy, PartialEq)]
enum Section {
    Play,
    Files,
    Graphics,
    Experimental,
    Theme,
    Diagnostics,
}
#[derive(Clone, Copy)]
enum Confirm {
    EnableReports,
    SendReport,
    FastModels,
    Performance,
    Reinstall,
    Optimize,
    Reset,
    ReinstallLauncher,
    Import,
    UpdatePack,
    StopGame,
    MoveInstallation,
    Uninstall,
}
#[derive(Default)]
struct Status {
    label: String,
    count: String,
    blocked: bool,
    notice: Option<Notice>,
    published: Option<(String,String)>,
}
struct Notice {
    reason: String,
    progress: Option<f64>,
    deadline: Option<Instant>,
}
impl Notice {
    fn title(&self, now: Instant) -> String {
        let clock = self.deadline.map(|end| {
            let t = end.saturating_duration_since(now).as_secs_f64().ceil() as u64;
            format!("{:02}:{:02}:{:02}",t/3600,t/60%60,t%60)
        });
        if let Some(percent) = self.progress {
            let mut line = format!("Прогрузка {percent:.1}%");
            if let Some(c) = clock { line.push_str(&format!("  ·  ≈ {c}")); }
            line
        } else {
            clock.map_or("До завершения работ".into(), |c| format!("Осталось {c}"))
        }
    }
    fn show(&self, ui: &mut Ui) {
        let w = (ui.available_width()-4.).clamp(0.,300.);
        if w < 40. {return;}
        let (r, response) = ui.allocate_exact_size(Vec2::new(w,34.),egui::Sense::hover());
        let title=self.title(Instant::now());
        let color=if self.progress.is_some() {ACCENT} else {Color32::from_rgb(255,195,112)};
        let p=ui.painter_at(r);
        for (line,size,y,tint) in [(&title,14.,8.,color),(&self.reason,13.,25.,TEXT)] {
            let mut job=egui::text::LayoutJob::simple_singleline(line.clone(),egui::FontId::proportional(size),tint);
            job.wrap.max_width=w-4.;
            job.wrap.max_rows=1;
            job.wrap.break_anywhere=true;
            let g=p.layout_job(job);
            p.galley(egui::pos2(r.center().x-g.size().x/2.,r.top()+y-g.size().y/2.),g,tint);
        }
        response.on_hover_text(format!("{title}\n{}",self.reason));
        if self.deadline.is_some() {ui.ctx().request_repaint_after(Duration::from_millis(500));}
    }
}
enum Event {
    Sent(bool),
    Progress(String, f32),
    Completed(Value,bool),
    Work(Result<(), String>),
    Pack(Result<Value, String>),
    Launcher(Result<Option<Value>, String>),
    Server(Status),
    Icons,
    Stream(usize, Option<bool>),
    Restart(PathBuf),
}
pub struct LiWo {
    root: PathBuf,
    ready: Option<PathBuf>,
    page: Page,
    section: Section,
    prefs: Settings,
    password: String,
    remembered: bool,
    cube: Option<egui::TextureHandle>,
    winter_cube: Option<egui::TextureHandle>,
    banners: [egui::TextureHandle; 2],
    glow: egui::TextureHandle,
    icons: [Option<egui::TextureHandle>; 5],
    icon_versions: [Option<std::time::SystemTime>; 5],
    streams: [Option<bool>; 2],
    last_streams: [Option<bool>; 2],
    status: Status,
    footer: String,
    progress: f32,
    boot: Instant,
    active: bool,
    checking: bool,
    patch_check: bool,
    installing_update: bool,
    patch: Option<Value>,
    check_result: String,
    patch_result: String,
    release: Option<Value>,
    next: Option<Value>,
    history: Value,
    group: usize,
    selected: String,
    next_status: Instant,
    next_patch: Instant,
    last_signal: Option<(String,String)>,
    next_streams: Instant,
    next_icons: Instant,
    memory_cap: u32,
    error_tab:bool,  consent:bool, sending:bool, payload:Option<Value>,
    next_diagnostics: Instant,
    sessions:Vec<liwo::session::Session>,
    log_stamp:u64,
    session_page:usize,
    opened_recorded:bool,
    save_theme_after: Option<Instant>,
    cancel: Arc<AtomicBool>,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    salute: Option<(i32, Instant)>,
    last_winter: Option<bool>,
    rendered_winter_year: Option<i32>,
    seasonal_restart: Option<Instant>,
    restarting: bool,
    preview: bool,
    use_default_shortcuts: bool,
    managed_update: bool,
    inno_program_layout: bool,
    rule_tab: usize,
    command_tab: usize,
    #[cfg(unix)] owner: (),
    #[cfg(windows)] owner: windows::Win32::Foundation::HWND,
    import_options: bool,
    import_shaders: bool,
    update_staging: bool,
    patch_ready: bool,
    auto_paused: bool,
    stop_game: Option<Arc<AtomicBool>>,
    game_started: bool,
    remove_personal: bool,
    removal_path: PathBuf,
    import_path: String,
    move_target: Option<PathBuf>,
    confirm: Option<Confirm>,
    graphics_plan: Option<crate::graphics::Plan>,
}
fn tex(ctx: &Context, id: &str, img: image::DynamicImage) -> egui::TextureHandle {
    let rgba = img.into_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    ctx.load_texture(
        id,
        egui::ColorImage::from_rgba_unmultiplied(size, &rgba),
        egui::TextureOptions::LINEAR,
    )
}
fn card(ui: &mut Ui, padding: i8, body: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(ui.visuals().window_fill)
        .stroke(ui.visuals().window_stroke)
        .corner_radius(9)
        .inner_margin(Margin::same(padding))
        .show(ui, body);
}
fn action(ui: &mut Ui, label: &str, selected: bool) -> bool {
    ui.add(
        egui::Button::new(RichText::new(label).size(15.))
            .fill(if selected {
                ui.visuals().selection.bg_fill
            } else {
                Color32::TRANSPARENT
            })
            .stroke(egui::Stroke::NONE)
            .corner_radius(7)
            .min_size(Vec2::new(48., 34.)),
    )
    .clicked()
}
fn bold() -> egui::FontFamily {
    egui::FontFamily::Name("LiWo Bold".into())
}
fn heading(text: &str, size: f32) -> RichText {
    RichText::new(text).size(size).family(bold()).strong()
}
fn slider_style(ui: &mut Ui) {
    let style = ui.style_mut();
    style.spacing.interact_size.y = 24.;
    style.spacing.slider_rail_height = 8.;
    let visuals = &mut style.visuals;
    visuals.slider_trailing_fill = true;
    visuals.handle_shape = egui::style::HandleShape::Rect { aspect_ratio: 0.74 };
    visuals.selection.bg_fill = Color32::from_rgb(31, 77, 67);
    for (widget, fill) in [
        (&mut visuals.widgets.inactive, Color32::from_rgb(29, 45, 67)),
        (&mut visuals.widgets.hovered, Color32::from_rgb(43, 61, 82)),
        (&mut visuals.widgets.active, Color32::from_rgb(52, 73, 94)),
    ] {
        widget.bg_fill = fill;
        widget.fg_stroke = egui::Stroke::new(1_f32, Color32::from_rgb(166, 184, 203));
        widget.corner_radius = 2.into();
        widget.expansion = 0.;
    }
}
fn garland_mode_picker(ui: &mut Ui, mode: &mut Lights) -> egui::Response {
    const MODES: [(Lights, &str); 6] = [
        (Lights::Steady, "Постоянный свет"),
        (Lights::Twinkle, "Мерцание"),
        (Lights::Wave, "Волна"),
        (Lights::Fade, "Плавное затухание"),
        (Lights::Sequential, "По очереди"),
        (Lights::Combined, "Комбинированный"),
    ];
    let mut selected = MODES.iter().position(|(item, _)| *item == *mode).unwrap();
    let response = ui
        .scope(|ui| {
            ui.visuals_mut().selection.bg_fill = Color32::from_rgb(31, 77, 67);
            ui.horizontal(|ui| {
                ui.label("Режим");
                egui::ComboBox::from_id_salt("garland-mode")
                    .width(166.)
                    .height(224.)
                    .show_index(ui, &mut selected, MODES.len(), |index| MODES[index].1)
            })
            .inner
        })
        .inner;
    *mode = MODES[selected].0;
    response
}
fn reference_button(ui: &Ui, title: &str, fill: Color32, bordered: bool) -> egui::Button<'static> {
    egui::Button::new(RichText::new(title.to_owned()).size(13.))
        .fill(fill)
        .stroke(if bordered {
            ui.visuals().window_stroke
        } else {
            egui::Stroke::NONE
        })
        .corner_radius(2)
        .min_size(Vec2::new(0., 29.))
}
fn windows_fonts(ctx: &Context) {
    let mut fonts = egui::FontDefinitions::default();
    let windows = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()))
        .join("Fonts");
    let pair=if cfg!(windows){["segoeui.ttf","segoeuib.ttf"]}else if cfg!(target_os="macos"){["/System/Library/Fonts/Supplemental/Arial.ttf","/System/Library/Fonts/Supplemental/Arial Bold.ttf"]}else{["/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf","/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"]};
    for (file,name) in pair.into_iter().zip(["LiWo UI","LiWo Bold"]) {
        if let Ok(bytes) = fs::read(windows.join(file)) {
            fonts
                .font_data
                .insert(name.into(), egui::FontData::from_owned(bytes).into());
        }
    }
    if fonts.font_data.contains_key("LiWo UI") {
        fonts
            .families
            .get_mut(&egui::FontFamily::Proportional)
            .unwrap()
            .insert(0, "LiWo UI".into());
    }
    for name in ["LiWo Bold"] {
        let mut fallbacks = fonts.families[&egui::FontFamily::Proportional].clone();
        if fonts.font_data.contains_key(name) {
            fallbacks.insert(0, name.into());
        }
        fonts
            .families
            .insert(egui::FontFamily::Name(name.into()), fallbacks);
    }
    ctx.set_fonts(fonts);
}
fn nav_action(ui: &mut Ui, icon: Icon, caption: &str, selected: bool, border: bool) -> bool {
    let mut text = egui::text::LayoutJob::default();
    text.append(
        caption,
        21.,
        egui::TextFormat::simple(egui::FontId::proportional(15.), TEXT),
    );
    let response = ui.add(
        egui::Button::new(text)
            .fill(if selected {
                ui.visuals().selection.bg_fill
            } else {
                Color32::TRANSPARENT
            })
            .stroke(if border || selected {
                ui.visuals().window_stroke
            } else {
                egui::Stroke::NONE
            })
            .corner_radius(8)
            .min_size(Vec2::new(48., 34.)),
    );
    crate::art::icon(
        ui.painter(),
        egui::pos2(response.rect.left() + 7., response.rect.center().y - 8.),
        icon,
        TEXT,
    );
    response.clicked()
}
fn palette(ctx: &Context, winter: bool) {
    let (bg, card, border, selected, field) = if winter {
        (
            Color32::from_rgb(13, 20, 32),
            Color32::from_rgb(19, 31, 48),
            Color32::from_rgb(51, 77, 105),
            Color32::from_rgb(34, 51, 72),
            Color32::from_rgb(13, 25, 41),
        )
    } else {
        (BG, CARD, BORDER, SELECTED, Color32::from_rgb(17, 34, 39))
    };
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = bg;
    visuals.window_fill = card;
    visuals.window_stroke = egui::Stroke::new(1_f32, border);
    visuals.extreme_bg_color = field;
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = selected;
    visuals.widgets.inactive.bg_fill = selected;
    visuals.widgets.inactive.weak_bg_fill = field;
    visuals.widgets.inactive.bg_stroke = visuals.window_stroke;
    visuals.widgets.hovered.bg_fill = selected;
    visuals.widgets.active.bg_fill = selected;
    ctx.set_visuals(visuals);
}
fn header(winter: bool) -> Color32 {
    if winter {
        Color32::from_rgb(16, 25, 40)
    } else {
        BG
    }
}
fn external(ui: &Ui, url: &str) {
    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
}
fn launch_folder(path: &Path) -> anyhow::Result<()> {
    fs::create_dir_all(path)?;
    Command::new(if cfg!(target_os="macos") {"open"}else if cfg!(windows){"explorer.exe"}else{"xdg-open"}).arg(path).spawn()?;
    Ok(())
}
fn version_of(release: Option<&Value>) -> &str {
    release.and_then(|v| v["version"].as_str()).unwrap_or("—")
}
fn fit_notes(notes: &str, n: usize) -> String {
    let mut prefix: String = notes.chars().take(n).collect();
    if notes.chars().count() > n {
        prefix.push('…');
    }
    prefix
}
fn memory_cap() -> u32 {
    desktop::physical_gib().unwrap_or_else(|| {
        let (total, _) = crate::repair::memory();
        if total == 0 {
            16
        } else {
            ((total + (1 << 29)) >> 30).max(2) as u32
        }
    })
}
impl LiWo {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        root: PathBuf,
        ready: Option<PathBuf>,
        mut prefs: Settings,
        preview: bool,
        use_default_shortcuts: bool,
        managed_update: bool,
    ) -> Self {
        let ctx = &cc.egui_ctx;
        windows_fonts(ctx);
        palette(ctx, false);
        ctx.style_mut(|s| {
            s.spacing.item_spacing = Vec2::new(8., 8.);
            s.spacing.button_padding = Vec2::new(8., 5.);
            s.text_styles
                .insert(egui::TextStyle::Body, egui::FontId::proportional(14.));
            s.text_styles
                .insert(egui::TextStyle::Button, egui::FontId::proportional(14.));
        });
        let cube = crate::art::cube_image(include_bytes!("../assets/liwo-cube.png"), false)
            .ok()
            .map(|i| tex(ctx, "cube", i));
        let winter_cube =
            crate::art::cube_image(include_bytes!("../assets/liwo-cube-winter.png"), true)
                .ok()
                .map(|i| tex(ctx, "winter-cube", i));
        let memory_cap = memory_cap();
        prefs.ram = prefs.ram.min(memory_cap);
        let release = pack::current(&root).map(|r| r["release"].clone());
        let mut history: Value =
            serde_json::from_str(include_str!("../assets/previous-releases.json")).unwrap();
        history["launcher"]["1.4.34"] = json!({"notes":"Восстановленный LiWo на Rust. Исправлен запуск NeoForge в профилях Windows с кириллицей. Современное и новогоднее оформления."});
        history["launcher"]["1.4.35"] = json!({"notes":"Уточнено оформление по LiWo 1.4.33, восстановлены диагностика и команды. Добавлены проверка целостности при запуске, управление обновлениями, переустановка и сброс."});
        history["launcher"]["1.4.36"] = json!({"notes":"Доработаны зимний баннер, заголовок Windows, команды и ползунки. У гирлянды шесть режимов. Снижена нагрузка от перерисовки и обращения к диску."});
        history["launcher"]["1.4.37"] = json!({"notes":"Исправлена подготовка пути к NeoForge. Известная конфликтующая версия MoreCulling отключается до запуска и не возвращается при восстановлении сборки. В диагностике указывается причина сбоя."});
        history["launcher"]["1.4.38"] = json!({"notes":"Режим гирлянды выбирается в выпадающем списке. В режиме «По очереди» соседние лампы плавно меняются яркостью. В настройках снега и гирлянды виден ползунок интенсивности."});
        history["launcher"]["1.4.66"]=json!({"notes":"LiWo автоматически проверяет обновления при открытии и каждые 5 минут. Новая сборка устанавливается прямо в лаунчере после выхода из игры."});
        if MSIX_BUILD {history["launcher"]["1.4.65"]=json!({"notes":"LiWo проверяет сборку и открывает официальный Minecraft Launcher. При первом запуске создайте установку LiWo по инструкции на главной."});}
        history["launcher"]["1.4.64"]=json!({"notes":"Проверка цифровой подписи сборки и модов перед запуском. Если добавлен сторонний JAR, перенесите его из папки mods."});
        history["launcher"]["1.4.63"]=json!({"notes":"Единый интерфейс для Windows, Linux и macOS. В Windows сохранено обновление через LiWoUpdater."});
        history["launcher"]["1.4.39"] = json!({"notes":"Значки окна и ярлыки Windows следуют за оформлением. 1 марта лаунчер возвращается в современную тему и перезапускается после текущих операций. Салют запускается в новогоднюю ночь и при первом открытии 1 января."});
        history["launcher"]["1.4.40"] = json!({"notes":"Сервер Light of the World автоматически появляется первым в сохранённом списке Minecraft. Остальные серверы и их настройки сохраняются."});
        history["launcher"]["1.4.41"] = json!({"notes":"Зимний значок LiWo показывает снежный куб на прозрачном фоне. Значок применяется в окне и ярлыках Windows."});
        history["launcher"]["1.4.42"] = json!({"notes":"Добавлен отдельный LiWoUpdater с проверкой подписи и возвратом к рабочей версии при сбое запуска."});
        history["launcher"]["1.4.43"] = json!({"notes":"Компактный LiWoUpdater устанавливает сборку, Minecraft, NeoForge и Java. После подготовки он открывает вход, кнопку «Играть» и настройки."});
        history["launcher"]["1.4.44"] = json!({"notes":"Окно LiWoUpdater уменьшено до одной строки и тонкой шкалы. Каналы лаунчера и сборки проверяются одновременно, а полная проверка готовой установки выполняется по кнопке «Играть»."});
        history["launcher"]["1.4.45"] = json!({"notes":"LiWoUpdater распространяется одним EXE и распаковывает лаунчер в профиль. У окна обновлятора нет заголовка и системных кнопок. Окно перетаскивается за строку статуса, а Esc отменяет подготовку или закрывает окно после ошибки."});
        history["launcher"]["1.4.46"] = json!({"notes":"Мастер первой установки выбирает папку и создаёт ярлык LiWo. Папку можно сменить в настройках с переносом сборки и файлов игрока. Мастер проверяет конфликты с другими установками."});
        history["launcher"]["1.4.47"] = json!({"notes":"Добавлен отдельный пробный установщик Inno Setup. Выбранная папка передаётся обновлятору, а ярлык LiWo Launcher открывает установленную тестовую копию."});
        history["launcher"]["1.4.48"] = json!({"notes": if MSIX_BUILD {
            "Тестовый пакет LiWo в формате MSIX. Сборка Minecraft устанавливается в отдельный профиль по кнопке."
        } else {
            "Inno Setup предлагает папку Program Files для программы. Сборка и миры хранятся в профиле игрока. Мастер показывает сохранённую папку программы при повторном запуске."
        }});
        history["launcher"]["1.4.62"] = json!({"notes":"Настройки → Экспериментальные. Добавлен LiWo Performance 0.3.0 для плавной загрузки мира и механизмов Create. Здесь же доступны быстрая загрузка моделей и рекомендации по графике с откатом. Оба эксперимента выключены по умолчанию. В диагностике можно скопировать сеанс, открыть таблицу CSV и добровольно включить отправку сводок. Для каждой ошибки LiWo спрашивает разрешение отдельно."});
        history["launcher"]["1.4.61"] = json!({"notes":"Настройки → Игра и загрузка → Высокий приоритет Minecraft. По умолчанию включён. Фактический приоритет процесса отображается в диагностике запуска. «Быстрая загрузка моделей» ModernFix доступна отдельно и по умолчанию выключена. Перед включением появится предупреждение о возможных паузах и ошибках отображения."});
        history["launcher"]["1.4.59"] = json!({"notes":"Секундомер в диагностике. История открытий LiWo и запусков Minecraft, время загрузки сборки, обновления, подготовки игры и общий итог."});
        history["launcher"]["1.4.58"] = json!({"notes":"Удаление сборки и лаунчера из настроек. Миры и скриншоты сохраняются по умолчанию. Загрузка с VDS и резервная докачка с GitHub. Исправлена история изменений, версии можно листать стрелками."});
        history["launcher"]["1.4.57"] = json!({"notes":"Загрузки с VDS и резервная докачка с GitHub. Уведомления после публикации, установка изменений, параллельная проверка файлов, скорость и оставшееся время."});
        history["launcher"]["1.4.56"] = json!({"notes":"Уведомления по публикации, параллельная установка, ускоренная проверка ресурсов, докачка со скоростью и оценкой времени."});
        history["launcher"]["1.4.55"] = json!({"notes":"Лаунчер проверяет обновления каждые 5 минут. Кнопка «Обновить» открывает LiWoUpdater после выхода из игры."});
        history["launcher"]["1.4.54"] = json!({"notes":"Таймер и причина техработ в верхней панели. Прогресс глобальной и сезонной обработки мира рядом с онлайном."});
        history["launcher"]["1.4.53"] = json!({"notes":"Повтор защищённого подключения при сетевых сбоях. Лаунчер сообщает об отказе во входе и убирает отклонённый сохранённый пароль."});
        history["launcher"]["1.4.52"] = json!({"notes":"Вернулись «Обновления», «Правила», «Ссылки», «Папка сборки» и блок «Последние правки» на главной. Автообновление работает через LiWoUpdater."});
        history["launcher"]["1.4.51"] = json!({"notes":"Повторная проверка обновлений при временном сбое сети. Поиск существующей сборки при первом запуске."});
        history["launcher"]["1.4.50"] = json!({"notes":"Автоматическое обновление LiWo с glg-studio.com. Проверка подписи выпуска и возврат к рабочей версии при ошибке."});
        history["launcher"]["1.4.49"] = json!({"notes":"Запуск через LiWoUpdater. Выбор папки до загрузки и перенос из настроек. Сервер liwo.glg-studio.com."});
        let mut next = None;
        if let Ok(bundled) = serde_json::from_str::<Value>(include_str!("../assets/pack-136.json"))
        {
            if (!managed_update || MSIX_BUILD) && pack::trusted(&bundled).is_ok() {
                next = Some(bundled);
            }
        }
        if let Some(installed)=&release { if next.as_ref().is_none_or(|v|version(version_of(Some(v))).ok()<version(version_of(Some(installed))).ok()){next=Some(installed.clone());} }
        let (tx, rx) = mpsc::channel();
        let now = Instant::now();
        let mut app = Self {
            root,
            ready,
            page: Page::Home,
            section: Section::Play,
            prefs,
            password: String::new(),
            remembered: false,
            cube,
            winter_cube,
            banners: [
                crate::art::banner_texture(ctx, false),
                crate::art::banner_texture(ctx, true),
            ],
            glow: crate::art::glow_texture(ctx),
            icons: Default::default(),
            icon_versions: Default::default(),
            streams: [None; 2],
            last_streams: [None; 2],
            status: Status {
                label: "Проверяю…".into(),
                count: String::new(),
                ..Default::default()
            },
            footer: format!("LiWo · {}",if cfg!(windows){"Windows"}else if cfg!(target_os="macos"){"macOS"}else{"Linux"}),
            progress: 0.,
            boot: now,
            active: false,
            checking: false,
            patch_check: false,
            installing_update: false,
            patch: None,
            check_result: if managed_update {"Ожидание публикации".into()} else {"Проверяю выпуск сборки…".into()},
            patch_result: if cfg!(feature="cross-preview") {"Предварительная версия".into()}else if cfg!(unix) {"Лаунчер обновляется вручную".into()}else if MSIX_BUILD {
                "Обновления лаунчера устанавливает Microsoft Store".into()
            } else if managed_update {
                "Ожидание публикации".into()
            } else {
                "Проверяю выпуск LiWo…".into()
            },
            release,
            next,
            history,
            group: 0,
            selected: String::new(),
            next_status: now,
            next_patch: if MSIX_BUILD { now + Duration::from_secs(300) } else { now },
            last_signal: None,
            next_streams: now,
            next_icons: now,
            memory_cap,
            error_tab:false, consent:false, sending:false, payload:None,
            next_diagnostics: now,
            sessions:vec![],log_stamp:0,session_page:0,opened_recorded:false,
            save_theme_after: None,
            cancel: Arc::new(AtomicBool::new(false)),
            tx,
            rx,
            salute: None,
            import_path: std::env::var("APPDATA")
                .ok()
                .map(|p| format!("{p}\\.minecraft"))
                .unwrap_or_default(),
            move_target: None,
            confirm: None,
            graphics_plan: None,
            last_winter: None,
            rendered_winter_year: None,
            seasonal_restart: None,
            restarting: false,
            preview,
            use_default_shortcuts,
            managed_update,
            inno_program_layout: managed_update
                && crate::paths::updater_exe()
                    .is_some_and(|exe| crate::paths::inno_program_installation(&exe)),
            rule_tab: 0,
            command_tab: 0,
            owner: desktop::window_handle(cc),
            import_options: true,
            import_shaders: true,
            update_staging: false,
            patch_ready: false,
            auto_paused: managed_update && std::env::args_os().any(|a| a == "--skip-auto-update"),
            stop_game: None,
            game_started: false,
            remove_personal:false,
            removal_path:PathBuf::new(),
        };
        app.icons(ctx);
        app.refresh_remembered();
        if !cfg!(feature="preview-capture") && MSIX_BUILD { app.check_pack(ctx); }
        app
    }
    fn remember_release(&mut self, r: &Value) {
        if let Some(v) = r["version"].as_str() {
            if self.history["pack"].get(v).is_none() {
                self.history["pack"][v] =
                    json!({"notes":r["notes"],"url":r["url"],"size":r["size"]});
            }
        }
    }
    fn icons(&mut self, ctx: &Context) {
        let dir = self.root.join("favicons/liwo");
        for (i, entry) in self.icons.iter_mut().enumerate() {
            let file = if i < 3 {
                format!("site-{i}.image")
            } else {
                format!("{}.image", links::STREAMERS[i - 3])
            };
            let path = dir.join(&file);
            let version = path
                .metadata()
                .and_then(|metadata| metadata.modified())
                .ok();
            if version == self.icon_versions[i] && (version.is_some() || !path.is_file()) {
                continue;
            }
            if let Some(image) = links::load_icon(&path) {
                *entry = Some(tex(ctx, &file, image));
                self.icon_versions[i] = version;
            }
        }
    }
    fn server(&self) -> String {
        // Old pack manifests still advertise the retired address.
        SERVER.into()
    }
    fn refresh_remembered(&mut self) {
        self.remembered =
            auth::remembered(&self.root, &self.prefs.nickname, &self.server()).is_some();
    }
    fn check_pack(&mut self, ctx: &Context) {
        if self.checking {
            return;
        }
        self.checking = true;
        self.check_result = "Проверяю выпуск сборки…".into();
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Event::Pack(pack::latest().map_err(|e| format!("{e:#}"))));
            ctx.request_repaint();
        });
    }
    fn check_launcher(&mut self, ctx: &Context) {
        if cfg!(feature="cross-preview") || !cfg!(windows) || MSIX_BUILD || self.patch_check || (!self.managed_update && self.patch.is_some()) {
            return;
        }
        self.patch_check = true;
        self.patch_result = "Проверяю выпуск LiWo…".into();
        let (root, tx, ctx) = (self.root.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Event::Launcher(
                updater::check(&root).map_err(|e| format!("{e:#}")),
            ));
            ctx.request_repaint();
        });
    }
    fn publication_check(&mut self, ctx:&Context) {
        if self.checking || self.patch_check || MSIX_BUILD {return;}
        self.checking=true;
        self.patch_check=true;
        self.next_patch=Instant::now()+Duration::from_secs(300);
        self.patch_result="Проверяю лаунчер и сборку…".into();
        self.check_result=self.patch_result.clone();
        let (root,tx,ctx)=(self.root.clone(),self.tx.clone(),ctx.clone());
        std::thread::spawn(move||{
            let (launcher,pack)=match updater::published() {
                Ok((l,p))=>(if cfg!(windows){updater::pending(&root,l).map_err(|e|e.to_string())}else{Ok(None)},Ok(p)),
                Err(e)=>(Err(e.to_string()),Err(e.to_string()))
            };
            let _=tx.send(Event::Launcher(launcher));
            let _=tx.send(Event::Pack(pack));
            ctx.request_repaint();
        });
    }
    fn on_status(&mut self,s:Status,ctx:&Context) {
        // Status is only a wake-up signal. It must never replace a signed offer.
        if self.managed_update && !MSIX_BUILD && !self.checking && !self.patch_check {
            if let Some((l,p))=&s.published {
                let newer=version(l).ok()>version(VERSION).ok() || version(p).ok()>version(version_of(self.release.as_ref())).ok();
                if newer && s.published!=self.last_signal {
                    self.last_signal=s.published.clone();
                    self.publication_check(ctx);
                }
            }
        }
        self.status=s;
    }
    fn timers(&mut self, ctx: &Context) {
        let now = Instant::now();
        if now >= self.next_patch && !self.checking && !self.patch_check {
            self.next_patch=now+Duration::from_secs(300);
            if self.managed_update && !MSIX_BUILD {
                self.publication_check(ctx);
            } else {
                self.check_pack(ctx);
                self.check_launcher(ctx);
            }
        }
        if now >= self.next_status {
            self.next_status = now + Duration::from_secs(12);
            let (address, tx, ctx) = (self.server(), self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(Event::Server(server_status(&address)));
                ctx.request_repaint();
            });
        }
        if now >= self.next_icons {
            self.next_icons = now + Duration::from_secs(3600);
            let (root, tx, ctx) = (self.root.clone(), self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                links::refresh_sites(&root);
                let _ = tx.send(Event::Icons);
                ctx.request_repaint();
            });
        }
        if now >= self.next_streams {
            self.next_streams = now + Duration::from_secs(40);
            for (i, name) in links::STREAMERS.iter().enumerate() {
                let (prev, root, tx, ctx) = (
                    self.last_streams[i],
                    self.root.clone(),
                    self.tx.clone(),
                    ctx.clone(),
                );
                std::thread::spawn(move || {
                    let _ = tx.send(Event::Stream(i, links::streamer(&root, name, prev).ok()));
                    ctx.request_repaint();
                });
            }
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }
    fn handle(&mut self, ctx: &Context) {
        while let Ok(item) = self.rx.try_recv() {
            match item {
                Event::Progress(label, p) => {
                    self.game_started |=
                        self.stop_game.is_some() && label == "Minecraft запускается";
                    if label == game::LOGIN_REJECTED { self.refresh_remembered(); }
                    self.footer = label;
                    self.progress = p;
                }
                Event::Sent(ok)=>{self.sending=false;self.footer=if ok{"Отчёт принят сайтом"}else{"Сайт не подтвердил приём отчёта"}.into();}
                Event::Completed(body,eligible)=>{
                    if self.stop_game.as_ref().is_some_and(|f|!f.load(Ordering::Relaxed)) && !self.cancel.load(Ordering::Relaxed) {
                        if body["error"]!="OK" {
                            self.consent=false; self.payload=Some(body);self.confirm=Some(Confirm::SendReport);
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                        }else if eligible && self.prefs.anonymous_diagnostics {
                            std::thread::spawn(move||{let _=liwo::telemetry::send(&body);});
                        }
                    }
                }
                Event::Work(result) => {
                    self.next_diagnostics = Instant::now();
                    let stopped = self
                        .stop_game
                        .as_ref()
                        .is_some_and(|flag| flag.load(Ordering::Relaxed));
                    self.active = false;
                    self.stop_game = None;
                    self.game_started = false;
                    if self.update_staging {
                        self.update_staging = false;
                        self.patch_ready = result.is_ok();
                        if result.is_err() {
                            self.auto_paused = true;
                        }
                    }
                    if self.installing_update {
                        self.installing_update = false;
                        if result.is_err() {
                            self.auto_paused = true;
                            self.check_result = "Обновление не завершено. Нажмите «Обновить», чтобы повторить.".into();
                        } else {
                            self.check_result = "Сборка обновлена".into();
                        }
                    }
                    self.progress = 0.;
                    let previous = version_of(self.release.as_ref()).to_owned();
                    self.release = pack::current(&self.root).map(|r| r["release"].clone());
                    let next = version_of(self.release.as_ref());
                    self.footer = result.err().unwrap_or_else(|| {
                        if stopped {
                            "Minecraft остановлен".into()
                        } else if self.prefs.notify_modpack_updates && next != previous {
                            format!("Установлена сборка {next}")
                        } else {
                            "Готово".into()
                        }
                    });
                    self.refresh_remembered();
                }
                Event::Pack(result) => {
                    self.checking = false;
                    match result {
                        Ok(r) => {
                            self.remember_release(&r);
                            self.next = Some(r);
                            self.check_result = if self.can_install() {
                                "Доступна сборка для установки"
                            } else {
                                "Установлена актуальная версия"
                            }
                            .into();
                        }
                        Err(e) => {
                            self.check_result =
                                "Не удалось проверить сборку. Проверку можно повторить.".into();
                            self.next_patch=Instant::now()+Duration::from_secs(60);
                            if !self.active { self.footer = self.check_result.clone(); }
                            let _ = write(&self.root.join("liwo-pack-check.log"), e.as_bytes());
                        }
                    }
                }
                Event::Launcher(result) => {
                    self.patch_check = false;
                    match result {
                        Ok(Some(m)) => {
                            self.patch_result = format!(
                                "Доступна версия LiWo {}",
                                m["version"].as_str().unwrap_or("")
                            );
                            if !self.managed_update && self.prefs.notify_launcher_updates {
                                self.footer = self.patch_result.clone();
                            }
                            self.patch = Some(m);
                        }
                        Ok(None) => { self.patch = None; self.patch_result = "Установлена актуальная версия".into(); },
                        Err(e) => {
                            self.patch_result = "Канал обновлений недоступен".into();
                            self.next_patch=Instant::now()+Duration::from_secs(60);
                            let _ = write(&self.root.join("liwo-update-error.log"), e.as_bytes());
                        }
                    }
                }
                Event::Restart(exe) => {
                    self.active = false;
                    self.restart_from(ctx, Ok(exe));
                }
                Event::Server(s) => self.on_status(s,ctx),
                Event::Icons => self.icons(ctx),
                Event::Stream(i, v) => {
                    self.streams[i] = v;
                    if v.is_some() {
                        self.last_streams[i] = v;
                    }
                    self.icons(ctx);
                }
            }
        }
    }
    fn job(
        &mut self,
        ctx: &Context,
        label: &str,
        job: impl FnOnce(PathBuf, &mut dyn FnMut(&str, f32) -> anyhow::Result<()>) -> anyhow::Result<()>
            + Send
            + 'static,
    ) {
        if self.active {
            return;
        }
        self.active = true;
        self.footer = label.into();
        self.progress = 0.;
        self.cancel = Arc::new(AtomicBool::new(false));
        let (root, tx, ctx, cancel) = (
            self.root.clone(),
            self.tx.clone(),
            ctx.clone(),
            self.cancel.clone(),
        );
        std::thread::spawn(move || {
            let mut last = Instant::now() - Duration::from_secs(1);
            let mut progress = |message: &str, p: f32| -> anyhow::Result<()> {
                anyhow::ensure!(!cancel.load(Ordering::Relaxed), "Загрузка отменена");
                if last.elapsed() > Duration::from_millis(70) || p == 0. || p == 1. {
                    let _ = tx.send(Event::Progress(message.into(), p));
                    ctx.request_repaint();
                    last = Instant::now();
                }
                Ok(())
            };
            let result = job(root, &mut progress).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Event::Work(result));
            ctx.request_repaint();
        });
    }
    fn has_update(&self) -> bool {
        self.patch.is_some() || (self.release.is_some() && self.can_install())
    }
    fn maybe_auto_update(&mut self, ctx: &Context) {
        if MSIX_BUILD || self.active || self.game_started || self.restarting || self.auto_paused
            || self.checking || self.patch_check || self.confirm.is_some()
            || self.seasonal_restart.is_some() || self.patch_ready {
            return;
        }
        if self.managed_update && self.can_install() {
            self.install(ctx, self.next.clone().unwrap(), None, false);
        } else if self.patch.is_some() {
            if !self.managed_update || std::env::var_os("LIWO_UPDATE_RETRY_GUARD").as_deref() != Some(std::ffi::OsStr::new(VERSION)) {
                self.start_update(ctx);
            }
        } else if self.release.is_some() && self.can_install() {
            self.start_update(ctx);
        }
    }
    fn start_update(&mut self, ctx: &Context) {
        if self.active || self.game_started || self.restarting || self.confirm.is_some() {
            return;
        }
        self.auto_paused = false;
        if self.managed_update && !MSIX_BUILD {
            if self.can_install() {
                self.install(ctx, self.next.clone().unwrap(), None, false);
            } else if self.patch_ready {
                self.open_updater(ctx);
            } else if let Some(manifest) = self.patch.clone() {
                #[cfg(windows)] {
                    self.update_staging = true;
                    self.job(ctx, "Скачиваю обновление лаунчера", move |root, progress| {
                        liwo::bootstrap::prefetch(&root, &manifest, progress)
                    });
                }
                #[cfg(unix)] let _ = manifest;
            } else {
                self.publication_check(ctx);
            }
            return;
        }
        if self.patch_ready {
            self.restart_from(ctx, std::env::current_exe());
        } else if let Some(manifest) = self.patch.clone() {
            self.update_staging = true;
            self.job(
                ctx,
                "Скачиваю обновление лаунчера",
                move |root, progress| updater::stage(&root, &manifest, progress),
            );
        } else if self.can_install() {
            self.install(ctx, self.next.clone().unwrap(), None, false);
        }
    }
    fn restart_from(&mut self, ctx: &Context, path: std::io::Result<PathBuf>) {
        if self.restarting {
            return;
        }
        if self.save_theme_after.is_some() {
            self.save_prefs();
        }
        let updater = self
            .managed_update
            .then(crate::paths::updater_exe)
            .flatten();
        let through_updater = updater.is_some();
        match updater.map_or(path, Ok).and_then(|path| {
            let mut child = Command::new(path);
            if through_updater {child.arg("--check-published").env("LIWO_UPDATE_RETRY_GUARD", VERSION);}
            if !through_updater || !crate::paths::uses_managed_location() {
                child.arg("--profile").arg(&self.root);
            }
            child.arg("--after").arg(std::process::id().to_string());
            if self.managed_update && !through_updater {
                child.arg("--managed-updater");
            }
            child.spawn()
        }) {
            Ok(_) => {
                self.restarting = true;
                self.seasonal_restart = None;
                self.patch_ready = false;
                self.auto_paused = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(error) => {
                self.auto_paused = true;
                self.footer = format!("Перезапуск LiWo: {error}");
            }
        }
    }
    #[cfg(windows)] fn create_shortcuts(&mut self) {
        self.footer = match desktop::shortcuts(
            &self.root,
            self.preview,
            self.use_default_shortcuts,
            self.last_winter == Some(true),
            true,
        ) {
            Ok(()) => "Ярлыки LiWo созданы на рабочем столе и в меню «Пуск»".into(),
            Err(error) => error.to_string(),
        };
    }
    #[cfg(windows)] fn select_installation(&mut self) {
        let result = (|| -> anyhow::Result<Option<PathBuf>> {
            let location = liwo::location::Location::from_local_app_data()?;
            let current = location.current()?.directory;
            let target = desktop::choose_path(self.owner, true, "Новая папка сборки LiWo")?;
            if let Some(target) = &target {
                location.check_target(&current, target, false)?;
                if self.inno_program_layout {
                    if let Some(updater) = crate::paths::updater_exe() {
                        if let Some(program) = updater.parent() {
                            liwo::location::check_program_data(program, target)?;
                        }
                    }
                }
            }
            Ok(target)
        })();
        match result {
            Ok(Some(target)) => {
                self.move_target = Some(target);
                self.confirm = Some(Confirm::MoveInstallation);
            }
            Ok(None) => {}
            Err(error) => self.footer = format!("{error:#}"),
        }
    }
    fn move_installation(&mut self, ctx: &Context) {
        let (Some(target), Some(updater)) = (self.move_target.take(), crate::paths::updater_exe())
        else {
            return;
        };
        match Command::new(updater)
            .arg("--after")
            .arg(std::process::id().to_string())
            .arg("--move-to")
            .arg(target)
            .spawn()
        {
            Ok(_) => {
                self.restarting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(error) => self.footer = format!("Не удалось начать перенос: {error}"),
        }
    }
    fn can_install(&self) -> bool {

        let Some(next) = self.next.as_ref() else {
            return false;
        };
        self.release.as_ref().is_none_or(|current| {
            version(version_of(Some(next))).ok() > version(version_of(Some(current))).ok()
        })
    }
    fn install(&mut self, ctx: &Context, manifest: Value, file: Option<PathBuf>, fresh: bool) {
        if self.release.as_ref().is_some_and(|v| {
            version(version_of(Some(v))).ok() > version(version_of(Some(&manifest))).ok()
        }) {
            self.footer = "Установленная сборка новее выбранной".into();
            return;
        }
        let limit = self.prefs.download_mbps;
        let first = self.release.is_none();
        self.installing_update = true;
        self.check_result = "Устанавливаю сборку…".into();
        self.job(
            ctx,
            "Подготавливаю сборку",
            move |root, p| {
                pack::install(
                    &root,
                    &manifest,
                    file.as_deref(),
                    !fresh,
                    limit,
                    &mut |s, f| p(s, f),
                )?;
                if MSIX_BUILD {
                    crate::official::prepare(&root,None,&mut |message,fraction|p(message,fraction))?;
                } else if fresh || first {
                    game::repair(&root, p)?;
                }
                Ok(())
            },
        );
    }
    fn outdated_pack(&self) -> bool {
        self.release.as_ref().is_some_and(|r| {
            version(version_of(Some(r))).is_ok_and(|v| v < pack::MIN_PACK)
        })
    }
    fn start(&mut self, ctx: &Context) {
        if self.outdated_pack() {
            self.confirm = Some(Confirm::UpdatePack);
            return;
        }
        if MSIX_BUILD && self.can_install() {
            if let Some(manifest) = self.next.clone() {
                self.install(ctx, manifest, None, false);
            }
            return;
        }
        if MSIX_BUILD {
            if self.release.is_none() { self.check_pack(ctx); return; }
            let fast=self.prefs.fast_models;
            self.job(ctx,"Проверяю сборку",move |root,p|{
                crate::official::prepare(&root,fast,&mut |s,f|p(s,f))?;
                crate::official::open()
            });
            return;
        }
        if !MSIX_BUILD && self.has_update() {
            self.start_update(ctx);
            return;
        }
        if self.release.is_none() {
            if self.managed_update {
                self.footer = "Открой LiWoUpdater, чтобы подготовить Minecraft".into();
            } else if let Some(manifest) = self.next.clone() {
                self.install(ctx, manifest, None, false);
            } else {
                self.check_pack(ctx);
            }
            return;
        }
        if self.status.blocked { return; }
        let server = self.server();
        let mut password = Zeroizing::new(self.password.as_bytes().to_vec());
        self.password.zeroize();
        if password.is_empty() && self.prefs.remember {
            password =
                auth::remembered(&self.root, &self.prefs.nickname, &server).unwrap_or_default();
        }
        if password.is_empty() {
            self.footer = "Введи пароль".into();
            return;
        }
        self.save_prefs();
        let login = game::Login {
            nick: self.prefs.nickname.clone(),
            password,
            remember: cfg!(windows) && self.prefs.remember,
            ram: self.prefs.ram,
            high_priority:self.prefs.high_priority,
            fast_models: self.prefs.fast_models,
            performance_030: self.prefs.performance_030,
            server,
        };
        let stop = Arc::new(AtomicBool::new(false));
        self.stop_game = Some(stop.clone());
        let tx=self.tx.clone();let opted=self.prefs.anonymous_diagnostics;
        self.job(
            ctx,
            "Подготавливаю Minecraft",
            move |root, progress| game::play(|s|{let _=tx.send(Event::Completed(liwo::telemetry::payload(s),opted && liwo::telemetry::eligible(s)));},&root, login, progress, &stop),
        );
    }
    fn save_prefs(&mut self) {
        self.save_theme_after = None;
        if let Err(e) = self.prefs.save(&self.root) {
            self.footer = format!("Не удалось сохранить настройки: {e}");
        }
    }
    fn nav(&mut self, ctx: &Context, winter: bool) -> egui::Rect {
        egui::TopBottomPanel::top("navigation")
            .frame(
                Frame::new()
                    .fill(header(winter))
                    .inner_margin(Margin::symmetric(15, 11)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for (icon, label, page) in [
                        (Icon::Home, "Главная", Page::Home),
                        (Icon::Refresh, "Обновления", Page::Releases),
                        (Icon::File, "Правила", Page::Rules),
                        (Icon::Link, "Ссылки", Page::Links),
                    ] {
                        if nav_action(ui, icon, label, self.page == page, false) {
                            self.page = page;
                        }
                    }
                    if nav_action(ui, Icon::Folder, "Папка сборки", false, false)
                    {
                        if let Err(e) = launch_folder(&self.root.join("game")) {
                            self.footer = e.to_string();
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if nav_action(
                            ui,
                            Icon::Settings,
                            "Настройки",
                            self.page == Page::Settings,
                            true,
                        ) {
                            self.page = Page::Settings;
                        }
                        ui.separator();
                        ui.label(&self.status.label);
                        ui.label(RichText::new("●").small().color(
                            if self.status.blocked || self.status.label == "Офлайн" {
                                Color32::LIGHT_RED
                            } else {
                                ACCENT
                            },
                        ));
                        if !self.status.count.is_empty() {
                            ui.label(&self.status.count);
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(17.), egui::Sense::hover());
                            crate::art::icon(ui.painter(), rect.min, Icon::People, ACCENT);
                        }
                        if let Some(n)=&self.status.notice { n.show(ui); }
                    });
                });
                if winter {
                    ui.add_space(7.);
                }
            })
            .response
            .rect
    }
    fn update_button(&mut self, ui: &mut Ui) {
        let enabled = !self.active && !self.game_started && !self.restarting && self.confirm.is_none() && (!self.checking || self.has_update());
        let button = egui::Button::new(RichText::new("Обновить").strong().color(BG)).fill(ACCENT);
        if ui.add_enabled(enabled, button).on_hover_text("Скачать и установить обновления").clicked() {
            self.start_update(ui.ctx());
        }
    }
    fn open_updater(&mut self, ctx: &Context) {
        if let Some(path) = crate::paths::updater_exe().filter(|p| p.is_file()) {
            self.restart_from(ctx, Ok(path));
        } else {
            self.auto_paused = true;
            self.footer = "LiWoUpdater.exe не найден. Скачайте его с glg-studio.com/launcher".into();
        }
    }
    fn footer(&mut self, ctx: &Context) {
        egui::TopBottomPanel::bottom("footer")
            .frame(
                Frame::new()
                    .fill(ctx.style().visuals.panel_fill)
                    .stroke(egui::Stroke::new(1_f32, BORDER))
                    .inner_margin(Margin::symmetric(24, 16)),
            )
            .show(ctx, |ui| {
                if self.managed_update && !MSIX_BUILD && self.has_update() {
                    ui.horizontal(|ui| {
                        self.update_button(ui);
                        let mut offers = Vec::new();
                        if self.prefs.notify_launcher_updates && self.patch.is_some() {
                            offers.push(format!("LiWo {}",version_of(self.patch.as_ref())));
                        }
                        if self.prefs.notify_modpack_updates && self.can_install() {
                            offers.push(format!("Сборка {}",version_of(self.next.as_ref())));
                        }
                        if !offers.is_empty() {
                            ui.label(RichText::new(offers.join("  ·  ")).color(ACCENT));
                        }
                        if self.game_started { ui.label("Для обновления закройте Minecraft"); }
                    });
                }
                ui.horizontal(|ui| {
                    if self.game_started && ui.button("Остановить Minecraft").clicked() {
                        self.confirm = Some(Confirm::StopGame);
                    }
                    ui.label(RichText::new(fit_notes(&self.footer, 110)).color(MUTED))
                        .on_hover_text(&self.footer);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(format!("LiWo {VERSION}")).color(MUTED));
                        if self.active
                            && (self.installing_update || self.footer.starts_with("Скачиваю"))
                            && ui.button("Отменить загрузку").clicked()
                        {
                            self.auto_paused = true;
                            self.cancel.store(true, Ordering::Relaxed);
                        }
                    });
                });
                if self.active && self.progress > 0. {
                    ui.add(
                        egui::ProgressBar::new(self.progress)
                            .show_percentage()
                            .fill(ACCENT),
                    );
                }
            });
    }
    fn login_card(&mut self, ui: &mut Ui) {
        card(ui, 16, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(340.);
            if MSIX_BUILD {
                ui.heading(heading("Играть через Minecraft Launcher", 21.));
                ui.add_space(7.);
                ui.label("Нужна лицензия Minecraft: Java Edition. Вход в Microsoft и запуск игры — только в официальном лаунчере.");
                ui.add_space(8.);
                ui.horizontal_wrapped(|ui|{
                    if ui.link("Minecraft Launcher").clicked(){external(ui,"https://www.minecraft.net/download");}
                    ui.label("·");
                    if ui.link("Установщик NeoForge 21.1.266").clicked(){external(ui,"https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.266/neoforge-21.1.266-installer.jar");}
                });
                ui.add_space(8.);
                ui.label("1. Войдите в Minecraft Launcher. Запустите Java Edition 1.21.1 один раз и закройте игру и лаунчер.");
                ui.label("2. Установите NeoForge через Install client (нужна Java 21). Скачайте сборку LiWo.");
                ui.label("3. В Minecraft Launcher откройте «Установки» → «Новая установка». Назовите её LiWo, выберите neoforge-21.1.266 и вставьте папку игры.");
                ui.add_space(8.);
                if ui.button("Скопировать папку игры").clicked(){
                    ui.ctx().copy_text(self.root.join("game").display().to_string());
                    self.footer="Путь скопирован. Вставьте его в поле папки игры в установке LiWo.".into();
                }
                ui.label("Выберите LiWo → «Играть» → «Сетевая игра» → Light of the World.");
                ui.add_space(8.);
                let title=if self.can_install(){
                    if self.release.is_some(){"Обновить сборку"}else{"Скачать сборку"}
                }else if self.release.is_none(){"Проверить сборку"}else{"Проверить и открыть Minecraft Launcher"};
                let button=egui::Button::new(RichText::new(title).color(BG)).fill(ACCENT);
                if ui.add_enabled(!self.active,button).clicked(){self.start(ui.ctx());}
                return;
            }
            ui.heading(heading("Вход в игру", 24.));
            ui.add_space(22.);
            let inset = (ui.available_width() * 0.135).clamp(12., 70.) as i8;
            Frame::new()
                .inner_margin(Margin::symmetric(inset, 0))
                .show(ui, |ui| {
                    ui.label("Ник Minecraft");
                    if ui
                        .add_sized(
                            [ui.available_width(), 30.],
                            egui::TextEdit::singleline(&mut self.prefs.nickname).char_limit(16),
                        )
                        .changed()
                    {
                        self.refresh_remembered();
                    }
                    ui.label("Пароль");
                    let password = ui.add_sized(
                        [ui.available_width(), 30.],
                        egui::TextEdit::singleline(&mut self.password)
                            .password(true)
                            .hint_text(if self.remembered {
                                "Пароль сохранён"
                            } else {
                                ""
                            }),
                    );
                    ui.label(
                        RichText::new("Для нового ника сервер создаст аккаунт.")
                            .size(12.)
                            .color(MUTED),
                    );
                    #[cfg(unix)] ui.label(RichText::new("Пароль не сохраняется").color(MUTED));
                    #[cfg(windows)] if ui
                        .checkbox(&mut self.prefs.remember, "Запомнить на 30 дней")
                        .changed()
                    {
                        if !self.prefs.remember {
                            if let Err(e) =
                                auth::forget(&self.root, &self.prefs.nickname, &self.server())
                            {
                                self.footer = e.to_string();
                            }
                            self.remembered = false;
                        }
                        self.save_prefs();
                    }
                    ui.add_space(14.);
                    let title = if !self.managed_update && self.has_update() {
                        "Обновить"
                    } else if self.release.is_some() || self.managed_update {
                        "Играть"
                    } else {
                        "Установить сборку"
                    };
                    let blocked = title == "Играть" && self.status.blocked;
                    let title=if blocked {"Техработы"} else {title};
                    let btn = egui::Button::new("")
                        .fill(if blocked {MUTED} else {ACCENT})
                        .corner_radius(8)
                        .min_size([ui.available_width(), 42.].into());
                    let enter =
                        password.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let response = ui.add_enabled(!self.active && !blocked, btn);
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, !self.active && !blocked, title)
                    });
                    ui.painter().text(
                        response.rect.center(),
                        egui::Align2::CENTER_CENTER,
                        title,
                        egui::FontId::new(19., bold()),
                        BG,
                    );
                    if response.clicked() || (!self.active && !blocked && enter) {
                        self.start(ui.ctx());
                    }
                });
        });
    }
    fn home(&mut self, ui: &mut Ui, now: chrono::DateTime<Local>, winter: bool) {
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 156.), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        egui::Image::new((self.banners[usize::from(winter)].id(), rect.size()))
            .corner_radius(9)
            .paint_at(ui, rect);
        if winter {
            crate::art::forest(&painter, rect);
        }
        painter.rect_stroke(
            rect,
            9,
            ui.visuals().window_stroke,
            egui::StrokeKind::Inside,
        );
        for (offset, caption, size, color) in [
            (7., "LiWo", 45., TEXT),
            (48., "Launcher", 45., TEXT),
            (98., "Light of the World", 17., MUTED),
            (124., "Minecraft 1.21.1 · NeoForge 21.1.266", 14., TEXT),
        ] {
            let drawn = painter.text(
                rect.left_top() + Vec2::new(28., offset),
                egui::Align2::LEFT_TOP,
                caption,
                egui::FontId::new(
                    size,
                    if offset < 120. {
                        bold()
                    } else {
                        egui::FontFamily::Proportional
                    },
                ),
                color,
            );
            if caption == "Launcher" {
                painter.text(
                    egui::pos2(drawn.right() - 1.0, drawn.top()),
                    egui::Align2::LEFT_TOP,
                    ".",
                    egui::FontId::new(45., bold()),
                    ACCENT,
                );
            }
        }
        if let Some(image) = if winter {
            &self.winter_cube
        } else {
            &self.cube
        } {
            let c = if winter {
                rect.left_top() + Vec2::new(rect.width() * 0.81, 75.)
            } else {
                rect.left_top() + Vec2::new(rect.width() * 0.815, 79.)
            };
            let bounds =
                egui::Rect::from_center_size(c, Vec2::splat(if winter { 202. } else { 180. }));
            let pulse = (self.boot.elapsed().as_secs_f32() * 1.35).sin() * 0.5 + 0.5;
            let glow = if winter {
                crate::art::glow(
                    &painter,
                    self.glow.id(),
                    c + Vec2::new(0., 47.),
                    Vec2::new(69., 18.),
                    Color32::from_rgba_unmultiplied(47, 243, 207, (29. + pulse * 55.) as u8),
                );
                0.87 + 0.13 * pulse
            } else {
                1.
            };
            painter.image(
                image.id(),
                bounds,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                Color32::from_gray((glow * 255.0) as u8),
            );
        }
        if winter {
            if let Some(seconds) = season::countdown(now) {
                crate::art::timer(&painter, rect, seconds, bold());
            }
        }
        ui.add_space(9.);
        ui.columns(2, |ui| {
            self.login_card(&mut ui[0]);
            card(&mut ui[1], 16, |ui| {
                ui.set_min_width(ui.available_width());
                ui.set_min_height(340.);
                ui.heading(heading("Последние правки", 24.));
                let pack = if self.managed_update || !self.can_install() { self.release.as_ref().or(self.next.as_ref()) } else { self.next.as_ref() };
                let server_v = latest_version(&self.history["server"]);
                let rows = [
                    (
                        format!("Сборка {}", version_of(pack)),
                        pack.and_then(|m| m["notes"].as_str()).unwrap_or(""),
                    ),
                    (
                        format!("Лаунчер {VERSION}"),
                        self.history["launcher"][VERSION]["notes"]
                            .as_str()
                            .unwrap_or(""),
                    ),
                    (
                        format!("Сервер {server_v}"),
                        self.history["server"][server_v]["notes"]
                            .as_str()
                            .unwrap_or(""),
                    ),
                ];
                for (name, notes) in rows {
                    ui.label(heading(&name, 16.).color(ACCENT));
                    ui.label(fit_notes(notes, 147));
                    ui.separator();
                }
                if ui
                    .link(heading("Все обновления →", 14.).color(ACCENT))
                    .clicked()
                {
                    self.page = Page::Releases;
                }
            });
        });
    }
}

impl LiWo {
    fn releases(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.heading(RichText::new("Обновления").size(28.).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.managed_update {
                    if !MSIX_BUILD {
                        self.update_button(ui);
                        if ui.add_enabled(!self.checking && !self.patch_check, egui::Button::new("Проверить версии")).clicked() {
                            self.publication_check(ui.ctx());
                        }
                    }
                    return;
                }
                let caption = if self.patch.is_some() {
                    "Обновить"
                } else if self.can_install() {
                    if self.release.is_some() {
                        "Обновить"
                    } else {
                        "Установить"
                    }
                } else {
                    "Проверить"
                };
                if ui
                    .add_enabled(!self.active && !self.checking, egui::Button::new(caption))
                    .clicked()
                {
                    if self.patch.is_some() {
                        self.start_update(ui.ctx());
                    } else if self.can_install() {
                        self.install(ui.ctx(), self.next.clone().unwrap(), None, false);
                    } else {
                        self.check_pack(ui.ctx());
                        self.check_launcher(ui.ctx());
                    }
                }
                if !self.checking && ui.small_button("Проверить версии").clicked() {
                    self.check_pack(ui.ctx());
                    self.check_launcher(ui.ctx());
                }
            });
        });
        let latest = latest_version(&self.history["server"]);
        let cards = [
            (
                "Сборка",
                format!(
                    "Установлено  {}\nДоступно  {}\n{}",
                    version_of(self.release.as_ref()),
                    version_of(self.next.as_ref()),
                    self.check_result
                ),
            ),
            (
                "Лаунчер",
                format!("Установлено  {VERSION}\n{}", self.patch_result),
            ),
            (
                "Сервер",
                format!(
                    "Последний выпуск  {latest}\n{}  {}",
                    self.status.label, self.status.count
                ),
            ),
        ];
        ui.columns(3, |ui| {
            for (column, (title, info)) in ui.iter_mut().zip(cards) {
                card(column, 16, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.set_min_height(112.);
                    ui.label(RichText::new(title).size(19.).strong());
                    ui.label(info);
                });
            }
        });
        ui.add_space(14.);
        ui.heading(RichText::new("История изменений").size(23.).strong());
        ui.horizontal(|ui| {
            for (i, tab) in ["Сборка", "Лаунчер", "Сервер"].iter().enumerate() {
                if action(ui, tab, self.group == i) {
                    self.group = i;
                    self.selected.clear();
                }
            }
        });
        let group = ["pack", "launcher", "server"][self.group];
        let Some(records) = self.history[group].as_object() else {
            return;
        };
        let mut versions = records.keys().collect::<Vec<_>>();
        versions.sort_by_key(|v| std::cmp::Reverse(version(v).ok()));
        if versions.is_empty(){ui.label("Пока нет опубликованных изменений.");return;}
        let mut focus=!records.contains_key(&self.selected);
        let mut index=versions.iter().position(|v|**v==self.selected).unwrap_or(0);
        card(ui,14,|ui|{
            ui.set_width(ui.available_width());
            ui.horizontal(|ui|{
                let arrow=|ui:&mut Ui,enabled:bool,label:&str,hint:&str|
                    ui.add_enabled(enabled,egui::Button::new(RichText::new(label).size(19.)).min_size(Vec2::new(36.,30.))).on_hover_text(hint).clicked();
                let (left,right)=ui.input(|i|(i.key_pressed(egui::Key::ArrowLeft),i.key_pressed(egui::Key::ArrowRight)));
                let width=ui.available_width();
                let spacing=ui.spacing().item_spacing.x;
                let back=arrow(ui,index>0,"←","К более новым версиям");
                let rect=ui.allocate_space(Vec2::new((width-72.-2.*spacing).max(64.),46.)).1;
                let forward=arrow(ui,index+1<versions.len(),"→","К более ранним версиям");
                if index>0 && (back || left){index-=1;focus=true;}
                if index+1<versions.len() && (forward || right){index+=1;focus=true;}
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)),|ui|{
                    ui.set_clip_rect(rect.intersect(ui.clip_rect()));
                    egui::ScrollArea::horizontal().id_salt(("release_versions",group)).auto_shrink([false,false]).animated(false).show(ui,|ui|{
                        ui.horizontal(|ui|{
                            for (i,v) in versions.iter().enumerate(){
                                let response=ui.add(egui::Button::new(RichText::new(v.as_str()).color(if i==index{BG}else{TEXT}))
                                    .fill(if i==index{ACCENT}else{Color32::TRANSPARENT}).min_size(Vec2::new(65.,30.)));
                                if response.clicked(){index=i;focus=true;}
                                if i==index && focus {response.scroll_to_me(Some(Align::Center));}
                            }
                        });
                    });
                });
            });
            self.selected=versions[index].clone();
            ui.separator();
            let name=["Сборка","Лаунчер","Сервер"][self.group];
            let record=&records[&self.selected];
            ui.horizontal(|ui|{
                ui.heading(format!("{name} {}",self.selected));
                if let Some(size)=record["size"].as_u64().filter(|s|*s!=0){
                    ui.label(RichText::new(format!("{:.1} МБ",size as f64/1048576.)).color(MUTED));
                }
                ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                    ui.label(RichText::new(format!("{} из {}",index+1,versions.len())).color(MUTED));
                });
            });
            let notes=record["notes"].as_str().map(str::trim).filter(|s|!s.is_empty()).unwrap_or("Для этой архивной версии описание не сохранилось.");
            ui.add(egui::Label::new(notes).wrap());
            if let Some(url)=record["url"].as_str().filter(|s|s.starts_with("https://github.com/Leshy152/States-Server-minecraft-Public/releases/download/")){
                if ui.link("Открыть выпуск ↗").clicked(){
                    let tag=url.split("/download/").nth(1).and_then(|s|s.split('/').next()).unwrap_or("");
                    external(ui,&format!("https://github.com/Leshy152/States-Server-minecraft-Public/releases/tag/{tag}"));
                }
            }
        });
    }
    fn rules(&mut self, ui: &mut Ui) {
        fn tab(ui: &mut Ui, title: &str, selected: bool) -> bool {
            let fill = if selected {
                Color32::from_rgb(31, 77, 67)
            } else {
                Color32::TRANSPARENT
            };
            ui.add(reference_button(ui, title, fill, selected))
                .clicked()
        }
        ui.heading(heading("Справочник сервера", 28.));
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding.x = 4.;
            for (i, title) in ["Правила", "Команды"].into_iter().enumerate() {
                if tab(ui, title, self.rule_tab == i) {
                    self.rule_tab = i;
                }
            }
        });
        ui.add_space(9.);
        if self.rule_tab == 0 {
            static RULES: OnceLock<Value> = OnceLock::new();
            let rules = RULES.get_or_init(|| {
                serde_json::from_str(include_str!("../assets/launcher-rules.json")).unwrap()
            });
            for (key, title) in [("communication", "Общение"), ("server", "Игра на сервере")]
            {
                card(ui, 18, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(heading(title, 19.));
                    for item in rules[key]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        ui.label(format!("•  {item}"));
                    }
                });
            }
        } else {
            static COMMANDS: OnceLock<Value> = OnceLock::new();
            let groups = COMMANDS.get_or_init(|| {
                serde_json::from_str(include_str!("../assets/server-commands.json")).unwrap()
            });
            let labels = ["Основное", "Государства", "Города", "Дипломатия", "Аккаунт"];
            card(ui, 16, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().button_padding.x = 4.;
                ui.horizontal_wrapped(|ui| {
                    for (i, label) in labels.iter().enumerate() {
                        if tab(ui, label, self.command_tab == i) {
                            self.command_tab = i;
                        }
                    }
                });
                ui.add_space(6.);
                for row in groups[labels[self.command_tab]]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    let command = row["command"].as_str().unwrap_or("");
                    ui.horizontal_wrapped(|ui| {
                        let button =
                            reference_button(ui, "Копировать", ui.visuals().extreme_bg_color, true);
                        if ui.add(button).clicked() {
                            ui.ctx().copy_text(command.into());
                            self.footer = "Команда скопирована".into();
                        }
                        ui.label(RichText::new(command).monospace().color(ACCENT));
                        ui.add(
                            egui::Label::new(
                                RichText::new(row["description"].as_str().unwrap_or(""))
                                    .color(MUTED),
                            )
                            .wrap(),
                        );
                    });
                    ui.separator();
                }
            });
        }
    }
    fn links(&self, ui: &mut Ui) {
        ui.heading(heading("Ссылки", 28.));
        ui.add_space(11.);
        ui.columns(3, |ui| {
            for (i, (name, url, _)) in links::SITES.iter().enumerate() {
                card(&mut ui[i], 15, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.set_min_height(31.);
                    ui.horizontal(|ui| {
                        if let Some(icon) = &self.icons[i] {
                            ui.add(
                                egui::Image::new((icon.id(), Vec2::splat(24.))).corner_radius(12),
                            );
                        }
                        if ui
                            .link(
                                RichText::new(format!("{name} ↗"))
                                    .color(Color32::from_rgb(94, 173, 242)),
                            )
                            .clicked()
                        {
                            external(ui, url);
                        }
                    });
                });
            }
        });
        ui.add_space(17.);
        ui.heading(heading("Стримеры", 23.));
        ui.columns(2, |ui| {
            for (i, name) in links::STREAMERS.iter().enumerate() {
                card(&mut ui[i], 15, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        if let Some(icon) = &self.icons[i + 3] {
                            ui.add(
                                egui::Image::new((icon.id(), Vec2::splat(42.))).corner_radius(21),
                            );
                        }
                        ui.vertical(|ui| {
                            ui.label(heading(name, 15.));
                            let (text, color) = match self.streams[i] {
                                Some(true) => ("В эфире", ACCENT),
                                Some(false) => ("Не в эфире", MUTED),
                                None => ("Статус недоступен", MUTED),
                            };
                            ui.label(RichText::new(text).size(12.).color(color));
                        });
                    });
                    let button =
                        ui.add(egui::Button::new("").min_size([ui.available_width(), 30.].into()));
                    button.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Смотреть")
                    });
                    ui.painter().text(
                        button.rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Смотреть ↗",
                        egui::FontId::new(14., bold()),
                        TEXT,
                    );
                    if button.clicked() {
                        external(ui, &format!("https://www.twitch.tv/{name}"));
                    }
                });
            }
        });
    }
    fn settings(&mut self, ui: &mut Ui, period: bool, season_year: i32) {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(218.);
                for (section, icon, label) in [
                    (Section::Play, Icon::Home, "Игра и загрузка"),
                    (Section::Files, Icon::Folder, "Сборка и файлы"),
                    (Section::Graphics, Icon::Monitor, "Графика"),
                    (Section::Experimental, Icon::Sparkles, "Экспериментальные"),
                    (Section::Theme, Icon::Sparkles, "Оформление"),
                    (Section::Diagnostics, Icon::File, "Диагностика запуска"),
                ] {
                    if nav_action(ui, icon, label, self.section == section, false) {
                        self.section = section;
                    }
                }
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.heading(heading(
                    match self.section {
                        Section::Play => "Игра и загрузка",
                        Section::Files => "Сборка и файлы",
                        Section::Graphics => "Графика",
                        Section::Experimental => "Экспериментальные",
                        Section::Theme => "Оформление",
                        Section::Diagnostics => "Диагностика запуска",
                    },
                    28.,
                ));
                ui.add_space(6.);
                match self.section {
                    Section::Play => {
                        card(ui, 16, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.set_min_height(158.);
                            if MSIX_BUILD {
                                ui.label("Оперативная память и параметры Java задаются в Minecraft Launcher в настройках установки LiWo.");
                            } else {
                            ui.label(heading("Память Minecraft, ГБ", 18.));
                            let cap = self.memory_cap;
                            ui.horizontal(|ui| {
                                ui.scope(|ui| {
                                    slider_style(ui);
                                    ui.spacing_mut().slider_width =
                                        (ui.available_width() - 73.).max(100.);
                                    ui.add(
                                        egui::Slider::new(&mut self.prefs.ram, 2..=cap)
                                            .show_value(false),
                                    );
                                });
                                ui.add_sized(
                                    [64., 30.],
                                    egui::DragValue::new(&mut self.prefs.ram).range(2..=cap),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label("2 ГБ");
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(format!("{cap} ГБ"))
                                });
                            });
                            ui.add_space(6.);
                            #[cfg(windows)] ui.checkbox(&mut self.prefs.high_priority,"Высокий приоритет Minecraft")
                                .on_hover_text("Применится при следующем запуске игры. Если другим программам не хватает процессора, снимите галочку для обычного приоритета.");
                            ui.add_space(6.);
                            }
                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.label("Лимит загрузки, МБ/с");
                                ui.add_sized(
                                    [94., 24.],
                                    egui::DragValue::new(&mut self.prefs.download_mbps)
                                        .range(0.0..=1024.0)
                                        .max_decimals(1),
                                );
                                ui.label(RichText::new("0 — без ограничения").color(MUTED));
                            });
                        });
                        ui.add_space(9.);
                        card(ui, 16, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.set_min_height(99.);
                            ui.label(heading("Уведомления об обновлениях", 18.));
                            if !MSIX_BUILD {ui.checkbox(&mut self.prefs.notify_launcher_updates, "Лаунчер");}
                            ui.add_space(5.);
                            ui.checkbox(&mut self.prefs.notify_modpack_updates, "Сборка модов");
                        });
                        ui.add_space(7.);
                        if ui
                            .add(
                                egui::Button::new(RichText::new("Сохранить").size(13.).color(BG))
                                    .fill(MINT_BUTTON)
                                    .min_size(Vec2::new(104., 30.))
                                    .corner_radius(8),
                            )
                            .clicked()
                        {
                            self.save_prefs();
                            self.footer = "Настройки сохранены".into();
                        }
                    }
                    Section::Files => {
                        card(ui, 16, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.label(heading("Файлы сборки", 19.));
                            if ui.button("Открыть папку сборки").clicked() {
                                if let Err(e) = launch_folder(&self.root.join("game")) {
                                    self.footer = e.to_string();
                                }
                            }
                            if self.managed_update {
                                #[cfg(windows)] if !MSIX_BUILD && crate::paths::uses_managed_location() {
                                    let directory = std::env::args_os()
                                        .skip_while(|arg| arg != "--profile")
                                        .nth(1)
                                        .map(PathBuf::from)
                                        .unwrap_or_else(|| self.root.clone());
                                    ui.label(
                                        RichText::new(directory.display().to_string()).color(MUTED),
                                    );
                                    let change_folder = "Сменить папку сборки";
                                    if ui
                                        .add_enabled(!self.active, egui::Button::new(change_folder))
                                        .clicked()
                                    {
                                        self.select_installation();
                                    }
                                }
                                #[cfg(windows)] if !MSIX_BUILD
                                    && crate::paths::updater_exe().is_some()
                                    && ui.button("Создать ярлыки LiWo").clicked()
                                {
                                    self.create_shortcuts();
                                }
                                if ui
                                    .add_enabled(
                                        !self.active,
                                        egui::Button::new("Восстановить заводские настройки"),
                                    )
                                    .clicked()
                                {
                                    self.confirm = Some(Confirm::Reset);
                                }
                                #[cfg(windows)] if !MSIX_BUILD && crate::paths::uses_managed_location() && !crate::paths::uses_inno_preview() {
                                    ui.add_space(10.);
                                    let btn=egui::Button::new(RichText::new("Удалить сборку и лаунчер").color(Color32::from_rgb(255,154,149)));
                                    if ui.add_enabled(!self.active && !self.game_started && !self.restarting,btn).clicked(){
                                        match crate::uninstall::directory(&self.root) {
                                            Ok(path)=>{self.removal_path=path; self.remove_personal=false; self.confirm=Some(Confirm::Uninstall);}
                                            Err(e)=>self.footer=e.to_string()
                                        }
                                    }
                                }
                                return;
                            }
                            if ui
                                .add_enabled(
                                    !self.active,
                                    egui::Button::new("Установить выпуск из файла"),
                                )
                                .clicked()
                            {
                                match desktop::choose_path(
                                    self.owner,
                                    false,
                                    "Выбрать states-update.json",
                                ) {
                                    Ok(Some(path)) => match read(&path) {
                                        Ok(manifest) => self.install(
                                            ui.ctx(),
                                            manifest,
                                            Some(path.with_file_name("states-client.zip")),
                                            false,
                                        ),
                                        Err(error) => {
                                            self.footer =
                                                format!("Не удалось прочитать выпуск: {error}")
                                        }
                                    },
                                    Ok(None) => {}
                                    Err(error) => self.footer = error.to_string(),
                                }
                            }
                            ui.label(
                                RichText::new("states-update.json + states-client.zip")
                                    .color(MUTED),
                            );
                            #[cfg(windows)] if ui.button("Создать ярлыки LiWo").clicked() {
                                self.create_shortcuts();
                            }
                        });
                        if self.managed_update {
                            return;
                        }
                        ui.add_space(9.);
                        card(ui, 16, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.label(heading("Восстановление", 19.));
                            if !MSIX_BUILD && ui
                                .add_enabled(
                                    !self.active && self.release.is_some(),
                                    egui::Button::new("Восстановить файлы Minecraft"),
                                )
                                .clicked()
                            {
                                self.job(
                                    ui.ctx(),
                                    "Восстанавливаю файлы",
                                    |root, p| game::repair(&root, p),
                                );
                            }
                            for (title, action, enabled) in [
                                (
                                    if MSIX_BUILD {"Переустановить сборку"} else {"Переустановить сборку и Minecraft"},
                                    Confirm::Reinstall,
                                    self.next.is_some(),
                                ),
                                #[cfg(all(windows,not(feature="cross-preview")))] (
                                    "Переустановить лаунчер",
                                    Confirm::ReinstallLauncher,
                                    !self.managed_update,
                                ),
                                ("Восстановить заводские настройки", Confirm::Reset, true),
                            ] {
                                if ui
                                    .add_enabled(!self.active && enabled, egui::Button::new(title))
                                    .clicked()
                                {
                                    self.confirm = Some(action);
                                }
                            }
                        });
                    }
                    Section::Experimental => {
                        let idle = !self.active && !self.game_started && !self.restarting;
                        card(ui, 16, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.label(heading("Графика под ваш ПК", 19.));
                            ui.label(RichText::new("Сравните текущие настройки с рекомендациями. Изменения можно отменить.").color(MUTED));
                            ui.add_space(9.);
                            ui.horizontal_wrapped(|ui| {
                                for (undo,caption) in [(false,"Рекомендуемые параметры графики"),(true,"Вернуть прежние")] {
                                    if undo && !crate::graphics::available(&self.root){continue;}
                                    let mut button=egui::Button::new(caption).min_size(Vec2::new(0.,32.)).corner_radius(7);
                                    if !undo{button=egui::Button::new(RichText::new(caption).color(BG)).fill(MINT_BUTTON).min_size(Vec2::new(0.,32.)).corner_radius(7);}
                                    if ui.add_enabled(idle,button).clicked(){
                                        match crate::graphics::Plan::read(&self.root,self.memory_cap,self.prefs.ram,undo){
                                            Ok(plan)=>{self.graphics_plan=Some(plan);self.confirm=Some(Confirm::Optimize);}
                                            Err(e)=>self.footer=format!("Графика · {e}"),
                                        }
                                    }
                                }
                            });
                            if !idle {ui.label("Закройте Minecraft и дождитесь завершения загрузки.");}
                        });
                        ui.add_space(10.);
                        card(ui, 16, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.label(heading("Загрузка мира и моделей", 19.));
                            if !MSIX_BUILD {
                            let mut perf = self.prefs.performance_030;
                            if ui.add_enabled(idle,egui::Checkbox::new(&mut perf,"LiWo Performance 0.3.0")).changed(){
                                if perf { self.confirm=Some(Confirm::Performance); }
                                else { self.prefs.performance_030=false; self.save_prefs(); }
                            }
                            ui.label(RichText::new("Сначала загружает ближайшие чанки и механизмы Create. Дальние детали могут появиться позже.").color(MUTED));
                            ui.add_space(6.);
                            ui.separator();
                            ui.add_space(6.);
                            }
                            let mut fast = self.prefs.fast_models.unwrap_or(false);
                            if ui.add_enabled(idle,egui::Checkbox::new(&mut fast, "Быстрая загрузка моделей"))
                                .on_hover_text("Экспериментальная функция ModernFix. Модели загружаются по мере необходимости. Если пропадают текстуры, отключите и перезапустите игру.")
                                .changed() {
                                if fast {
                                    self.confirm = Some(Confirm::FastModels);
                                } else {
                                    self.prefs.fast_models = Some(false);
                                    self.save_prefs();
                                }
                            }
                            ui.label(RichText::new("ModernFix может ускорить запуск. Возможны паузы и пропавшие текстуры.").color(MUTED));
                            ui.small("Выбор сохраняется автоматически и действует со следующего запуска игры.");
                        });
                    }
                    Section::Graphics => {
                        for (title, description, button, action) in [
                            (
                                "Настройки и шейдеры",
                                "Перенос из другого профиля Minecraft",
                                "Импортировать настройки и шейдеры",
                                Some(Confirm::Import),
                            ),
                            ("Диагностика FPS", "", "Скопировать диагностику FPS", None),
                        ] {
                            card(ui, 16, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.label(heading(title, 19.));
                                if !description.is_empty() {
                                    ui.label(RichText::new(description).color(MUTED));
                                }
                                if ui
                                    .add_enabled(
                                        !self.active || action.is_none(),
                                        egui::Button::new(button),
                                    )
                                    .clicked()
                                {
                                    if let Some(action) = action {
                                        if matches!(action, Confirm::Import) {
                                            self.import_path.clear();
                                            self.import_options = true;
                                            self.import_shaders = true;
                                        }
                                        self.confirm = Some(action);
                                    } else {
                                        ui.ctx().copy_text(settings::diagnostics(
                                            &self.root,
                                            self.prefs.ram,
                                        ));
                                        self.footer = "Диагностика FPS скопирована".into();
                                    }
                                }
                            });
                            ui.add_space(9.);
                        }
                    }
                    Section::Diagnostics => {
                        let now = Instant::now();
                        if now >= self.next_diagnostics {
                            let stamp=liwo::session::stamp(&self.root);
                            if stamp!=self.log_stamp {
                                self.log_stamp=stamp;
                                self.sessions=liwo::session::history(&self.root);
                                self.session_page=0;
                            }
                            self.next_diagnostics = now + Duration::from_secs(1);
                        }
                        self.session_view(ui);
                    }
                    Section::Theme => {
                        let old = self.prefs.clone();
                        let modern = !period
                            || (self.prefs.skin == "modern"
                                && self.prefs.season_override == season_year);
                        card(ui, 16, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                if ui.selectable_label(modern, "Современное").clicked() {
                                    self.prefs.skin = "modern".into();
                                    self.prefs.season_override = season_year;
                                }
                                if period && ui.selectable_label(!modern, "Новогоднее").clicked()
                                {
                                    self.prefs.skin = "winter".into();
                                    self.prefs.season_override = season_year;
                                }
                            });
                        });
                        if period && !modern {
                            card(ui, 16, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.checkbox(&mut self.prefs.snow.enabled, "Показывать снег");
                                slider_style(ui);
                                ui.add(
                                    egui::Slider::new(&mut self.prefs.snow.intensity, 10.0..=180.0)
                                        .text("Интенсивность")
                                        .suffix(" %")
                                        .integer(),
                                )
                                .on_hover_text("Количество снежинок в окне");
                                ui.add(
                                    egui::Slider::new(&mut self.prefs.snow.speed, 10.0..=200.0)
                                        .text("Скорость")
                                        .suffix(" %")
                                        .integer(),
                                );
                            });
                            card(ui, 16, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.checkbox(&mut self.prefs.garland.enabled, "Показывать гирлянду");
                                garland_mode_picker(ui, &mut self.prefs.garland.mode);
                                slider_style(ui);
                                ui.add(
                                    egui::Slider::new(
                                        &mut self.prefs.garland.brightness,
                                        10.0..=100.0,
                                    )
                                    .text("Яркость")
                                    .suffix(" %")
                                    .integer(),
                                );
                                ui.add(
                                    egui::Slider::new(
                                        &mut self.prefs.garland.intensity,
                                        10.0..=180.0,
                                    )
                                    .text("Интенсивность")
                                    .suffix(" %")
                                    .integer(),
                                )
                                .on_hover_text("Количество лампочек на проводе");
                                ui.add(
                                    egui::Slider::new(&mut self.prefs.garland.speed, 10.0..=200.0)
                                        .text("Скорость")
                                        .suffix(" %")
                                        .integer(),
                                );
                            });
                        }
                        if self.prefs != old {
                            self.save_theme_after =
                                Some(Instant::now() + Duration::from_millis(250));
                        }
                    }
                }
            });
        });
    }
    fn session_view(&mut self,ui:&mut Ui) {
        use liwo::session::{duration,CSV};
        use liwo::telemetry;
        let mut enabled=self.prefs.anonymous_diagnostics;
        if ui.checkbox(&mut enabled,"Отправлять анонимные диагностические данные").changed(){
            if enabled{self.confirm=Some(Confirm::EnableReports);}
            else{self.prefs.anonymous_diagnostics=false;self.save_prefs();}
        }
        ui.small("Помогает ускорить запуск LiWo. Для каждой ошибки спросим разрешение отдельно.");
        ui.horizontal_wrapped(|ui|{
            if ui.selectable_value(&mut self.error_tab,false,"Журнал сеансов").changed(){self.session_page=0;}
            if ui.selectable_value(&mut self.error_tab,true,"Отчёты об ошибках").changed(){self.session_page=0;}
            if ui.button("Таблица CSV").clicked(){
                match liwo::session::export(&self.root).and_then(|_|{
                    Command::new(if cfg!(target_os="macos") {"open"}else if cfg!(windows){"explorer.exe"}else{"xdg-open"}).arg(self.root.join(CSV)).spawn()?;Ok(())
                }){Ok(())=>self.footer="Таблица сохранена в папке LiWo".into(),Err(_)=>self.footer="Не удалось обновить CSV. Закройте таблицу и повторите.".into()}
            }
            if ui.button("Папка журналов").clicked(){let _=launch_folder(&self.root);}
        });
        if self.error_tab {ui.label(RichText::new("При каждой ошибке LiWo спрашивает разрешение заново. Отправка добровольная.").color(MUTED));}
        let rows:Vec<_>=self.sessions.iter().filter(|s|!self.error_tab||!s.error.is_empty()||matches!(s.phase.as_str(),"Ошибка запуска"|"Подготовка прервана")).collect();
        let count=rows.len();
        if count==0 {ui.label(if self.error_tab{"Ошибок пока нет"}else{"Запусков пока нет"});return;}
        self.session_page=self.session_page.min(count-1);
        let s=rows[self.session_page];
        card(ui,12,|ui|{
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui|{
                if ui.add_enabled(self.session_page>0,egui::Button::new("← Позже")).clicked(){self.session_page-=1;}
                ui.label(format!("{} / {}",self.session_page+1,count));
                if ui.add_enabled(self.session_page+1<count,egui::Button::new("Раньше →")).clicked(){self.session_page+=1;}
                if ui.button("К последнему").clicked(){self.session_page=0;}
            });
            ui.horizontal_wrapped(|ui|{
                ui.strong(&s.at);ui.colored_label(ACCENT,&s.phase);
                ui.label(format!("LiWo {} · Сборка {}",s.version,s.pack));
            });
            if !s.error.is_empty(){ui.colored_label(Color32::from_rgb(255,168,134),format!("{} · Код выхода {}",s.error,s.exit_code.map_or("—".into(),|c|c.to_string())));}
            ui.separator();
            egui::Grid::new("one-session").num_columns(3).spacing([10.,3.]).striped(true).show(ui,|ui|{
                for (i,(label,seconds)) in s.stages().iter().enumerate(){
                    ui.colored_label(MUTED,format!("{}",i+1));ui.label(*label);ui.colored_label(ACCENT,duration(*seconds));ui.end_row();
                }
                if let Some(t)=s.play{ui.label("");ui.label("Играть → готово");ui.label(duration(t));ui.end_row();}
                if let Some(t)=s.overall(){ui.label("");ui.strong(s.total_label());ui.strong(duration(t));ui.end_row();}
                if let Some(t)=s.world_wall.or(s.wall){ui.label("");ui.label("С ожиданием");ui.label(duration(t));ui.end_row();}
                if s.started>0 && s.phase=="Запуск" && self.active{
                    ui.ctx().request_repaint_after(Duration::from_millis(100));
                    ui.label("");ui.label("Прошло с нажатия «Играть»");ui.label(duration((Local::now().timestamp_millis()-s.started).max(0) as f64/1000.));ui.end_row();
                }
            });
            ui.label(RichText::new("Минуты, секунды и сотые. Часть этапов идёт параллельно.").small().color(MUTED));
            if !s.events.is_empty(){ui.push_id(&s.id,|ui|ui.collapsing("События запуска",|ui|{
                for (n,title) in &s.events{ui.label(format!("{} · {}",duration(*n),title));}
            }));}
            ui.add_space(5.);
            ui.horizontal_wrapped(|ui|{
                if ui.add(egui::Button::new(RichText::new("Скопировать диагностику запуска").color(BG)).fill(MINT_BUTTON)).clicked(){
                    ui.ctx().copy_text(s.copy_text());self.footer="Диагностика сеанса скопирована".into();
                }
                if ui.add_enabled(!self.sending,egui::Button::new(if self.error_tab{"Отправить отчёт об ошибке…"}else{"Отправить один отчёт…"})).clicked(){
                    self.payload=Some(telemetry::payload(s));self.consent=false;self.confirm=Some(Confirm::SendReport);
                }
            });
        });
        ui.add_space(6.);
        let first=self.session_page/5*5;
        for (i,item) in rows.iter().enumerate().skip(first).take(5){
            let t=duration(item.overall().unwrap_or(item.before+item.opening));
            if ui.selectable_label(i==self.session_page,format!("{}   ·   {}   ·   {}   ·   LiWo {}",item.at,item.phase,t,item.version)).clicked(){self.session_page=i;}
        }
    }
    fn confirmation(&mut self, ctx: &Context) {
        let Some(confirm) = self.confirm else { return };
        let (title,message,action)=match confirm{
            Confirm::Performance=>("Включить LiWo Performance 0.3.0?", "Экспериментальный мод подбирает число рабочих потоков с учётом процессора и памяти Java. При входе в мир он отдаёт приоритет ближайшим объектам.\n\nДальние механизмы Create могут появиться с задержкой до нескольких секунд. Возможны зависания при входе и снижение FPS. Прирост зависит от ПК.\n\nЧтобы вернуть обычную загрузку, закройте Minecraft и снимите галочку. Мир и сервер не изменятся.", "Включить"),
            Confirm::EnableReports=>("Помочь развитию LiWo?","Сводки помогут найти долгие этапы запуска и улучшить работу на разных ПК. После подтверждения LiWo будет отправлять по одному отчёту после обычного выхода из будущих успешных игр. История останется на ПК. Для каждой ошибки спросим отдельно. Отключить можно здесь в любой момент.","Разрешить"),
            Confirm::SendReport=>(if self.payload.as_ref().is_some_and(|p|p["error"]!="OK"){"Отправить отчёт об ошибке?"}else{"Помочь проекту LiWo?"},"Одна сводка поможет найти причины сбоев и ускорить запуск. Время этапов указано в миллисекундах.","Отправить"),
            Confirm::FastModels=>("Включить быструю загрузку моделей?", "Экспериментальная функция ModernFix. Игра может открыться быстрее, потому что часть моделей загружается при первом показе.\n\nПри входе в мир и открытии инвентаря возможны короткие зависания. Из-за несовместимости с модами могут пропасть модели или появиться чёрно-фиолетовые текстуры.\n\nЕсли это произойдёт, закройте Minecraft, снимите галочку и запустите игру снова.", "Включить"),
            Confirm::Uninstall=>("Удалить сборку и лаунчер?","LiWo закроется. Будут удалены программа, обновлятор, ярлыки, сохранённый вход, Java, кэш, моды, карты, шейдеры и настройки профиля. Отменить удаление нельзя.","Удалить"),
            Confirm::Optimize=>if self.graphics_plan.as_ref().is_some_and(|p|p.undo){
                ("Вернуть прежнюю графику?","Другие параметры и управление сохранятся.","Вернуть")
            }else{
                ("Рекомендуемые параметры графики","Оценка по процессору, памяти и данным видеокарты из последнего запуска игры. Это ориентир, точный FPS зависит от мира и модов.","Применить")
            },
            Confirm::Reinstall=>("Переустановить сборку и Minecraft?","Миры, карты, шейдеры и личные настройки сохранятся.\nМоды и конфиги сборки вернутся к версии выпуска.\nДобавленные вручную моды будут удалены.","Переустановить"),
            Confirm::ReinstallLauncher=>("Переустановить лаунчер?","LiWo подготовит чистую копию приложения и перезапустится. Сборка, миры и настройки сохранятся.","Переустановить"),
            Confirm::Reset=>("Восстановить заводские настройки?","Будут сброшены настройки LiWo, включая тему, эффекты, память и уведомления. Резервная копия прежних настроек останется в settings-backups. Миры, сборка и сохранённые пароли сохранятся.","Сбросить настройки"),
            Confirm::Import=>("Импорт настроек и шейдеров","Выбери папку другого профиля Minecraft.","Импортировать"),
            Confirm::UpdatePack=>("Доступна новая версия сборки", "Для запуска Minecraft нужно обновить сборку. Обновить сейчас?", "Обновить сейчас"),
            Confirm::StopGame=>("Принудительно остановить Minecraft?","Несохранённый прогресс игры может потеряться.","Остановить Minecraft"),
            Confirm::MoveInstallation=>("Сменить папку сборки?","LiWo скопирует сборку, миры и настройки в выбранную папку, затем откроет её. Исходная папка останется резервной копией.","Скопировать и переключить"),
        };
        egui::Modal::new(egui::Id::new("confirm-action")).show(ctx, |ui| {
            ui.set_width(470.);
            ui.label(heading(title, 23.));
            ui.label(message);
            if matches!(confirm, Confirm::UpdatePack) {
                let [major, minor, patch] = pack::MIN_PACK;
                ui.label(format!("Установлена {} · Требуется {major}.{minor}.{patch} или новее", version_of(self.release.as_ref())));
                if self.managed_update && !MSIX_BUILD {
                    ui.small("LiWo закроется и откроет LiWoUpdater.");
                }
                ui.add_space(10.);
            }
            if matches!(confirm,Confirm::EnableReports|Confirm::SendReport){
                ui.separator();
                ui.label(liwo::telemetry::PRIVACY);
                if self.payload.as_ref().is_some_and(|p|p["details"].is_object()) && matches!(confirm,Confirm::SendReport){ui.label(liwo::telemetry::EXTRA);}
                ui.label(liwo::telemetry::EXCLUDED);
                ui.small(liwo::telemetry::RETENTION);
            }
            if matches!(confirm,Confirm::SendReport){
                {
                    if let Some(p)=&self.payload{
                        egui::ScrollArea::vertical().max_height(125.).show(ui,|ui|{
                        let text=|k:&str|p[k].as_str().unwrap_or("—");
                        ui.add_space(6.);
                        ui.colored_label(ACCENT,format!("{} · LiWo {} · Сборка {}",text("at"),text("launcher"),text("pack")));
                        ui.label(format!("CPU {} потоков · ОЗУ {} ГиБ · Java {} ГиБ · GPU {}",p["cpu"],p["ram"],p["heap"],text("gpu")));
                        ui.label(format!("Этап {} · Статус {} · Выход {} · Попытки {}",text("stage"),text("error"),p["exit"],p["attempts"]));
                        let names=["Обновление","Сборка","Ресурсы","Установка","Профиль","Обновлятор","Открытие LiWo","Подготовка","Старт Java","Minecraft","Сервер","До готовности","Итого"];
                        let timings=names.iter().enumerate().filter(|(i,_)|p["ms"][*i].as_u64().unwrap_or(0)>0).map(|(i,k)|format!("{} {}",k,p["ms"][i])).collect::<Vec<_>>().join(" · ");
                        ui.label(timings);
                        ui.small("0 и unknown означают отсутствие данных о ПК или замера.");
                        if p["details"].is_object(){ui.label(liwo::telemetry::summary(p));}
                        });
                    }
                }
                ui.separator();
                ui.checkbox(&mut self.consent,"Согласен отправить только этот отчёт");
            }

            if matches!(confirm,Confirm::Optimize){
                if let Some(plan)=&self.graphics_plan {
                    ui.add_space(6.);
                    ui.colored_label(ACCENT,&plan.info);
                    ui.separator();
                    egui::Grid::new("recommended-values").num_columns(3).spacing([18.,5.]).striped(true).show(ui,|ui|{
                        ui.strong("Параметр");ui.strong("Сейчас");ui.strong("Будет");ui.end_row();
                        for (label,(a,b)) in crate::graphics::LABELS.iter().zip(&plan.rows){
                            ui.label(*label);ui.label(a);ui.colored_label(if a!=b {ACCENT}else{MUTED},b);ui.end_row();
                        }
                    });
                    ui.separator();
                    if !plan.changed(){ui.colored_label(ACCENT,"Эти параметры уже установлены.");}
                    if !plan.undo{
                        ui.label("Меньшая дальность и меньше эффектов снижают нагрузку, но дальние объекты появляются позже. Более высокие значения улучшают детализацию и могут снизить FPS.");
                        ui.label("Симуляция влияет на одиночную игру. Шейдеры, VSync, лимит FPS и быстрая загрузка моделей не изменятся.");
                        ui.label(RichText::new("Прежние значения сохранятся для отката. Изменения вступят в силу при следующем запуске.").color(MUTED));
                    }
                    ui.add_space(6.);
                }
            }
            if matches!(confirm, Confirm::MoveInstallation) {
                if let Some(target) = &self.move_target {
                    ui.label(RichText::new(target.display().to_string()).color(MUTED));
                }
            }
            if matches!(confirm,Confirm::Uninstall){
                ui.label(RichText::new(self.removal_path.display().to_string()).color(MUTED));
                ui.add_space(8.);
                ui.checkbox(&mut self.remove_personal,"Удалить также миры и скриншоты");
                if self.remove_personal {
                    ui.colored_label(Color32::from_rgb(255,140,130),"Все одиночные миры и снимки в этом профиле будут удалены безвозвратно.");
                } else {
                    ui.label("Папки game/saves и game/screenshots останутся на диске.");
                }
                ui.add_space(10.);
            }
            let importing = matches!(confirm, Confirm::Import);
            if importing {
                ui.checkbox(&mut self.import_options, "Настройки Minecraft");
                ui.checkbox(&mut self.import_shaders, "Совместимые шейдеры");
                if !self.import_path.is_empty() {
                    ui.label(RichText::new(&self.import_path).color(MUTED));
                }
            }
            ui.horizontal(|ui| {
                let experimental = matches!(confirm, Confirm::FastModels | Confirm::Performance | Confirm::Optimize | Confirm::SendReport | Confirm::EnableReports);
                if ui.button(if matches!(confirm,Confirm::UpdatePack){"Позже"}else if matches!(confirm,Confirm::SendReport){"Не отправлять"}else if experimental { "Отмена" } else { "Назад" }).clicked()
                    || ((experimental || matches!(confirm,Confirm::UpdatePack)) && ui.input(|i| i.key_pressed(egui::Key::Escape))) {
                    self.confirm = None;self.payload=None;self.consent=false;
                    return;
                }
                if importing && ui.button("Выбрать папку").clicked() {
                    match desktop::choose_path(self.owner, true, "Выбрать папку профиля Minecraft")
                    {
                        Ok(Some(path)) => self.import_path = path.to_string_lossy().into_owned(),
                        Ok(None) => {}
                        Err(error) => self.footer = error.to_string(),
                    }
                }
                let enabled = if matches!(confirm,Confirm::EnableReports){true}else if matches!(confirm,Confirm::SendReport){self.consent && !self.sending} else if matches!(confirm,Confirm::Optimize){!self.active && !self.game_started && !self.restarting && self.graphics_plan.as_ref().is_some_and(|p|p.changed())} else if matches!(confirm,Confirm::Uninstall) { !self.active && !self.game_started && !self.restarting } else if importing {
                    !self.active
                        && !self.import_path.is_empty()
                        && (self.import_options || self.import_shaders)
                } else if matches!(confirm, Confirm::StopGame) {
                    self.game_started
                } else {
                    !self.active
                };
                let button = egui::Button::new(RichText::new(action).color(BG))
                    .fill(if matches!(confirm,Confirm::Uninstall){Color32::from_rgb(255,140,130)}else{ACCENT.gamma_multiply(0.86)});
                if ui.add_enabled(enabled, button).clicked() {
                    self.confirm = None;
                    match confirm {
                        Confirm::UpdatePack => {
                            if self.managed_update && !MSIX_BUILD {
                                self.start_update(ctx);
                            } else if let Some(pack) = self.next.clone().filter(|p| pack::trusted(p).is_ok()) {
                                self.install(ctx, pack, None, false);
                            } else {
                                self.check_pack(ctx);
                            }
                        }
                        Confirm::EnableReports=>{self.prefs.anonymous_diagnostics=true;self.save_prefs();},
                        Confirm::SendReport=>if let Some(body)=self.payload.take(){
                            let tx=self.tx.clone();let ctx=ctx.clone();self.sending=true;self.footer="Отправляю отчёт…".into();
                            std::thread::spawn(move||{let ok=liwo::telemetry::send(&body);let _=tx.send(Event::Sent(ok));ctx.request_repaint();});
                        },
                        Confirm::FastModels => {self.prefs.fast_models = Some(true);self.save_prefs();},
                        Confirm::Performance => {self.prefs.performance_030=true;self.save_prefs();},
                        Confirm::Uninstall=>{
                            #[cfg(windows)] match crate::uninstall::start(&self.root,&self.removal_path,self.remove_personal){
                                Ok(())=>{self.restarting=true; self.save_theme_after=None;ctx.send_viewport_cmd(egui::ViewportCommand::Close);}
                                Err(e)=>self.footer=format!("Удаление недоступно. {e}")
                            }
                        }
                        Confirm::Optimize => if let Some(plan)=self.graphics_plan.take(){
                            let undo=plan.undo;
                            self.footer=match plan.apply(&self.root){
                                Ok(())=>if undo{"Прежняя графика восстановлена"}else{"Параметры графики применены"}.into(),
                                Err(e)=>format!("Графика · {e}"),
                            };
                        },
                        Confirm::Reinstall => {
                            if let Some(m) = self.next.clone() {
                                self.install(ctx, m, None, true);
                            }
                        }
                        Confirm::ReinstallLauncher => {
                            let tx = self.tx.clone();
                            self.job(
                                ctx,
                                "Переустанавливаю лаунчер",
                                move |root, progress| {
                                    let path = updater::reinstall(&root, progress)?;
                                    let _ = tx.send(Event::Restart(path));
                                    Ok(())
                                },
                            );
                        }
                        Confirm::Reset => match settings::factory_reset(&self.root) {
                            Ok(prefs) => {
                                self.password.zeroize();
                                self.prefs = prefs;
                                self.refresh_remembered();
                                self.footer = "Заводские настройки восстановлены".into();
                            }
                            Err(error) => self.footer = error.to_string(),
                        },
                        Confirm::Import => {
                            let path = PathBuf::from(&self.import_path);
                            let (options, shaders) = (self.import_options, self.import_shaders);
                            self.job(
                                ctx,
                                "Импортирую настройки",
                                move |root, _| settings::import(&root, &path, options, shaders),
                            );
                        }
                        Confirm::StopGame => {
                            if let Some(stop) = &self.stop_game {
                                stop.store(true, Ordering::Relaxed);
                            }
                            self.footer = "Останавливаю Minecraft".into();
                        }
                        Confirm::MoveInstallation => self.move_installation(ctx),
                    }
                }
            });
        });
    }
}
impl eframe::App for LiWo {
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.handle(ctx);
        if self.restarting {
            return;
        }
        if !cfg!(feature="preview-capture"){self.timers(ctx);}
        #[cfg(feature="preview-capture")]
        if self.preview {
            self.status.label="Предпросмотр".into();
            let outfile = if self.page==Page::Home {"Home.png"}else{"Settings.png"};
            if let Some(img)=ctx.input(|i|i.events.iter().find_map(|e|if let egui::Event::Screenshot{image,..}=e{Some(image.clone())}else{None})){
                let pixels:Vec<u8>=img.pixels.iter().flat_map(|p|p.to_array()).collect();
                image::save_buffer(self.root.join(outfile),&pixels,img.width() as u32,img.height() as u32,image::ColorType::Rgba8).unwrap();
                if self.page==Page::Settings {ctx.send_viewport_cmd(egui::ViewportCommand::Close);}else{self.page=Page::Settings;}
            }
            if ctx.cumulative_pass_nr()%10==5{ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));}ctx.request_repaint();
        }
        if let Some(due) = self.save_theme_after {
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                ctx.request_repaint_after(wait);
            } else {
                self.save_prefs();
            }
        }
        let now = Local::now();
        let today = now.date_naive();
        let season_year = season::winter_year(today);
        let active_year = self.prefs.winter_theme(season_year);
        let winter = active_year.is_some();
        if season::winter_finished(&mut self.rendered_winter_year, today, active_year) {
            self.seasonal_restart = Some(Instant::now());
        } else if winter {
            self.seasonal_restart = None;
        }
        self.maybe_auto_update(ctx);
        if self.last_winter != Some(winter) {
            self.last_winter = Some(winter);
            palette(ctx, winter);
            desktop::chrome(frame, header(winter));
            #[cfg(windows)] if !MSIX_BUILD && !cfg!(feature="cross-preview") {
                if let Err(error) = desktop::shortcuts(
                    &self.root,
                    self.preview,
                    self.use_default_shortcuts,
                    winter,
                    self.use_default_shortcuts,
                ) {
                    self.footer = format!("Ярлыки LiWo: {error}");
                }
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(crate::icon(winter))));
        }
        let minimized = ctx.input(|i| i.viewport().minimized == Some(true));
        if !winter || minimized {
            self.salute = None;
        }
        if let Some((year, start)) = self.salute {
            if start.elapsed() >= Duration::from_secs(10) {
                self.salute = None;
                self.prefs.fireworks_seen_year = i64::from(year);
                self.save_prefs();
            }
        }
        if winter
            && !minimized
            && self.salute.is_none()
            && season::can_celebrate(
                now.month(),
                now.day(),
                now.year(),
                self.prefs.fireworks_seen_year,
            )
        {
            self.salute = Some((now.year(), Instant::now()));
        }
        let show_salute = winter && self.salute.is_some();
        let nav = self.nav(ctx, winter);
        self.footer(ctx);
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(ctx.style().visuals.panel_fill)
                    .inner_margin(Margin::symmetric(
                        if self.page == Page::Rules { 16 } else { 24 },
                        13,
                    )),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| match self.page {
                    Page::Home => self.home(ui, now, winter),
                    Page::Releases => self.releases(ui),
                    Page::Rules => self.rules(ui),
                    Page::Links => self.links(ui),
                    Page::Settings => {
                        self.settings(ui, season_year.is_some(), season_year.unwrap_or(now.year()))
                    }
                });
            });
        self.confirmation(ctx);
        if winter && !minimized {
            season::show(
                ctx,
                self.boot,
                self.salute.map(|(_, instant)| instant),
                &self.prefs.snow,
                &self.prefs.garland,
                now,
                nav,
                self.glow.id(),
                winter && self.page == Page::Home,
            );
        }
        if !self.opened_recorded {liwo::session::opened(&self.root);self.opened_recorded=true;}
        if let Some(path) = self.ready.take() {
            let _ = write(&path, b"ready");
        }
        if !self.active && self.confirm.is_none() && !ctx.wants_keyboard_input() {
            if self
                .seasonal_restart
                .is_some_and(|due| due <= Instant::now())
            {
                self.seasonal_restart = Some(Instant::now() + Duration::from_secs(30));
                self.restart_from(ctx, std::env::current_exe());
            } else if self.patch_ready
                && !self.auto_paused
                && !show_salute
                && self.password.is_empty()
            {
                if self.managed_update { self.open_updater(ctx); }
                else { self.restart_from(ctx, std::env::current_exe()); }
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) && self.active {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.footer = "Дождись завершения операции или закрой Minecraft".into();
        }
    }
}
impl Drop for LiWo {
    fn drop(&mut self) {
        if self.save_theme_after.is_some() {
            self.save_prefs();
        }
        self.password.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_stopwatch_and_history(){
        let temp=tempfile::tempdir().unwrap();
        let ctx=Context::default();
        let cc=eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app=LiWo::new(&cc,temp.path().into(),None,Settings::default(),false,false,true);
        app.sessions=vec![liwo::session::Session{play:Some(62.),total:Some(70.),archive:3.,runtime:4.,update:1.,..Default::default()};9];
        let mut frame=|events|ctx.run(egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(720.,680.))),events,..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|app.session_view(ui));
        });
        let _=frame(vec![]);
        let out=frame(vec![]);
        let find=|text:&str|out.shapes.iter().find_map(|s|match &s.shape{
            egui::Shape::Text(t) if t.galley.job.text==text=>Some(t.galley.rect.translate(t.pos.to_vec2())),_=>None
        }).unwrap_or_else(||panic!("Missing {text}"));
        for time in ["00:03,00","00:04,00","00:01,00","01:10,00","01:02,00"]{assert!(find(time).max.x<720.);}
        let pos=find("Раньше →").center();
        for pressed in [true,false]{let _=frame(vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE}]);}
        assert_eq!(app.session_page,1);
    }
    #[test]
    fn history_stays_visible_and_scrolls(){
        let temp=tempfile::tempdir().unwrap();
        let ctx=Context::default();
        let cc=eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app=LiWo::new(&cc,temp.path().into(),None,Settings::default(),false,false,true);
        for width in [940.,1280.]{
            for group in 0..3{
                app.group=group;app.selected.clear();
                let name=["pack","launcher","server"][group];
                let mut frame=|events| {
                    let result=ctx.run(egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width,720.))),events,..Default::default()},|ctx|{
                        egui::CentralPanel::default().show(ctx,|ui|{egui::ScrollArea::vertical().show(ui,|ui|app.releases(ui));});
                    });
                    (app.selected.clone(),app.history[name][&app.selected]["notes"].as_str().unwrap_or("").to_string(),result)
                };
                let _=frame(vec![]);
                let (v,n,out)=frame(vec![]);
                let find=|out:&egui::FullOutput,txt:&str|out.shapes.iter().find_map(|s|match &s.shape{
                    egui::Shape::Text(t) if t.galley.job.text==txt=>Some(t.galley.rect.translate(t.pos.to_vec2())),_=>None
                }).unwrap_or_else(||panic!("Missing {txt}"));
                let notes=find(&out,&n);
                let arrow=find(&out,"→");
                assert!(arrow.max.x<width && notes.max.x<=width && notes.min.y>arrow.max.y && notes.min.y<720.);
                let pos=arrow.center();
                let click=|pressed|vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE}];
                let _=frame(click(true));
                let (next,_,_)=frame(click(false));assert_ne!(v,next);
                if group==1 {
                    for _ in 0..18{let _=frame(click(true));let _=frame(click(false));}
                    let (old,text,output)=frame(vec![]);
                    let selected=find(&output,&old);
                    assert!(selected.min.x>0. && selected.max.x<width && find(&output,&text).max.x<=width);
                }
            }
        }
    }

    #[test]
    fn published_signal_is_not_polled_twice() {
        let temp=tempfile::tempdir().unwrap();
        let ctx=Context::default();
        let cc=eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app=LiWo::new(&cc,temp.path().into(),None,Settings::default(),false,false,true);
        app.release=Some(json!({"version":"1.3.5"}));
        if MSIX_BUILD {
            let before=app.checking;
            app.on_status(status_from(&json!({"state":"online","published":{"launcher":"99.0.0","pack":"1.3.5"}})),&ctx);
            assert_eq!(app.checking,before);
            assert!(!app.patch_check && app.patch.is_none());
            return;
        }
        for pubdata in [Value::Null,json!({"launcher":VERSION,"pack":"1.3.5"})] {
            app.on_status(status_from(&json!({"state":"online","published":pubdata})),&ctx);
            assert!(!app.checking && !app.patch_check && !app.has_update());
        }
        app.last_signal=Some(("99.0.0".into(),"1.3.5".into()));
        app.patch=Some(json!({"version":"99.0.0"}));
        app.on_status(status_from(&json!({"state":"online","published":{"launcher":"99.0.0","pack":"1.3.5"}})),&ctx);
        assert!(app.has_update() && !app.checking && !app.patch_check);
    }
    #[test]
    fn old_pack_prompts_before_login() {
        let temp = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = LiWo::new(&cc,temp.path().into(),None,Settings::default(),false,false,true);
        for version in ["1.3.6", "1.3.10", "bad"] {
            app.release = Some(json!({"version":version}));
            assert!(!app.outdated_pack());
        }
        app.release = Some(json!({"version":"1.3.5"}));
        app.next = None;
        app.start(&ctx);
        assert!(matches!(app.confirm, Some(Confirm::UpdatePack)));
        assert!(!app.active && app.payload.is_none() && !app.restarting);
        let _ = ctx.run(Default::default(), |ctx| app.confirmation(ctx));
        let mut input = egui::RawInput::default();
        input.events.push(egui::Event::Key {key:egui::Key::Escape, physical_key:None, pressed:true, repeat:false, modifiers:Default::default()});
        let _ = ctx.run(input, |ctx| app.confirmation(ctx));
        assert!(app.confirm.is_none() && !app.active && !app.restarting);
    }
    #[test]
    fn managed_pack_waits_for_game_and_both_checks() {
        if MSIX_BUILD { return; }
        let temp=tempfile::tempdir().unwrap();
        let ctx=Context::default();
        let cc=eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app=LiWo::new(&cc,temp.path().into(),None,Settings::default(),false,false,true);
        app.release=Some(json!({"version":"1.3.11"}));
        app.next=Some(json!({"version":"1.3.13"}));
        app.patch_check=true;
        app.maybe_auto_update(&ctx);
        assert!(!app.active);
        app.patch_check=false;
        app.game_started=true;
        app.maybe_auto_update(&ctx);
        assert!(!app.active);
        app.game_started=false;
        app.auto_paused=true;
        app.maybe_auto_update(&ctx);
        assert!(!app.active);
        app.auto_paused=false;
        app.maybe_auto_update(&ctx);
        assert!(app.active && app.installing_update && !app.restarting);
        for _ in 0..200 {
            app.handle(&ctx);
            if !app.active {break;}
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.auto_paused && !app.active && app.can_install());
        app.maybe_auto_update(&ctx);
        assert!(!app.active);
    }

    #[test]
    fn managed_pack_skips_intermediate_release() {
        let Some(dir)=std::env::var_os("LIWO_TEST_PACK_PAIR") else {return;};
        let dir=PathBuf::from(dir);
        let temp=tempfile::tempdir().unwrap();
        let downloads=temp.path().join("downloads");
        std::fs::create_dir(&downloads).unwrap();
        let cache=|folder:&str| {
            let base=dir.join(folder);
            let manifest=liwo::common::read(&base.join("ready/states-update.json")).unwrap();
            pack::trusted(&manifest).unwrap();
            for entry in std::fs::read_dir(base.join("cache")).unwrap() {
                let f=entry.unwrap();
                std::fs::copy(f.path(),downloads.join(format!("modrinth-{}",f.file_name().to_string_lossy()))).unwrap();
            }
            std::fs::copy(base.join("ready/states-client.zip"),downloads.join(format!("{}.zip",manifest["sha256"].as_str().unwrap()))).unwrap();
            manifest
        };
        let old=cache("menu1311");
        let new=cache("voice1313");
        assert_ne!(old["sha256"],new["delta"]["from"]);
        pack::install(temp.path(),&old,None,true,0.,&mut |_,_|Ok(())).unwrap();
        let ctx=Context::default();
        let cc=eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app=LiWo::new(&cc,temp.path().into(),None,Settings::default(),false,false,true);
        app.tx.send(Event::Pack(Ok(new.clone()))).unwrap();
        app.handle(&ctx);
        assert!(app.can_install());
        app.start_update(&ctx);
        assert!(app.active && !app.restarting);
        let deadline=Instant::now()+Duration::from_secs(300);
        while app.active && Instant::now()<deadline {
            app.handle(&ctx);
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(app.release.as_ref(),Some(&new),"{}",app.footer);
        assert!(!app.can_install() && !app.active);
        liwo::mod_signatures::catalog(&new).unwrap().check_launch(temp.path(),false).unwrap();
    }

    #[test]
    fn managed_update_notice() {
        let temp = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = LiWo::new(&cc,temp.path().into(),None,Settings::default(),false,false,true);
        app.release = Some(json!({"version":"1.3.5"}));
        app.tx.send(Event::Pack(Ok(json!({"version":"1.3.4"})))).unwrap();
        app.handle(&ctx);
        assert!(!app.has_update());
        app.tx.send(Event::Pack(Ok(json!({"version":"1.3.6"})))).unwrap();
        app.handle(&ctx);
        assert!(app.has_update() && !app.active);
        app.tx.send(Event::Launcher(Ok(Some(json!({"version":"1.4.56"}))))).unwrap();
        app.handle(&ctx);
        assert!(!app.restarting && !app.active && !app.update_staging);
        app.active=true;
        app.game_started=true;
        let mut frame=|events|ctx.run(egui::RawInput{events,..Default::default()},|ctx|app.footer(ctx));
        let _=frame(vec![]);
        let out=frame(vec![]);
        let locate=|label: &str|out.shapes.iter().find_map(|s|match &s.shape{
            egui::Shape::Text(t) if t.galley.job.text.contains(label)=>Some(t.pos+t.galley.rect.center().to_vec2()),
            _=>None,
        }).unwrap_or_else(||panic!("Missing {label}"));
        if MSIX_BUILD {
            assert!(!out.shapes.iter().any(|s|matches!(&s.shape,egui::Shape::Text(t) if t.galley.job.text.contains("1.4.56") || t.galley.job.text=="Обновить")));
            assert!(!app.restarting && !app.update_staging);
            return;
        }
        locate("1.4.56"); locate("1.3.6"); locate("закройте Minecraft");
        let pos=locate("Обновить");
        for pressed in [true,false] {
            let _=frame(vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE}]);
        }
        assert!(!app.restarting && app.game_started && !app.footer.contains("не найден"));
        let Some(probe)=std::env::var_os("LIWO_TEST_HANDOFF") else { return; };
        assert_eq!(crate::paths::updater_exe(),Some(PathBuf::from(probe)));
        app.active=false;
        app.game_started=false;
        app.next=app.release.clone();
        app.patch_ready=true;
        let mut frame=|events|ctx.run(egui::RawInput{events,..Default::default()},|ctx|app.footer(ctx));
        let _=frame(vec![]);
        let click=|pressed|vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE}];
        let _=frame(click(true));
        let out=frame(click(false));
        assert!(app.restarting);
        assert!(out.viewport_output.values().any(|v|v.commands.iter().any(|c|matches!(c,egui::ViewportCommand::Close))));
        let marker=temp.path().join("handoff.pid");
        for _ in 0..100 {
            if std::fs::read_to_string(&marker).ok()==Some(std::process::id().to_string()) { return; }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("Updater did not receive profile and pid");
    }

    #[test]
    fn each_failure_needs_fresh_permission(){
        let temp=tempfile::tempdir().unwrap();
        let ctx=Context::default();
        let cc=eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app=LiWo::new(&cc,temp.path().into(),None,Settings::default(),false,false,true);
        app.prefs.anonymous_diagnostics=true;
        for code in ["Game","Login"]{
            app.stop_game=Some(Arc::new(AtomicBool::new(false)));
            app.consent=true;
            let session=liwo::session::Session{error:code.into(),..Default::default()};
            app.tx.send(Event::Completed(liwo::telemetry::payload(&session),false)).unwrap();
            app.handle(&ctx);
            assert!(matches!(app.confirm,Some(Confirm::SendReport)));
            assert!(!app.consent && !app.sending);
            assert_eq!(app.payload.as_ref().unwrap()["error"],code);
            app.confirm=None;
        }
    }
    #[test]
    fn reports_need_confirmation(){
        let temp=tempfile::tempdir().unwrap();
        let ctx=Context::default();
        let cc=eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app=LiWo::new(&cc,temp.path().into(),None,Settings::default(),false,false,true);
        app.active=false;
        app.section=Section::Diagnostics;
        let mut frame=|events|ctx.run(egui::RawInput{
            screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(850.,650.))),
            events,..Default::default()
        },|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|app.settings(ui,false,2026));
            app.confirmation(ctx);
        });
        let mut click=|caption:&str|{
            let _=frame(vec![]);
            let out=frame(vec![]);
            let rect=out.shapes.iter().find_map(|s|match &s.shape{
                egui::Shape::Text(t) if t.galley.job.text==caption=>Some(t.galley.rect.translate(t.pos.to_vec2())),_=>None
            }).unwrap_or_else(||panic!("Missing {caption}"));
            assert!(rect.max.x<850.&&rect.max.y<650.,"{caption} outside {rect:?}");
            let pos=rect.center();
            for pressed in [true,false]{
                let _=frame(vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE}]);
            }
        };
        let label="Отправлять анонимные диагностические данные";
        click(label);click("Отмена");
        assert!(!Settings::read(temp.path()).anonymous_diagnostics);
        click(label);click("Разрешить");assert!(Settings::read(temp.path()).anonymous_diagnostics);
        click(label);assert!(!Settings::read(temp.path()).anonymous_diagnostics);
    }
    #[test]
    fn experimental_graphics_flow(){
        let temp=tempfile::tempdir().unwrap();
        let ctx=Context::default();
        let cc=eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app=LiWo::new(&cc,temp.path().into(),None,Settings::default(),false,false,true);
        app.active=false;
        app.section=Section::Experimental;
        let mut frame=|events|ctx.run(egui::RawInput{
            screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(850.,650.))),
            events,..Default::default()
        },|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|app.settings(ui,false,2026));
            app.confirmation(ctx);
        });
        let mut click=|caption:&str|{
            let _=frame(vec![]);
            let out=frame(vec![]);
            let rect=out.shapes.iter().find_map(|s|match &s.shape{
                egui::Shape::Text(t) if t.galley.job.text==caption=>Some(t.galley.rect.translate(t.pos.to_vec2())),_=>None
            }).unwrap_or_else(||panic!("Missing {caption}"));
            assert!(rect.max.x<850.&&rect.max.y<650.,"{caption} outside {rect:?}");
            let pos=rect.center();
            for pressed in [true,false]{
                let _=frame(vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE}]);
            }
        };
        let file=temp.path().join("game/options.txt");
        crate::common::write(&file,b"version:3955\nrenderDistance:23\n").unwrap();
        click("Рекомендуемые параметры графики");
        click("Отмена");
        assert!(std::fs::read_to_string(&file).unwrap().contains("renderDistance:23"));
        click("Рекомендуемые параметры графики");
        click("Применить");
        assert!(!std::fs::read_to_string(&file).unwrap().contains("renderDistance:23"));
        click("Вернуть прежние");
        click("Вернуть");
        assert!(std::fs::read_to_string(&file).unwrap().contains("renderDistance:23"));
        click("Быстрая загрузка моделей");
        click("Отмена");
        if MSIX_BUILD {
            let out=frame(vec![]);
            assert!(!out.shapes.iter().any(|s|matches!(&s.shape,egui::Shape::Text(t) if t.galley.job.text.contains("LiWo Performance 0.3.0"))));
            assert!(!Settings::read(temp.path()).performance_030);
            return;
        }
        click("LiWo Performance 0.3.0");
        click("Отмена");
        assert!(!Settings::read(temp.path()).performance_030);
        click("LiWo Performance 0.3.0");
        click("Включить");
        assert!(Settings::read(temp.path()).performance_030);
        click("LiWo Performance 0.3.0");
        assert!(!Settings::read(temp.path()).performance_030);
        drop(click);
        drop(frame);
        assert_ne!(app.prefs.fast_models,Some(true));
    }

    #[test]
    fn updater_keeps_full_navigation_and_home() {
        let temp = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = LiWo::new(&cc,temp.path().into(),None,Settings::default(),false,false,true);
        app.status=status_from(&json!({"state":"maintenance","reason":"Проверка карты","remainingSeconds":3600,"online":0,"max":60}));
        let mut frame = |events| {
            let result = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1160.,725.))),
                events, ..Default::default()
            }, |ctx| {
                app.nav(ctx,true);
                egui::CentralPanel::default().show(ctx,|ui| match app.page {
                    Page::Home => app.home(ui,Local::now(),true),
                    Page::Rules => app.rules(ui),
                    Page::Links => app.links(ui),
                    Page::Releases => app.releases(ui),
                    _ => {}
                });
            });
            (app.page, result)
        };
        let _ = frame(vec![]);
        let (_,home) = frame(vec![]);
        let locate = |caption: &str| home.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.job.text == caption => Some(t.pos + t.galley.rect.center().to_vec2()),
            _ => None,
        }).unwrap_or_else(|| panic!("Missing {caption}"));
        assert!(locate("Проверка карты").x>locate("Папка сборки").x);
        assert!(locate("Проверка карты").x<locate("0/60").x);
        assert!(locate("Проверка карты").y<80.);
        assert!(locate("Последние правки").x > locate(if MSIX_BUILD {"Играть через Minecraft Launcher"} else {"Вход в игру"}).x);
        for label in ["Папка сборки","Настройки","Главная"] { assert!(locate(label).x < 1160.); }
        for (label,expected) in [("Все обновления →",Page::Releases),("Правила",Page::Rules),
            ("Ссылки",Page::Links),("Главная",Page::Home),("Обновления",Page::Releases)] {
            let pos=locate(label);
            let button=|pressed| egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
            let (page,_) = frame(vec![egui::Event::PointerMoved(pos),button(true),button(false)]);
            assert!(page==expected,"Click failed: {label}");
        }
    }

    #[test]
    fn garland_dropdown_selects_a_mode() {
        fn text_center(shape: &egui::Shape, caption: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.job.text == caption => {
                    Some(text.pos + text.galley.rect.center().to_vec2())
                }
                egui::Shape::Vec(shapes) => {
                    shapes.iter().find_map(|shape| text_center(shape, caption))
                }
                _ => None,
            }
        }
        let ctx = Context::default();
        let mut mode = Lights::Twinkle;
        let mut response = None;
        let mut frame = |events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(520., 400.),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        response = Some(garland_mode_picker(ui, &mut mode));
                    });
                },
            )
        };
        let click = |pos| {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            vec![egui::Event::PointerMoved(pos), button(true), button(false)]
        };
        let closed = frame(vec![]);
        let label = closed
            .shapes
            .iter()
            .find_map(|shape| text_center(&shape.shape, "Мерцание"))
            .unwrap();
        frame(click(label));
        let open = frame(vec![]);
        let item = open
            .shapes
            .iter()
            .find_map(|shape| text_center(&shape.shape, "По очереди"))
            .unwrap();
        frame(click(item));
        drop(frame);
        assert!(mode == Lights::Sequential);
        assert!(response.unwrap().changed());
    }
}

fn latest_version(group: &Value) -> &str {
    group
        .as_object()
        .and_then(|m| m.keys().max_by_key(|s| version(s).ok()))
        .map(String::as_str)
        .unwrap_or("—")
}
fn server_status(server: &str) -> Status {
    let value = crate::server::state(server).unwrap_or(Value::Null);
    status_from(&value)
}
fn status_from(value:&Value)->Status {
    let label = match value["state"].as_str().unwrap_or("offline") {
        "online" => "В сети".into(),
        "starting" => "Запускается".into(),
        "restarting" => "Перезагрузка".into(),
        "maintenance" => "Техработы".into(),
        _ => "Офлайн".into(),
    };
    let count = match (value["online"].as_u64(), value["max"].as_u64()) {
        (Some(players), Some(max)) => format!("{players}/{max}"),
        _ => String::new(),
    };
    let blocked = value["state"] == "maintenance";
    let progress = value["progress"].as_f64().filter(|n| (0.0..=100.0).contains(n));
    let notice = (blocked || progress.is_some()).then(|| Notice {
        reason: value["reason"].as_str().filter(|s| !s.trim().is_empty())
            .unwrap_or(if blocked {"Плановые работы"} else {"Глобальная прогрузка мира"})
            .chars().filter(|c| !c.is_control()).take(100).collect(),
        progress: if blocked {None} else {progress},
        deadline: value["remainingSeconds"].as_u64().filter(|n| *n<=31536000)
            .map(|s| Instant::now()+Duration::from_secs(s)),
    });
    let published=value["published"]["launcher"].as_str().zip(value["published"]["pack"].as_str())
        .filter(|(l,p)|version(l).is_ok() && version(p).is_ok()).map(|(l,p)|(l.to_owned(),p.to_owned()));
    Status { label, count, blocked, notice, published }
}

#[test]
fn notice_time_reason_and_access() {
    let v = status_from(&json!({"state":"maintenance","reason":"Замена модов","remainingSeconds":3661}));
    assert!(v.blocked);
    let n=v.notice.unwrap();
    assert_eq!(n.reason,"Замена модов");
    assert_eq!(n.title(n.deadline.unwrap()-Duration::from_secs(3661)), "Осталось 01:01:01");
    assert_eq!(n.title(n.deadline.unwrap()),"Осталось 00:00:00");
    let v=status_from(&json!({"state":"online","progress":66.5,"remainingSeconds":42}));
    assert!(!v.blocked);
    assert!(v.notice.unwrap().title(Instant::now()).contains("66.5%"));
    assert!(status_from(&json!({"state":"online"})).notice.is_none());
    let v=status_from(&json!({"state":"maintenance"}));
    assert!(v.blocked && v.notice.unwrap().deadline.is_none());
}

