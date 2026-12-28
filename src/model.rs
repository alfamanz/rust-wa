use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub from_me: bool,
    pub sender: String,
    /// JID pengirim asli (dipakai untuk balasan, reaksi, dan read receipt di grup).
    #[serde(default)]
    pub sender_id: String,
    /// Untuk pesan media berisi caption; untuk pesan teks berisi teksnya.
    pub text: String,
    pub timestamp: i64,
    #[serde(default)]
    pub status: MessageStatus,
    #[serde(default)]
    pub media: Option<MediaMeta>,
    /// Path file lokal jika media sudah diunduh (atau file yang kita kirim).
    #[serde(default)]
    pub local_path: Option<String>,
    #[serde(default)]
    pub reaction: Option<String>,
    #[serde(default)]
    pub reply_to: Option<ReplyPreview>,
    #[serde(default)]
    pub deleted: bool,
}

impl ChatMessage {
    pub fn preview(&self) -> String {
        if self.deleted {
            return "Pesan ini telah dihapus".into();
        }
        if let Some(media) = &self.media {
            let caption = self.text.trim();
            if !caption.is_empty() {
                return caption.to_string();
            }
            return match media.kind {
                MediaKind::Image => "Foto".into(),
                MediaKind::Video => "Video".into(),
                MediaKind::Voice => "Pesan suara".into(),
                MediaKind::Audio => "Audio".into(),
                MediaKind::Sticker => "Stiker".into(),
                MediaKind::Document => {
                    if media.file_name.trim().is_empty() {
                        "Dokumen".into()
                    } else {
                        format!("Dokumen: {}", media.file_name)
                    }
                }
            };
        }
        self.text.clone()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageStatus {
    #[default]
    Sent,
    Pending,
    Delivered,
    Read,
    Failed,
}

impl MessageStatus {
    pub fn rank(self) -> u8 {
        match self {
            MessageStatus::Pending => 0,
            MessageStatus::Failed => 1,
            MessageStatus::Sent => 2,
            MessageStatus::Delivered => 3,
            MessageStatus::Read => 4,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ReplyPreview {
    pub id: String,
    pub sender: String,
    pub text: String,
    #[serde(default)]
    pub from_me: bool,
    /// JID pengirim asli pesan yang dikutip (untuk konteks balasan di grup).
    #[serde(default)]
    pub sender_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
    Voice,
    Sticker,
    Document,
}

impl MediaKind {
    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Image => "Foto",
            MediaKind::Video => "Video",
            MediaKind::Audio => "Audio",
            MediaKind::Voice => "Pesan suara",
            MediaKind::Sticker => "Stiker",
            MediaKind::Document => "Dokumen",
        }
    }

    pub fn default_ext(self) -> &'static str {
        match self {
            MediaKind::Image => "jpg",
            MediaKind::Video => "mp4",
            MediaKind::Audio => "mp3",
            MediaKind::Voice => "ogg",
            MediaKind::Sticker => "webp",
            MediaKind::Document => "bin",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MediaMeta {
    pub kind: MediaKind,
    #[serde(default)]
    pub mimetype: String,
    #[serde(default)]
    pub file_name: String,
    #[serde(default)]
    pub caption: String,
    #[serde(default)]
    pub direct_path: String,
    #[serde(default)]
    pub media_key: Vec<u8>,
    #[serde(default)]
    pub file_sha256: Vec<u8>,
    #[serde(default)]
    pub file_enc_sha256: Vec<u8>,
    #[serde(default)]
    pub file_length: u64,
    #[serde(default)]
    pub seconds: u32,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub ptt: bool,
    #[serde(default)]
    pub view_once: bool,
    /// Thumbnail JPEG kecil yang ikut di protobuf (bisa ditampilkan sebelum unduh).
    #[serde(default)]
    pub thumbnail: Vec<u8>,
}

impl MediaMeta {
    pub fn new_sent(kind: MediaKind, mimetype: String, file_name: String) -> Self {
        Self {
            kind,
            mimetype,
            file_name,
            caption: String::new(),
            direct_path: String::new(),
            media_key: Vec::new(),
            file_sha256: Vec::new(),
            file_enc_sha256: Vec::new(),
            file_length: 0,
            seconds: 0,
            width: 0,
            height: 0,
            ptt: matches!(kind, MediaKind::Voice),
            view_once: false,
            thumbnail: Vec::new(),
        }
    }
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StatusItem {
    pub id: String,
    pub sender_id: String,
    pub sender_name: String,
    pub timestamp: i64,
    pub message: ChatMessage,
}

#[derive(Debug)]
pub struct LiveMessage {
    pub chat_id: String,
    pub chat_name_hint: String,
    pub is_group: bool,
    pub message: ChatMessage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypingState {
    Typing,
    Recording,
    Stopped,
}

#[derive(Debug)]
pub enum Ingest {
    Reaction {
        chat_id: String,
        target_id: String,
        emoji: String,
        from_me: bool,
    },
    Revoke {
        chat_id: String,
        target_id: String,
    },
    Edit {
        chat_id: String,
        target_id: String,
        text: String,
        media: Option<MediaMeta>,
    },
    Typing {
        chat_id: String,
        sender: String,
        state: TypingState,
    },
    Receipt {
        chat_id: String,
        message_ids: Vec<String>,
        status: MessageStatus,
    },
    Status(StatusItem),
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
    Ingest(Ingest),
    SendResult {
        local_id: String,
        chat_id: String,
        result: Result<String, String>,
    },
    MediaDownloaded {
        chat_id: String,
        msg_id: String,
        path: String,
    },
    MediaError {
        chat_id: String,
        msg_id: String,
        error: String,
    },
    StatusSent {
        result: Result<String, String>,
    },
    Flash {
        text: String,
        ok: bool,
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

pub fn media_dir() -> PathBuf {
    data_dir().join("media")
}
