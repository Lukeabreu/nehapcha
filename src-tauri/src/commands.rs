//! Tauri commands. Each one asks `AppState` to act and answers with the resulting state; none
//! returns a token, a full topic (except the subscribe link asked for by name) or a captcha image.

use tauri::State;

use crate::{
    app_state::{
        AppSnapshot, AppState, DetectorStatus, HealthView, InputView, MacroSnapshot,
        MacroStatePayload, MobileView, NotificationsView, PairingView, SettingsView,
    },
    capture::MonitorInfo,
    config::InputBackendKind,
    macro_engine::model::MacroDefinition,
    mobile::server::MacroCommand,
};

type Answer<T> = Result<T, String>;

#[tauri::command]
pub async fn app_snapshot(state: State<'_, AppState>) -> Answer<AppSnapshot> {
    Ok(state.snapshot().await)
}

#[tauri::command]
pub fn settings_get(state: State<'_, AppState>) -> SettingsView {
    state.settings()
}

#[tauri::command]
pub async fn settings_update(
    state: State<'_, AppState>,
    settings: SettingsView,
) -> Answer<SettingsView> {
    state.update_settings(settings).await
}

#[tauri::command]
pub fn sound_test(state: State<'_, AppState>) -> Answer<()> {
    state.test_sound()
}

#[tauri::command]
pub fn sound_stop(state: State<'_, AppState>) -> Answer<()> {
    state.stop_sound()
}

#[tauri::command]
pub fn input_get(state: State<'_, AppState>) -> InputView {
    state.input_view()
}

#[tauri::command]
pub async fn input_set_backend(
    state: State<'_, AppState>,
    backend: InputBackendKind,
) -> Answer<InputView> {
    state.set_input_backend(backend).await
}

#[tauri::command]
pub async fn capture_monitors(state: State<'_, AppState>) -> Answer<Vec<MonitorInfo>> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.monitors())
        .await
        .map_err(|_| "the monitors could not be listed".to_owned())?
}

#[tauri::command]
pub fn detector_status(state: State<'_, AppState>) -> DetectorStatus {
    state.detector_status()
}

#[tauri::command]
pub fn detector_start(state: State<'_, AppState>) -> Answer<DetectorStatus> {
    state.start_detector()
}

#[tauri::command]
pub async fn detector_stop(state: State<'_, AppState>) -> Answer<DetectorStatus> {
    Ok(state.stop_detector().await)
}

#[tauri::command]
pub fn macro_get(state: State<'_, AppState>) -> MacroSnapshot {
    state.macro_snapshot()
}

#[tauri::command]
pub async fn macro_save(
    state: State<'_, AppState>,
    definition: MacroDefinition,
) -> Answer<MacroSnapshot> {
    state.save_macro(definition).await
}

#[tauri::command]
pub async fn macro_start(state: State<'_, AppState>) -> Answer<MacroStatePayload> {
    state.macro_command(MacroCommand::Start).await
}

#[tauri::command]
pub async fn macro_pause(state: State<'_, AppState>) -> Answer<MacroStatePayload> {
    state.macro_command(MacroCommand::Pause).await
}

#[tauri::command]
pub async fn macro_resume(state: State<'_, AppState>) -> Answer<MacroStatePayload> {
    state.macro_command(MacroCommand::Resume).await
}

#[tauri::command]
pub async fn macro_stop(state: State<'_, AppState>) -> Answer<MacroStatePayload> {
    state.stop_macro().await
}

#[tauri::command]
pub fn mobile_status(state: State<'_, AppState>) -> MobileView {
    state.mobile_view()
}

#[tauri::command]
pub fn mobile_pairing_offer(state: State<'_, AppState>) -> Answer<PairingView> {
    state.pairing_offer()
}

#[tauri::command]
pub fn mobile_revoke(state: State<'_, AppState>, device_id: String) -> Answer<MobileView> {
    state.revoke_device(&device_id)
}

#[tauri::command]
pub async fn mobile_set_interactive(
    state: State<'_, AppState>,
    interactive: bool,
) -> Answer<MobileView> {
    state.set_interactive(interactive).await
}

#[tauri::command]
pub fn notifications_get(state: State<'_, AppState>) -> NotificationsView {
    state.notifications()
}

#[tauri::command]
pub async fn notification_health(state: State<'_, AppState>) -> Answer<Vec<HealthView>> {
    Ok(state.health().await)
}

#[tauri::command]
pub async fn notification_test(
    state: State<'_, AppState>,
    channel: String,
) -> Answer<Vec<HealthView>> {
    state.test_channel(channel).await
}

#[tauri::command]
pub async fn phone_push_configure(
    state: State<'_, AppState>,
    enabled: bool,
    server: String,
) -> Answer<NotificationsView> {
    state.configure_phone_push(enabled, server).await
}

#[tauri::command]
pub async fn ntfy_channel_create(
    state: State<'_, AppState>,
    name: String,
    server: String,
) -> Answer<NotificationsView> {
    state.create_channel(name, server).await
}

#[tauri::command]
pub async fn ntfy_channel_rotate(
    state: State<'_, AppState>,
    id: String,
) -> Answer<NotificationsView> {
    state.rotate_channel(id).await
}

#[tauri::command]
pub async fn ntfy_channel_remove(
    state: State<'_, AppState>,
    id: String,
) -> Answer<NotificationsView> {
    state.remove_channel(id).await
}

#[tauri::command]
pub async fn ntfy_channel_set_enabled(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Answer<NotificationsView> {
    state.set_channel_enabled(id, enabled).await
}

#[tauri::command]
pub fn ntfy_channel_subscribe_url(state: State<'_, AppState>, id: String) -> Answer<String> {
    state.channel_subscribe_url(&id)
}

#[tauri::command]
pub async fn telegram_set_token(
    state: State<'_, AppState>,
    token: String,
) -> Answer<NotificationsView> {
    state.set_telegram_token(token).await
}

#[tauri::command]
pub async fn telegram_clear_token(state: State<'_, AppState>) -> Answer<NotificationsView> {
    state.clear_telegram_token().await
}

#[tauri::command]
pub async fn telegram_verify(state: State<'_, AppState>) -> Answer<NotificationsView> {
    state.verify_telegram().await
}

#[tauri::command]
pub async fn telegram_configure(
    state: State<'_, AppState>,
    enabled: bool,
    chat_id: Option<String>,
) -> Answer<NotificationsView> {
    state.configure_telegram(enabled, chat_id).await
}

#[tauri::command]
pub async fn whatsapp_configure(
    state: State<'_, AppState>,
    enabled: bool,
    recipient: Option<String>,
) -> Answer<NotificationsView> {
    state.configure_whatsapp(enabled, recipient).await
}

#[tauri::command]
pub async fn whatsapp_pair_qr(state: State<'_, AppState>) -> Answer<()> {
    state.whatsapp_pair_qr().await
}

#[tauri::command]
pub async fn whatsapp_pair_code(state: State<'_, AppState>, phone: String) -> Answer<()> {
    state.whatsapp_pair_code(phone).await
}

#[tauri::command]
pub async fn whatsapp_logout(state: State<'_, AppState>) -> Answer<NotificationsView> {
    state.whatsapp_logout().await
}
