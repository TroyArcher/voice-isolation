use std::borrow::Cow;
use std::time::Instant;

use anyhow::{Context, Result};
use ort::ep;
use ort::environment::Environment;
use ort::session::{Session, SessionInputValue, builder::GraphOptimizationLevel};
use ort::value::Tensor;
use serde::{Deserialize, Serialize};

pub const HOP: usize = 512;
pub const SAMPLE_RATE: usize = 48_000;
pub const HOP_BUDGET_US: f64 = HOP as f64 * 1e6 / SAMPLE_RATE as f64;

static MODEL: &[u8] = include_bytes!("../models/deepfilternet3_streaming.onnx");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Backend {
    #[default]
    Auto,
    Gpu,
    Cpu,
}

impl Backend {
    pub fn label(self) -> &'static str {
        match self {
            Backend::Auto => "Automatic",
            Backend::Gpu => "GPU",
            Backend::Cpu => "CPU",
        }
    }
}

pub struct Denoiser {
    session: Session,
    states: Vec<(String, Tensor<f32>)>,
    initial: Vec<Vec<f32>>,
    frame: Tensor<f32>,
    mix: Tensor<f32>,
    pub device: &'static str,
    pub note: String,
}

impl Denoiser {
    pub fn new(backend: Backend) -> Result<Self> {
        match backend {
            Backend::Cpu => Self::build(false),
            Backend::Gpu => Self::build(true),
            Backend::Auto => {
                let mut cpu = Self::build(false)?;
                let c = cpu.benchmark()?;
                cpu.reset();
                cpu.note = format!("Worst-case frame time: {:.1} ms on CPU", c / 1e3);
                if c < HOP_BUDGET_US * 0.4 {
                    return Ok(cpu);
                }
                let Ok(mut gpu) = Self::build(true) else { return Ok(cpu) };
                let g = gpu.benchmark()?;
                let mut best = if g < c { gpu } else { cpu };
                best.reset();
                best.note = format!("Worst-case frame time: {:.1} ms on GPU, {:.1} ms on CPU", g / 1e3, c / 1e3);
                Ok(best)
            }
        }
    }

    fn build(gpu: bool) -> Result<Self> {
        let session = session(environment()?, gpu).map_err(|e| anyhow::anyhow!("{e}"))?;

        let mut states = Vec::new();
        let mut initial = Vec::new();
        for input in session.inputs().iter().filter(|i| i.name() != "input_frame" && i.name() != "mix") {
            let shape: Vec<i64> = input
                .dtype()
                .tensor_shape()
                .context("state input is not a tensor")?
                .iter()
                .copied()
                .collect();
            let n: i64 = shape.iter().product();
            let init = match input.name() {
                // Matches DeepFilterNet's normalization init (linspace over bands).
                "erb_norm_state" => linspace(-60.0, -90.0, n as usize),
                "band_unit_norm_state" => linspace(0.001, 0.0001, n as usize),
                _ => vec![0.0; n as usize],
            };
            states.push((input.name().to_string(), Tensor::from_array((shape, init.clone()))?));
            initial.push(init);
        }
        let frame = Tensor::from_array(([HOP as i64], vec![0f32; HOP]))?;
        let mix = Tensor::from_array(([1i64], vec![0f32]))?;
        Ok(Self { session, states, initial, frame, mix, device: if gpu { "GPU" } else { "CPU" }, note: String::new() })
    }

    pub fn reset(&mut self) {
        for ((_, t), init) in self.states.iter_mut().zip(&self.initial) {
            t.extract_tensor_mut().1.copy_from_slice(init);
        }
    }

    /// 1.0 removes all noise; lower values cap the reduction (down to 6 dB) to keep word endings.
    pub fn set_strength(&mut self, strength: f32) {
        let mix = if strength >= 0.999 { 0.0 } else { 10f32.powf(-(6.0 + 34.0 * strength.max(0.0)) / 20.0) };
        self.mix.extract_tensor_mut().1[0] = mix;
    }

    pub fn process(&mut self, audio: &mut [f32; HOP]) -> Result<()> {
        self.frame.extract_tensor_mut().1.copy_from_slice(audio);
        let mut inputs: Vec<(Cow<str>, SessionInputValue)> = Vec::with_capacity(self.states.len() + 1);
        inputs.push(("input_frame".into(), (&self.frame).into()));
        inputs.push(("mix".into(), (&self.mix).into()));
        for (name, t) in &self.states {
            inputs.push((name.as_str().into(), t.into()));
        }
        let outputs = self.session.run(inputs)?;
        audio.copy_from_slice(outputs[0].try_extract_tensor::<f32>()?.1);
        for (i, (_, state)) in self.states.iter_mut().enumerate() {
            let new = outputs[i + 1].try_extract_tensor::<f32>()?.1;
            state.extract_tensor_mut().1.copy_from_slice(new);
        }
        Ok(())
    }

    fn benchmark(&mut self) -> Result<f64> {
        let mut seed = 0x1234_5678u32;
        let mut times = Vec::with_capacity(200);
        for i in 0..220 {
            let mut buf = [0f32; HOP];
            for s in &mut buf {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                *s = (seed as f32 / u32::MAX as f32 - 0.5) * 0.1;
            }
            let t = Instant::now();
            self.process(&mut buf)?;
            if i >= 20 {
                times.push(t.elapsed().as_secs_f64() * 1e6);
            }
        }
        times.sort_by(f64::total_cmp);
        Ok(times[times.len() * 99 / 100])
    }
}

fn session(env: &Environment, gpu: bool) -> ort::Result<Session> {
    let mut b = Session::builder(env)?
        .with_optimization_level(GraphOptimizationLevel::All)?
        .with_flush_to_zero()?
        .with_intra_threads(1)?
        .with_inter_threads(1)?;
    b = if gpu {
        b.with_memory_pattern(false)?
            .with_parallel_execution(false)?
            .with_execution_providers([ep::DirectML::default().build().error_on_failure()])?
    } else {
        b.with_execution_providers([ep::CPU::default().build()])?
    };
    b.commit_from_memory(MODEL)
}

fn environment() -> Result<&'static Environment> {
    static ENV: std::sync::OnceLock<Environment> = std::sync::OnceLock::new();
    if let Some(e) = ENV.get() {
        return Ok(e);
    }
    let e = ort::init().with_name("voice-isolation").build()?;
    Ok(ENV.get_or_init(|| e))
}

fn linspace(a: f32, b: f32, n: usize) -> Vec<f32> {
    (0..n).map(|i| a + (b - a) * i as f32 / (n.max(2) - 1) as f32).collect()
}
