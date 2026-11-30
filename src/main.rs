#![windows_subsystem = "windows"]

mod audio;
mod cable;
mod config;
mod engine;
mod policy;
mod ui;
mod update;

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateEventW, CreateMutexW, GetCurrentThreadId, INFINITE, SetEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, FindWindowW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
    SW_RESTORE, SetForegroundWindow, ShowWindow, TranslateMessage,
};
use windows::core::w;

fn main() -> eframe::Result {
    let mut first_run = false;
    velopack::VelopackApp::build()
        .on_first_run(|_| first_run = true)
        .on_before_uninstall_fast_callback(|_| {
            config::set_autostart(false);
            config::remove_all();
        })
        .run();
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--setup-cable") => {
            let _ = cable::elevated_setup(args.get(2).map(std::path::Path::new));
            return Ok(());
        }
        Some("--rename-cable") => {
            let _ = cable::elevated_setup(None);
            return Ok(());
        }
        _ => {}
    }
    if let [_, flag, input, output] = args.as_slice() {
        if flag == "--process" {
            if let Err(e) = process_file(input, output) {
                eprintln!("{e:#}");
                std::process::exit(1);
            }
            return Ok(());
        }
    }
    let Some(show_event) = single_instance() else { return Ok(()) };
    let _ = wasapi::initialize_sta();
    let minimized = args.iter().any(|a| a == "--minimized");
    let settings = config::Settings::load();
    let shared = Arc::new(audio::Shared::default());
    shared.enabled.store(settings.enabled, Relaxed);
    shared.strength.set(settings.strength);
    *shared.settings.lock().unwrap() = settings;

    audio::spawn(shared.clone(), ui::repaint);
    update::spawn(shared.clone());
    if update::installed() {
        config::set_autostart(true);
    }
    if !audio::cable_present() {
        if first_run {
            ui::install_cable(shared.clone());
        }
    } else if !shared.settings.lock().unwrap().rename_attempted && !cable::renamed() {
        shared.update_quiet(|s| s.rename_attempted = true);
        std::thread::spawn(|| cable::run_elevated("--rename-cable"));
    }
    let _tray = ui::tray(shared.clone(), unsafe { GetCurrentThreadId() });
    if !minimized {
        ui::run(shared.clone());
    }
    loop {
        wait_for_show(show_event);
        ui::run(shared.clone());
    }
}

fn wait_for_show(event: HANDLE) {
    let mut msg = MSG::default();
    loop {
        let r = unsafe { MsgWaitForMultipleObjects(Some(&[event]), false, INFINITE, QS_ALLINPUT) };
        if r == WAIT_OBJECT_0 {
            return;
        }
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == ui::WM_SHOW {
                return;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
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

fn single_instance() -> Option<HANDLE> {
    unsafe {
        let _ = CreateMutexW(None, false, w!("VoiceIsolation.SingleInstance"));
        let first = GetLastError() != ERROR_ALREADY_EXISTS;
        let event = CreateEventW(None, false, false, w!("VoiceIsolation.Show")).ok()?;
        if first {
            return Some(event);
        }
        match FindWindowW(None, w!("Voice Isolation")) {
            Ok(h) if !h.is_invalid() => {
                let _ = ShowWindow(h, SW_RESTORE);
                let _ = SetForegroundWindow(h);
            }
            _ => {
                let _ = SetEvent(event);
            }
        }
        None
    }
}
