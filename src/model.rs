use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub from_me: bool,
    pub sender: String,
    pub text: String,
    pub timestamp: i64,
    #[serde(default)]
    pub status: MessageStatus,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageStatus {
    #[default]
    Sent,
    Pending,
    Failed,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Chat {
    pub id: String,
    pub name: String,
    pub is_group: bool,
    pub last_message: String,
    pub last_timestamp: i64,
    pub unread: u32,
    pub messages: Vec<ChatMessage>,
}

#[derive(Debug)]
pub struct LiveMessage {
    pub chat_id: String,
    pub chat_name_hint: String,
    pub is_group: bool,
    pub message: ChatMessage,
}

#[derive(Debug)]
pub enum UiEvent {
    Qr {
        code: String,
        seconds: u64,
    },
    PairCode {
        code: String,
        seconds: u64,
    },
    PairCodeError(String),
    Connected {
        name: String,
        phone: String,
    },
    LoggedOut(String),
    Status(String),
    History {
        chats: Vec<Chat>,
    },
    Incoming(LiveMessage),
    SendResult {
        local_id: String,
        chat_id: String,
        result: Result<(), String>,
    },
    Fatal(String),
}

pub fn data_dir() -> PathBuf {
    if let Some(dirs) = directories::ProjectDirs::from("dev", "rustwa", "rust-wa") {
        dirs.data_dir().to_path_buf()
    } else {
        PathBuf::from(".rust-wa")
    }
}
