use std::io::Cursor;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::HWND;
use windows::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CHOICE_FILE,
    WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE, WinVerifyTrust,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, w};

const PAGE: &str = "https://vb-audio.com/Cable/";
const FALLBACK: &str = "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack45.zip";

/// Downloads VB-Audio's official driver pack and launches their installer (UAC prompt).
pub fn install() -> Result<()> {
    let url = latest_url().unwrap_or_else(|| FALLBACK.to_string());
    let zip = ureq::get(&url)
        .call()?
        .body_mut()
        .with_config()
        .limit(64 << 20)
        .read_to_vec()
        .context("downloading VB-CABLE")?;
    let dir = std::env::temp_dir().join("VoiceIsolation-VBCABLE");
    let _ = std::fs::remove_dir_all(&dir);
    zip::ZipArchive::new(Cursor::new(zip))?.extract(&dir)?;
    let setup = dir.join("VBCABLE_Setup_x64.exe");
    if !signature_valid(&setup) {
        bail!("VB-CABLE installer signature check failed");
    }
    let file = wide(setup.as_os_str());
    let cwd = wide(dir.as_os_str());
    let r = unsafe {
        ShellExecuteW(Some(HWND::default()), w!("runas"), PCWSTR(file.as_ptr()), PCWSTR::null(), PCWSTR(cwd.as_ptr()), SW_SHOWNORMAL)
    };
    if r.0 as usize <= 32 {
        bail!("VB-CABLE installer was cancelled");
    }
    Ok(())
}

fn latest_url() -> Option<String> {
    let page = ureq::get(PAGE).call().ok()?.body_mut().read_to_string().ok()?;
    let start = page.find("https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack")?;
    let end = start + page[start..].find(".zip")? + 4;
    Some(page[start..end].to_string())
}

fn signature_valid(path: &Path) -> bool {
    let file = wide(path.as_os_str());
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(file.as_ptr()),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    unsafe {
        let ok = WinVerifyTrust(HWND::default(), &mut action, &mut data as *mut _ as *mut _) == 0;
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(HWND::default(), &mut action, &mut data as *mut _ as *mut _);
        ok
    }
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}
