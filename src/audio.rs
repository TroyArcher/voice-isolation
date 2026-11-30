use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use wasapi::{
    AudioClientProperties, Device, DeviceEnumerator, DeviceState, Direction, Role, SampleType,
    StreamCategory, StreamMode, WaveFormat,
};

use crate::config::Settings;
use crate::engine::{Backend, Denoiser, HOP, SAMPLE_RATE};

pub const CABLE: &str = "VB-Audio Virtual Cable";
pub const CABLE_CAPTURE: &str = "CABLE Output";

#[derive(Default)]
pub struct Shared {
    pub settings: Mutex<Settings>,
    pub generation: AtomicU64,
    pub quit: AtomicBool,
    pub enabled: AtomicBool,
    pub status: Mutex<Status>,
    pub level_in: AtomicF32,
    pub level_out: AtomicF32,
    pub infer_us: AtomicF32,
    pub strength: AtomicF32,
    pub cable_missing: AtomicBool,
    pub cable_installing: AtomicBool,
    pub update: Mutex<Option<velopack::VelopackAsset>>,
    /// One-off message for the user (driver setup results and similar).
    pub notice: Mutex<Option<String>>,
}

#[derive(Default, Clone)]
pub struct Status {
    pub running: bool,
    pub message: String,
    pub device: &'static str,
    pub note: String,
    pub problem: Problem,
}

#[derive(Default, Clone, Copy, PartialEq)]
pub enum Problem {
    #[default]
    None,
    MicBlocked,
}

#[derive(Default)]
pub struct AtomicF32(AtomicU32);
impl AtomicF32 {
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }
    pub fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Relaxed)
    }
}

impl Shared {
    pub fn update(&self, f: impl FnOnce(&mut Settings)) {
        let mut s = self.settings.lock().unwrap();
        f(&mut s);
        s.save();
        self.generation.fetch_add(1, Relaxed);
    }
    pub fn update_quiet(&self, f: impl FnOnce(&mut Settings)) {
        let mut s = self.settings.lock().unwrap();
        f(&mut s);
        s.save();
    }
    pub fn set_status(&self, f: impl FnOnce(&mut Status)) {
        f(&mut self.status.lock().unwrap());
    }
}

pub fn spawn(shared: Arc<Shared>, repaint: impl Fn() + Send + 'static) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("audio".into())
        .spawn(move || {
            let _ = wasapi::initialize_mta();
            boost_thread();
            let mut denoiser: Option<(Backend, Denoiser)> = None;
            while !shared.quit.load(Relaxed) {
                let settings = shared.settings.lock().unwrap().clone();
                let generation = shared.generation.load(Relaxed);

                if denoiser.as_ref().map(|d| d.0) != Some(settings.backend) {
                    shared.set_status(|s| {
                        s.running = false;
                        s.message = "Starting…".into();
                    });
                    repaint();
                    match Denoiser::new(settings.backend) {
                        Ok(d) => {
                            shared.set_status(|s| {
                                s.device = d.device;
                                s.note = d.note.clone();
                            });
                            denoiser = Some((settings.backend, d));
                        }
                        Err(e) => {
                            shared.set_status(|s| s.message = format!("Couldn’t start noise removal: {e:#}"));
                            repaint();
                            thread::sleep(Duration::from_secs(2));
                            continue;
                        }
                    }
                }
                let dn = &mut denoiser.as_mut().unwrap().1;
                dn.reset();

                if let Err(e) = run(&shared, &settings, generation, dn, &repaint) {
                    let (message, problem) = explain(&e);
                    shared.set_status(|s| {
                        s.running = false;
                        s.message = message;
                        s.problem = problem;
                    });
                    shared.level_in.set(0.0);
                    shared.level_out.set(0.0);
                    repaint();
                    let until = Instant::now() + Duration::from_secs(2);
                    while Instant::now() < until
                        && shared.generation.load(Relaxed) == generation
                        && !shared.quit.load(Relaxed)
                    {
                        thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        })
        .expect("spawn audio thread")
}

fn run(
    shared: &Shared,
    settings: &Settings,
    generation: u64,
    dn: &mut Denoiser,
    repaint: &dyn Fn(),
) -> Result<()> {
    let enumerator = DeviceEnumerator::new()?;
    let (mic, substitute) = find_input(shared, &enumerator, settings.input_device.as_deref())?;
    let cable = find_cable(&enumerator);
    shared.cable_missing.store(cable.is_err(), Relaxed);
    let cable = cable?;
    let cable_id = cable.get_id().unwrap_or_default();
    let mic_name = mic.get_friendlyname().unwrap_or_default();

    let format = WaveFormat::new(32, 32, SampleType::Float, SAMPLE_RATE, 1, None);
    // Category Other + ducking opt-out: Windows must never treat us as call audio and duck other apps.
    let props = || AudioClientProperties::new().set_category(StreamCategory::Other);

    let mut capture = mic.get_iaudioclient()?;
    let _ = capture.set_properties(props());
    let (_, min_period) = capture.get_device_period()?;
    capture.initialize_client(
        &format,
        Direction::Capture,
        StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: min_period.max(100_000) },
        None,
    )?;
    let event = capture.set_get_eventhandle()?;
    let capture_client = capture.get_audiocaptureclient()?;

    let mut render = cable.get_iaudioclient()?;
    let _ = render.set_properties(props());
    render.initialize_client(
        &format,
        Direction::Render,
        StreamMode::PollingShared { autoconvert: true, buffer_duration_hns: 1_000_000 },
        None,
    )?;
    let render_client = render.get_audiorenderclient()?;
    let render_size = render.get_buffer_size()? as usize;

    for session in [capture.get_audiosessioncontrol(), render.get_audiosessioncontrol()].into_iter().flatten() {
        let _ = session.set_ducking_preference(true);
        let _ = session.set_display_name("Voice Isolation");
    }

    let silence = vec![0u8; HOP * 2 * 4];
    render_client.write_to_device(&silence, None)?;
    render.start_stream()?;
    capture.start_stream()?;

    shared.set_status(|s| {
        s.running = true;
        s.problem = Problem::None;
        s.message = if substitute {
            format!("{} (your selected microphone is unplugged)", mic_name)
        } else {
            mic_name
        };
    });
    repaint();

    let mut pkt = vec![0u8; capture.get_buffer_size()? as usize * 4];
    let mut pending: Vec<f32> = Vec::with_capacity(SAMPLE_RATE);
    let mut out: VecDeque<f32> = VecDeque::with_capacity(SAMPLE_RATE);
    let mut hop = [0f32; HOP];
    let mut bytes: Vec<u8> = Vec::with_capacity(render_size * 4);
    let mut was_enabled = shared.enabled.load(Relaxed);
    let mut level = (HOP * 9 / 4) as f32;
    let mut agc = Agc::default();
    let default_id = || enumerator.get_default_device(Direction::Capture).and_then(|d| d.get_id()).ok();
    let follow_default = settings.input_device.is_none();
    let start_default = default_id();
    let mut last_poll = Instant::now();

    let result = loop {
        if shared.quit.load(Relaxed) || shared.generation.load(Relaxed) != generation {
            break Ok(());
        }
        if event.wait_for_event(1000).is_err() {
            break Err(anyhow!("Microphone disconnected. Reconnecting…"));
        }
        if last_poll.elapsed() > Duration::from_secs(2) {
            last_poll = Instant::now();
            if follow_default && default_id() != start_default {
                break Ok(());
            }
            if substitute && settings.input_device.as_deref().is_some_and(|id| is_active(&enumerator, id)) {
                break Ok(());
            }
            guard_speakers(shared, &enumerator, &cable_id);
        }
        let enabled_now = shared.enabled.load(Relaxed);
        if enabled_now && !was_enabled {
            dn.reset();
        }
        was_enabled = enabled_now;

        let mut read_err = None;
        loop {
            match capture_client.get_next_packet_size() {
                Ok(Some(n)) if n > 0 => {}
                Ok(_) => break,
                Err(e) => {
                    read_err = Some(e);
                    break;
                }
            }
            match capture_client.read_from_device(&mut pkt) {
                Ok((n, _)) => pending.extend(pkt[..n as usize * 4].chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap()))),
                Err(e) => {
                    read_err = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = read_err {
            break Err(e).context("Couldn’t read from the microphone");
        }

        let mut peak_in = 0f32;
        let mut peak_out = 0f32;
        let mut failed = None;
        let mut pos = 0;
        while pending.len() - pos >= HOP {
            hop.copy_from_slice(&pending[pos..pos + HOP]);
            pos += HOP;
            peak_in = hop.iter().fold(peak_in, |m, s| m.max(s.abs()));
            let energy_in = hop.iter().map(|s| s * s).sum::<f32>() / HOP as f32;
            if enabled_now {
                dn.set_strength(shared.strength.get());
                let t = Instant::now();
                if let Err(e) = dn.process(&mut hop) {
                    failed = Some(e);
                    break;
                }
                let us = t.elapsed().as_secs_f32() * 1e6;
                shared.infer_us.set(shared.infer_us.get() * 0.95 + us * 0.05);
                agc.process(&mut hop, energy_in);
            }
            peak_out = hop.iter().fold(peak_out, |m, s| m.max(s.abs()));
            out.extend(hop);
        }
        pending.drain(..pos);
        if let Some(e) = failed {
            break Err(e).context("Noise removal stopped unexpectedly");
        }
        shared.level_in.set(peak_in.max(shared.level_in.get() * 0.8));
        shared.level_out.set(peak_out.max(shared.level_out.get() * 0.8));

        // Hold the cable queue near 2.25 hops (a hop can arrive 20 ms apart); drift is absorbed one sample at a time.
        let padding = render.get_current_padding()? as usize;
        let space = render_size - padding;
        let queued = padding + out.len();
        level = level * 0.99 + queued as f32 * 0.01;
        if queued > HOP * 5 {
            out.drain(..(queued - HOP * 2).min(out.len()));
            level = (HOP * 2) as f32;
        } else if level > (HOP * 11 / 4) as f32 {
            stretch(&mut out, -1);
        } else if level < (HOP * 7 / 4) as f32 {
            stretch(&mut out, 1);
        }
        let n = out.len().min(space);
        bytes.clear();
        for s in out.drain(..n) {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        if padding + n < HOP / 8 && space - n >= HOP / 4 {
            bytes.resize(bytes.len() + HOP / 4 * 4, 0);
        }
        if !bytes.is_empty() {
            render_client.write_to_device(&bytes, None)?;
        }
    };

    let _ = capture.stop_stream();
    let _ = render.stop_stream();
    shared.set_status(|s| s.running = false);
    result
}

/// Brings speech to a steady loudness. It only adapts on frames the model kept most of
/// (speech), never on frames it suppressed (noise), so residual noise is not pumped up.
struct Agc {
    level: f32,
    gain: f32,
    energy_in: f32,
    energy_out: f32,
}

impl Default for Agc {
    fn default() -> Self {
        Self { level: AGC_TARGET, gain: 1.0, energy_in: 0.0, energy_out: 0.0 }
    }
}

const AGC_TARGET: f32 = 0.1;

impl Agc {
    fn process(&mut self, hop: &mut [f32; HOP], energy_in: f32) {
        let energy_out = hop.iter().map(|s| s * s).sum::<f32>() / HOP as f32;
        self.energy_in += (energy_in - self.energy_in) * 0.25;
        self.energy_out += (energy_out - self.energy_out) * 0.25;
        let speech = self.energy_out > 0.003 * 0.003 && self.energy_out > self.energy_in * 0.063;
        let rms = energy_out.sqrt();
        if speech && rms > 0.003 {
            let k = if rms > self.level { 0.3 } else { 0.02 };
            self.level += (rms - self.level) * k;
        }
        let want = (AGC_TARGET / self.level.max(1e-4)).clamp(0.5, 8.0);
        for s in hop.iter_mut() {
            self.gain += (want - self.gain) * 0.0005;
            let v = *s * self.gain;
            let a = v.abs();
            *s = if a > 0.9 { v.signum() * (0.9 + 0.1 * ((a - 0.9) / 0.1).tanh()) } else { v };
        }
    }
}

const XFADE: usize = 96;

fn stretch(out: &mut VecDeque<f32>, delta: i32) {
    if out.len() <= XFADE + 1 {
        return;
    }
    let mut src = [0f32; XFADE];
    for (d, s) in src.iter_mut().zip(out.iter()) {
        *d = *s;
    }
    let m = (XFADE as i32 + delta) as usize;
    let at = |j: usize| {
        let x = j as f32 * (XFADE - 1) as f32 / (m - 1) as f32;
        let i = (x as usize).min(XFADE - 2);
        src[i] + (src[i + 1] - src[i]) * (x - i as f32)
    };
    if delta < 0 {
        out.pop_front();
    } else {
        out.push_front(0.0);
    }
    for j in 0..m {
        out[j] = at(j);
    }
}

static LAST_SPEAKERS: Mutex<Option<String>> = Mutex::new(None);

// If the cable's feed becomes the default output, all system audio would go into the mic.
fn guard_speakers(shared: &Shared, e: &DeviceEnumerator, cable_id: &str) {
    let Ok(id) = e.get_default_device(Direction::Render).and_then(|d| d.get_id()) else { return };
    if id != cable_id {
        *LAST_SPEAKERS.lock().unwrap() = Some(id);
        return;
    }
    let fallback = LAST_SPEAKERS.lock().unwrap().clone().or_else(|| {
        let coll = e.get_device_collection(Direction::Render).ok()?;
        coll.into_iter().flatten().find(|d| !d.get_friendlyname().unwrap_or_default().contains(CABLE))?.get_id().ok()
    });
    if let Some(target) = fallback {
        if crate::policy::set_default(&target).is_ok() {
            let name = e.get_device(&target).and_then(|d| d.get_friendlyname()).unwrap_or_default();
            shared.set_status(|s| s.message = format!("Restored your speakers to {name}"));
        }
    }
}

pub fn cable_present() -> bool {
    DeviceEnumerator::new().is_ok_and(|e| find_cable(&e).is_ok())
}

pub fn list_inputs() -> Vec<(String, String)> {
    let mut v = Vec::new();
    if let Ok(e) = DeviceEnumerator::new() {
        if let Ok(coll) = e.get_device_collection(Direction::Capture) {
            for d in coll.into_iter().flatten() {
                if let (Ok(id), Ok(name)) = (d.get_id(), d.get_friendlyname()) {
                    if !name.contains(CABLE) && !name.contains("Voice Isolation") {
                        v.push((id, name));
                    }
                }
            }
        }
    }
    v
}

/// Returns the microphone to use, and whether it stands in for an unplugged selected mic.
fn find_input(shared: &Shared, e: &DeviceEnumerator, id: Option<&str>) -> Result<(Device, bool)> {
    if let Some(id) = id {
        if is_active(e, id) {
            return Ok((e.get_device(id)?, false));
        }
    }
    let usable = |d: &Device| d.get_friendlyname().is_ok_and(|n| !is_virtual(&n) && !is_loopback(&n));
    let default = e.get_default_device(Direction::Capture)?;
    let mic = if usable(&default) {
        let did = default.get_id().ok();
        if did.is_some() && shared.settings.lock().unwrap().last_real_mic != did {
            shared.update_quiet(|s| s.last_real_mic = did);
        }
        default
    } else if let Some(d) = e.get_default_device_for_role(Direction::Capture, Role::Communications).ok().filter(|d| usable(d)) {
        d
    } else if let Some(d) = shared.settings.lock().unwrap().last_real_mic.clone().filter(|id| is_active(e, id)) {
        e.get_device(&d)?
    } else {
        let inputs: Vec<_> = list_inputs().into_iter().filter(|d| !is_virtual(&d.1) && !is_loopback(&d.1)).collect();
        let is_cam = |n: &str| ["webcam", "camera"].iter().any(|c| n.to_lowercase().contains(c));
        let best = inputs.iter().find(|d| !is_cam(&d.1)).or(inputs.first());
        let (id, _) = best.ok_or_else(|| anyhow!("No microphone found. Plug one in to continue."))?;
        e.get_device(id)?
    };
    Ok((mic, id.is_some()))
}

fn is_active(e: &DeviceEnumerator, id: &str) -> bool {
    e.get_device(id).and_then(|d| d.get_state()).is_ok_and(|s| s == DeviceState::Active)
}

fn is_virtual(name: &str) -> bool {
    [CABLE, "Voice Isolation", "RTX Voice", "NVIDIA Broadcast", "Krisp"].iter().any(|v| name.contains(v))
}

fn is_loopback(name: &str) -> bool {
    let n = name.to_lowercase();
    ["stereo mix", "what u hear", "what you hear", "wave out", "loopback"].iter().any(|v| n.contains(v))
}

/// Turns Windows audio errors into something a person can act on.
fn explain(e: &anyhow::Error) -> (String, Problem) {
    let text = format!("{e:?}").to_lowercase();
    let has = |codes: &[&str]| codes.iter().any(|c| text.contains(c));
    if has(&["0x80070005", "-2147024891"]) {
        ("Windows is blocking microphone access for desktop apps".into(), Problem::MicBlocked)
    } else if has(&["0x8889000a", "-2004287478"]) {
        ("Another app is using your microphone exclusively. Close it or turn off exclusive mode.".into(), Problem::None)
    } else if has(&["0x88890004", "-2004287484"]) {
        ("Microphone disconnected. Reconnecting…".into(), Problem::None)
    } else {
        (format!("{e:#}"), Problem::None)
    }
}

fn find_cable(e: &DeviceEnumerator) -> Result<Device> {
    let coll = e.get_device_collection(Direction::Render)?;
    for d in coll.into_iter().flatten() {
        let name = d.get_friendlyname().unwrap_or_default();
        if name.contains(CABLE) && !name.to_lowercase().contains("16 ch") && !name.to_lowercase().contains("16ch") {
            return Ok(d);
        }
    }
    Err(anyhow!("The VB-CABLE audio driver isn’t installed yet"))
}

fn boost_thread() {
    use windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW;
    use windows::core::w;
    let mut idx = 0u32;
    unsafe {
        let _ = AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut idx);
        #[cfg(target_arch = "x86_64")]
        #[allow(deprecated)]
        {
            use std::arch::x86_64::{_mm_getcsr, _mm_setcsr};
            _mm_setcsr(_mm_getcsr() | 0x8040);
        }
    }
}
