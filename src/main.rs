#![windows_subsystem = "windows"]

mod audio;
mod config;
mod engine;
mod ui;

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use eframe::egui;

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    if let [_, flag, input, output] = args.as_slice() {
        if flag == "--process" {
            if let Err(e) = process_file(input, output) {
                eprintln!("{e:#}");
                std::process::exit(1);
            }
            return Ok(());
        }
    }
    if !single_instance() {
        return Ok(());
    }
    let minimized = args.iter().any(|a| a == "--minimized");
    let settings = config::Settings::load();
    let shared = Arc::new(audio::Shared::default());
    shared.enabled.store(settings.enabled, Relaxed);
    *shared.settings.lock().unwrap() = settings;

    let (rgba, size) = ui::icon_rgba(64);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Voice Isolation")
            .with_inner_size([340.0, 360.0])
            .with_resizable(false)
            .with_maximize_button(false)
            .with_icon(egui::IconData { rgba, width: size, height: size }),
        ..Default::default()
    };
    eframe::run_native(
        "Voice Isolation",
        options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            audio::spawn(shared.clone(), move || ctx.request_repaint());
            Ok(Box::new(ui::App::new(cc, shared, minimized)))
        }),
    )
}

fn process_file(input: &str, output: &str) -> anyhow::Result<()> {
    let mut reader = hound::WavReader::open(input)?;
    let spec = reader.spec();
    anyhow::ensure!(
        spec.sample_rate == engine::SAMPLE_RATE as u32 && spec.channels == 1,
        "input must be 48 kHz mono"
    );
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader.samples::<i32>().map(|s| s.map(|v| v as f32 / scale)).collect::<Result<_, _>>()?
        }
    };
    let mut dn = engine::Denoiser::new(engine::Backend::Cpu)?;
    let out_spec = hound::WavSpec { channels: 1, sample_rate: engine::SAMPLE_RATE as u32, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut writer = hound::WavWriter::create(output, out_spec)?;
    for chunk in samples.chunks(engine::HOP) {
        let mut hop = [0f32; engine::HOP];
        hop[..chunk.len()].copy_from_slice(chunk);
        dn.process(&mut hop)?;
        for s in &hop[..chunk.len()] {
            writer.write_sample(*s)?;
        }
    }
    writer.finalize()?;
    Ok(())
}

fn single_instance() -> bool {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SW_SHOW, SetForegroundWindow, ShowWindow};
    use windows::core::w;
    unsafe {
        let _ = CreateMutexW(None, false, w!("VoiceIsolation.SingleInstance"));
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return true;
        }
        if let Ok(h) = FindWindowW(None, w!("Voice Isolation")) {
            let _ = ShowWindow(h, SW_SHOW);
            let _ = SetForegroundWindow(h);
        }
    }
    false
}
