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
    pub backend: Backend,
    pub rename_attempted: bool,
    pub strength: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self { enabled: true, input_device: None, backend: Backend::Auto, rename_attempted: false, strength: 1.0 }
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
            let _ = std::fs::write(p, serde_json::to_vec_pretty(self).unwrap());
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

pub fn autostart() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, RRF_RT_ANY, None, None, None).is_ok() }
}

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
    let mut v = 0u32;
    let mut sz = 4u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            AUDIO_KEY,
            DUCK_VALUE,
            RRF_RT_ANY,
            None,
            Some(&mut v as *mut u32 as *mut _),
            Some(&mut sz),
        )
        .is_ok()
            && v == 3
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

