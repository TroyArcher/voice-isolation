use std::io::Cursor;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use anyhow::{Context, Result, bail};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_DeviceDesc;
use windows::Win32::Foundation::HWND;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::{CoTaskMemFree, STGM_READ, STGM_READWRITE};

use windows::core::GUID;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantToStringAlloc};
use windows::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CHOICE_FILE,
    WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE, WinVerifyTrust,
};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::{SHStrDupW, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, w};

const PAGE: &str = "https://vb-audio.com/Cable/";
const FALLBACK: &str = "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack45.zip";

pub const MIC_NAME: &str = "Voice Isolation (VB-Audio Virtual Cable)";
const FEED_DESC: &str = "Voice Isolation Feed - do not select";

/// Downloads VB-Audio's official driver pack, then relaunches us elevated (one UAC prompt)
/// to run their installer and rename the cable's microphone.
pub fn install() -> Result<()> {
    let url = latest_url().unwrap_or_else(|| FALLBACK.to_string());
    let zip = ureq::get(&url)
        .call()?
        .body_mut()
        .with_config()
        .limit(64 << 20)
        .read_to_vec()
        .context("Couldn’t download the VB-CABLE driver")?;
    let dir = std::env::temp_dir().join("VoiceIsolation-VBCABLE");
    let _ = std::fs::remove_dir_all(&dir);
    zip::ZipArchive::new(Cursor::new(zip))?.extract(&dir)?;
    let setup = dir.join("VBCABLE_Setup_x64.exe");
    run_elevated(&format!("--setup-cable \"{}\"", setup.display()))
}

pub fn run_elevated(args: &str) -> Result<()> {
    let exe = wide(std::env::current_exe()?.as_os_str());
    let params = wide(std::ffi::OsStr::new(args));
    let r = unsafe {
        ShellExecuteW(Some(HWND::default()), w!("runas"), PCWSTR(exe.as_ptr()), PCWSTR(params.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL)
    };
    if r.0 as usize <= 32 {
        bail!("Driver setup was cancelled");
    }
    Ok(())
}

/// Runs in the elevated helper process.
pub fn elevated_setup(setup: Option<&Path>) -> Result<()> {
    if let Some(setup) = setup {
        if !signature_valid(setup) {
            bail!("The downloaded driver failed its security check. Please try again.");
        }
        std::process::Command::new(setup).current_dir(setup.parent().unwrap()).status()?;
    }
    rename()
}

const DEVNODE_DESC: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xb3f8fa53_0004_438e_9003_51a46e139bfc), pid: 6 };

fn cable_mic() -> Option<wasapi::Device> {
    cable_endpoints(wasapi::Direction::Capture).into_iter().next()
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

pub fn renamed() -> bool {
    cable_mic().is_some_and(|d| d.get_friendlyname().unwrap_or_default() == MIC_NAME)
}

fn rename() -> Result<()> {
    let _ = wasapi::initialize_mta();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    let dev = loop {
        if let Some(d) = cable_mic() {
            break d;
        }
        if std::time::Instant::now() > deadline {
            bail!("The VB-CABLE microphone didn’t appear. Restart Windows and open Voice Isolation again.");
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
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
    Ok(())
}

fn set_desc(d: &wasapi::Device, desc: &str) -> Result<()> {
    unsafe {
        let store = d.as_immdevice().OpenPropertyStore(STGM_READWRITE)?;
        store.SetValue(&PKEY_Device_DeviceDesc, &lpwstr(desc)?)?;
        store.Commit()?;
    }
    Ok(())
}

fn cable_endpoints(dir: wasapi::Direction) -> Vec<wasapi::Device> {
    let Ok(e) = wasapi::DeviceEnumerator::new() else { return Vec::new() };
    let Ok(coll) = e.get_device_collection(dir) else { return Vec::new() };
    coll.into_iter()
        .flatten()
        .filter(|d| prop_string(d, &DEVNODE_DESC).is_some_and(|n| n.contains("VB-Audio Virtual Cable")))
        .collect()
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
