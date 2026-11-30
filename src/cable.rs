use std::io::Cursor;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_DeviceDesc;
use windows::Win32::Foundation::{CloseHandle, HWND, PROPERTYKEY};
use windows::Win32::Media::Audio::{DEVICE_STATE, DEVICE_STATE_ACTIVE, DEVICE_STATE_DISABLED, DEVICE_STATE_UNPLUGGED, IMMDeviceEnumerator, MMDeviceEnumerator, eAll};
use windows::Win32::Security::Cryptography::{CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW};
use windows::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CHOICE_FILE,
    WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE, WTHelperGetProvSignerFromChain,
    WTHelperProvDataFromStateData, WinVerifyTrust,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantToStringAlloc};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ, STGM_READWRITE};
use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SHStrDupW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{GUID, PCWSTR, w};

const PAGE: &str = "https://vb-audio.com/Cable/";
const FALLBACK: &str = "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack45.zip";
const SIGNER: &str = "BUREL VINCENT";

pub const MIC_NAME: &str = "Voice Isolation (VB-Audio Virtual Cable)";
const FEED_DESC: &str = "Voice Isolation Feed - do not select";

pub const EXIT_OK: u32 = 0;
pub const EXIT_RESTART: u32 = 2;
pub const EXIT_UNTRUSTED: u32 = 3;
pub const EXIT_FAILED: u32 = 4;

/// Downloads VB-Audio's official driver pack, then relaunches us elevated (one UAC prompt)
/// to run their installer and rename the cable's endpoints. Returns a message for the user.
pub fn install() -> Result<String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(120))).build().into();
    let url = latest_url(&agent).unwrap_or_else(|| FALLBACK.to_string());
    let zip = agent
        .get(&url)
        .call()
        .and_then(|mut r| r.body_mut().with_config().limit(64 << 20).read_to_vec())
        .context("Couldn’t download the VB-CABLE driver. Check your internet connection and try again")?;
    let dir = std::env::temp_dir().join("VoiceIsolation-VBCABLE");
    let _ = std::fs::remove_dir_all(&dir);
    zip::ZipArchive::new(Cursor::new(zip))?.extract(&dir)?;
    let setup = dir.join("VBCABLE_Setup_x64.exe");
    let code = run_elevated(&std::env::current_exe()?, &format!("--setup-cable \"{}\"", setup.display()), true)?;
    Ok(match code {
        EXIT_OK => "Audio driver installed.".into(),
        EXIT_RESTART => "Restart Windows to finish installing the audio driver.".into(),
        EXIT_UNTRUSTED => "The downloaded driver failed its security check, so it wasn’t installed.".into(),
        _ => "The audio driver couldn’t be installed. Please try again.".into(),
    })
}

/// Launches `exe` elevated. When `wait` is set, blocks until it exits and returns its exit code.
pub fn run_elevated(exe: &Path, args: &str, wait: bool) -> Result<u32> {
    let file = wide(exe.as_os_str());
    let params = wide(std::ffi::OsStr::new(args));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        if ShellExecuteExW(&mut info).is_err() {
            bail!("Driver setup was cancelled.");
        }
        let mut code = EXIT_OK;
        if wait && !info.hProcess.is_invalid() {
            WaitForSingleObject(info.hProcess, INFINITE);
            let _ = GetExitCodeProcess(info.hProcess, &mut code);
        }
        if !info.hProcess.is_invalid() {
            let _ = CloseHandle(info.hProcess);
        }
        Ok(code)
    }
}

/// Runs in the elevated helper process; the return value becomes its exit code.
pub fn elevated_setup(setup: Option<&Path>) -> u32 {
    let _ = wasapi::initialize_mta();
    if let Some(setup) = setup {
        if !signed_by_vb_audio(setup) {
            return EXIT_UNTRUSTED;
        }
        if std::process::Command::new(setup).current_dir(setup.parent().unwrap()).status().is_err() {
            return EXIT_FAILED;
        }
    }
    match rename() {
        Ok(true) => EXIT_OK,
        Ok(false) => EXIT_RESTART,
        Err(_) => EXIT_FAILED,
    }
}

/// Runs elevated during uninstall: puts VB-CABLE back the way its installer left it.
pub fn elevated_restore() -> u32 {
    let _ = wasapi::initialize_mta();
    for d in all_cable_endpoints() {
        let name = d.get_friendlyname().unwrap_or_default().to_lowercase();
        if name.contains("16ch") || name.contains("16 ch") {
            if let Ok(id) = d.get_id() {
                let _ = crate::policy::set_enabled(&id, true);
            }
        } else if d.get_direction() == wasapi::Direction::Capture {
            let _ = set_desc(&d, "CABLE Output");
        } else {
            let _ = set_desc(&d, "CABLE Input");
        }
    }
    EXIT_OK
}

const DEVNODE_DESC: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xb3f8fa53_0004_438e_9003_51a46e139bfc), pid: 6 };

fn cable_mic() -> Option<wasapi::Device> {
    cable_endpoints(wasapi::Direction::Capture).into_iter().next()
}

pub fn renamed() -> bool {
    cable_mic().is_some_and(|d| d.get_friendlyname().unwrap_or_default() == MIC_NAME)
}

/// Returns Ok(false) when the cable hasn't appeared yet (Windows needs a restart).
fn rename() -> Result<bool> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let dev = loop {
        if let Some(d) = cable_mic() {
            break d;
        }
        if Instant::now() > deadline {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_secs(1));
    };
    set_desc(&dev, "Voice Isolation")?;
    for d in cable_endpoints(wasapi::Direction::Render) {
        let name = d.get_friendlyname().unwrap_or_default().to_lowercase();
        if name.contains("16ch") || name.contains("16 ch") {
            if let Ok(id) = d.get_id() {
                let _ = crate::policy::set_enabled(&id, false);
            }
        } else {
            set_desc(&d, FEED_DESC)?;
        }
    }
    Ok(true)
}

fn set_desc(d: &wasapi::Device, desc: &str) -> Result<()> {
    unsafe {
        let store = d.as_immdevice().OpenPropertyStore(STGM_READWRITE)?;
        store.SetValue(&PKEY_Device_DeviceDesc, &lpwstr(desc)?)?;
        store.Commit()?;
    }
    Ok(())
}

fn is_cable(d: &wasapi::Device) -> bool {
    prop_string(d, &DEVNODE_DESC).is_some_and(|n| n.contains("VB-Audio Virtual Cable"))
}

fn cable_endpoints(dir: wasapi::Direction) -> Vec<wasapi::Device> {
    let Ok(e) = wasapi::DeviceEnumerator::new() else { return Vec::new() };
    let Ok(coll) = e.get_device_collection(dir) else { return Vec::new() };
    coll.into_iter().flatten().filter(is_cable).collect()
}

/// Includes disabled and unplugged endpoints, which the regular enumeration skips.
fn all_cable_endpoints() -> Vec<wasapi::Device> {
    let mut v = Vec::new();
    unsafe {
        let Ok(e) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return v };
        let Ok(coll) = e.EnumAudioEndpoints(eAll, DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0 | DEVICE_STATE_UNPLUGGED.0)) else { return v };
        for i in 0..coll.GetCount().unwrap_or(0) {
            if let Some(d) = coll.Item(i).ok().and_then(|d| wasapi::Device::from_immdevice(d).ok()) {
                if is_cable(&d) {
                    v.push(d);
                }
            }
        }
    }
    v
}

fn prop_string(d: &wasapi::Device, key: &PROPERTYKEY) -> Option<String> {
    unsafe {
        let store = d.as_immdevice().OpenPropertyStore(STGM_READ).ok()?;
        let v = store.GetValue(key).ok()?;
        let p = PropVariantToStringAlloc(&v).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

// Endpoint property stores only accept VT_LPWSTR strings (VT_BSTR corrupts the device entry).
fn lpwstr(s: &str) -> Result<PROPVARIANT> {
    let w = wide(std::ffi::OsStr::new(s));
    unsafe {
        let p = SHStrDupW(PCWSTR(w.as_ptr()))?;
        let mut v = PROPVARIANT::default();
        let inner = &mut *v.Anonymous.Anonymous;
        inner.vt = VT_LPWSTR;
        inner.Anonymous.pwszVal = p;
        Ok(v)
    }
}

fn latest_url(agent: &ureq::Agent) -> Option<String> {
    let page = agent.get(PAGE).call().ok()?.body_mut().read_to_string().ok()?;
    let start = page.find("https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack")?;
    let end = start + page[start..].find(".zip")? + 4;
    Some(page[start..end].to_string())
}

/// True only for a valid Authenticode signature whose signer is VB-Audio's publisher.
fn signed_by_vb_audio(path: &Path) -> bool {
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
        let valid = WinVerifyTrust(HWND::default(), &mut action, &mut data as *mut _ as *mut _) == 0;
        let signer = valid.then(|| signer_name(&data)).flatten().unwrap_or_default();
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(HWND::default(), &mut action, &mut data as *mut _ as *mut _);
        valid && signer.contains(SIGNER)
    }
}

unsafe fn signer_name(data: &WINTRUST_DATA) -> Option<String> {
    unsafe {
        let prov = WTHelperProvDataFromStateData(data.hWVTStateData);
        if prov.is_null() {
            return None;
        }
        let sgnr = WTHelperGetProvSignerFromChain(prov, 0, false, 0);
        if sgnr.is_null() || (*sgnr).pasCertChain.is_null() {
            return None;
        }
        let cert = (*(*sgnr).pasCertChain).pCert;
        let mut buf = [0u16; 256];
        let n = CertGetNameStringW(cert, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, Some(&mut buf));
        Some(String::from_utf16_lossy(&buf[..(n as usize).saturating_sub(1)]))
    }
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}
