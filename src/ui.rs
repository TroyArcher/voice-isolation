use std::sync::atomic::AtomicIsize;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, Color32, RichText, vec2};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, PostThreadMessageW, QS_ALLINPUT,
    SW_RESTORE, SW_SHOWNORMAL, SetForegroundWindow, ShowWindow, TranslateMessage, WM_APP,
};
use windows::core::{PCWSTR, w};

use crate::audio::{CABLE_CAPTURE, Problem, Shared};
use crate::config;
use crate::engine::{Backend, HOP_BUDGET_US};

const ACCENT: Color32 = Color32::from_rgb(118, 185, 0);

static HWND_OPEN: AtomicIsize = AtomicIsize::new(0);
static CTX: Mutex<Option<egui::Context>> = Mutex::new(None);
pub const WM_SHOW: u32 = WM_APP + 1;

pub fn repaint() {
    if let Some(c) = CTX.lock().unwrap().as_ref() {
        c.request_repaint();
    }
}

pub fn open_window(main_thread: u32) {
    let h = HWND_OPEN.load(Relaxed);
    if h != 0 {
        show_window(h);
    } else {
        unsafe {
            let _ = PostThreadMessageW(main_thread, WM_SHOW, WPARAM(0), LPARAM(0));
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum TrayState {
    Starting,
    On,
    Paused,
    Problem,
}

impl TrayState {
    fn color(self) -> [u8; 3] {
        match self {
            TrayState::Starting => [140, 140, 140],
            TrayState::On => [118, 185, 0],
            TrayState::Paused => [215, 160, 30],
            TrayState::Problem => [215, 70, 55],
        }
    }
}

/// The tray lives on its own thread with its own message loop, so it stays current
/// whether or not the window exists.
pub fn spawn_tray(shared: Arc<Shared>, main_thread: u32) {
    std::thread::spawn(move || {
        let show = MenuItem::with_id("show", "Open Voice Isolation", true, None);
        let toggle = CheckMenuItem::with_id("toggle", "Noise removal", true, true, None);
        let quit = MenuItem::with_id("quit", "Quit", true, None);
        let menu = Menu::new();
        let _ = menu.append_items(&[&show, &toggle, &PredefinedMenuItem::separator(), &quit]);
        let icon = |state: TrayState| {
            let (rgba, size) = icon_rgba(32, state.color());
            tray_icon::Icon::from_rgba(rgba, size, size).unwrap()
        };
        let Ok(tray) = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Voice Isolation")
            .with_icon(icon(TrayState::Starting))
            .build()
        else {
            return;
        };
        TrayIconEvent::set_event_handler(Some(move |e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, .. } = e {
                open_window(main_thread);
            }
        }));
        let sh = shared.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| match e.id.0.as_str() {
            "show" => open_window(main_thread),
            "toggle" => {
                let on = !sh.enabled.load(Relaxed);
                sh.enabled.store(on, Relaxed);
                sh.update_quiet(|s| s.enabled = on);
                repaint();
            }
            "quit" => {
                sh.quit.store(true, Relaxed);
                std::thread::sleep(Duration::from_millis(100));
                std::process::exit(0);
            }
            _ => {}
        })));

        let mut shown: Option<(TrayState, String)> = None;
        let mut msg = MSG::default();
        loop {
            unsafe {
                MsgWaitForMultipleObjects(None, false, 500, QS_ALLINPUT);
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            let status = shared.status.lock().unwrap().clone();
            let enabled = shared.enabled.load(Relaxed);
            let state = if shared.cable_missing.load(Relaxed) || (!status.running && !status.message.starts_with("Starting")) {
                TrayState::Problem
            } else if !status.running {
                TrayState::Starting
            } else if enabled {
                TrayState::On
            } else {
                TrayState::Paused
            };
            let text = match state {
                TrayState::On => format!("Voice Isolation: on\n{}", status.message),
                TrayState::Paused => "Voice Isolation: paused".to_string(),
                TrayState::Starting => "Voice Isolation: starting".to_string(),
                TrayState::Problem => format!("Voice Isolation: {}", status.message),
            };
            let text: String = text.chars().take(120).collect();
            if shown.as_ref() != Some(&(state, text.clone())) {
                let _ = tray.set_icon(Some(icon(state)));
                let _ = tray.set_tooltip(Some(&text));
                toggle.set_checked(enabled);
                shown = Some((state, text));
            }
        }
    });
}

/// Runs the window until it is closed; the GL context and UI memory are freed on return.
pub fn run(shared: Arc<Shared>) {
    let (rgba, size) = icon_rgba(64, [118, 185, 0]);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Voice Isolation")
            .with_inner_size([340.0, 340.0])
            .with_resizable(false)
            .with_maximize_button(false)
            .with_icon(egui::IconData { rgba, width: size, height: size }),
        ..Default::default()
    };
    let _ = eframe::run_native(
        "Voice Isolation",
        options,
        Box::new(move |cc| {
            if let Ok(RawWindowHandle::Win32(h)) = cc.window_handle().map(|h| h.as_raw()) {
                HWND_OPEN.store(h.hwnd.get(), Relaxed);
            }
            *CTX.lock().unwrap() = Some(cc.egui_ctx.clone());
            Ok(Box::new(App {
                shared,
                inputs: crate::audio::list_inputs(),
                no_ducking: config::ducking_disabled(),
                mic_name: if crate::cable::renamed() { crate::cable::MIC_NAME } else { CABLE_CAPTURE },
                height: 0.0,
            }))
        }),
    );
    HWND_OPEN.store(0, Relaxed);
    *CTX.lock().unwrap() = None;
}

pub fn install_cable(shared: Arc<Shared>) {
    if shared.cable_installing.swap(true, Relaxed) {
        return;
    }
    std::thread::spawn(move || {
        let message = crate::cable::install().unwrap_or_else(|e| format!("{e:#}"));
        *shared.notice.lock().unwrap() = Some(message);
        shared.cable_installing.store(false, Relaxed);
        repaint();
    });
}

struct App {
    shared: Arc<Shared>,
    inputs: Vec<(String, String)>,
    no_ducking: bool,
    mic_name: &'static str,
    height: f32,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let sh = self.shared.clone();
        let status = sh.status.lock().unwrap().clone();
        let settings = sh.settings.lock().unwrap().clone();
        let mut enabled = sh.enabled.load(Relaxed);

        let content = egui::CentralPanel::default().show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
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
                .or_else(|| settings.input_device.as_ref().map(|_| {
                    format!("{} (unplugged)", settings.input_name.as_deref().unwrap_or("Selected microphone"))
                }))
                .unwrap_or_else(|| "Windows default".into());
            ui.label("Microphone");
            let combo = egui::ComboBox::from_id_salt("mic")
                .width(ui.available_width())
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    let mut choice = settings.input_device.clone();
                    ui.selectable_value(&mut choice, None, "Windows default");
                    for (id, name) in &self.inputs {
                        ui.selectable_value(&mut choice, Some(id.clone()), name);
                    }
                    if choice != settings.input_device {
                        let name = choice.as_ref().and_then(|id| self.inputs.iter().find(|d| &d.0 == id)).map(|d| d.1.clone());
                        sh.update(|s| {
                            s.input_device = choice;
                            s.input_name = name;
                        });
                    }
                });
            if combo.response.clicked() {
                self.inputs = crate::audio::list_inputs();
            }

            ui.horizontal(|ui| {
                ui.label("Strength");
                let mut pct = sh.strength.get() * 100.0;
                let r = ui.add(egui::Slider::new(&mut pct, 0.0..=100.0).suffix("%").fixed_decimals(0));
                if r.changed() {
                    sh.strength.set(pct / 100.0);
                }
                if r.drag_stopped() || (r.changed() && !r.dragged()) {
                    sh.update_quiet(|s| s.strength = pct / 100.0);
                }
            })
            .response
            .on_hover_text("Lower settings keep more of the natural fade at the end of words, at the cost of a little background noise.");

            let (lin, lout) = (sh.level_in.get(), sh.level_out.get());
            meter(ui, "In", lin);
            meter(ui, "Out", lout);

            let dot = match (status.running, enabled) {
                (true, true) => ACCENT,
                (true, false) => Color32::from_rgb(200, 160, 40),
                _ => Color32::from_rgb(220, 80, 60),
            };
            ui.horizontal_wrapped(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, dot);
                ui.label(&status.message);
            });
            if status.running {
                let detail = if enabled {
                    let load = sh.infer_us.get() as f64 / HOP_BUDGET_US * 100.0;
                    format!("Noise removal on {} · {load:.0}% of real-time budget", status.device)
                } else {
                    "Paused · your microphone passes through unchanged".to_string()
                };
                let r = ui.label(RichText::new(detail).small().weak());
                if !status.note.is_empty() {
                    r.on_hover_text(&status.note);
                }
            }
            if status.problem == Problem::MicBlocked && ui.button("Open microphone privacy settings").clicked() {
                open_url("ms-settings:privacy-microphone");
            }
            if let Some(notice) = sh.notice.lock().unwrap().clone() {
                ui.label(RichText::new(notice).small());
            }
            if sh.cable_missing.load(Relaxed) {
                let busy = sh.cable_installing.load(Relaxed);
                let text = if busy { "Installing audio driver…" } else { "Install the VB-CABLE audio driver" };
                if ui.add_enabled(!busy, egui::Button::new(text)).clicked() {
                    install_cable(sh.clone());
                }
            }
            let update = sh.update.lock().unwrap().clone();
            if let Some(asset) = update {
                if ui.button(format!("Restart to update to {}", asset.Version)).clicked() {
                    crate::update::apply_and_restart(&asset);
                }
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
            if ui
                .checkbox(&mut self.no_ducking, "Never lower other apps' volume during calls")
                .on_hover_text("Sets Windows Sound → Communications to “Do nothing”.")
                .changed()
            {
                if !settings.ducking_saved {
                    let original = config::ducking_value();
                    sh.update_quiet(|s| {
                        s.ducking_saved = true;
                        s.ducking_original = original;
                    });
                }
                config::set_ducking_disabled(self.no_ducking);
            }
            ui.label(RichText::new(format!("In Discord, Zoom or Teams, choose “{}” as your microphone.", self.mic_name)).small());
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Version {} · by Troy Archer ·", env!("CARGO_PKG_VERSION"))).small().weak());
                ui.hyperlink_to(RichText::new("GitHub").small(), "https://github.com/TroyArcher/voice-isolation");
            });
            ui.cursor().top()
        });

        let height = (content.inner + 4.0).ceil().clamp(200.0, 700.0);
        if (height - self.height).abs() > 1.0 {
            self.height = height;
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(340.0, height)));
        }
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

fn show_window(hwnd: isize) {
    let h = HWND(hwnd as *mut _);
    unsafe {
        let _ = ShowWindow(h, SW_RESTORE);
        let _ = SetForegroundWindow(h);
    }
}

fn open_url(url: &str) {
    let w: Vec<u16> = url.encode_utf16().chain([0]).collect();
    unsafe {
        ShellExecuteW(None, w!("open"), PCWSTR(w.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

pub fn icon_rgba(size: u32, color: [u8; 3]) -> (Vec<u8>, u32) {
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
            let (r, g, b) = if on_bar { (255, 255, 255) } else { (color[0], color[1], color[2]) };
            px[i..i + 4].copy_from_slice(&[r, g, b, (a * 255.0) as u8]);
        }
    }
    (px, size)
}
