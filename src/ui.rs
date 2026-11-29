use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use eframe::egui::{self, Color32, RichText, vec2};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOW, SetForegroundWindow, ShowWindow};

use crate::audio::{CABLE_CAPTURE, Shared};
use crate::config;
use crate::engine::{Backend, HOP_BUDGET_US};

const ACCENT: Color32 = Color32::from_rgb(118, 185, 0);

pub struct App {
    shared: Arc<Shared>,
    hwnd: isize,
    inputs: Vec<(String, String)>,
    autostart: bool,
    no_ducking: bool,
    _tray: TrayIcon,
}

impl App {
    pub fn new(cc: &eframe::CreationContext, shared: Arc<Shared>, minimized: bool) -> Self {
        let hwnd = match cc.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
            _ => 0,
        };

        let toggle = MenuItem::with_id("toggle", "Toggle noise removal", true, None);
        let show = MenuItem::with_id("show", "Open", true, None);
        let quit = MenuItem::with_id("quit", "Quit", true, None);
        let menu = Menu::new();
        let _ = menu.append_items(&[&show, &toggle, &PredefinedMenuItem::separator(), &quit]);
        let (rgba, size) = icon_rgba(32);
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Voice Isolation")
            .with_icon(tray_icon::Icon::from_rgba(rgba, size, size).unwrap())
            .build()
            .expect("tray icon");

        let ctx = cc.egui_ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, .. } = e {
                show_window(hwnd, true);
                ctx.request_repaint();
            }
        }));
        let ctx = cc.egui_ctx.clone();
        let sh = shared.clone();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| match e.id.0.as_str() {
            "show" => {
                show_window(hwnd, true);
                ctx.request_repaint();
            }
            "toggle" => {
                let on = !sh.enabled.load(Relaxed);
                sh.enabled.store(on, Relaxed);
                sh.update_quiet(|s| s.enabled = on);
                ctx.request_repaint();
            }
            "quit" => {
                sh.quit.store(true, Relaxed);
                std::thread::sleep(Duration::from_millis(100));
                std::process::exit(0);
            }
            _ => {}
        })));

        if minimized {
            show_window(hwnd, false);
        }

        Self {
            shared,
            hwnd,
            inputs: crate::audio::list_inputs(),
            autostart: config::autostart(),
            no_ducking: config::ducking_disabled(),
            _tray: tray,
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            show_window(self.hwnd, false);
            return;
        }
        let sh = self.shared.clone();
        let status = sh.status.lock().unwrap().clone();
        let settings = sh.settings.lock().unwrap().clone();
        let mut enabled = sh.enabled.load(Relaxed);

        egui::CentralPanel::default().show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
            ui.horizontal(|ui| {
                ui.heading(RichText::new("Voice Isolation").strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if toggle(ui, &mut enabled).changed() {
                        sh.enabled.store(enabled, Relaxed);
                        sh.update_quiet(|s| s.enabled = enabled);
                    }
                });
            });

            let selected = settings
                .input_device
                .as_ref()
                .and_then(|id| self.inputs.iter().find(|d| &d.0 == id))
                .map(|d| d.1.clone())
                .unwrap_or_else(|| "System default".into());
            ui.label("Microphone");
            let combo = egui::ComboBox::from_id_salt("mic")
                .width(ui.available_width())
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    let mut choice = settings.input_device.clone();
                    ui.selectable_value(&mut choice, None, "System default");
                    for (id, name) in &self.inputs {
                        ui.selectable_value(&mut choice, Some(id.clone()), name);
                    }
                    if choice != settings.input_device {
                        sh.update(|s| s.input_device = choice);
                    }
                });
            if combo.response.clicked() {
                self.inputs = crate::audio::list_inputs();
            }

            let (lin, lout) = (sh.level_in.get(), sh.level_out.get());
            meter(ui, "In", lin);
            meter(ui, "Out", lout);

            let dot = if status.running { ACCENT } else { Color32::from_rgb(220, 80, 60) };
            ui.horizontal_wrapped(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, dot);
                ui.label(&status.message);
            });
            if status.running {
                let us = sh.infer_us.get();
                let load = us as f64 / HOP_BUDGET_US * 100.0;
                ui.label(RichText::new(format!("{} · {:.1} ms/frame ({load:.0}% of budget)", status.device, us / 1000.0)).small());
            }
            if !status.note.is_empty() {
                ui.label(RichText::new(&status.note).small().weak());
            }

            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Engine");
                let mut b = settings.backend;
                egui::ComboBox::from_id_salt("backend").selected_text(b.label()).show_ui(ui, |ui| {
                    for o in [Backend::Auto, Backend::Gpu, Backend::Cpu] {
                        ui.selectable_value(&mut b, o, o.label());
                    }
                });
                if b != settings.backend {
                    sh.update(|s| s.backend = b);
                }
            });
            if ui.checkbox(&mut self.autostart, "Start with Windows").changed() {
                config::set_autostart(self.autostart);
            }
            if ui
                .checkbox(&mut self.no_ducking, "Never lower other sounds during calls")
                .on_hover_text("Sets Windows Sound > Communications to \"Do nothing\"")
                .changed()
            {
                config::set_ducking_disabled(self.no_ducking);
            }
            ui.label(
                RichText::new(format!("In your call app, pick the microphone \"{CABLE_CAPTURE}\"."))
                    .small()
                    .weak(),
            );
        });

        ctx.request_repaint_after(Duration::from_millis(50));
    }
}

fn toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let size = vec2(40.0, 22.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, egui::Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool(resp.id, *on);
    let bg = if *on { ACCENT } else { ui.visuals().widgets.inactive.bg_fill };
    let r = rect.height() / 2.0;
    ui.painter().rect_filled(rect, r, bg);
    let x = egui::lerp(rect.left() + r..=rect.right() - r, t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), r - 3.0, Color32::WHITE);
    resp
}

fn meter(ui: &mut egui::Ui, label: &str, level: f32) {
    ui.horizontal(|ui| {
        ui.add_sized([28.0, 12.0], egui::Label::new(RichText::new(label).small()));
        let db = 20.0 * level.max(1e-5).log10();
        let frac = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 3.0, ui.visuals().extreme_bg_color);
        let mut fill = rect;
        fill.set_width(rect.width() * frac);
        ui.painter().rect_filled(fill, 3.0, ACCENT);
    });
}

fn show_window(hwnd: isize, show: bool) {
    if hwnd == 0 {
        return;
    }
    let h = HWND(hwnd as *mut _);
    unsafe {
        let _ = ShowWindow(h, if show { SW_SHOW } else { SW_HIDE });
        if show {
            let _ = SetForegroundWindow(h);
        }
    }
}

pub fn icon_rgba(size: u32) -> (Vec<u8>, u32) {
    let mut px = vec![0u8; (size * size * 4) as usize];
    let c = size as f32 / 2.0;
    for y in 0..size {
        for x in 0..size {
            let (dx, dy) = (x as f32 + 0.5 - c, y as f32 + 0.5 - c);
            let d = (dx * dx + dy * dy).sqrt();
            let a = (c - d).clamp(0.0, 1.0);
            let bars = [-0.5f32, 0.0, 0.5];
            let heights = [0.35f32, 0.6, 0.35];
            let on_bar = bars.iter().zip(heights).any(|(&bx, h)| {
                (dx / c - bx).abs() < 0.11 && (dy / c).abs() < h
            });
            let i = ((y * size + x) * 4) as usize;
            let (r, g, b) = if on_bar { (255, 255, 255) } else { (118, 185, 0) };
            px[i..i + 4].copy_from_slice(&[r, g, b, (a * 255.0) as u8]);
        }
    }
    (px, size)
}
