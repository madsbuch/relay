use tauri::{
    plugin::{Builder, TauriPlugin},
    Manager, Runtime,
};

pub mod error;
pub mod models;

#[cfg(target_os = "android")]
mod android;
#[cfg(not(target_os = "android"))]
mod desktop;

pub use error::{Error, Result};

#[cfg(target_os = "android")]
use android::RelayPhone;
#[cfg(not(target_os = "android"))]
use desktop::RelayPhone;

pub trait RelayPhoneExt<R: Runtime> {
    fn relay_phone(&self) -> &RelayPhone<R>;
}

impl<R: Runtime, T: Manager<R>> RelayPhoneExt<R> for T {
    fn relay_phone(&self) -> &RelayPhone<R> {
        self.state::<RelayPhone<R>>().inner()
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("relay-phone")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            let phone = android::init(app, api)?;
            #[cfg(not(target_os = "android"))]
            let phone = desktop::init(app, api)?;
            app.manage(phone);
            Ok(())
        })
        .build()
}
