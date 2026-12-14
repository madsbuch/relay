//! Encrypted Messenger chats. Since 2024 Messenger encrypts chats end to end, over the
//! WhatsApp protocol: each of the account's browsers and apps is a device with its own
//! keys. Relay becomes one more such device (as a browser does when you open Messenger),
//! and from then on receives every encrypted message, decrypts it and logs it.
//!
//! Earlier encrypted messages aren't sent to new devices: those sit in Messenger's
//! PIN-protected backup.

mod client;
mod proto;
mod store;
mod wabin;

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, watch};

use self::client::{Outcome, RegisterError};
use self::store::Device;
use super::{Command, Shared};

/// What the encrypted side needs from the logged-in web page.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub fbid: String,
    /// The crypto auth token (`MessengerWebInitData.cryptoAuthToken`).
    pub cat: String,
    /// `MessengerWebInitData.appId`.
    pub app_id: String,
    /// The web client's revision.
    pub revision: u32,
}

pub enum E2eeCmd {
    /// Unregister the device with Meta (when connected), then forget it.
    Logout,
    /// Forget the device without telling Meta (another account logged in).
    Forget,
}

/// Handle to the encrypted side, kept by the Messenger worker.
pub struct E2ee {
    config: watch::Sender<Option<Config>>,
    cmds: mpsc::UnboundedSender<E2eeCmd>,
}

impl E2ee {
    /// Starts the encrypted side; it waits for a configuration.
    pub fn start(shared: Arc<Shared>, worker: mpsc::UnboundedSender<Command>) -> E2ee {
        let (config, config_rx) = watch::channel(None);
        let (cmds, cmds_rx) = mpsc::unbounded_channel();
        tokio::spawn(supervise(shared, config_rx, cmds_rx, worker));
        E2ee { config, cmds }
    }

    /// A freshly loaded page: (re)start with its token.
    pub fn configure(&self, config: Config) {
        self.config.send_if_modified(|c| {
            let changed = c.as_ref() != Some(&config);
            *c = Some(config);
            changed
        });
    }

    pub fn logout(&self) {
        self.config.send_replace(None);
        let _ = self.cmds.send(E2eeCmd::Logout);
    }

    pub fn forget(&self) {
        self.config.send_replace(None);
        let _ = self.cmds.send(E2eeCmd::Forget);
    }
}

fn set_state(shared: &Shared, state: &str) {
    let state = state.to_string();
    shared.set(|s| s.encrypted = state);
}

async fn supervise(
    shared: Arc<Shared>,
    mut config: watch::Receiver<Option<Config>>,
    mut cmds: mpsc::UnboundedReceiver<E2eeCmd>,
    worker: mpsc::UnboundedSender<Command>,
) {
    let mut wait = Duration::from_secs(5);
    let mut reregistered_at: Option<std::time::Instant> = None;
    loop {
        // Wait for a logged-in page (handling logouts meanwhile).
        let cfg = loop {
            if let Some(c) = config.borrow_and_update().clone() {
                break c;
            }
            tokio::select! {
                changed = config.changed() => if changed.is_err() { return },
                cmd = cmds.recv() => match cmd {
                    Some(_) => {
                        Device::forget(&shared);
                        set_state(&shared, "off");
                        shared.log("encrypted: device forgotten");
                    }
                    None => return,
                },
            }
        };
        if cfg.cat.is_empty() {
            set_state(&shared, "error");
            shared.log("encrypted: the page has no crypto token; encrypted chats can't be read");
            let _ = config.changed().await;
            continue;
        }
        set_state(&shared, "connecting");

        // Relay's device for this account (registered once, kept).
        let mut device = match Device::load(&shared) {
            Some(d) if d.fbid == cfg.fbid => d,
            _ => {
                Device::forget(&shared);
                let d = Device::new(&cfg.fbid);
                d.save(&shared);
                d
            }
        };
        if device.wa_device_id == 0 {
            shared.log("encrypted: registering Relay as a Messenger device");
            match client::register(&cfg, &device).await {
                Ok(id) => {
                    shared.log(format!("encrypted: registered as device {id}"));
                    device.wa_device_id = id;
                    device.save(&shared);
                }
                Err(RegisterError::Unauthorized) => {
                    shared.log("encrypted: registration refused the token; reloading the page");
                    let _ = worker.send(Command::Reload);
                    pause(&mut config, wait).await;
                    wait = (wait * 2).min(Duration::from_secs(30 * 60));
                    continue;
                }
                Err(RegisterError::Other(e)) => {
                    shared.log(format!("encrypted: {e}"));
                    set_state(&shared, "error");
                    pause(&mut config, wait).await;
                    wait = (wait * 2).min(Duration::from_secs(30 * 60));
                    continue;
                }
            }
        }

        let started = std::time::Instant::now();
        let outcome = client::run(&shared, &cfg, &mut device, &mut cmds).await;
        if started.elapsed() > Duration::from_secs(120) {
            wait = Duration::from_secs(5);
        }
        match outcome {
            Outcome::Stopped => {
                Device::forget(&shared);
                set_state(&shared, "off");
                shared.log("encrypted: stopped; device forgotten");
                continue;
            }
            Outcome::Lost(e) => {
                shared.log(format!("encrypted: connection lost: {e}"));
                set_state(&shared, "connecting");
            }
            Outcome::TokenExpired(e) => {
                shared.log(format!("encrypted: {e}; reloading the page for a fresh token"));
                set_state(&shared, "connecting");
                let _ = worker.send(Command::Reload);
            }
            Outcome::Reregister(e) => {
                // Each registration makes a new device on the account: not more than once
                // an hour.
                if reregistered_at.is_some_and(|t| t.elapsed() < Duration::from_secs(3600)) {
                    shared.log(format!("encrypted: {e}; registered recently, so waiting"));
                    set_state(&shared, "error");
                    wait = Duration::from_secs(3600);
                } else {
                    shared.log(format!("encrypted: {e}; registering a new device"));
                    reregistered_at = Some(std::time::Instant::now());
                    Device::forget(&shared);
                }
            }
        }
        pause(&mut config, wait).await;
        wait = (wait * 2).min(Duration::from_secs(10 * 60));
    }
}

/// Waits, or until the configuration changes (a new page, or logged out).
async fn pause(config: &mut watch::Receiver<Option<Config>>, wait: Duration) {
    tokio::select! {
        _ = tokio::time::sleep(wait) => {}
        _ = config.changed() => {}
    }
}
