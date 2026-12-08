use crate::config::ClientConfig;
use crate::i18n::{strings, Language};
use crate::input::egui_key_to_vk;
use crate::network::{spawn_client_network, ClientHandle, NetworkCommand, NetworkEvent};
use d_remote_protocol::{
    format_device_id, generate_session_password, MonitorInfo, MouseButtonKind, RemoteInputEvent,
};
use eframe::egui;
use std::time::{Duration, Instant};

// Brand Blue Palette (from user specification)
const BLUE_900: egui::Color32 = egui::Color32::from_rgb(0x01, 0x5C, 0x92); // #015C92
const BLUE_700: egui::Color32 = egui::Color32::from_rgb(0x2D, 0x82, 0xB5); // #2D82B5
const BLUE_500: egui::Color32 = egui::Color32::from_rgb(0x53, 0xA7, 0xD8); // #53A7D8
const BLUE_300: egui::Color32 = egui::Color32::from_rgb(0x88, 0xCD, 0xF6); // #88CDF6
const BLUE_100: egui::Color32 = egui::Color32::from_rgb(0xBC, 0xE6, 0xFF); // #BCE6FF
const BLUE_50: egui::Color32 = egui::Color32::from_rgb(0xEC, 0xF6, 0xFD);

// Tailwind-inspired Neutrals
const BG_CANVAS: egui::Color32 = egui::Color32::from_rgb(0xF4, 0xF8, 0xFB);
const BG_WHITE: egui::Color32 = egui::Color32::from_rgb(0xFF, 0xFF, 0xFF);
const BORDER_CARD: egui::Color32 = egui::Color32::from_rgb(0xD8, 0xE7, 0xF3);
const BORDER_SLATE_300: egui::Color32 = egui::Color32::from_rgb(0xCB, 0xD5, 0xE1);
const TEXT_SLATE_900: egui::Color32 = egui::Color32::from_rgb(0x0F, 0x17, 0x2A);
const TEXT_SLATE_600: egui::Color32 = egui::Color32::from_rgb(0x47, 0x55, 0x69);
const TEXT_SLATE_400: egui::Color32 = egui::Color32::from_rgb(0x94, 0xA3, 0xB8);

const STATUS_GREEN: egui::Color32 = egui::Color32::from_rgb(0x16, 0xA3, 0x4A);
const STATUS_AMBER: egui::Color32 = egui::Color32::from_rgb(0xD9, 0x77, 0x06);
const STATUS_RED: egui::Color32 = egui::Color32::from_rgb(0xDC, 0x26, 0x26);

const LOGO_PNG_BYTES: &[u8] = include_bytes!("../../../assets/d-remote.png");

/// Decode embedded PNG logo for the Windows titlebar & taskbar icon.
pub fn load_app_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(LOGO_PNG_BYTES).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

/// Load Windows native Segoe UI / Consolas fonts so Vietnamese diacritics render crisply.
fn install_vietnamese_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();

    let proportional_candidates = [
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arial.ttf",
        r"C:\Windows\Fonts\tahoma.ttf",
    ];
    for path in proportional_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("win_ui".to_owned(), egui::FontData::from_owned(bytes));
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "win_ui".to_owned());
            break;
        }
    }

    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\consola.ttf") {
        fonts
            .font_data
            .insert("win_mono".to_owned(), egui::FontData::from_owned(bytes));
        fonts
            .families
            .entry(egui::FontFamily::Monospace)
            .or_default()
            .insert(0, "win_mono".to_owned());
    }

    ctx.set_fonts(fonts);
}

/// Apply the D-Remote Blue + Tailwind CSS Light Theme to egui.
pub fn apply_brand_theme(ctx: &egui::Context) {
    install_vietnamese_fonts(ctx);
    let mut visuals = egui::Visuals::light();
    visuals.panel_fill = BG_CANVAS;
    visuals.window_fill = BG_WHITE;
    visuals.extreme_bg_color = BG_WHITE;
    visuals.faint_bg_color = BLUE_50;
    visuals.override_text_color = Some(TEXT_SLATE_900);

    visuals.selection.bg_fill = BLUE_100;
    visuals.selection.stroke = egui::Stroke::new(1.5_f32, BLUE_700);

    // Tailwind-style rounded-lg controls
    let r8 = egui::Rounding::same(8.0);
    visuals.widgets.noninteractive.rounding = r8;
    visuals.widgets.noninteractive.bg_fill = BG_WHITE;
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, BORDER_CARD);
    visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, TEXT_SLATE_900);

    visuals.widgets.inactive.rounding = r8;
    visuals.widgets.inactive.bg_fill = BLUE_50;
    visuals.widgets.inactive.weak_bg_fill = BLUE_50;
    visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, BLUE_100);
    visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, BLUE_900);

    visuals.widgets.hovered.rounding = r8;
    visuals.widgets.hovered.bg_fill = BLUE_100;
    visuals.widgets.hovered.weak_bg_fill = BLUE_100;
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, BLUE_500);
    visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.5_f32, BLUE_900);

    visuals.widgets.active.rounding = r8;
    visuals.widgets.active.bg_fill = BLUE_300;
    visuals.widgets.active.weak_bg_fill = BLUE_300;
    visuals.widgets.active.bg_stroke = egui::Stroke::new(1.5_f32, BLUE_900);
    visuals.widgets.active.fg_stroke = egui::Stroke::new(1.5_f32, BLUE_900);

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    ctx.set_style(style);
}

/// Render a Tailwind CSS styled text input (`rounded-lg border border-slate-300 bg-white px-3 py-2 focus:border-[#2D82B5] focus:ring-2 focus:ring-[#88CDF6]`).
fn tw_input(
    ui: &mut egui::Ui,
    value: &mut String,
    hint: &str,
    is_password: bool,
    width: Option<f32>,
) -> egui::Response {
    let mut edit = egui::TextEdit::singleline(value)
        .hint_text(egui::RichText::new(hint).color(TEXT_SLATE_400))
        .password(is_password)
        .frame(false)
        .margin(egui::vec2(2.0, 2.0));

    if let Some(w) = width {
        edit = edit.desired_width(w);
    } else {
        edit = edit.desired_width(f32::INFINITY);
    }

    let id = ui.make_persistent_id(("tw_input_focus", hint, width.map(|w| w as i32)));
    let was_focused = ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false));

    let border_stroke = if was_focused {
        egui::Stroke::new(1.8_f32, BLUE_700)
    } else {
        egui::Stroke::new(1.0_f32, BORDER_SLATE_300)
    };

    let frame_resp = egui::Frame::none()
        .fill(BG_WHITE)
        .stroke(border_stroke)
        .rounding(egui::Rounding::same(8.0))
        .inner_margin(egui::Margin::symmetric(10.0, 7.0))
        .show(ui, |ui| ui.add(edit));

    let is_focused = frame_resp.inner.has_focus();
    ui.data_mut(|d| d.insert_temp(id, is_focused));

    // Soft Tailwind focus ring outside border
    if is_focused {
        ui.painter().rect_stroke(
            frame_resp.response.rect.expand(2.0),
            egui::Rounding::same(10.0),
            egui::Stroke::new(
                2.0_f32,
                egui::Color32::from_rgba_unmultiplied(0x88, 0xCD, 0xF6, 150),
            ),
        );
    }

    frame_resp.inner
}

/// Primary Tailwind CTA button (`bg-[#015C92] hover:bg-[#2D82B5] text-white rounded-lg`).
fn tw_primary_button(ui: &mut egui::Ui, label: &str, full_width: bool) -> egui::Response {
    let btn = egui::Button::new(
        egui::RichText::new(label)
            .color(BG_WHITE)
            .size(14.0)
            .strong(),
    )
    .fill(BLUE_900)
    .stroke(egui::Stroke::new(1.0_f32, BLUE_900))
    .rounding(egui::Rounding::same(8.0));

    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        w.hovered.bg_fill = BLUE_700;
        w.hovered.weak_bg_fill = BLUE_700;
        w.hovered.bg_stroke = egui::Stroke::new(1.0_f32, BLUE_700);
        w.active.bg_fill = BLUE_500;
        w.active.weak_bg_fill = BLUE_500;
        if full_width {
            ui.add_sized([ui.available_width(), 38.0], btn)
        } else {
            ui.add(btn.min_size(egui::vec2(0.0, 34.0)))
        }
    })
    .inner
}

/// Soft Tailwind secondary button (`bg-[#ECF6FD] text-[#015C92] border-[#BCE6FF] rounded-lg`).
fn tw_soft_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let btn = egui::Button::new(
        egui::RichText::new(label)
            .color(BLUE_900)
            .size(13.0)
            .strong(),
    )
    .fill(BLUE_50)
    .stroke(egui::Stroke::new(1.0_f32, BLUE_100))
    .rounding(egui::Rounding::same(8.0))
    .min_size(egui::vec2(0.0, 32.0));
    ui.add(btn)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConnectionHealth {
    Online,
    Reconnecting,
    Offline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewScaleMode {
    Fit,
    Original,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QualityPreset {
    Fast,
    Balanced,
    Sharp,
}

impl QualityPreset {
    fn params(self) -> (u8, u8) {
        match self {
            QualityPreset::Fast => (30, 50),
            QualityPreset::Balanced => (30, 70),
            QualityPreset::Sharp => (30, 85),
        }
    }

    fn label(self, lang: Language) -> &'static str {
        let s = strings(lang);
        match self {
            QualityPreset::Fast => s.quality_fast,
            QualityPreset::Balanced => s.quality_balanced,
            QualityPreset::Sharp => s.quality_sharp,
        }
    }
}

pub struct DRemoteApp {
    handle: ClientHandle,
    config: ClientConfig,
    logo_texture: Option<egui::TextureHandle>,
    server_host_input: String,
    server_port_input: String,
    connection_health: ConnectionHealth,
    connection_status: String,
    my_device_id: Option<String>,
    my_password: String,
    unattended_pw_input: String,
    unattended_saved_until: Option<Instant>,
    copied_feedback_until: Option<Instant>,
    partner_id: String,
    partner_password: String,
    active_session_info: Option<String>,
    remote_monitors: Vec<MonitorInfo>,
    selected_monitor: u32,
    scale_mode: ViewScaleMode,
    quality_preset: QualityPreset,
    audio_enabled: bool,
    host_input_locked: bool,
    is_fullscreen: bool,
    last_rtt_ms: Option<u64>,
    last_ping_sent: Instant,
    status_log: String,

    // Remote video texture state
    remote_texture: Option<egui::TextureHandle>,
    last_uploaded_seq: u64,
    remote_resolution: (usize, usize),
    fps_counter: u32,
    fps_window_start: Instant,
    display_fps: u32,
    last_mouse_norm: Option<(f32, f32)>,
}

impl DRemoteApp {
    pub fn new(ctx: &egui::Context, config: ClientConfig) -> Self {
        let initial_password = generate_session_password();
        let server_host_input = config.server_host.clone();
        let server_port_input = config.signaling_port.to_string();
        let unattended_pw_input = config.unattended_password.clone().unwrap_or_default();
        let handle = spawn_client_network(
            config.server_host.clone(),
            config.signaling_port,
            config.device_id.clone(),
            initial_password.clone(),
            config.unattended_password.clone(),
        );

        let logo_texture = image::load_from_memory(LOGO_PNG_BYTES).ok().map(|img| {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            let color_image = egui::ColorImage::from_rgba_unmultiplied(
                [w as usize, h as usize],
                rgba.as_raw(),
            );
            ctx.load_texture("d_remote_logo", color_image, egui::TextureOptions::LINEAR)
        });

        let lang = config.language;
        let s = strings(lang);

        Self {
            handle,
            my_device_id: config.device_id.clone(),
            config,
            logo_texture,
            server_host_input,
            server_port_input,
            connection_health: ConnectionHealth::Reconnecting,
            connection_status: s.status_connecting.to_string(),
            my_password: initial_password,
            unattended_pw_input,
            unattended_saved_until: None,
            copied_feedback_until: None,
            partner_id: String::new(),
            partner_password: String::new(),
            active_session_info: None,
            remote_monitors: Vec::new(),
            selected_monitor: 0,
            scale_mode: ViewScaleMode::Fit,
            quality_preset: QualityPreset::Balanced,
            audio_enabled: false,
            host_input_locked: false,
            is_fullscreen: false,
            last_rtt_ms: None,
            last_ping_sent: Instant::now(),
            status_log: s.ready.to_string(),
            remote_texture: None,
            last_uploaded_seq: 0,
            remote_resolution: (0, 0),
            fps_counter: 0,
            fps_window_start: Instant::now(),
            display_fps: 0,
            last_mouse_norm: None,
        }
    }

    fn poll_network_events(&mut self) {
        let lang = self.config.language;
        let s = strings(lang);
        while let Ok(ev) = self.handle.event_rx.try_recv() {
            match ev {
                NetworkEvent::Registered {
                    device_id,
                    public_addr,
                } => {
                    if self.config.device_id.as_deref() != Some(device_id.as_str()) {
                        self.config.device_id = Some(device_id.clone());
                        self.config.save();
                    }
                    self.my_device_id = Some(device_id);
                    self.connection_health = ConnectionHealth::Online;
                    self.connection_status = s.status_online.to_string();
                    self.status_log = match lang {
                        Language::Vi => format!("Đã kết nối máy chủ ({})", public_addr),
                        Language::En => format!("Connected to server ({})", public_addr),
                    };
                }
                NetworkEvent::Reconnecting {
                    attempt,
                    delay_secs,
                    reason,
                } => {
                    self.connection_health = ConnectionHealth::Reconnecting;
                    self.connection_status = match lang {
                        Language::Vi => format!("Kết nối lại (#{}, {}s)", attempt, delay_secs),
                        Language::En => format!("Reconnecting (#{}, {}s)", attempt, delay_secs),
                    };
                    self.status_log = match lang {
                        Language::Vi => format!("Mất kết nối máy chủ: {}", reason),
                        Language::En => format!("Server link lost: {}", reason),
                    };
                }
                NetworkEvent::Disconnected(err) => {
                    self.connection_health = ConnectionHealth::Offline;
                    self.connection_status = s.status_offline.to_string();
                    self.status_log = match lang {
                        Language::Vi => format!("Đã ngắt kết nối máy chủ: {}", err),
                        Language::En => format!("Server disconnected: {}", err),
                    };
                }
                NetworkEvent::IncomingSessionAuthenticated { viewer_id, .. } => {
                    let id = format_device_id(&viewer_id);
                    self.status_log = match lang {
                        Language::Vi => format!("Đang được điều khiển từ {}", id),
                        Language::En => format!("Incoming control from {}", id),
                    };
                }
                NetworkEvent::IncomingSessionRejected { viewer_id, reason } => {
                    let id = format_device_id(&viewer_id);
                    self.status_log = match lang {
                        Language::Vi => format!("Đã từ chối {} ({})", id, reason),
                        Language::En => format!("Rejected {} ({})", id, reason),
                    };
                }
                NetworkEvent::OutgoingSessionReady {
                    host_id, host_name, ..
                } => {
                    self.config.record_recent_device(&host_id, &host_name);
                    self.config.save();
                    self.active_session_info =
                        Some(format!("{} ({})", host_name, format_device_id(&host_id)));
                    self.remote_monitors.clear();
                    self.selected_monitor = 0;
                    self.audio_enabled = false;
                    self.host_input_locked = false;
                    self.remote_texture = None;
                    self.last_uploaded_seq = 0;
                    self.status_log = match lang {
                        Language::Vi => "Phiên điều khiển từ xa đang hoạt động".to_string(),
                        Language::En => "Remote session active".to_string(),
                    };
                    let _ = self.handle.cmd_tx.send(NetworkCommand::SendPing);
                    self.last_ping_sent = Instant::now();
                }
                NetworkEvent::OutgoingSessionFailed(err) => {
                    self.active_session_info = None;
                    self.status_log = match lang {
                        Language::Vi => format!("Kết nối thất bại: {}", err),
                        Language::En => format!("Connect failed: {}", err),
                    };
                }
                NetworkEvent::MonitorsUpdated(monitors) => {
                    self.remote_monitors = monitors;
                }
                NetworkEvent::RemoteFilesOffered { entries, .. } => {
                    self.status_log = match lang {
                        Language::Vi => {
                            format!("Clipboard: {} mục từ xa sẵn sàng dán (Ctrl+V)", entries.len())
                        }
                        Language::En => format!(
                            "Clipboard: {} remote item(s) ready to paste (Ctrl+V)",
                            entries.len()
                        ),
                    };
                }
                NetworkEvent::DropFilesCompleted {
                    ok,
                    saved_count,
                    target_dir,
                    error,
                } => {
                    self.status_log = if ok {
                        match lang {
                            Language::Vi => {
                                format!("Đã gửi {} file tới {}", saved_count, target_dir)
                            }
                            Language::En => {
                                format!("Sent {} file(s) to {}", saved_count, target_dir)
                            }
                        }
                    } else {
                        let e = error.unwrap_or_else(|| "unknown".into());
                        match lang {
                            Language::Vi => format!("Gửi file thất bại: {}", e),
                            Language::En => format!("File drop failed: {}", e),
                        }
                    };
                }
                NetworkEvent::PongReceived { rtt_ms } => {
                    self.last_rtt_ms = Some(rtt_ms);
                }
                NetworkEvent::SessionEnded(reason) => {
                    self.active_session_info = None;
                    self.remote_texture = None;
                    self.remote_monitors.clear();
                    self.last_rtt_ms = None;
                    self.display_fps = 0;
                    self.status_log = match lang {
                        Language::Vi => format!("Phiên kết thúc: {}", reason),
                        Language::En => format!("Session ended: {}", reason),
                    };
                }
            }
        }
    }

    fn upload_latest_frame(&mut self, ctx: &egui::Context) {
        let maybe_frame = {
            let mut guard = self.handle.latest_frame.lock().unwrap();
            match guard.as_ref() {
                Some(f) if f.frame_seq != self.last_uploaded_seq => guard.take(),
                _ => None,
            }
        };

        if let Some(frame) = maybe_frame {
            self.last_uploaded_seq = frame.frame_seq;
            self.remote_resolution = (frame.width, frame.height);
            let color_image = egui::ColorImage::from_rgba_unmultiplied(
                [frame.width, frame.height],
                &frame.rgba,
            );
            match &mut self.remote_texture {
                Some(tex) => tex.set(color_image, egui::TextureOptions::LINEAR),
                None => {
                    self.remote_texture = Some(ctx.load_texture(
                        "remote_screen",
                        color_image,
                        egui::TextureOptions::LINEAR,
                    ));
                }
            }
            self.fps_counter += 1;
        }

        if self.fps_window_start.elapsed() >= Duration::from_secs(1) {
            self.display_fps = self.fps_counter;
            self.fps_counter = 0;
            self.fps_window_start = Instant::now();
        }
    }

    fn render_status_pill(&self, ui: &mut egui::Ui) {
        let (dot_color, bg_color, text_color) = match self.connection_health {
            ConnectionHealth::Online => (
                STATUS_GREEN,
                egui::Color32::from_rgb(0xEC, 0xFD, 0xF5),
                egui::Color32::from_rgb(0x15, 0x80, 0x3D),
            ),
            ConnectionHealth::Reconnecting => (
                STATUS_AMBER,
                egui::Color32::from_rgb(0xFF, 0xFB, 0xEB),
                egui::Color32::from_rgb(0xB4, 0x53, 0x09),
            ),
            ConnectionHealth::Offline => (
                STATUS_RED,
                egui::Color32::from_rgb(0xFE, 0xF2, 0xF2),
                egui::Color32::from_rgb(0xB9, 0x1C, 0x1C),
            ),
        };

        egui::Frame::none()
            .fill(bg_color)
            .rounding(egui::Rounding::same(99.0))
            .inner_margin(egui::Margin::symmetric(10.0, 4.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                    ui.painter().circle_filled(rect.center(), 4.0, dot_color);
                    ui.label(
                        egui::RichText::new(&self.connection_status)
                            .color(text_color)
                            .size(12.0)
                            .strong(),
                    );
                });
            });
    }

    fn render_language_toggle(&mut self, ui: &mut egui::Ui) {
        egui::Frame::none()
            .fill(BLUE_50)
            .stroke(egui::Stroke::new(1.0_f32, BLUE_100))
            .rounding(egui::Rounding::same(8.0))
            .inner_margin(egui::Margin::same(2.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for lang in [Language::En, Language::Vi] {
                        let active = self.config.language == lang;
                        let fill = if active { BLUE_900 } else { egui::Color32::TRANSPARENT };
                        let text_color = if active { BG_WHITE } else { BLUE_900 };
                        let btn = egui::Button::new(
                            egui::RichText::new(lang.code())
                                .color(text_color)
                                .size(11.5)
                                .strong(),
                        )
                        .fill(fill)
                        .stroke(egui::Stroke::NONE)
                        .rounding(egui::Rounding::same(6.0))
                        .min_size(egui::vec2(28.0, 22.0));

                        if ui.add(btn).clicked() && !active {
                            self.config.language = lang;
                            self.config.save();
                            let s = strings(lang);
                            if self.connection_health == ConnectionHealth::Online {
                                self.connection_status = s.status_online.to_string();
                            } else if self.connection_health == ConnectionHealth::Offline {
                                self.connection_status = s.status_offline.to_string();
                            }
                        }
                    }
                });
            });
    }

    fn render_dashboard(&mut self, ctx: &egui::Context) {
        let s = strings(self.config.language);

        // Brand Header Bar
        egui::TopBottomPanel::top("header")
            .frame(
                egui::Frame::none()
                    .fill(BG_WHITE)
                    .stroke(egui::Stroke::new(1.0_f32, BORDER_CARD))
                    .inner_margin(egui::Margin::symmetric(16.0, 10.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some(logo) = &self.logo_texture {
                        ui.add(egui::Image::new((logo.id(), egui::vec2(28.0, 28.0))));
                    }
                    ui.label(
                        egui::RichText::new("D-")
                            .color(BLUE_900)
                            .size(19.0)
                            .strong(),
                    );
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.label(
                        egui::RichText::new("Remote")
                            .color(BLUE_700)
                            .size(19.0)
                            .strong(),
                    );
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(2.0);

                    ui.label(
                        egui::RichText::new(s.server)
                            .color(TEXT_SLATE_600)
                            .size(12.5),
                    );
                    tw_input(ui, &mut self.server_host_input, s.server_hint, false, Some(108.0));
                    ui.label(egui::RichText::new(":").color(TEXT_SLATE_400));
                    tw_input(ui, &mut self.server_port_input, "7443", false, Some(44.0));

                    if tw_soft_button(ui, s.apply).clicked() {
                        if let Ok(port) = self.server_port_input.trim().parse::<u16>() {
                            let host = self.server_host_input.trim().to_string();
                            if !host.is_empty() {
                                self.config.server_host = host.clone();
                                self.config.signaling_port = port;
                                self.config.save();
                                self.connection_health = ConnectionHealth::Reconnecting;
                                self.connection_status = s.status_connecting.to_string();
                                let _ = self.handle.cmd_tx.send(NetworkCommand::UpdateServer {
                                    server_host: host,
                                    signaling_port: port,
                                });
                            }
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.render_language_toggle(ui);
                        self.render_status_pill(ui);
                    });
                });
            });

        // Clean Status Footer (copyright + right badge pinned first, left log cleanly truncated with hover tooltip)
        egui::TopBottomPanel::bottom("footer")
            .frame(
                egui::Frame::none()
                    .fill(BG_WHITE)
                    .stroke(egui::Stroke::new(1.0_f32, BORDER_CARD))
                    .inner_margin(egui::Margin::symmetric(16.0, 8.0)),
            )
            .show(ctx, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.hyperlink_to(
                        egui::RichText::new(format!(
                            "© 2026 duyntech · v{}",
                            env!("CARGO_PKG_VERSION")
                        ))
                        .color(TEXT_SLATE_400)
                        .size(11.5),
                        "https://github.com/duyntech/d-remote",
                    );
                    ui.separator();
                    ui.label(
                        egui::RichText::new(s.footer_file_sync)
                            .color(BLUE_700)
                            .size(12.0)
                            .strong(),
                    );
                    ui.separator();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&self.status_log)
                                    .color(TEXT_SLATE_600)
                                    .size(12.0),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&self.status_log);
                    });
                });
            });

        // Main Two-Column Card Workspace
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(BG_CANVAS)
                    .inner_margin(egui::Margin::same(18.0)),
            )
            .show(ctx, |ui| {
                let card_frame = egui::Frame::none()
                    .fill(BG_WHITE)
                    .stroke(egui::Stroke::new(1.0_f32, BORDER_CARD))
                    .rounding(egui::Rounding::same(12.0))
                    .inner_margin(egui::Margin::same(16.0));

                ui.columns(2, |cols| {
                    // Left Card: Allow Remote Control (Host)
                    cols[0].push_id("host_card", |ui| {
                        card_frame.show(ui, |ui| {
                            ui.set_min_height(315.0);
                            ui.label(
                                egui::RichText::new(s.allow_remote_title)
                                    .color(BLUE_900)
                                    .size(17.0)
                                    .strong(),
                            );
                            ui.label(
                                egui::RichText::new(s.allow_remote_sub)
                                    .color(TEXT_SLATE_600)
                                    .size(12.5),
                            );
                            ui.add_space(16.0);

                            // Your ID Field
                            ui.label(
                                egui::RichText::new(s.your_id)
                                    .color(TEXT_SLATE_600)
                                    .size(12.5)
                                    .strong(),
                            );
                            let id_display = self
                                .my_device_id
                                .as_deref()
                                .map(format_device_id)
                                .unwrap_or_else(|| "--- --- ---".to_string());

                            egui::Frame::none()
                                .fill(BLUE_50)
                                .stroke(egui::Stroke::new(1.0_f32, BLUE_100))
                                .rounding(egui::Rounding::same(8.0))
                                .inner_margin(egui::Margin::symmetric(12.0, 9.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new(&id_display)
                                                .monospace()
                                                .color(BLUE_900)
                                                .size(20.0)
                                                .strong(),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                let copied = self
                                                    .copied_feedback_until
                                                    .is_some_and(|t| Instant::now() < t);
                                                let btn_text =
                                                    if copied { s.copied } else { s.copy };
                                                if tw_soft_button(ui, btn_text).clicked() {
                                                    ui.output_mut(|o| {
                                                        o.copied_text = id_display.clone()
                                                    });
                                                    self.copied_feedback_until =
                                                        Some(Instant::now() + Duration::from_secs(2));
                                                }
                                            },
                                        );
                                    });
                                });

                            ui.add_space(14.0);

                            // Session Password Field
                            ui.label(
                                egui::RichText::new(s.session_password)
                                    .color(TEXT_SLATE_600)
                                    .size(12.5)
                                    .strong(),
                            );
                            egui::Frame::none()
                                .fill(BLUE_50)
                                .stroke(egui::Stroke::new(1.0_f32, BLUE_100))
                                .rounding(egui::Rounding::same(8.0))
                                .inner_margin(egui::Margin::symmetric(12.0, 9.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new(&self.my_password)
                                                .monospace()
                                                .color(BLUE_900)
                                                .size(20.0)
                                                .strong(),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if tw_soft_button(ui, s.refresh).clicked() {
                                                    let next = generate_session_password();
                                                    self.my_password = next.clone();
                                                    self.handle
                                                        .auth_state
                                                        .lock()
                                                        .unwrap()
                                                        .set_password(next);
                                                }
                                            },
                                        );
                                    });
                                });

                            ui.add_space(12.0);
                            ui.label(
                                egui::RichText::new(s.unattended_pw)
                                    .color(TEXT_SLATE_600)
                                    .size(12.0)
                                    .strong(),
                            );
                            ui.horizontal(|ui| {
                                tw_input(
                                    ui,
                                    &mut self.unattended_pw_input,
                                    s.unattended_pw_hint,
                                    true,
                                    Some((ui.available_width() - 78.0).max(120.0)),
                                );
                                let saved = self
                                    .unattended_saved_until
                                    .is_some_and(|t| Instant::now() < t);
                                let lbl = if saved { s.saved } else { s.save };
                                if tw_soft_button(ui, lbl).clicked() {
                                    let val = self.unattended_pw_input.trim().to_string();
                                    let opt = if val.is_empty() { None } else { Some(val) };
                                    self.config.unattended_password = opt.clone();
                                    self.config.save();
                                    self.handle
                                        .auth_state
                                        .lock()
                                        .unwrap()
                                        .set_unattended_password(opt);
                                    self.unattended_saved_until =
                                        Some(Instant::now() + Duration::from_secs(2));
                                }
                            });
                        });
                    });

                    // Right Card: Control Remote Computer (Viewer)
                    cols[1].push_id("viewer_card", |ui| {
                        card_frame.show(ui, |ui| {
                            ui.set_min_height(315.0);
                            ui.label(
                                egui::RichText::new(s.control_remote_title)
                                    .color(BLUE_900)
                                    .size(17.0)
                                    .strong(),
                            );
                            ui.label(
                                egui::RichText::new(s.control_remote_sub)
                                    .color(TEXT_SLATE_600)
                                    .size(12.5),
                            );
                            ui.add_space(16.0);

                            ui.label(
                                egui::RichText::new(s.partner_id)
                                    .color(TEXT_SLATE_600)
                                    .size(12.5)
                                    .strong(),
                            );
                            tw_input(ui, &mut self.partner_id, s.partner_id_hint, false, None);

                            ui.add_space(12.0);

                            ui.label(
                                egui::RichText::new(s.password)
                                    .color(TEXT_SLATE_600)
                                    .size(12.5)
                                    .strong(),
                            );
                            let pw_resp = tw_input(
                                ui,
                                &mut self.partner_password,
                                s.password_hint,
                                true,
                                None,
                            );

                            ui.add_space(18.0);
                            let enter_pressed = pw_resp.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter));

                            if tw_primary_button(ui, s.connect_btn, true).clicked()
                                || enter_pressed
                            {
                                let _ = self.handle.cmd_tx.send(NetworkCommand::ConnectToPeer {
                                    target_device_id: self.partner_id.clone(),
                                    password: self.partner_password.clone(),
                                });
                                self.status_log = s.connecting_partner.to_string();
                            }
                        });
                    });
                });

                // Phase 2: Address Book & Recent Devices
                ui.add_space(12.0);
                card_frame.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        egui::RichText::new(s.address_book)
                            .color(BLUE_900)
                            .size(14.0)
                            .strong(),
                    );
                    ui.add_space(6.0);

                    if self.config.saved_devices.is_empty() {
                        ui.label(
                            egui::RichText::new(s.address_book_empty)
                                .color(TEXT_SLATE_400)
                                .size(12.0),
                        );
                    } else {
                        let mut select_id: Option<String> = None;
                        let mut delete_id: Option<String> = None;

                        egui::ScrollArea::horizontal().show(ui, |ui| {
                            ui.horizontal(|ui| {
                                for dev in &self.config.saved_devices {
                                    egui::Frame::none()
                                        .fill(BLUE_50)
                                        .stroke(egui::Stroke::new(1.0_f32, BLUE_100))
                                        .rounding(egui::Rounding::same(8.0))
                                        .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                let label = format!(
                                                    "{} ({})",
                                                    dev.alias,
                                                    format_device_id(&dev.device_id)
                                                );
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            egui::RichText::new(label)
                                                                .color(BLUE_900)
                                                                .size(12.5)
                                                                .strong(),
                                                        )
                                                        .frame(false),
                                                    )
                                                    .clicked()
                                                {
                                                    select_id = Some(dev.device_id.clone());
                                                }
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            egui::RichText::new("×")
                                                                .color(TEXT_SLATE_400)
                                                                .size(14.0),
                                                        )
                                                        .frame(false),
                                                    )
                                                    .clicked()
                                                {
                                                    delete_id = Some(dev.device_id.clone());
                                                }
                                            });
                                        });
                                }
                            });
                        });

                        if let Some(id) = select_id {
                            self.partner_id = format_device_id(&id);
                        }
                        if let Some(id) = delete_id {
                            self.config.remove_saved_device(&id);
                            self.config.save();
                        }
                    }
                });
            });
    }

    fn render_remote_viewer(&mut self, ctx: &egui::Context) {
        let lang = self.config.language;
        let s = strings(lang);
        self.upload_latest_frame(ctx);

        if self.last_ping_sent.elapsed() >= Duration::from_secs(3) {
            let _ = self.handle.cmd_tx.send(NetworkCommand::SendPing);
            self.last_ping_sent = Instant::now();
        }

        let session_title = self.active_session_info.clone().unwrap_or_default();

        egui::TopBottomPanel::top("viewer_toolbar")
            .frame(
                egui::Frame::none()
                    .fill(BLUE_900)
                    .inner_margin(egui::Margin::symmetric(12.0, 8.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some(logo) = &self.logo_texture {
                        ui.add(egui::Image::new((logo.id(), egui::vec2(22.0, 22.0))));
                    }
                    ui.label(
                        egui::RichText::new(&session_title)
                            .color(BG_WHITE)
                            .size(13.5)
                            .strong(),
                    );
                    ui.add_space(6.0);

                    if self.remote_monitors.len() > 1 {
                        for mon in &self.remote_monitors {
                            let selected = self.selected_monitor == mon.index;
                            let fill = if selected { BLUE_500 } else { BLUE_700 };
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new(format!("Mon {}", mon.index + 1))
                                            .color(BG_WHITE)
                                            .size(12.0),
                                    )
                                    .fill(fill)
                                    .rounding(egui::Rounding::same(6.0)),
                                )
                                .clicked()
                            {
                                self.selected_monitor = mon.index;
                                let _ = self
                                    .handle
                                    .cmd_tx
                                    .send(NetworkCommand::SelectMonitor(mon.index));
                            }
                        }
                    }

                    for (mode, label) in [
                        (ViewScaleMode::Fit, s.scale_fit),
                        (ViewScaleMode::Original, s.scale_original),
                    ] {
                        let fill = if self.scale_mode == mode {
                            BLUE_500
                        } else {
                            BLUE_700
                        };
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(label).color(BG_WHITE).size(12.0),
                                )
                                .fill(fill)
                                .rounding(egui::Rounding::same(6.0)),
                            )
                            .clicked()
                        {
                            self.scale_mode = mode;
                        }
                    }

                    let fs_label = if self.is_fullscreen {
                        s.exit_fullscreen
                    } else {
                        s.fullscreen
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(fs_label).color(BG_WHITE).size(12.0),
                            )
                            .fill(BLUE_700)
                            .rounding(egui::Rounding::same(6.0)),
                        )
                        .clicked()
                    {
                        self.is_fullscreen = !self.is_fullscreen;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(
                            self.is_fullscreen,
                        ));
                    }

                    for preset in [
                        QualityPreset::Fast,
                        QualityPreset::Balanced,
                        QualityPreset::Sharp,
                    ] {
                        let fill = if self.quality_preset == preset {
                            BLUE_500
                        } else {
                            BLUE_700
                        };
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(preset.label(lang))
                                        .color(BG_WHITE)
                                        .size(12.0),
                                )
                                .fill(fill)
                                .rounding(egui::Rounding::same(6.0)),
                            )
                            .clicked()
                        {
                            self.quality_preset = preset;
                            let (fps, quality) = preset.params();
                            let _ = self
                                .handle
                                .cmd_tx
                                .send(NetworkCommand::SetStreamConfig { fps, quality });
                        }
                    }

                    // Phase 2 Toolbar Utilities: Audio, Lock Host, Ctrl+Alt+Del
                    let audio_lbl = if self.audio_enabled {
                        s.audio_on
                    } else {
                        s.audio_off
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(audio_lbl).color(BG_WHITE).size(12.0),
                            )
                            .fill(if self.audio_enabled { BLUE_500 } else { BLUE_700 })
                            .rounding(egui::Rounding::same(6.0)),
                        )
                        .clicked()
                    {
                        self.audio_enabled = !self.audio_enabled;
                        let _ = self
                            .handle
                            .cmd_tx
                            .send(NetworkCommand::SetAudioEnabled(self.audio_enabled));
                    }

                    let lock_lbl = if self.host_input_locked {
                        s.unlock_host
                    } else {
                        s.lock_host
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(lock_lbl).color(BG_WHITE).size(12.0),
                            )
                            .fill(if self.host_input_locked {
                                STATUS_AMBER
                            } else {
                                BLUE_700
                            })
                            .rounding(egui::Rounding::same(6.0)),
                        )
                        .clicked()
                    {
                        self.host_input_locked = !self.host_input_locked;
                        let _ = self
                            .handle
                            .cmd_tx
                            .send(NetworkCommand::SetHostInputLock(self.host_input_locked));
                    }

                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("Ctrl+Alt+Del")
                                    .color(BG_WHITE)
                                    .size(12.0),
                            )
                            .fill(BLUE_700)
                            .rounding(egui::Rounding::same(6.0)),
                        )
                        .clicked()
                    {
                        let _ = self.handle.cmd_tx.send(NetworkCommand::SendCtrlAltDel);
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(s.disconnect)
                                        .color(BG_WHITE)
                                        .size(12.0)
                                        .strong(),
                                )
                                .fill(STATUS_RED)
                                .rounding(egui::Rounding::same(6.0)),
                            )
                            .clicked()
                        {
                            if self.is_fullscreen {
                                self.is_fullscreen = false;
                                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                            }
                            let _ = self.handle.cmd_tx.send(NetworkCommand::DisconnectSession);
                            self.active_session_info = None;
                            self.remote_texture = None;
                        }
                        if let Some(rtt) = self.last_rtt_ms {
                            ui.label(
                                egui::RichText::new(format!("{} ms", rtt))
                                    .color(BLUE_100)
                                    .size(12.0),
                            );
                        }
                        ui.label(
                            egui::RichText::new(format!("{} FPS", self.display_fps))
                                .color(BLUE_100)
                                .size(12.0),
                        );
                        if self.remote_resolution.0 > 0 {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{}x{}",
                                    self.remote_resolution.0, self.remote_resolution.1
                                ))
                                .color(BLUE_300)
                                .size(12.0),
                            );
                        }
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(egui::Color32::from_rgb(15, 23, 42)))
            .show(ctx, |ui| {
                let Some(tex) = &self.remote_texture else {
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            egui::RichText::new(s.waiting_screen)
                                .color(BLUE_100)
                                .size(15.0),
                        );
                    });
                    return;
                };

                let tex_size = tex.size_vec2();
                let available = ui.available_size();

                let draw_canvas = |ui: &mut egui::Ui, target_size: egui::Vec2| -> egui::Response {
                    let (rect, response) =
                        ui.allocate_exact_size(target_size, egui::Sense::click_and_drag());
                    ui.painter().image(
                        tex.id(),
                        rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                    response
                };

                let response = match self.scale_mode {
                    ViewScaleMode::Fit => {
                        let scale = (available.x / tex_size.x)
                            .min(available.y / tex_size.y)
                            .max(0.05);
                        let fitted = tex_size * scale;
                        ui.centered_and_justified(|ui| draw_canvas(ui, fitted))
                            .inner
                    }
                    ViewScaleMode::Original => {
                        egui::ScrollArea::both()
                            .show(ui, |ui| draw_canvas(ui, tex_size))
                            .inner
                    }
                };

                self.forward_canvas_input(ctx, &response);

                // Phase 2: Drag & Drop files directly onto the Remote Viewer canvas
                let hovered_files = ctx.input(|i| !i.raw.hovered_files.is_empty());
                if hovered_files {
                    let screen_rect = ui.max_rect();
                    ui.painter().rect_filled(
                        screen_rect,
                        egui::Rounding::ZERO,
                        egui::Color32::from_rgba_unmultiplied(0x01, 0x5C, 0x92, 185),
                    );
                    ui.painter().text(
                        screen_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        s.drop_overlay,
                        egui::FontId::proportional(18.0),
                        BG_WHITE,
                    );
                }

                let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
                    i.raw
                        .dropped_files
                        .iter()
                        .filter_map(|f| f.path.clone())
                        .collect()
                });
                if !dropped.is_empty() {
                    let _ = self
                        .handle
                        .cmd_tx
                        .send(NetworkCommand::DropFilesToRemote(dropped));
                }
            });
    }

    fn forward_canvas_input(&mut self, ctx: &egui::Context, response: &egui::Response) {
        let rect = response.rect;
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return;
        }

        let norm_from_pos = |pos: egui::Pos2| -> (f32, f32) {
            let x = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
            let y = ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
            (x, y)
        };

        if let Some(pos) = response.hover_pos() {
            let (x_norm, y_norm) = norm_from_pos(pos);
            let moved = match self.last_mouse_norm {
                Some((lx, ly)) => (lx - x_norm).abs() > 0.0005 || (ly - y_norm).abs() > 0.0005,
                None => true,
            };
            if moved {
                self.last_mouse_norm = Some((x_norm, y_norm));
                let _ = self
                    .handle
                    .cmd_tx
                    .send(NetworkCommand::SendInput(RemoteInputEvent::MouseMove {
                        x_norm,
                        y_norm,
                    }));
            }
        }

        let events = ctx.input(|i| i.events.clone());
        let pointer_in_canvas = response.hovered() || response.dragged();

        for ev in events {
            match ev {
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    ..
                } if rect.contains(pos) || response.dragged() => {
                    let kind = match button {
                        egui::PointerButton::Primary => MouseButtonKind::Left,
                        egui::PointerButton::Secondary => MouseButtonKind::Right,
                        egui::PointerButton::Middle => MouseButtonKind::Middle,
                        _ => continue,
                    };
                    let (x_norm, y_norm) = norm_from_pos(pos);
                    let _ = self.handle.cmd_tx.send(NetworkCommand::SendInput(
                        RemoteInputEvent::MouseButton {
                            button: kind,
                            pressed,
                            x_norm,
                            y_norm,
                        },
                    ));
                }
                egui::Event::MouseWheel { delta, .. } if pointer_in_canvas => {
                    let dx = (delta.x * 40.0).round() as i32;
                    let dy = (delta.y * 40.0).round() as i32;
                    if dx != 0 || dy != 0 {
                        let _ = self.handle.cmd_tx.send(NetworkCommand::SendInput(
                            RemoteInputEvent::MouseWheel {
                                delta_x: dx,
                                delta_y: dy,
                            },
                        ));
                    }
                }
                egui::Event::Key {
                    key,
                    pressed,
                    repeat: false,
                    ..
                } => {
                    if let Some(vk_code) = egui_key_to_vk(key) {
                        let _ = self.handle.cmd_tx.send(NetworkCommand::SendInput(
                            RemoteInputEvent::Key { vk_code, pressed },
                        ));
                    }
                }
                _ => {}
            }
        }
    }
}

impl eframe::App for DRemoteApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_network_events();

        if self.active_session_info.is_some() {
            ctx.request_repaint_after(Duration::from_millis(16));
            self.render_remote_viewer(ctx);
        } else {
            ctx.request_repaint_after(Duration::from_millis(100));
            self.render_dashboard(ctx);
        }
    }
}
