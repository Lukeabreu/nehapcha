pub mod app_state;
pub mod audio;
pub mod captcha;
pub mod capture;
pub mod commands;
pub mod config;
pub mod detection;
pub mod hotkey;
pub mod input;
pub mod macro_engine;
pub mod mobile;
pub mod monitor;
pub mod notifications;
pub mod runtime;

use tauri::{Manager, RunEvent};

use app_state::AppState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            let state = tauri::async_runtime::block_on(AppState::start(app.handle().clone()));
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            runtime::get_runtime_status,
            commands::app_snapshot,
            commands::settings_get,
            commands::settings_update,
            commands::sound_test,
            commands::sound_stop,
            commands::capture_monitors,
            commands::input_get,
            commands::input_set_backend,
            commands::detector_status,
            commands::detector_start,
            commands::detector_stop,
            commands::macro_get,
            commands::macro_save,
            commands::macro_start,
            commands::macro_pause,
            commands::macro_resume,
            commands::macro_stop,
            commands::mobile_status,
            commands::mobile_pairing_offer,
            commands::mobile_revoke,
            commands::mobile_set_interactive,
            commands::notifications_get,
            commands::notification_health,
            commands::notification_test,
            commands::phone_push_configure,
            commands::ntfy_channel_create,
            commands::ntfy_channel_rotate,
            commands::ntfy_channel_remove,
            commands::ntfy_channel_set_enabled,
            commands::ntfy_channel_subscribe_url,
            commands::telegram_set_token,
            commands::telegram_clear_token,
            commands::telegram_verify,
            commands::telegram_configure,
            commands::whatsapp_configure,
            commands::whatsapp_pair_qr,
            commands::whatsapp_pair_code,
            commands::whatsapp_logout,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|handle, event| {
        if let RunEvent::Exit = event
            && let Some(state) = handle.try_state::<AppState>()
        {
            let state = state.inner().clone();
            tauri::async_runtime::block_on(state.shutdown());
        }
    });
}
