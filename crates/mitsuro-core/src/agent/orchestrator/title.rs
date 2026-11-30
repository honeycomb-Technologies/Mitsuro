use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;

use crate::ai::client::AiClient;
use crate::ai::types::{Content, ModelMessage, Role};
use crate::ai::{derive_title, generate_concise_title, is_auto_replaceable_title};

use super::super::loop_events::LoopEvent;
use super::persistence::{current_session_title, save_title_if_auto_replaceable};

/// Kick off non-blocking session title generation right at the start of a new
/// session so the title updates naturally without blocking or interrupting the
/// main agent loop.
pub(super) fn spawn_async_title_generation(
    ai_client: Arc<AiClient>,
    conversation: &[ModelMessage],
    event_tx: mpsc::UnboundedSender<LoopEvent>,
    session_id: String,
    db_path: PathBuf,
) {
    let first_user_msg = conversation
        .iter()
        .find(|m| m.role == Role::User)
        .and_then(|m| {
            m.content.iter().find_map(|c| {
                if let Content::Text { text, .. } = c {
                    Some(text.clone())
                } else {
                    None
                }
            })
        })
        .unwrap_or_default();

    if first_user_msg.trim().is_empty() {
        return;
    }

    let initial_title = current_session_title(&db_path, &session_id);
    if !initial_title.trim().is_empty()
        && !is_auto_replaceable_title(&initial_title, &derive_title(&first_user_msg))
    {
        // Respect a title the user explicitly chose before sending message 1.
        return;
    }

    // Immediately establish a clean, condensed fallback if still a blank/default placeholder.
    let fallback = derive_title(&first_user_msg);
    let baseline_title = if !fallback.is_empty()
        && save_title_if_auto_replaceable(&db_path, &session_id, &initial_title, &fallback)
    {
        let _ = event_tx.send(LoopEvent::TitleGenerated {
            title: fallback.clone(),
        });
        fallback
    } else {
        initial_title
    };

    tokio::spawn(async move {
        if let Some(generated) = generate_concise_title(&ai_client, &first_user_msg).await {
            if save_title_if_auto_replaceable(&db_path, &session_id, &baseline_title, &generated) {
                let _ = event_tx.send(LoopEvent::TitleGenerated { title: generated });
            }
        }
    });
}
