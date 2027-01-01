use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket};
use serde_json::json;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::watch;
use tokio::time::timeout;

use crate::desk::{Note, Status};

const SEND_WITHIN: Duration = Duration::from_secs(10);
pub(crate) const LARGEST_MESSAGE: usize = 1_024;

pub(crate) struct Page {
    pub(crate) notes: broadcast::Receiver<Note>,
    pub(crate) status: watch::Receiver<(Status, Option<String>)>,
    pub(crate) logouts: broadcast::Receiver<[u8; 32]>,
    pub(crate) token_hash: [u8; 32],
    pub(crate) lasts: Duration,
}

async fn send(socket: &mut WebSocket, text: &str) -> bool {
    let sending = socket.send(Message::Text(text.into()));
    matches!(timeout(SEND_WITHIN, sending).await, Ok(Ok(())))
}

fn exchange(status: &(Status, Option<String>)) -> String {
    json!({"type": "exchange", "status": status.0.name(), "day": status.1}).to_string()
}

async fn next(notes: &mut broadcast::Receiver<Note>) -> Option<Note> {
    match notes.recv().await {
        Ok(text) => Some(text),
        Err(RecvError::Lagged(_)) => Some(json!({"type": "refresh"}).to_string().into()),
        Err(RecvError::Closed) => None,
    }
}

pub(crate) async fn serve(mut socket: WebSocket, mut page: Page) {
    let expired = tokio::time::sleep(page.lasts);
    tokio::pin!(expired);
    let first = exchange(&page.status.borrow_and_update().clone());
    if !send(&mut socket, &first).await {
        return;
    }
    loop {
        let text: Arc<str> = tokio::select! {
            note = next(&mut page.notes) => match note {
                Some(text) => text,
                None => return,
            },
            gone = page.logouts.recv() => match gone {
                Ok(hash) if hash != page.token_hash => continue,
                _ => return,
            },
            changed = page.status.changed() => {
                if changed.is_err() {
                    return;
                }
                exchange(&page.status.borrow_and_update().clone()).into()
            }
            received = socket.recv() => match received {
                Some(Ok(Message::Close(_)) | Err(_)) | None => return,
                Some(Ok(_)) => continue,
            },
            () = &mut expired => return,
        };
        if !send(&mut socket, &text).await {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_page_that_falls_behind_is_told_to_read_the_portfolio_again() {
        let (tell, mut notes) = broadcast::channel::<Note>(2);
        for number in 1..=5 {
            tell.send(number.to_string().into()).unwrap();
        }
        drop(tell);
        let mut heard = Vec::new();
        while let Some(note) = next(&mut notes).await {
            heard.push(note.to_string());
        }
        assert_eq!(heard, [r#"{"type":"refresh"}"#, "4", "5"]);
    }
}
