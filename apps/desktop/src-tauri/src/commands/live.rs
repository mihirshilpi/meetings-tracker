//! Live feed and agent-card commands (docs/LIVE-FEED.md). The feed is its own Tauri state (`Arc<LiveFeed>`),
//! registered by `live::install`.

use std::sync::Arc;

use mt_core::ipc::InvokeError;
use mt_live::{Card, LiveConfig, LiveFeed};
use tauri::{AppHandle, Manager};

use super::CmdResult;
use crate::live::{self, LiveFeedInfo};

fn feed(app: &AppHandle) -> CmdResult<Arc<LiveFeed>> {
    app.try_state::<Arc<LiveFeed>>()
        .map(|s| s.inner().clone())
        .ok_or_else(|| InvokeError {
            code: "unavailable".into(),
            message: "The live feed is unavailable on this Mac.".into(),
        })
}

fn invoke_error(e: mt_live::Error) -> InvokeError {
    let code = match &e {
        mt_live::Error::Invalid(_) => "invalid",
        mt_live::Error::NotFound => "not_found",
        _ => "internal",
    };
    let message = match e {
        mt_live::Error::Invalid(m) => m,
        other => other.to_string(),
    };
    InvokeError {
        code: code.into(),
        message,
    }
}

#[tauri::command]
pub async fn get_live_feed(app: AppHandle) -> CmdResult<LiveFeedInfo> {
    let feed = feed(&app)?;
    Ok(LiveFeedInfo::of(&feed))
}

/// Saves and applies the whole settings object; the token in it is kept as sent (use `regenerate_live_token` to
/// replace it).
#[tauri::command]
pub async fn set_live_feed(app: AppHandle, config: LiveConfig) -> CmdResult<LiveFeedInfo> {
    let feed = feed(&app)?;
    let protect = config.hide_cards_from_capture;
    tracing::info!(
        enabled = config.enabled,
        port = config.port,
        webhook = config.webhook_url.is_some(),
        "live feed settings change"
    );
    feed.apply(config).await.map_err(invoke_error)?;
    live::set_capture_protection(&app, protect);
    live::emit_changed(&app, &feed);
    Ok(LiveFeedInfo::of(&feed))
}

#[tauri::command]
pub async fn regenerate_live_token(app: AppHandle) -> CmdResult<LiveFeedInfo> {
    let feed = feed(&app)?;
    feed.regenerate_token().await.map_err(invoke_error)?;
    tracing::info!("live feed token replaced");
    live::emit_changed(&app, &feed);
    Ok(LiveFeedInfo::of(&feed))
}

/// Cards that are up now, oldest first.
#[tauri::command]
pub async fn get_agent_cards(app: AppHandle) -> CmdResult<Vec<Card>> {
    Ok(feed(&app)?.hub().cards())
}

#[tauri::command]
pub async fn dismiss_agent_card(app: AppHandle, id: String) -> CmdResult<()> {
    match feed(&app)?.hub().dismiss_card(&id, "user") {
        // Already gone (expired, or dismissed from another window): nothing to report.
        Ok(()) | Err(mt_live::Error::NotFound) => Ok(()),
        Err(e) => Err(invoke_error(e)),
    }
}

fn open_web(app: &AppHandle, url: &str) {
    use tauri_plugin_opener::OpenerExt;
    // `NewCard::validated` only lets http(s) links in; checked again here because this opens things.
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        tracing::warn!("card link refused: not a web link");
        return;
    }
    if let Err(e) = app.opener().open_url(url, None::<&str>) {
        tracing::warn!(error = %e, "card link could not be opened");
    }
}

/// The user pressed a card's button: agents are told, and the button's link (if any) opens.
#[tauri::command]
pub async fn agent_card_action(app: AppHandle, id: String, action_id: String) -> CmdResult<()> {
    let url = feed(&app)?
        .hub()
        .card_action(&id, &action_id)
        .map_err(invoke_error)?;
    if let Some(url) = url {
        open_web(&app, &url);
    }
    Ok(())
}

/// The user clicked the card itself: its link opens.
#[tauri::command]
pub async fn open_agent_card(app: AppHandle, id: String) -> CmdResult<()> {
    let url = feed(&app)?
        .hub()
        .cards()
        .into_iter()
        .find(|c| c.id == id)
        .and_then(|c| c.url);
    if let Some(url) = url {
        open_web(&app, &url);
    }
    Ok(())
}

/// The cards page reports the height of its stack; zero hides the panel.
#[tauri::command]
pub async fn set_cards_panel_height(app: AppHandle, height: f64) -> CmdResult<()> {
    live::layout_panel(
        &app,
        if height.is_finite() {
            height.max(0.0)
        } else {
            0.0
        },
    );
    Ok(())
}

/// Settings > Live Feed > "Show a Test Card": the same path an agent's card takes.
#[tauri::command]
pub async fn show_test_card(app: AppHandle) -> CmdResult<()> {
    let card = mt_live::NewCard {
        title: "This is what a card looks like".into(),
        body: Some(
            "Your agent can show an answer, a link or a reminder here while you are in a meeting."
                .into(),
        ),
        kind: mt_live::CardKind::Answer,
        source: Some("Meetings Tracker".into()),
        ttl_s: Some(20),
        dedupe_key: Some("test-card".into()),
        ..mt_live::NewCard::default()
    };
    feed(&app)?.hub().post_card(card).map_err(invoke_error)?;
    Ok(())
}

/// Opens the folder holding `endpoint.json` and `feed.jsonl`.
#[tauri::command]
pub async fn reveal_live_folder(app: AppHandle) -> CmdResult<()> {
    use tauri_plugin_opener::OpenerExt;
    let feed = feed(&app)?;
    let dir = feed.dir().to_path_buf();
    let _ = std::fs::create_dir_all(&dir);
    app.opener()
        .open_path(dir.display().to_string(), None::<&str>)
        .map_err(|e| InvokeError {
            code: "io".into(),
            message: e.to_string(),
        })?;
    Ok(())
}
