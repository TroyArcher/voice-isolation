use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_SZ, RRF_RT_ANY, RegCloseKey,
    RegCreateKeyExW, RegDeleteKeyValueW, RegGetValueW, RegSetValueExW, REG_OPTION_NON_VOLATILE,
};
use windows::core::{PCWSTR, w};

use crate::engine::Backend;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub input_device: Option<String>,
    pub input_name: Option<String>,
    pub backend: Backend,
    pub rename_attempted: bool,
    pub strength: f32,
    pub last_real_mic: Option<String>,
    pub ducking_saved: bool,
    pub ducking_original: Option<u32>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { enabled: true, input_device: None, input_name: None, backend: Backend::Auto, rename_attempted: false, strength: 0.9, last_real_mic: None, ducking_saved: false, ducking_original: None }
    }
}

fn path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("VoiceIsolation").join("config.json"))
}

impl Settings {
    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Some(p) = path() {
            let _ = std::fs::create_dir_all(p.parent().unwrap());
            let tmp = p.with_extension("tmp");
            if std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap()).is_ok() {
                let _ = std::fs::rename(&tmp, &p);
            }
        }
    }
}

pub fn remove_all() {
    if let Some(p) = path() {
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }
}

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("VoiceIsolation");
const AUDIO_KEY: PCWSTR = w!("Software\\Microsoft\\Multimedia\\Audio");
const DUCK_VALUE: PCWSTR = w!("UserDuckingPreference");

pub fn set_autostart(on: bool) {
    unsafe {
        if on {
            let exe = std::env::current_exe().unwrap_or_default();
            let cmd = format!("\"{}\" --minimized", exe.display());
            let wide: Vec<u16> = cmd.encode_utf16().chain([0]).collect();
            if let Some(k) = open(RUN_KEY) {
                let _ = RegSetValueExW(k, RUN_VALUE, None, REG_SZ, Some(as_bytes(&wide)));
                let _ = RegCloseKey(k);
            }
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
        }
    }
}

/// UserDuckingPreference 3 = "Do nothing" when Windows detects communications activity.
pub fn ducking_disabled() -> bool {
    ducking_value() == Some(3)
}

pub fn ducking_value() -> Option<u32> {
    let mut v = 0u32;
    let mut sz = 4u32;
    let ok = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, AUDIO_KEY, DUCK_VALUE, RRF_RT_ANY, None, Some(&mut v as *mut u32 as *mut _), Some(&mut sz))
            .is_ok()
    };
    ok.then_some(v)
}

pub fn restore_ducking(original: Option<u32>) {
    match original {
        Some(v) => unsafe {
            if let Some(k) = open(AUDIO_KEY) {
                let _ = RegSetValueExW(k, DUCK_VALUE, None, REG_DWORD, Some(&v.to_le_bytes()));
                let _ = RegCloseKey(k);
            }
        },
        None => unsafe {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, AUDIO_KEY, DUCK_VALUE);
        },
    }
}

pub fn set_ducking_disabled(off: bool) {
    let v: u32 = if off { 3 } else { 1 };
    unsafe {
        if let Some(k) = open(AUDIO_KEY) {
            let _ = RegSetValueExW(k, DUCK_VALUE, None, REG_DWORD, Some(&v.to_le_bytes()));
            let _ = RegCloseKey(k);
        }
    }
}

unsafe fn open(path: PCWSTR) -> Option<HKEY> {
    let mut k = HKEY::default();
    let r = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            path,
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_READ | KEY_WRITE,
            None,
            &mut k,
            None,
        )
    };
    r.is_ok().then_some(k)
}

fn as_bytes(w: &[u16]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 2) }
}

