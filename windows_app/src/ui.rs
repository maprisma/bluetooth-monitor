use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{Align, Color32, Frame, Layout, Margin, RichText, Rounding, Sense, Stroke, Ui, Vec2, ViewportCommand};

use crate::collector::{open_bluetooth_settings, CollectorCmd, CollectorHandle};
use crate::i18n::{set_language, system_language_name, tr, trf, LANGUAGES};
use crate::model::{Config, DeviceInfo, Snapshot, APP_VERSION};
use crate::tray::{AppTray, TrayAction, TrayVisualState};
use crate::tray_autostart::{has_run_entry, is_autostart_enabled, poll_show_requested, set_autostart_enabled, start_instance_wakeup_thread};

const RUN_VALUE: &str = "Maprisma Bluetooth Monitor";

const BG: Color32 = Color32::from_rgb(17, 17, 19);
const SURFACE: Color32 = Color32::from_rgb(24, 24, 28);
const TRACK: Color32 = Color32::from_rgb(44, 44, 50);
const TEXT_PRI: Color32 = Color32::from_rgb(232, 232, 236);
const TEXT_DIM: Color32 = Color32::from_rgb(142, 144, 152);
const TEXT_MUTED: Color32 = Color32::from_rgb(106, 108, 116);
const COL_OK: Color32 = Color32::from_rgb(102, 196, 128);
const COL_BLUE: Color32 = Color32::from_rgb(92, 168, 244);
const COL_LOW: Color32 = Color32::from_rgb(238, 160, 64);
const COL_CRIT: Color32 = Color32::from_rgb(235, 82, 76);

pub struct BtMonitorApp {
    config: Config,
    shared: Arc<Mutex<Option<Snapshot>>>,
    collector: CollectorHandle,
    tray: Option<AppTray>,
    show_settings: bool,
    show_hidden: bool,
    window_visible: bool,
    hide_pending_frames: u8,
    allow_close: bool,
    updater: maprisma_windows_update::Updater,
    quit_flag: Arc<AtomicBool>,
    autostart_in_tray: bool,
    tray_error: Option<String>,
}

impl BtMonitorApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        mut config: Config,
        shared: Arc<Mutex<Option<Snapshot>>>,
        collector: CollectorHandle,
        start_in_tray: bool,
    ) -> Self {
        apply_visuals(&cc.egui_ctx);
        enable_dark_titlebar(cc);

        let quit_flag = Arc::new(AtomicBool::new(false));
        #[cfg(windows)]
        let hwnd: isize = {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            cc.window_handle()
                .ok()
                .and_then(|h| match h.as_raw() {
                    RawWindowHandle::Win32(w) => Some(w.hwnd.get() as isize),
                    _ => None,
                })
                .unwrap_or(0)
        };
        #[cfg(not(windows))]
        let hwnd: isize = 0;

        let tx_bg = collector.tx.clone();
        let bg_dispatch: Arc<dyn Fn(TrayAction) + Send + Sync> = Arc::new(move |act| match act {
            TrayAction::Refresh => {
                let _ = tx_bg.send(CollectorCmd::RefreshNow);
            }
            TrayAction::OpenSettings => open_bluetooth_settings(),
            _ => {}
        });
        AppTray::register_window(hwnd, cc.egui_ctx.clone(), Arc::clone(&quit_flag), bg_dispatch);
        start_instance_wakeup_thread(hwnd, cc.egui_ctx.clone());

        let autostart_in_tray = is_autostart_enabled(RUN_VALUE);
        if autostart_in_tray && !config.permanent_tray {
            config.permanent_tray = true;
            let _ = config.save();
        }
        let tray = if config.permanent_tray || start_in_tray {
            AppTray::new()
        } else {
            None
        };
        let window_visible = !(start_in_tray && tray.is_some());
        if !window_visible {
            let _ = collector.tx.send(CollectorCmd::SetWindowVisible(false));
        } else if start_in_tray {
            cc.egui_ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        }
        Self {
            config,
            shared,
            collector,
            tray,
            show_settings: false,
            show_hidden: false,
            window_visible,
            hide_pending_frames: if window_visible { 0 } else { 2 },
            allow_close: false,
            updater: maprisma_windows_update::Updater::new(
                maprisma_windows_update::App::Bluetooth,
                env!("CARGO_PKG_VERSION"),
            ),
            quit_flag,
            autostart_in_tray,
            tray_error: None,
        }
    }

    fn accent(&self) -> Color32 {
        match self.config.skin.as_str() {
            "synthwave" => Color32::from_rgb(232, 92, 188),
            "cozy" => Color32::from_rgb(218, 154, 96),
            "terminal" => Color32::from_rgb(88, 212, 128),
            "disco" => Color32::from_rgb(116, 148, 246),
            "zen" => Color32::from_rgb(122, 182, 176),
            _ => COL_BLUE,
        }
    }

    fn save_config(&mut self) {
        set_language(&self.config.language);
        if let Some(ref mut t) = self.tray {
            t.refresh_labels();
        }
        let _ = self
            .collector
            .tx
            .send(CollectorCmd::UpdateConfig(self.config.clone()));
        let _ = self.config.save();
    }

    fn battery_color(&self, pct: u8) -> Color32 {
        if pct <= self.config.critical_battery {
            COL_CRIT
        } else if pct <= self.config.low_battery {
            COL_LOW
        } else {
            COL_OK
        }
    }

    fn handle_tray(&mut self, ctx: &egui::Context, snap: Option<&Snapshot>) {
        let actions = self.tray.as_ref().map(|t| t.poll_actions()).unwrap_or_default();
        for action in actions {
            match action {
                TrayAction::OpenWindow => {
                    self.hide_pending_frames = 0;
                    self.window_visible = true;
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                    let _ = self.collector.tx.send(CollectorCmd::SetWindowVisible(true));
                }
                TrayAction::ToggleWindow => {
                    self.hide_pending_frames = 0;
                    self.window_visible = !self.window_visible;
                    if self.window_visible {
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(ViewportCommand::Focus);
                    } else {
                        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                    }
                    let _ = self
                        .collector
                        .tx
                        .send(CollectorCmd::SetWindowVisible(self.window_visible));
                }
                TrayAction::Refresh => {
                    let _ = self.collector.tx.send(CollectorCmd::RefreshNow);
                }
                TrayAction::OpenSettings => open_bluetooth_settings(),
                TrayAction::Quit => {
                    self.allow_close = true;
                    self.quit_flag.store(true, Ordering::SeqCst);
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }

        if let (Some(ref mut tray), Some(s)) = (&mut self.tray, snap) {
            let connected: Vec<&DeviceInfo> = s
                .devices
                .iter()
                .filter(|d| d.connected && !self.config.hidden_ids.contains(&d.id))
                .collect();
            let lowest = connected.iter().filter_map(|d| d.battery).min();
            let (state, tip) = if connected.is_empty() {
                (TrayVisualState::Idle, tr("No devices connected"))
            } else if let Some(low) = lowest {
                let st = if low <= self.config.critical_battery {
                    TrayVisualState::Critical
                } else if low <= self.config.low_battery {
                    TrayVisualState::Low
                } else {
                    TrayVisualState::Ok
                };
                let tip = trf(
                    "{0} connected · lowest battery {1}%",
                    &[&connected.len().to_string(), &low.to_string()],
                );
                (st, tip)
            } else {
                (
                    TrayVisualState::Ok,
                    trf("{0} connected · no battery reading", &[&connected.len().to_string()]),
                )
            };
            tray.update(state, &tip);
        }
    }
}

impl eframe::App for BtMonitorApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let snap = self.shared.lock().ok().and_then(|g| g.clone());
        self.handle_tray(ctx, snap.as_ref());

        if poll_show_requested() {
            self.hide_pending_frames = 0;
            self.window_visible = true;
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            let _ = self.collector.tx.send(CollectorCmd::SetWindowVisible(true));
        }

        if self.hide_pending_frames > 0 {
            self.hide_pending_frames -= 1;
            if !self.window_visible {
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                if self.hide_pending_frames > 0 {
                    ctx.request_repaint();
                }
            }
        }

        if ctx.input(|i| i.viewport().close_requested())
            && !self.allow_close
            && !self.quit_flag.load(Ordering::SeqCst)
            && self.config.permanent_tray
            && self.tray.is_some()
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.window_visible = false;
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            let _ = self
                .collector
                .tx
                .send(CollectorCmd::SetWindowVisible(false));
        }

        ctx.request_repaint_after(Duration::from_millis(250));

        let accent = self.accent();
        egui::CentralPanel::default()
            .frame(Frame::none().fill(BG).inner_margin(Margin::same(16.0)))
            .show(ctx, |ui| {
                self.draw_header(ui, snap.as_ref(), accent);
                let language = if self.config.language == "system" {
                    crate::i18n::detect_system_code()
                } else {
                    self.config.language.as_str()
                };
                if self.updater.show(ui, self.show_settings, language) {
                    self.allow_close = true;
                    self.quit_flag.store(true, Ordering::SeqCst);
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    return;
                }
                ui.add_space(12.0);
                if self.show_settings {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            self.draw_settings(ui);
                        });
                } else {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| match snap.as_ref() {
                            None => {
                                ui.add_space(40.0);
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        RichText::new(tr("Looking for devices …")).color(TEXT_DIM),
                                    );
                                });
                            }
                            Some(s) => self.draw_main(ui, s, accent),
                        });
                }
            });
    }
}

impl BtMonitorApp {
    fn draw_header(&mut self, ui: &mut Ui, snap: Option<&Snapshot>, accent: Color32) {
        let (conn_count, total_count, lowest) = if let Some(s) = snap {
            let vis: Vec<&DeviceInfo> = s
                .devices
                .iter()
                .filter(|d| !self.config.hidden_ids.contains(&d.id))
                .collect();
            let conn = vis.iter().filter(|d| d.connected).count();
            let low = vis.iter().filter(|d| d.connected).filter_map(|d| d.battery).min();
            (conn, vis.len(), low)
        } else {
            (0, 0, None)
        };

        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
            let col = lowest.map(|b| self.battery_color(b)).unwrap_or(if conn_count > 0 { accent } else { TEXT_MUTED });
            ui.painter().circle_stroke(rect.center(), 9.0, Stroke::new(1.8_f32, col));
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "ᛒ",
                egui::FontId::proportional(13.0),
                col,
            );
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.label(RichText::new("Bluetooth Monitor").color(TEXT_PRI).size(16.0).strong());
                let sub = if total_count == 0 {
                    tr("No devices connected")
                } else {
                    trf("{0} of {1} devices connected", &[&conn_count.to_string(), &total_count.to_string()])
                };
                ui.label(RichText::new(sub).color(TEXT_DIM).size(11.0));
            });

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let gear = ui
                    .add(
                        egui::Button::new(
                            RichText::new(if self.show_settings { "←" } else { "⚙" })
                                .size(14.0)
                                .color(TEXT_PRI),
                        )
                        .fill(SURFACE)
                        .stroke(Stroke::new(1.0_f32, TRACK))
                        .min_size(Vec2::new(28.0, 26.0)),
                    )
                    .on_hover_text(if self.show_settings { tr("Back") } else { tr("Settings") });
                if gear.clicked() {
                    self.show_settings = !self.show_settings;
                }

                if !self.show_settings {
                    if let Some(low) = lowest {
                        let c = self.battery_color(low);
                        Frame::none()
                            .fill(SURFACE)
                            .stroke(Stroke::new(1.0_f32, c.linear_multiply(0.7)))
                            .rounding(Rounding::same(10.0))
                            .inner_margin(Margin::symmetric(8.0, 3.0))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(trf("Lowest battery {0}%", &[&low.to_string()]))
                                        .color(c)
                                        .size(11.0),
                                );
                            });
                    }
                }
            });
        });
    }

    fn draw_main(&mut self, ui: &mut Ui, s: &Snapshot, accent: Color32) {
        if let Some(ref err) = s.error {
            Frame::none()
                .fill(SURFACE)
                .stroke(Stroke::new(1.0_f32, COL_CRIT))
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::same(10.0))
                .show(ui, |ui| {
                    ui.label(RichText::new(trf("Error: {0}", &[err])).color(COL_CRIT).size(11.5));
                });
            ui.add_space(10.0);
        }

        // Connection map / Receivers
        if !s.adapters.is_empty() || !s.receivers.is_empty() {
            section_heading(ui, &tr("Receivers"));
            Frame::none()
                .fill(SURFACE)
                .stroke(Stroke::new(1.0_f32, TRACK))
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::symmetric(10.0, 8.0))
                .show(ui, |ui| {
                    for a in &s.adapters {
                        ui.horizontal(|ui| {
                            let ok = a.status.eq_ignore_ascii_case("OK");
                            let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                            ui.painter().circle_filled(
                                dot_rect.center(),
                                3.5,
                                if ok { accent } else { TEXT_MUTED },
                            );
                            ui.label(RichText::new(&a.name).color(TEXT_PRI).size(12.0));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(&a.status).color(TEXT_DIM).size(11.0));
                            });
                        });
                    }
                    for r in &s.receivers {
                        ui.horizontal(|ui| {
                            let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                            ui.painter().circle_filled(
                                dot_rect.center(),
                                3.5,
                                COL_OK,
                            );
                            ui.label(RichText::new(&r.name).color(TEXT_PRI).size(12.0));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(&r.kind).color(TEXT_DIM).size(11.0));
                            });
                        });
                    }
                });
            ui.add_space(12.0);
        }

        // Devices
        section_heading(ui, &tr("Devices"));
        let hidden_count = s
            .devices
            .iter()
            .filter(|d| self.config.hidden_ids.contains(&d.id))
            .count();
        let mut toggle_hide: Option<String> = None;

        let shown: Vec<&DeviceInfo> = s
            .devices
            .iter()
            .filter(|d| {
                (self.show_hidden || !self.config.hidden_ids.contains(&d.id))
                    && (self.config.show_disconnected || d.connected)
            })
            .collect();

        if shown.is_empty() {
            ui.label(
                RichText::new(tr("No receiver or battery-powered device found."))
                    .color(TEXT_DIM)
                    .size(12.0),
            );
        } else {
            for d in shown {
                let is_hidden = self.config.hidden_ids.contains(&d.id);
                Frame::none()
                    .fill(SURFACE)
                    .stroke(Stroke::new(
                        1.0_f32,
                        if d.connected { TRACK } else { Color32::from_rgb(32, 32, 36) },
                    ))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(Margin::symmetric(10.0, 8.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let badge = match d.kind.as_str() {
                                "mouse" => "🖱",
                                "keyboard" => "⌨",
                                "headset" => "🎧",
                                "speaker" => "🔊",
                                "controller" => "🎮",
                                _ => "◦",
                            };
                            ui.label(RichText::new(badge).size(14.0).color(if d.connected { TEXT_PRI } else { TEXT_MUTED }));
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(&d.name)
                                        .color(if d.connected { TEXT_PRI } else { TEXT_DIM })
                                        .strong()
                                        .size(12.5),
                                );
                                let mut meta = vec![d.transport.clone()];
                                if !d.connected {
                                    meta.push(tr("not connected"));
                                } else if d.battery.is_none() {
                                    meta.push(tr("no battery reading"));
                                }
                                if let Some(ref addr) = d.address {
                                    meta.push(addr.clone());
                                }
                                ui.label(RichText::new(meta.join("  ·  ")).color(TEXT_MUTED).size(10.5));
                            });

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let eye = ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(if is_hidden { "👁" } else { "×" })
                                                .size(11.0)
                                                .color(TEXT_MUTED),
                                        )
                                        .frame(false),
                                    )
                                    .on_hover_text(if is_hidden { "Show" } else { "Hide" });
                                if eye.clicked() {
                                    toggle_hide = Some(d.id.clone());
                                }

                                if let Some(bat) = d.battery {
                                    let col = self.battery_color(bat);
                                    ui.label(RichText::new(format!("{bat}%")).color(col).strong().size(13.0));
                                }
                            });
                        });
                        if let Some(bat) = d.battery {
                            ui.add_space(4.0);
                            let col = self.battery_color(bat);
                            let w = ui.available_width().max(1.0);
                            let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 4.0), Sense::hover());
                            ui.painter().rect_filled(rect, 2.0, TRACK);
                            let fill = egui::Rect::from_min_size(
                                rect.min,
                                Vec2::new(w * (bat as f32 / 100.0), 4.0),
                            );
                            ui.painter().rect_filled(fill, 2.0, col);
                        }
                    });
                ui.add_space(6.0);
            }
        }

        if let Some(id) = toggle_hide {
            if !self.config.hidden_ids.remove(&id) {
                self.config.hidden_ids.insert(id);
            }
            self.save_config();
        }

        if hidden_count > 0 {
            if ui
                .button(RichText::new(if self.show_hidden {
                    format!("Hide {hidden_count} hidden")
                } else {
                    format!("Show {hidden_count} hidden")
                }).size(11.0).color(TEXT_DIM))
                .clicked()
            {
                self.show_hidden = !self.show_hidden;
            }
            ui.add_space(6.0);
        }

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new("Bluetooth Settings").size(12.0).color(TEXT_PRI))
                        .fill(SURFACE)
                        .stroke(Stroke::new(1.0_f32, TRACK))
                        .min_size(Vec2::new(0.0, 28.0)),
                )
                .clicked()
            {
                open_bluetooth_settings();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("↻").size(13.0).color(TEXT_DIM))
                            .fill(SURFACE)
                            .stroke(Stroke::new(1.0_f32, TRACK))
                            .min_size(Vec2::new(28.0, 28.0)),
                    )
                    .clicked()
                {
                    let _ = self.collector.tx.send(CollectorCmd::RefreshNow);
                }
            });
        });

        ui.add_space(6.0);
        ui.label(
            RichText::new(format!("Maprisma Bluetooth Monitor v{APP_VERSION} (Windows)"))
                .color(TEXT_MUTED)
                .size(10.0),
        );
    }

    fn draw_settings(&mut self, ui: &mut Ui) {
        let mut changed = false;
        Frame::none()
            .fill(SURFACE)
            .stroke(Stroke::new(1.0_f32, TRACK))
            .rounding(Rounding::same(8.0))
            .inner_margin(Margin::same(12.0))
            .show(ui, |ui| {
                ui.label(RichText::new(tr("Language")).strong().color(TEXT_PRI).size(12.5));
                let cur = if self.config.language == "system" {
                    trf("System ({0})", &[system_language_name()])
                } else {
                    LANGUAGES
                        .iter()
                        .find(|&&(c, _)| c == self.config.language)
                        .map(|&(_, n)| n.to_string())
                        .unwrap_or_else(|| "English".to_string())
                };
                egui::ComboBox::from_id_salt("bt_lang")
                    .selected_text(cur)
                    .show_ui(ui, |ui| {
                        let sys = trf("System ({0})", &[system_language_name()]);
                        if ui.selectable_value(&mut self.config.language, "system".to_string(), sys).changed() {
                            changed = true;
                        }
                        for &(c, n) in LANGUAGES {
                            if ui.selectable_value(&mut self.config.language, c.to_string(), n).changed() {
                                changed = true;
                            }
                        }
                    });

                ui.add_space(10.0);
                if ui.checkbox(&mut self.config.show_disconnected, "Show disconnected devices").changed() {
                    changed = true;
                }

                ui.add_space(10.0);
                ui.label(RichText::new("Low battery warning").strong().color(TEXT_PRI).size(12.5));
                ui.label(RichText::new(tr("At this level or less the icon turns orange")).color(TEXT_DIM).size(11.0));
                ui.horizontal(|ui| {
                    for v in [10u8, 15, 20, 25, 30] {
                        if ui.selectable_label(self.config.low_battery == v, format!("{v}%")).clicked() {
                            self.config.low_battery = v;
                            changed = true;
                        }
                    }
                });

                ui.add_space(10.0);
                ui.label(RichText::new("Critical battery warning").strong().color(TEXT_PRI).size(12.5));
                ui.label(RichText::new(tr("At this level or less the icon turns red")).color(TEXT_DIM).size(11.0));
                ui.horizontal(|ui| {
                    for v in [5u8, 10, 15] {
                        if ui.selectable_label(self.config.critical_battery == v, format!("{v}%")).clicked() {
                            self.config.critical_battery = v;
                            changed = true;
                        }
                    }
                });

                ui.add_space(10.0);
                ui.label(RichText::new("Refresh interval").strong().color(TEXT_PRI).size(12.5));
                ui.horizontal(|ui| {
                    for s in [5u64, 10, 15, 30, 60] {
                        if ui.selectable_label(self.config.refresh_interval == s, format!("{s} s")).clicked() {
                            self.config.refresh_interval = s;
                            changed = true;
                        }
                    }
                });

                ui.add_space(10.0);
                let mut permanent_tray = self.config.permanent_tray;
                if ui.checkbox(&mut permanent_tray, tr("Permanent tray icon")).changed() {
                    self.tray_error = None;
                    if permanent_tray {
                        if self.tray.is_none() {
                            self.tray = AppTray::new();
                        }
                        if self.tray.is_some() {
                            self.config.permanent_tray = true;
                            changed = true;
                        } else {
                            self.tray_error = Some(tr("Could not update the tray setting."));
                        }
                    } else {
                        let clear_autostart = has_run_entry(RUN_VALUE);
                        if clear_autostart && set_autostart_enabled(RUN_VALUE, false).is_err() {
                            self.tray_error = Some(tr("Could not update the tray setting."));
                        } else {
                            self.autostart_in_tray = false;
                            self.config.permanent_tray = false;
                            self.tray = None;
                            changed = true;
                        }
                    }
                }
                ui.label(
                    RichText::new(tr("Keep the app icon in the system tray when the window is closed."))
                        .color(TEXT_DIM)
                        .size(11.0),
                );

                ui.add_space(6.0);
                let mut autostart = self.autostart_in_tray;
                if ui.checkbox(&mut autostart, tr("Autostart as tray icon")).changed() {
                    self.tray_error = None;
                    if autostart {
                        if self.tray.is_none() {
                            self.tray = AppTray::new();
                        }
                        if self.tray.is_none() {
                            self.tray_error = Some(tr("Could not update the tray setting."));
                        } else if set_autostart_enabled(RUN_VALUE, true).is_err() {
                            if !self.config.permanent_tray {
                                self.tray = None;
                            }
                            self.tray_error = Some(tr("Could not update the tray setting."));
                        } else {
                            self.autostart_in_tray = true;
                            if !self.config.permanent_tray {
                                self.config.permanent_tray = true;
                                changed = true;
                            }
                        }
                    } else if set_autostart_enabled(RUN_VALUE, false).is_err() {
                        self.tray_error = Some(tr("Could not update the tray setting."));
                    } else {
                        self.autostart_in_tray = false;
                    }
                }
                ui.label(
                    RichText::new(tr("Start silently in the system tray when signing in to Windows."))
                        .color(TEXT_DIM)
                        .size(11.0),
                );
                if let Some(ref err) = self.tray_error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(err).color(COL_CRIT).size(11.0));
                }
            });
        if changed {
            self.config = self.config.clone().sanitized();
            self.save_config();
        }
    }
}

fn section_heading(ui: &mut Ui, label: &str) {
    ui.label(RichText::new(label.to_uppercase()).color(TEXT_MUTED).size(10.5).strong());
    ui.add_space(4.0);
}

fn apply_visuals(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = BG;
    visuals.panel_fill = BG;
    visuals.faint_bg_color = SURFACE;
    visuals.extreme_bg_color = BG;
    visuals.override_text_color = Some(TEXT_PRI);
    ctx.set_visuals(visuals);
}

#[cfg(windows)]
fn enable_dark_titlebar(cc: &eframe::CreationContext<'_>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
    if let Ok(handle) = cc.window_handle() {
        if let RawWindowHandle::Win32(h) = handle.as_raw() {
            let hwnd = h.hwnd.get() as *mut std::ffi::c_void;
            let enabled: i32 = 1;
            unsafe {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                    &enabled as *const i32 as *const std::ffi::c_void,
                    std::mem::size_of::<i32>() as u32,
                );
            }
        }
    }
}

#[cfg(not(windows))]
fn enable_dark_titlebar(_cc: &eframe::CreationContext<'_>) {}
