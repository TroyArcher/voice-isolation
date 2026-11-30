use std::sync::Arc;
use std::thread;
use std::time::Duration;

use velopack::sources::GithubSource;
use velopack::{UpdateCheck, UpdateManager, VelopackAsset};

use crate::audio::Shared;

const REPO: &str = "https://github.com/TroyArcher/voice-isolation";

fn manager() -> Option<UpdateManager> {
    UpdateManager::new(GithubSource::new(REPO, None, false), None, None).ok()
}

pub fn installed() -> bool {
    manager().is_some()
}

pub fn spawn(shared: Arc<Shared>) {
    let _ = thread::Builder::new().name("updates".into()).spawn(move || {
        let Some(um) = manager() else { return };
        loop {
            if let Ok(UpdateCheck::UpdateAvailable(info)) = um.check_for_updates() {
                if um.download_updates(&info, None).is_ok() {
                    *shared.update.lock().unwrap() = Some(info.TargetFullRelease.clone());
                    crate::ui::repaint();
                }
            }
            thread::sleep(Duration::from_secs(6 * 3600));
        }
    });
}

pub fn apply_and_restart(asset: &VelopackAsset) {
    let Some(um) = manager() else { return };
    if um.apply_updates_and_restart(asset).is_ok() {
        std::process::exit(0);
    }
}
