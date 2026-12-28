use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, FontId, Layout, RichText};
use tokio::sync::mpsc::UnboundedSender;

use crate::audio::{self, Player, Recorder};
use crate::backend::{spawn_backend, Command, MediaMode, QuotedRef};
use crate::model::{
    data_dir, media_dir, Chat, ChatMessage, Ingest, MediaKind, MediaMeta, MessageStatus,
    ReplyPreview, StatusItem, TypingState, UiEvent,
};
use crate::util::{
    display_name_for_jid, ext_lower, format_chat_time, format_duration, format_relative,
    format_size, format_time, kind_for_path, mime_for_ext, open_path,
};

const BG: Color32 = Color32::from_rgb(0x0b, 0x14, 0x18);
const PANEL: Color32 = Color32::from_rgb(0x11, 0x1b, 0x21);
const PANEL_ALT: Color32 = Color32::from_rgb(0x20, 0x2c, 0x33);
const HOVER: Color32 = Color32::from_rgb(0x2a, 0x39, 0x42);
const TEXT: Color32 = Color32::from_rgb(0xe9, 0xed, 0xef);
const MUTED: Color32 = Color32::from_rgb(0x86, 0x99, 0xa3);
const ACCENT: Color32 = Color32::from_rgb(0x00, 0xa8, 0x84);
const OUT_BG: Color32 = Color32::from_rgb(0x00, 0x5c, 0x4b);
const DANGER: Color32 = Color32::from_rgb(0xf2, 0x8b, 0x82);
const DARK: Color32 = Color32::from_rgb(0x0b, 0x14, 0x18);
const INSET: Color32 = Color32::from_rgb(0x0f, 0x1a, 0x20);
const TICK_BLUE: Color32 = Color32::from_rgb(0x53, 0xb6, 0xf1);

const STATUS_COLORS: [(&str, u32); 5] = [
    ("Hijau", 0xFF1E6E4F),
    ("Biru", 0xFF1F4E79),
    ("Ungu", 0xFF5B2C6F),
    ("Oranye", 0xFF8A4B08),
    ("Gelap", 0xFF202C33),
];

struct QrState {
    texture: egui::TextureHandle,
    seconds: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarTab {
    Chats,
    Status,
}

struct MediaViewer {
    chat_id: String,
    msg: ChatMessage,
}

enum MsgAction {
    ToggleMenu(String),
    Reply(ChatMessage),
    React {
        msg_id: String,
        sender_id: String,
        from_me: bool,
        emoji: String,
    },
    Revoke {
        msg_id: String,
    },
    Download {
        msg_id: String,
        media: MediaMeta,
    },
    Open(String),
    PlayMedia {
        msg_id: String,
        path: String,
    },
    StopVoice,
    ViewMedia(ChatMessage),
}

pub struct RustWaApp {
    cmd_tx: UnboundedSender<Command>,
    ev_rx: Receiver<UiEvent>,
    connected: bool,
    account_name: String,
    account_phone: String,
    status: String,
    qr: Option<QrState>,
    pair_code: Option<(String, u64)>,
    pair_error: Option<String>,
    pair_phone: String,
    pair_requested: bool,
    logged_out: Option<String>,
    fatal: Option<String>,
    chats: BTreeMap<String, Chat>,
    active_chat: Option<String>,
    search: String,
    composer: String,
    local_counter: u64,
    flash: Option<(String, bool)>,
    sidebar_tab: SidebarTab,
    statuses: Vec<StatusItem>,
    status_color: u32,
    show_status_create: bool,
    status_draft: String,
    status_draft_image: Option<String>,
    status_sending: bool,
    viewing_status: Option<String>,
    view_msg: Option<MediaViewer>,
    reply_to: Option<ReplyPreview>,
    open_menu_msg: Option<String>,
    show_attach_menu: bool,
    downloads: HashSet<String>,
    textures: HashMap<String, egui::TextureHandle>,
    failed_textures: HashSet<String>,
    player: Option<(String, Player)>,
    recorder: Option<(Recorder, Instant, String)>,
    typing: HashMap<String, (String, TypingState, Instant)>,
    typing_sent: HashMap<String, Instant>,
}

impl RustWaApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = cc.egui_ctx.clone();
        apply_style(&ctx);

        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = std::sync::mpsc::channel();
        spawn_backend(ctx.clone(), ev_tx, cmd_rx);

        Self {
            cmd_tx,
            ev_rx,
            connected: false,
            account_name: "Akun WhatsApp".into(),
            account_phone: String::new(),
            status: "Menghubungkan ke WhatsApp...".into(),
            qr: None,
            pair_code: None,
            pair_error: None,
            pair_phone: String::new(),
            pair_requested: false,
            logged_out: None,
            fatal: None,
            chats: load_cache(),
            active_chat: None,
            search: String::new(),
            composer: String::new(),
            local_counter: 0,
            flash: None,
            sidebar_tab: SidebarTab::Chats,
            statuses: Vec::new(),
            status_color: 0xFF1E6E4F,
            show_status_create: false,
            status_draft: String::new(),
            status_draft_image: None,
            status_sending: false,
            viewing_status: None,
            view_msg: None,
            reply_to: None,
            open_menu_msg: None,
            show_attach_menu: false,
            downloads: HashSet::new(),
            textures: HashMap::new(),
            failed_textures: HashSet::new(),
            player: None,
            recorder: None,
            typing: HashMap::new(),
            typing_sent: HashMap::new(),
        }
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.ev_rx.try_recv() {
            self.handle_event(ctx, ev);
        }
        let now = Instant::now();
        self.typing
            .retain(|_, (_, _, at)| now.duration_since(*at).as_secs() < 8);
        if let Some((_, p)) = &self.player {
            if p.is_finished() {
                self.player = None;
            }
        }
        let wall = chrono::Local::now().timestamp();
        self.statuses
            .retain(|s| s.timestamp <= 0 || wall - s.timestamp <= 86_400 + 3_600);
        let delay = if self.recorder.is_some() || self.player.is_some() {
            200
        } else {
            500
        };
        ctx.request_repaint_after(Duration::from_millis(delay));
    }

    fn handle_event(&mut self, ctx: &egui::Context, ev: UiEvent) {
        match ev {
            UiEvent::Qr { code, seconds } => {
                if let Some(texture) = make_qr_texture(ctx, &code) {
                    self.qr = Some(QrState { texture, seconds });
                }
                self.pair_code = None;
                self.pair_error = None;
                self.status = "Scan QR untuk menautkan perangkat.".into();
            }
            UiEvent::PairCode { code, seconds } => {
                self.pair_code = Some((code, seconds));
                self.pair_error = None;
                self.pair_requested = false;
            }
            UiEvent::PairCodeError(err) => {
                self.pair_error = Some(err);
                self.pair_requested = false;
            }
            UiEvent::Connected { name, phone } => {
                self.connected = true;
                self.logged_out = None;
                self.qr = None;
                self.pair_code = None;
                self.pair_error = None;
                self.status = "Terhubung".into();
                if !name.trim().is_empty() {
                    self.account_name = name;
                }
                if !phone.trim().is_empty() {
                    self.account_phone = phone;
                }
            }
            UiEvent::LoggedOut(msg) => {
                self.connected = false;
                self.qr = None;
                self.pair_code = None;
                if let Some((rec, _, _)) = self.recorder.take() {
                    rec.cancel();
                }
                self.player = None;
                self.logged_out = Some(msg);
            }
            UiEvent::Status(status) => {
                self.status = status;
            }
            UiEvent::History { chats } => {
                for incoming in chats {
                    self.merge_chat(incoming);
                }
                self.save_cache();
            }
            UiEvent::Incoming(live) => {
                let is_active = self.active_chat.as_deref() == Some(live.chat_id.as_str());
                let mut changed = false;
                let preview = live.message.preview();
                let incoming_id = live.message.id.clone();
                let incoming_sender = live.message.sender_id.clone();
                let incoming_from_me = live.message.from_me;
                {
                    let chat = self.chats.entry(live.chat_id.clone()).or_insert_with(|| {
                        let name = if live.chat_name_hint.trim().is_empty() {
                            display_name_for_jid(&live.chat_id)
                        } else {
                            live.chat_name_hint.clone()
                        };
                        Chat {
                            id: live.chat_id.clone(),
                            name,
                            is_group: live.is_group,
                            ..Default::default()
                        }
                    });
                    if live.is_group {
                        chat.is_group = true;
                    }
                    if !live.is_group
                        && chat.name.starts_with("Kontak ")
                        && !live.chat_name_hint.trim().is_empty()
                    {
                        chat.name = live.chat_name_hint.clone();
                    }
                    let duplicate = !live.message.id.is_empty()
                        && chat.messages.iter().any(|m| m.id == live.message.id);
                    if !duplicate {
                        chat.last_message = preview;
                        chat.last_timestamp = live.message.timestamp;
                        if !live.message.from_me && !is_active {
                            chat.unread = chat.unread.saturating_add(1);
                        }
                        chat.messages.push(live.message);
                        changed = true;
                    }
                }
                if !incoming_from_me {
                    self.typing.remove(&live.chat_id);
                    if is_active && !incoming_id.is_empty() {
                        let _ = self.cmd_tx.send(Command::MarkRead {
                            chat_id: live.chat_id.clone(),
                            items: vec![(incoming_sender, incoming_id)],
                        });
                    }
                }
                if changed {
                    self.save_cache();
                }
            }
            UiEvent::Ingest(ingest) => {
                self.handle_ingest(ingest);
            }
            UiEvent::SendResult {
                local_id,
                chat_id,
                result,
            } => {
                if let Some(chat) = self.chats.get_mut(&chat_id) {
                    if let Some(msg) = chat.messages.iter_mut().find(|m| m.id == local_id) {
                        msg.status = if result.is_ok() {
                            MessageStatus::Sent
                        } else {
                            MessageStatus::Failed
                        };
                        if let Ok(remote_id) = &result {
                            if !remote_id.is_empty() {
                                msg.id = remote_id.clone();
                            }
                        }
                    }
                }
                if let Ok(remote_id) = &result {
                    if !remote_id.is_empty()
                        && self.open_menu_msg.as_deref() == Some(local_id.as_str())
                    {
                        self.open_menu_msg = Some(remote_id.clone());
                    }
                }
                match result {
                    Err(err) => {
                        self.flash = Some((format!("Gagal mengirim pesan: {err}"), false));
                    }
                    Ok(_) => {
                        if matches!(self.flash, Some((_, false))) {
                            self.flash = None;
                        }
                    }
                }
                self.save_cache();
            }
            UiEvent::MediaDownloaded {
                chat_id,
                msg_id,
                path,
            } => {
                let mut found = false;
                if let Some(chat) = self.chats.get_mut(&chat_id) {
                    if let Some(msg) = chat.messages.iter_mut().find(|m| m.id == msg_id) {
                        msg.local_path = Some(path.clone());
                        found = true;
                    }
                }
                if !found {
                    for st in &mut self.statuses {
                        if st.message.id == msg_id {
                            st.message.local_path = Some(path.clone());
                            break;
                        }
                    }
                }
                self.downloads.remove(&download_key(&chat_id, &msg_id));
                self.flash = Some(("Media berhasil diunduh.".into(), true));
                self.save_cache();
            }
            UiEvent::MediaError {
                chat_id,
                msg_id,
                error,
            } => {
                self.downloads.remove(&download_key(&chat_id, &msg_id));
                self.flash = Some((format!("Gagal mengunduh media: {error}"), false));
            }
            UiEvent::StatusSent { result } => {
                self.status_sending = false;
                match result {
                    Ok(()) => {
                        self.status_draft.clear();
                        self.status_draft_image = None;
                        self.show_status_create = false;
                        self.flash = Some(("Status berhasil diunggah.".into(), true));
                    }
                    Err(err) => {
                        self.show_status_create = true;
                        self.flash = Some((format!("Gagal mengunggah status: {err}"), false));
                    }
                }
            }
            UiEvent::Flash { text, ok } => {
                self.flash = Some((text, ok));
            }
            UiEvent::Fatal(err) => {
                self.fatal = Some(err);
            }
        }
    }

    fn handle_ingest(&mut self, ingest: Ingest) {
        match ingest {
            Ingest::Reaction {
                chat_id,
                target_id,
                emoji,
                ..
            } => {
                let mut changed = false;
                if let Some(chat) = self.chats.get_mut(&chat_id) {
                    if let Some(m) = chat.messages.iter_mut().find(|m| m.id == target_id) {
                        m.reaction = if emoji.trim().is_empty() {
                            None
                        } else {
                            Some(emoji)
                        };
                        changed = true;
                    }
                }
                if changed {
                    self.save_cache();
                }
            }
            Ingest::Revoke { chat_id, target_id } => {
                let mut changed = false;
                if let Some(chat) = self.chats.get_mut(&chat_id) {
                    if let Some(m) = chat.messages.iter_mut().find(|m| m.id == target_id) {
                        m.deleted = true;
                        m.text.clear();
                        m.media = None;
                        m.reaction = None;
                        m.reply_to = None;
                        changed = true;
                    }
                    if let Some(last) = chat.messages.iter().rev().find(|m| !m.deleted) {
                        chat.last_message = last.preview();
                    }
                }
                if changed {
                    self.save_cache();
                }
            }
            Ingest::Edit {
                chat_id,
                target_id,
                text,
                media,
            } => {
                let mut changed = false;
                if let Some(chat) = self.chats.get_mut(&chat_id) {
                    if let Some(m) = chat.messages.iter_mut().find(|m| m.id == target_id) {
                        m.text = text;
                        if media.is_some() {
                            m.media = media;
                        }
                        changed = true;
                    }
                    if let Some(last) = chat.messages.last() {
                        chat.last_message = last.preview();
                    }
                }
                if changed {
                    self.save_cache();
                }
            }
            Ingest::Typing {
                chat_id,
                sender,
                state,
            } => {
                if state == TypingState::Stopped {
                    self.typing.remove(&chat_id);
                } else {
                    let name = if sender.is_empty() {
                        String::new()
                    } else {
                        display_name_for_jid(&sender)
                    };
                    self.typing.insert(chat_id, (name, state, Instant::now()));
                }
            }
            Ingest::Receipt {
                chat_id,
                message_ids,
                status,
            } => {
                let mut changed = false;
                if let Some(chat) = self.chats.get_mut(&chat_id) {
                    for m in &mut chat.messages {
                        if m.from_me
                            && message_ids.iter().any(|id| id == &m.id)
                            && status.rank() > m.status.rank()
                        {
                            m.status = status;
                            changed = true;
                        }
                    }
                }
                if changed {
                    self.save_cache();
                }
            }
            Ingest::Status(item) => {
                let wall = chrono::Local::now().timestamp();
                if item.timestamp > 0 && wall - item.timestamp > 86_400 + 3_600 {
                    return;
                }
                if !self.statuses.iter().any(|s| s.id == item.id) {
                    self.statuses.push(item);
                    self.statuses.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
                }
            }
        }
    }

    fn merge_chat(&mut self, incoming: Chat) {
        match self.chats.get_mut(&incoming.id) {
            Some(existing) => {
                let default_like = existing.name.trim().is_empty()
                    || existing.name.starts_with('+')
                    || existing.name.starts_with("Kontak ")
                    || existing.name.starts_with("Grup ");
                if !incoming.name.trim().is_empty() && default_like {
                    existing.name = incoming.name.clone();
                }
                existing.is_group = existing.is_group || incoming.is_group;
                existing.unread = existing.unread.max(incoming.unread);
                if incoming.last_timestamp >= existing.last_timestamp {
                    if !incoming.last_message.is_empty() {
                        existing.last_message = incoming.last_message.clone();
                    }
                    existing.last_timestamp = incoming.last_timestamp;
                }
                for msg in incoming.messages {
                    if !msg.id.is_empty() && existing.messages.iter().any(|m| m.id == msg.id) {
                        continue;
                    }
                    if msg.id.is_empty()
                        && existing
                            .messages
                            .iter()
                            .any(|m| m.timestamp == msg.timestamp && m.text == msg.text)
                    {
                        continue;
                    }
                    existing.messages.push(msg);
                }
                existing.messages.sort_by_key(|m| m.timestamp);
            }
            None => {
                self.chats.insert(incoming.id.clone(), incoming);
            }
        }
    }

    fn select_chat(&mut self, id: &str) {
        let changed = match self.chats.get_mut(id) {
            Some(chat) => {
                let was_unread = chat.unread != 0;
                chat.unread = 0;
                was_unread
            }
            None => false,
        };
        self.active_chat = Some(id.to_string());
        self.reply_to = None;
        self.open_menu_msg = None;
        self.show_attach_menu = false;
        if let Some(chat) = self.chats.get(id) {
            let items: Vec<(String, String)> = chat
                .messages
                .iter()
                .filter(|m| !m.from_me && !m.id.is_empty() && !m.id.starts_with("local-"))
                .map(|m| (m.sender_id.clone(), m.id.clone()))
                .collect();
            if !items.is_empty() {
                let _ = self.cmd_tx.send(Command::MarkRead {
                    chat_id: id.to_string(),
                    items,
                });
            }
        }
        if changed {
            self.save_cache();
        }
    }

    fn notify_typing(&mut self, chat_id: &str) {
        let now = Instant::now();
        let should_send = self
            .typing_sent
            .get(chat_id)
            .map(|t| now.duration_since(*t).as_secs_f32() > 4.0)
            .unwrap_or(true);
        if should_send {
            self.typing_sent.insert(chat_id.to_string(), now);
            let _ = self.cmd_tx.send(Command::Typing {
                chat_id: chat_id.to_string(),
            });
        }
    }

    fn send_current(&mut self) {
        let Some(chat_id) = self.active_chat.clone() else {
            return;
        };
        let text = self.composer.trim().to_string();
        if text.is_empty() {
            return;
        }
        let reply_preview = self.reply_to.take();
        let reply = reply_preview.as_ref().map(quoted_ref);
        self.local_counter += 1;
        let local_id = format!("local-{}", self.local_counter);
        let now = chrono::Local::now().timestamp();
        let msg = ChatMessage {
            id: local_id.clone(),
            from_me: true,
            sender: String::new(),
            sender_id: String::new(),
            text: text.clone(),
            timestamp: now,
            status: MessageStatus::Pending,
            media: None,
            local_path: None,
            reaction: None,
            reply_to: reply_preview,
            deleted: false,
        };
        if let Some(chat) = self.chats.get_mut(&chat_id) {
            chat.last_message = text.clone();
            chat.last_timestamp = now;
            chat.messages.push(msg);
        }
        self.composer.clear();
        self.typing_sent.remove(&chat_id);
        let _ = self.cmd_tx.send(Command::Paused {
            chat_id: chat_id.clone(),
        });
        if self
            .cmd_tx
            .send(Command::SendText {
                local_id,
                chat_id,
                text,
                reply,
            })
            .is_err()
        {
            self.flash = Some(("Backend WhatsApp tidak berjalan.".into(), false));
        }
        self.save_cache();
    }

    fn pick_and_send(&mut self, mode: MediaMode) {
        let dialog = rfd::FileDialog::new();
        let files = match mode {
            MediaMode::PhotoVideo => dialog
                .set_title("Pilih foto atau video")
                .add_filter(
                    "Foto & Video",
                    &[
                        "jpg", "jpeg", "png", "gif", "bmp", "webp", "mp4", "m4v", "mov", "mkv",
                        "webm", "3gp",
                    ],
                )
                .pick_files(),
            MediaMode::Document => dialog.set_title("Pilih dokumen").pick_files(),
            MediaMode::Sticker => dialog
                .set_title("Pilih gambar untuk stiker")
                .add_filter("Gambar", &["jpg", "jpeg", "png", "gif", "bmp", "webp"])
                .pick_files(),
            MediaMode::Audio => dialog
                .set_title("Pilih file audio")
                .add_filter("Audio", &["ogg", "oga", "opus", "mp3", "m4a", "aac", "wav"])
                .pick_files(),
        };
        let Some(files) = files else {
            return;
        };
        let paths: Vec<String> = files
            .into_iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        self.send_files(paths, mode);
    }

    fn send_files(&mut self, paths: Vec<String>, mode: MediaMode) {
        let Some(chat_id) = self.active_chat.clone() else {
            return;
        };
        let caption = self.composer.trim().to_string();
        let mut sent_any = false;
        for path in paths {
            if path.trim().is_empty() {
                continue;
            }
            let (kind, mime, file_name, ptt) = match mode {
                MediaMode::PhotoVideo => {
                    let (kind, mime, _ext) = kind_for_path(&path);
                    if !matches!(kind, MediaKind::Image | MediaKind::Video) {
                        self.flash = Some(("File bukan foto atau video.".into(), false));
                        continue;
                    }
                    (kind, mime, short_file_name(&path), false)
                }
                MediaMode::Document => {
                    let ext = ext_lower(&path);
                    (
                        MediaKind::Document,
                        mime_for_ext(&ext).to_string(),
                        short_file_name(&path),
                        false,
                    )
                }
                MediaMode::Sticker => {
                    let stem = Path::new(&path)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("stiker");
                    (
                        MediaKind::Sticker,
                        "image/webp".to_string(),
                        format!("{stem}.webp"),
                        false,
                    )
                }
                MediaMode::Audio => {
                    let (kind, mime, _ext) = kind_for_path(&path);
                    if !matches!(kind, MediaKind::Voice | MediaKind::Audio) {
                        self.flash = Some(("File bukan audio.".into(), false));
                        continue;
                    }
                    let ptt = kind == MediaKind::Voice;
                    (kind, mime, short_file_name(&path), ptt)
                }
            };

            let cap = if sent_any {
                String::new()
            } else {
                caption.clone()
            };
            let reply_preview = if sent_any { None } else { self.reply_to.take() };
            let reply = reply_preview.as_ref().map(quoted_ref);
            let now = chrono::Local::now().timestamp();
            self.local_counter += 1;
            let local_id = format!("local-{}", self.local_counter);
            let mut meta = MediaMeta::new_sent(kind, mime, file_name);
            meta.caption = cap.clone();
            meta.ptt = ptt;
            let msg = ChatMessage {
                id: local_id.clone(),
                from_me: true,
                sender: String::new(),
                sender_id: String::new(),
                text: cap.clone(),
                timestamp: now,
                status: MessageStatus::Pending,
                media: Some(meta),
                local_path: Some(path.clone()),
                reaction: None,
                reply_to: reply_preview,
                deleted: false,
            };
            if let Some(chat) = self.chats.get_mut(&chat_id) {
                chat.last_message = msg.preview();
                chat.last_timestamp = now;
                chat.messages.push(msg);
            }
            let _ = self.cmd_tx.send(Command::Paused {
                chat_id: chat_id.clone(),
            });
            self.typing_sent.remove(&chat_id);
            if self
                .cmd_tx
                .send(Command::SendMedia {
                    local_id,
                    chat_id: chat_id.clone(),
                    path,
                    mode,
                    caption: cap,
                    reply,
                })
                .is_err()
            {
                self.flash = Some(("Backend WhatsApp tidak berjalan.".into(), false));
            }
            sent_any = true;
        }
        if sent_any {
            self.composer.clear();
        }
        self.show_attach_menu = false;
        self.save_cache();
    }

    fn start_recording(&mut self, chat_id: &str) {
        if self.recorder.is_some() {
            return;
        }
        match Recorder::start() {
            Ok(rec) => {
                self.recorder = Some((rec, Instant::now(), chat_id.to_string()));
                let _ = self.cmd_tx.send(Command::Recording {
                    chat_id: chat_id.to_string(),
                });
            }
            Err(e) => {
                self.flash = Some((format!("Gagal merekam: {e}"), false));
            }
        }
    }

    fn finish_recording(&mut self, chat_id: &str, send: bool) {
        let Some((rec, _started, rec_chat)) = self.recorder.take() else {
            return;
        };
        let _ = self.cmd_tx.send(Command::Paused {
            chat_id: chat_id.to_string(),
        });
        if !send || rec_chat != chat_id {
            rec.cancel();
            return;
        }
        match rec.stop() {
            Ok((ogg, seconds)) => {
                if ogg.len() < 200 {
                    self.flash = Some(("Rekaman terlalu pendek.".into(), false));
                    return;
                }
                let secs = seconds.max(1);
                let now = chrono::Local::now().timestamp();
                self.local_counter += 1;
                let local_id = format!("local-{}", self.local_counter);
                let _ = std::fs::create_dir_all(media_dir());
                let path = media_dir().join(format!("vn_{now}_{}.ogg", self.local_counter));
                let path_str = path.to_string_lossy().to_string();
                let saved = std::fs::write(&path, &ogg).is_ok();
                let reply_preview = self.reply_to.take();
                let reply = reply_preview.as_ref().map(quoted_ref);
                let mut meta = MediaMeta::new_sent(
                    MediaKind::Voice,
                    "audio/ogg; codecs=opus".to_string(),
                    "Pesan suara.ogg".to_string(),
                );
                meta.seconds = secs;
                meta.ptt = true;
                meta.file_length = ogg.len() as u64;
                let msg = ChatMessage {
                    id: local_id.clone(),
                    from_me: true,
                    sender: String::new(),
                    sender_id: String::new(),
                    text: String::new(),
                    timestamp: now,
                    status: MessageStatus::Pending,
                    media: Some(meta),
                    local_path: if saved { Some(path_str) } else { None },
                    reaction: None,
                    reply_to: reply_preview,
                    deleted: false,
                };
                if let Some(chat) = self.chats.get_mut(chat_id) {
                    chat.last_message = msg.preview();
                    chat.last_timestamp = now;
                    chat.messages.push(msg);
                }
                if self
                    .cmd_tx
                    .send(Command::SendVoice {
                        local_id,
                        chat_id: chat_id.to_string(),
                        ogg,
                        seconds: secs,
                        reply,
                    })
                    .is_err()
                {
                    self.flash = Some(("Backend WhatsApp tidak berjalan.".into(), false));
                }
                self.save_cache();
            }
            Err(e) => {
                self.flash = Some((format!("Gagal menyelesaikan rekaman: {e}"), false));
            }
        }
    }

    fn status_recipients(&self) -> Vec<String> {
        self.chats
            .values()
            .filter(|c| {
                !c.is_group && (c.id.ends_with("@s.whatsapp.net") || c.id.ends_with("@lid"))
            })
            .map(|c| c.id.clone())
            .collect()
    }

    fn save_cache(&self) {
        let _ = std::fs::create_dir_all(data_dir());
        let chats: Vec<&Chat> = self.chats.values().collect();
        if let Ok(json) = serde_json::to_string(&chats) {
            let _ = std::fs::write(cache_path(), json);
        }
    }

    fn texture_for_bytes(
        &mut self,
        ctx: &egui::Context,
        key: &str,
        bytes: &[u8],
    ) -> Option<egui::TextureHandle> {
        if let Some(t) = self.textures.get(key) {
            return Some(t.clone());
        }
        if self.failed_textures.contains(key) {
            return None;
        }
        match decode_texture(bytes) {
            Some(img) => {
                let tex = ctx.load_texture(key.to_string(), img, egui::TextureOptions::LINEAR);
                self.textures.insert(key.to_string(), tex.clone());
                Some(tex)
            }
            None => {
                self.failed_textures.insert(key.to_string());
                None
            }
        }
    }

    fn message_texture(
        &mut self,
        ctx: &egui::Context,
        msg: &ChatMessage,
        media: &MediaMeta,
    ) -> Option<egui::TextureHandle> {
        if let Some(path) = msg.local_path.as_ref().filter(|p| !p.trim().is_empty()) {
            let key = format!("file:{path}");
            if let Some(t) = self.textures.get(&key) {
                return Some(t.clone());
            }
            if !self.failed_textures.contains(&key) {
                match std::fs::read(path) {
                    Ok(bytes) => {
                        if let Some(t) = self.texture_for_bytes(ctx, &key, &bytes) {
                            return Some(t);
                        }
                    }
                    Err(_) => {
                        self.failed_textures.insert(key);
                    }
                }
            }
        }
        if !media.thumbnail.is_empty() {
            let key = format!("thumb:{}:{}", msg.id, media.thumbnail.len());
            if let Some(t) = self.textures.get(&key) {
                return Some(t.clone());
            }
            let bytes = media.thumbnail.clone();
            if let Some(t) = self.texture_for_bytes(ctx, &key, &bytes) {
                return Some(t);
            }
        }
        None
    }

    fn find_message(&self, chat_id: &str, msg_id: &str) -> Option<ChatMessage> {
        if let Some(chat) = self.chats.get(chat_id) {
            if let Some(m) = chat.messages.iter().find(|m| m.id == msg_id) {
                return Some(m.clone());
            }
        }
        for s in &self.statuses {
            if s.message.id == msg_id {
                return Some(s.message.clone());
            }
        }
        None
    }

    fn show_pairing(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(PANEL))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space(36.0);
                            ui.label(RichText::new("rust-wa").size(34.0).strong().color(TEXT));
                            ui.label(
                                RichText::new(
                                    "Klien WhatsApp desktop tidak resmi, ditulis dengan Rust",
                                )
                                .size(13.0)
                                .color(MUTED),
                            );
                            ui.add_space(18.0);

                            if let Some(err) = &self.fatal {
                                ui.label(RichText::new(err).color(DANGER));
                                return;
                            }

                            if let Some(msg) = &self.logged_out {
                                ui.label(RichText::new("Sesi berakhir").size(20.0).strong());
                                ui.add_space(6.0);
                                ui.label(RichText::new(msg).color(MUTED));
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(
                                        "Tutup lalu buka ulang aplikasi untuk menautkan ulang.",
                                    )
                                    .size(12.0)
                                    .color(MUTED),
                                );
                                return;
                            }

                            if let Some(qr) = &self.qr {
                                ui.add(egui::Image::new((
                                    qr.texture.id(),
                                    egui::vec2(280.0, 280.0),
                                )));
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(format!(
                                        "Scan dari WhatsApp > Perangkat Tertaut > Tautkan Perangkat. QR berlaku {} detik.",
                                        qr.seconds
                                    ))
                                    .size(12.0)
                                    .color(MUTED),
                                );
                            } else if let Some((code, secs)) = &self.pair_code {
                                ui.label(RichText::new("Kode pairing").size(16.0).strong());
                                ui.label(RichText::new(code).size(38.0).strong().color(ACCENT));
                                ui.label(
                                    RichText::new(format!(
                                        "Masukkan di WhatsApp > Perangkat Tertaut > Tautkan dengan nomor telepon. Berlaku {} detik.",
                                        secs
                                    ))
                                    .size(12.0)
                                    .color(MUTED),
                                );
                            } else {
                                ui.spinner();
                                ui.add_space(4.0);
                                ui.label(RichText::new(&self.status).color(MUTED));
                            }

                            ui.add_space(22.0);
                            ui.separator();
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new("Atau tautkan dengan nomor telepon")
                                    .strong()
                                    .color(TEXT),
                            );
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.pair_phone)
                                        .hint_text("6281234567890")
                                        .desired_width(220.0),
                                );
                                if ui.button("Minta kode").clicked() {
                                    let phone = self.pair_phone.trim().to_string();
                                    if phone.is_empty() {
                                        self.pair_error = Some(
                                            "Masukkan nomor telepon beserta kode negara.".into(),
                                        );
                                    } else {
                                        self.pair_error = None;
                                        self.pair_requested = true;
                                        let _ = self
                                            .cmd_tx
                                            .send(Command::RequestPairCode { phone });
                                    }
                                }
                            });
                            if self.pair_requested
                                && self.pair_code.is_none()
                                && self.pair_error.is_none()
                            {
                                ui.label(
                                    RichText::new("Menunggu kode pairing dari WhatsApp...")
                                        .size(12.0)
                                        .color(MUTED),
                                );
                            }
                            if let Some(err) = &self.pair_error {
                                ui.label(RichText::new(err).size(12.0).color(DANGER));
                            }

                            ui.add_space(14.0);
                            ui.label(
                                RichText::new(
                                    "Catatan: klien tidak resmi dapat melanggar Ketentuan Layanan WhatsApp. Gunakan nomor cadangan dengan risiko sendiri.",
                                )
                                .size(11.0)
                                .color(MUTED),
                            );
                            ui.add_space(24.0);
                        });
                    });
            });
    }

    fn show_main(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("sidebar")
            .resizable(true)
            .default_size(330.0)
            .min_size(260.0)
            .max_size(460.0)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(0))
            .show(ui, |ui| self.show_sidebar(ui));

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(0))
            .show(ui, |ui| self.show_chat_area(ui));
    }

    fn show_sidebar(&mut self, ui: &mut egui::Ui) {
        egui::Frame::new()
            .fill(PANEL_ALT)
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    avatar(ui, &self.account_name, 40.0, &self.account_phone);
                    ui.add_space(4.0);
                    let w = (ui.available_width() - 80.0).max(80.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(w, 40.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(w);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&self.account_name).strong().color(TEXT),
                                )
                                .truncate(),
                            );
                            let sub = if self.account_phone.is_empty() {
                                "Terhubung".to_string()
                            } else {
                                format!("{} · Terhubung", self.account_phone)
                            };
                            ui.label(RichText::new(sub).size(11.0).color(MUTED));
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Keluar").clicked() {
                            let _ = self.cmd_tx.send(Command::Logout);
                        }
                    });
                });
            });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            let w = (ui.available_width() - 8.0).max(80.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("Telusuri chat")
                    .desired_width(w),
            );
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            if ui
                .selectable_label(self.sidebar_tab == SidebarTab::Chats, "Chat")
                .clicked()
            {
                self.sidebar_tab = SidebarTab::Chats;
            }
            if ui
                .selectable_label(
                    self.sidebar_tab == SidebarTab::Status,
                    format!("Status ({})", self.statuses.len()),
                )
                .clicked()
            {
                self.sidebar_tab = SidebarTab::Status;
            }
        });
        ui.add_space(2.0);

        if let Some((text, ok)) = &self.flash {
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                let color = if *ok { ACCENT } else { DANGER };
                ui.add(egui::Label::new(RichText::new(text).size(11.0).color(color)).truncate());
            });
        }

        match self.sidebar_tab {
            SidebarTab::Chats => self.show_chat_list(ui),
            SidebarTab::Status => self.show_status_list(ui),
        }
    }

    fn show_chat_list(&mut self, ui: &mut egui::Ui) {
        let query = self.search.trim().to_lowercase();
        let mut rows: Vec<(String, String, String, i64, u32)> = Vec::new();
        for chat in self.chats.values() {
            if !query.is_empty()
                && !chat.name.to_lowercase().contains(&query)
                && !chat.last_message.to_lowercase().contains(&query)
            {
                continue;
            }
            rows.push((
                chat.id.clone(),
                chat.name.clone(),
                chat.last_message.clone(),
                chat.last_timestamp,
                chat.unread,
            ));
        }
        rows.sort_by(|a, b| b.3.cmp(&a.3));

        let active = self.active_chat.clone();
        let mut select: Option<String> = None;
        egui::ScrollArea::vertical()
            .id_salt("chat_list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if rows.is_empty() {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("Belum ada chat. Chat akan muncul setelah sinkronisasi.")
                                .size(12.0)
                                .color(MUTED),
                        );
                    });
                }
                for (id, name, preview, ts, unread) in &rows {
                    let selected = active.as_deref() == Some(id.as_str());
                    if chat_row(ui, id, name, preview, *ts, *unread, selected) {
                        select = Some(id.clone());
                    }
                }
            });

        if let Some(id) = select {
            self.select_chat(&id);
        }
    }

    fn show_status_list(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            if ui
                .add_sized(
                    [140.0, 30.0],
                    egui::Button::new(RichText::new("+ Buat status").strong().color(DARK))
                        .fill(ACCENT),
                )
                .clicked()
            {
                self.show_status_create = true;
            }
        });
        ui.add_space(4.0);
        let mut open: Option<String> = None;
        egui::ScrollArea::vertical()
            .id_salt("status_list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.statuses.is_empty() {
                    ui.add_space(16.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("Belum ada status dari kontak.")
                                .size(12.0)
                                .color(MUTED),
                        );
                        ui.label(
                            RichText::new("Pembaruan status 24 jam terakhir akan tampil di sini.")
                                .size(11.0)
                                .color(MUTED),
                        );
                    });
                }
                for item in &self.statuses {
                    let preview = if item.message.deleted {
                        "Pesan dihapus".to_string()
                    } else {
                        item.message.preview()
                    };
                    if chat_row(
                        ui,
                        &item.id,
                        &item.sender_name,
                        &preview,
                        item.timestamp,
                        0,
                        false,
                    ) {
                        open = Some(item.id.clone());
                    }
                }
            });
        if let Some(id) = open {
            self.viewing_status = Some(id);
        }
    }

    fn show_chat_area(&mut self, ui: &mut egui::Ui) {
        let Some(chat) = self
            .active_chat
            .as_ref()
            .and_then(|id| self.chats.get(id))
            .cloned()
        else {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.35);
                ui.label(RichText::new("rust-wa").size(28.0).strong().color(HOVER));
                ui.label(
                    RichText::new(
                        "Pilih chat di kiri untuk mulai mengirim pesan, media, stiker, atau pesan suara",
                    )
                    .color(MUTED),
                );
            });
            return;
        };
        let ctx = ui.ctx().clone();

        egui::Frame::new()
            .fill(PANEL_ALT)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    avatar(ui, &chat.name, 40.0, &chat.id);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&chat.name).strong().size(15.0).color(TEXT),
                            )
                            .truncate(),
                        );
                        let typing = self.typing.get(&chat.id).cloned();
                        if let Some((name, state, at)) = typing {
                            if at.elapsed().as_secs() < 8 {
                                let verb = if state == TypingState::Recording {
                                    "merekam suara..."
                                } else {
                                    "mengetik..."
                                };
                                let sub = if chat.is_group && !name.is_empty() {
                                    format!("{name} {verb}")
                                } else {
                                    verb.to_string()
                                };
                                ui.label(RichText::new(sub).size(11.0).color(ACCENT));
                            } else {
                                let sub = if chat.is_group {
                                    format!("Grup · {}", chat.id)
                                } else {
                                    chat.id.clone()
                                };
                                ui.label(RichText::new(sub).size(11.0).color(MUTED));
                            }
                        } else {
                            let sub = if chat.is_group {
                                format!("Grup · {}", chat.id)
                            } else {
                                chat.id.clone()
                            };
                            ui.label(RichText::new(sub).size(11.0).color(MUTED));
                        }
                    });
                });
            });

        let composer_h = 84.0;
        let messages_h = (ui.available_height() - composer_h - 10.0).max(120.0);
        let mut actions: Vec<MsgAction> = Vec::new();
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), messages_h),
            Layout::top_down(Align::Min),
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("messages", &chat.id))
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        ui.add_space(6.0);
                        let max_w = (ui.available_width() * 0.68).clamp(180.0, 620.0);
                        if chat.messages.is_empty() {
                            ui.vertical_centered(|ui| {
                                ui.add_space(40.0);
                                ui.label(RichText::new("Belum ada pesan di chat ini").color(MUTED));
                            });
                        }
                        for (idx, msg) in chat.messages.iter().enumerate() {
                            ui.push_id((&chat.id, idx), |ui| {
                                self.message_bubble_ui(
                                    &ctx,
                                    ui,
                                    chat.is_group,
                                    msg,
                                    max_w,
                                    &mut actions,
                                );
                            });
                        }
                        ui.add_space(4.0);
                    });
            },
        );
        self.apply_actions(&chat.id, actions);

        ui.separator();
        self.composer_ui(ui);
    }

    fn apply_actions(&mut self, chat_id: &str, actions: Vec<MsgAction>) {
        for act in actions {
            match act {
                MsgAction::ToggleMenu(id) => {
                    self.open_menu_msg = if self.open_menu_msg.as_deref() == Some(id.as_str()) {
                        None
                    } else {
                        Some(id)
                    };
                }
                MsgAction::Reply(msg) => {
                    let sender = if msg.from_me {
                        "Kamu".to_string()
                    } else if !msg.sender.trim().is_empty() {
                        msg.sender.clone()
                    } else if !msg.sender_id.is_empty() {
                        display_name_for_jid(&msg.sender_id)
                    } else {
                        "Pesan".to_string()
                    };
                    self.reply_to = Some(ReplyPreview {
                        id: msg.id.clone(),
                        sender,
                        text: msg.preview(),
                        from_me: msg.from_me,
                        sender_id: msg.sender_id.clone(),
                    });
                    self.open_menu_msg = None;
                }
                MsgAction::React {
                    msg_id,
                    sender_id,
                    from_me,
                    emoji,
                } => {
                    let mut ok = false;
                    if let Some(chat) = self.chats.get_mut(chat_id) {
                        if let Some(m) = chat.messages.iter_mut().find(|m| m.id == msg_id) {
                            m.reaction = if emoji.trim().is_empty() {
                                None
                            } else {
                                Some(emoji.clone())
                            };
                            ok = true;
                        }
                    }
                    if ok {
                        let _ = self.cmd_tx.send(Command::React {
                            chat_id: chat_id.to_string(),
                            target_id: msg_id,
                            target_sender: sender_id,
                            target_from_me: from_me,
                            emoji,
                        });
                        self.save_cache();
                    }
                    self.open_menu_msg = None;
                }
                MsgAction::Revoke { msg_id } => {
                    if let Some(chat) = self.chats.get_mut(chat_id) {
                        if let Some(m) = chat.messages.iter_mut().find(|m| m.id == msg_id) {
                            m.deleted = true;
                            m.text.clear();
                            m.media = None;
                            m.reaction = None;
                            m.reply_to = None;
                            m.local_path = None;
                        }
                        if let Some(last) = chat.messages.iter().rev().find(|m| !m.deleted) {
                            chat.last_message = last.preview();
                        }
                    }
                    let _ = self.cmd_tx.send(Command::Revoke {
                        chat_id: chat_id.to_string(),
                        msg_id,
                    });
                    self.save_cache();
                    self.open_menu_msg = None;
                }
                MsgAction::Download { msg_id, media } => {
                    let key = download_key(chat_id, &msg_id);
                    if self.downloads.insert(key) {
                        if self
                            .cmd_tx
                            .send(Command::DownloadMedia {
                                chat_id: chat_id.to_string(),
                                msg_id,
                                media,
                            })
                            .is_err()
                        {
                            self.flash = Some(("Backend WhatsApp tidak berjalan.".into(), false));
                        }
                    }
                }
                MsgAction::Open(path) => {
                    if let Err(e) = open_path(&path) {
                        self.flash = Some((e, false));
                    }
                }
                MsgAction::PlayMedia { msg_id, path } => {
                    self.player = None;
                    let lower = path.to_ascii_lowercase();
                    if lower.ends_with(".ogg")
                        || lower.ends_with(".oga")
                        || lower.ends_with(".opus")
                    {
                        match audio::play_opus(&path) {
                            Ok(p) => {
                                self.player = Some((msg_id, p));
                            }
                            Err(e) => {
                                self.flash = Some((format!("Gagal memutar audio: {e}"), false));
                            }
                        }
                    } else if let Err(e) = open_path(&path) {
                        self.flash = Some((e, false));
                    }
                }
                MsgAction::StopVoice => {
                    self.player = None;
                }
                MsgAction::ViewMedia(msg) => {
                    self.view_msg = Some(MediaViewer {
                        chat_id: chat_id.to_string(),
                        msg,
                    });
                    self.open_menu_msg = None;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn message_bubble_ui(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        is_group: bool,
        msg: &ChatMessage,
        max_w: f32,
        actions: &mut Vec<MsgAction>,
    ) {
        let is_sticker = matches!(&msg.media, Some(m) if m.kind == MediaKind::Sticker)
            && msg.text.trim().is_empty()
            && !msg.deleted;
        // Ambil tekstur & status unduhan di luar closure agar closure tidak meminjam `self`.
        let texture: Option<egui::TextureHandle> = if msg.deleted {
            None
        } else {
            match &msg.media {
                Some(m)
                    if matches!(
                        m.kind,
                        MediaKind::Image | MediaKind::Sticker | MediaKind::Video
                    ) =>
                {
                    self.message_texture(ctx, msg, m)
                }
                _ => None,
            }
        };
        let downloading = self
            .active_chat
            .as_deref()
            .map(|c| self.downloads.contains(&download_key(c, &msg.id)))
            .unwrap_or(false);
        let playing = self
            .player
            .as_ref()
            .map(|(id, _)| id == &msg.id)
            .unwrap_or(false);
        let menu_open = self.open_menu_msg.as_deref() == Some(msg.id.as_str());
        let fill = if is_sticker {
            Color32::TRANSPARENT
        } else if msg.from_me {
            OUT_BG
        } else {
            PANEL_ALT
        };
        let layout = if msg.from_me {
            Layout::right_to_left(Align::TOP)
        } else {
            Layout::left_to_right(Align::TOP)
        };
        ui.with_layout(layout, |ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(max_w, 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_max_width(max_w);
                    egui::Frame::new()
                        .fill(fill)
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(if is_sticker { 4 } else { 8 })
                        .show(ui, |ui| {
                            ui.set_max_width((max_w - 16.0).max(80.0));
                            if is_group && !msg.from_me && !msg.sender.is_empty() && !msg.deleted {
                                ui.label(
                                    RichText::new(&msg.sender)
                                        .size(11.0)
                                        .strong()
                                        .color(Color32::from_rgb(0x53, 0xb6, 0x5a)),
                                );
                            }
                            if msg.deleted {
                                ui.label(
                                    RichText::new("Pesan ini telah dihapus")
                                        .italics()
                                        .color(MUTED),
                                );
                            } else {
                                if let Some(r) = &msg.reply_to {
                                    reply_block(ui, r);
                                }
                                if let Some(media) = &msg.media {
                                    match media.kind {
                                        MediaKind::Image => {
                                            bubble_image_ui(
                                                ui,
                                                msg,
                                                media,
                                                texture.as_ref(),
                                                downloading,
                                                260.0,
                                                300.0,
                                                false,
                                                actions,
                                            );
                                        }
                                        MediaKind::Sticker => {
                                            bubble_image_ui(
                                                ui,
                                                msg,
                                                media,
                                                texture.as_ref(),
                                                downloading,
                                                132.0,
                                                132.0,
                                                true,
                                                actions,
                                            );
                                        }
                                        MediaKind::Video => {
                                            bubble_video_ui(
                                                ui,
                                                msg,
                                                media,
                                                texture.as_ref(),
                                                downloading,
                                                actions,
                                            );
                                        }
                                        MediaKind::Voice | MediaKind::Audio => {
                                            bubble_audio_ui(
                                                ui,
                                                msg,
                                                media,
                                                playing,
                                                downloading,
                                                actions,
                                            );
                                        }
                                        MediaKind::Document => {
                                            bubble_document_ui(
                                                ui,
                                                msg,
                                                media,
                                                downloading,
                                                actions,
                                            );
                                        }
                                    }
                                }
                                let show_caption = msg
                                    .media
                                    .as_ref()
                                    .map(|m| m.kind != MediaKind::Sticker)
                                    .unwrap_or(true);
                                if show_caption && !msg.text.trim().is_empty() {
                                    ui.add(
                                        egui::Label::new(RichText::new(&msg.text).color(TEXT))
                                            .wrap(),
                                    );
                                }
                                if let Some(r) = &msg.reaction {
                                    if ui
                                        .small_button(RichText::new(format!("{r}  ×")).size(11.0))
                                        .on_hover_text("Klik untuk menghapus reaksi")
                                        .clicked()
                                    {
                                        actions.push(MsgAction::React {
                                            msg_id: msg.id.clone(),
                                            sender_id: msg.sender_id.clone(),
                                            from_me: msg.from_me,
                                            emoji: String::new(),
                                        });
                                    }
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if msg.from_me {
                                        let (ticks, color) = match msg.status {
                                            MessageStatus::Pending => ("· mengirim", MUTED),
                                            MessageStatus::Failed => ("· gagal", DANGER),
                                            MessageStatus::Sent => ("✓", MUTED),
                                            MessageStatus::Delivered => ("✓✓", MUTED),
                                            MessageStatus::Read => ("✓✓", TICK_BLUE),
                                        };
                                        ui.label(RichText::new(ticks).size(10.0).color(color));
                                    }
                                    ui.label(
                                        RichText::new(format_time(msg.timestamp))
                                            .size(10.0)
                                            .color(MUTED),
                                    );
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(if menu_open { "×" } else { "⋯" })
                                                    .size(12.0)
                                                    .color(MUTED),
                                            )
                                            .frame(false),
                                        )
                                        .clicked()
                                    {
                                        actions.push(MsgAction::ToggleMenu(msg.id.clone()));
                                    }
                                });
                                if menu_open {
                                    ui.separator();
                                    ui.horizontal_wrapped(|ui| {
                                        if ui.small_button("Balas").clicked() {
                                            actions.push(MsgAction::Reply(msg.clone()));
                                        }
                                        for emoji in ["👍", "❤️", "😂", "😮", "😢", "🙏"]
                                        {
                                            if ui.small_button(emoji).clicked() {
                                                actions.push(MsgAction::React {
                                                    msg_id: msg.id.clone(),
                                                    sender_id: msg.sender_id.clone(),
                                                    from_me: msg.from_me,
                                                    emoji: emoji.to_string(),
                                                });
                                            }
                                        }
                                        if msg.from_me && ui.small_button("Hapus").clicked() {
                                            actions.push(MsgAction::Revoke {
                                                msg_id: msg.id.clone(),
                                            });
                                        }
                                        if let Some(media) = &msg.media {
                                            if msg.local_path.is_none()
                                                && !media.direct_path.is_empty()
                                            {
                                                if downloading {
                                                    ui.label(
                                                        RichText::new("mengunduh...")
                                                            .size(10.0)
                                                            .color(MUTED),
                                                    );
                                                } else if ui.small_button("Unduh").clicked() {
                                                    actions.push(MsgAction::Download {
                                                        msg_id: msg.id.clone(),
                                                        media: media.clone(),
                                                    });
                                                }
                                            }
                                            if let Some(p) = &msg.local_path {
                                                if ui.small_button("Buka").clicked() {
                                                    actions.push(MsgAction::Open(p.clone()));
                                                }
                                            }
                                        }
                                    });
                                }
                            }
                        });
                },
            );
        });
        ui.add_space(2.0);
    }

    fn composer_ui(&mut self, ui: &mut egui::Ui) {
        let Some(chat_id) = self.active_chat.clone() else {
            return;
        };
        let mut send = false;
        let mut start_rec = false;
        let mut stop_rec: Option<bool> = None;
        let mut attach: Option<MediaMode> = None;
        let mut cancel_reply = false;
        let mut toggle_attach = false;
        let mut text_changed = false;
        let recording = self.recorder.is_some();
        let elapsed = self
            .recorder
            .as_ref()
            .map(|(_, t, _)| t.elapsed().as_secs())
            .unwrap_or(0);

        egui::Frame::new()
            .fill(PANEL)
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if self.show_attach_menu && !recording {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Foto / Video").clicked() {
                            attach = Some(MediaMode::PhotoVideo);
                        }
                        if ui.button("Dokumen").clicked() {
                            attach = Some(MediaMode::Document);
                        }
                        if ui.button("Stiker").clicked() {
                            attach = Some(MediaMode::Sticker);
                        }
                        if ui.button("Audio").clicked() {
                            attach = Some(MediaMode::Audio);
                        }
                        ui.label(
                            RichText::new("Teks di kolom ketik dipakai sebagai caption.")
                                .size(10.0)
                                .color(MUTED),
                        );
                    });
                }
                if let Some(r) = &self.reply_to {
                    ui.horizontal(|ui| {
                        let who = if r.from_me {
                            "Kamu".to_string()
                        } else if !r.sender.trim().is_empty() {
                            r.sender.clone()
                        } else {
                            "Pesan".to_string()
                        };
                        let preview = truncate_chars(&r.text, 60);
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("Membalas {who}: {preview}"))
                                    .size(11.0)
                                    .color(ACCENT),
                            )
                            .truncate(),
                        );
                        if ui.small_button("Batal").clicked() {
                            cancel_reply = true;
                        }
                    });
                }
                if recording {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("● Merekam {} dtk", elapsed))
                                .strong()
                                .color(DANGER),
                        );
                        if ui.button("Batal").clicked() {
                            stop_rec = Some(false);
                        }
                        if ui.button("Kirim").clicked() {
                            stop_rec = Some(true);
                        }
                    });
                } else {
                    ui.horizontal(|ui| {
                        if ui
                            .add_sized([78.0, 34.0], egui::Button::new("Lampiran"))
                            .clicked()
                        {
                            toggle_attach = true;
                        }
                        let right_w = 150.0;
                        let edit_w = (ui.available_width() - right_w).max(100.0);
                        let resp = ui.add(
                            egui::TextEdit::multiline(&mut self.composer)
                                .hint_text("Ketik pesan")
                                .desired_rows(1)
                                .desired_width(edit_w)
                                .return_key(egui::KeyboardShortcut::new(
                                    egui::Modifiers::SHIFT,
                                    egui::Key::Enter,
                                )),
                        );
                        if resp.changed() {
                            text_changed = true;
                        }
                        let enter = resp.has_focus()
                            && ui.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                            });
                        if enter && !self.composer.trim().is_empty() {
                            send = true;
                        }
                        if ui
                            .add_sized([64.0, 34.0], egui::Button::new("Rekam"))
                            .clicked()
                        {
                            start_rec = true;
                        }
                        let send_clicked = ui
                            .add_sized(
                                [64.0, 34.0],
                                egui::Button::new(RichText::new("Kirim").strong().color(DARK))
                                    .fill(ACCENT),
                            )
                            .clicked();
                        if send_clicked && !self.composer.trim().is_empty() {
                            send = true;
                        }
                    });
                }
            });

        if toggle_attach {
            self.show_attach_menu = !self.show_attach_menu;
        }
        if cancel_reply {
            self.reply_to = None;
        }
        if text_changed {
            if self.composer.trim().is_empty() {
                if self.typing_sent.remove(&chat_id).is_some() {
                    let _ = self.cmd_tx.send(Command::Paused {
                        chat_id: chat_id.clone(),
                    });
                }
            } else {
                self.notify_typing(&chat_id);
            }
        }
        if let Some(mode) = attach {
            self.show_attach_menu = false;
            self.pick_and_send(mode);
        }
        if send {
            self.send_current();
        }
        if start_rec {
            self.start_recording(&chat_id);
        }
        if let Some(ok) = stop_rec {
            self.finish_recording(&chat_id, ok);
        }
    }

    fn show_media_viewer(&mut self, ctx: &egui::Context) {
        let Some(mut viewer) = self.view_msg.take() else {
            return;
        };
        let mut open = true;
        let msg = self
            .find_message(&viewer.chat_id, &viewer.msg.id)
            .unwrap_or_else(|| viewer.msg.clone());
        let texture: Option<egui::TextureHandle> = msg
            .media
            .as_ref()
            .filter(|m| {
                matches!(
                    m.kind,
                    MediaKind::Image | MediaKind::Sticker | MediaKind::Video
                )
            })
            .and_then(|m| self.message_texture(ctx, &msg, m));
        let dl_key = download_key(&viewer.chat_id, &msg.id);
        let downloading = self.downloads.contains(&dl_key);
        let mut req_download = false;
        let mut open_external: Option<String> = None;
        let mut close = false;
        egui::Window::new("Media")
            .open(&mut open)
            .default_size([900.0, 650.0])
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| {
                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if let Some(media) = &msg.media {
                            if matches!(
                                media.kind,
                                MediaKind::Image | MediaKind::Sticker | MediaKind::Video
                            ) {
                                if let Some(tex) = texture.as_ref() {
                                    let size = tex.resolution_vec2();
                                    let avail_w = (ui.available_width() - 20.0).max(280.0);
                                    let (w, h) = fit_size(size, avail_w, 560.0);
                                    ui.add(egui::Image::new((tex.id(), egui::vec2(w, h))));
                                } else {
                                    ui.label(
                                        RichText::new("Pratinjau belum tersedia.").color(MUTED),
                                    );
                                }
                            } else {
                                ui.label(
                                    RichText::new(format!(
                                        "{} · {}",
                                        media.kind.label(),
                                        if media.file_name.trim().is_empty() {
                                            "file"
                                        } else {
                                            &media.file_name
                                        }
                                    ))
                                    .color(TEXT),
                                );
                            }
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                if msg.local_path.is_none() && !media.direct_path.is_empty() {
                                    if downloading {
                                        ui.label(
                                            RichText::new("Mengunduh...").size(11.0).color(MUTED),
                                        );
                                    } else if ui.button("Unduh media").clicked() {
                                        req_download = true;
                                    }
                                }
                                if let Some(p) = &msg.local_path {
                                    if ui.button("Buka dengan aplikasi default").clicked() {
                                        open_external = Some(p.clone());
                                    }
                                }
                                if ui.button("Tutup").clicked() {
                                    close = true;
                                }
                            });
                        }
                        if !msg.text.trim().is_empty() {
                            ui.add_space(6.0);
                            ui.add(egui::Label::new(RichText::new(&msg.text).color(TEXT)).wrap());
                        }
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!(
                                "{} · {}",
                                if msg.from_me { "Kamu" } else { "Mereka" },
                                format_chat_time(msg.timestamp)
                            ))
                            .size(11.0)
                            .color(MUTED),
                        );
                    });
            });
        if req_download {
            if let Some(media) = msg.media.clone() {
                if self.downloads.insert(dl_key) {
                    let _ = self.cmd_tx.send(Command::DownloadMedia {
                        chat_id: viewer.chat_id.clone(),
                        msg_id: msg.id.clone(),
                        media,
                    });
                }
            }
        }
        if let Some(p) = open_external {
            if let Err(e) = open_path(&p) {
                self.flash = Some((e, false));
            }
        }
        if open && !close {
            viewer.msg = msg;
            self.view_msg = Some(viewer);
        }
    }

    fn show_status_viewer(&mut self, ctx: &egui::Context) {
        let Some(id) = self.viewing_status.clone() else {
            return;
        };
        let Some(item) = self.statuses.iter().find(|s| s.id == id).cloned() else {
            self.viewing_status = None;
            return;
        };
        let mut open = true;
        let mut download = false;
        let mut close = false;
        let mut open_external: Option<String> = None;
        let status_chat = "status@broadcast".to_string();
        let dl_key = download_key("status@broadcast", &item.message.id);
        let downloading = self.downloads.contains(&dl_key);
        let texture: Option<egui::TextureHandle> = item
            .message
            .media
            .as_ref()
            .filter(|m| {
                matches!(
                    m.kind,
                    MediaKind::Image | MediaKind::Sticker | MediaKind::Video
                )
            })
            .and_then(|m| self.message_texture(ctx, &item.message, m));

        egui::Window::new("Status")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([440.0, 600.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    avatar(ui, &item.sender_name, 36.0, &item.sender_id);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&item.sender_name).strong().color(TEXT));
                        ui.label(
                            RichText::new(format_relative(item.timestamp))
                                .size(11.0)
                                .color(MUTED),
                        );
                    });
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if let Some(media) = &item.message.media {
                            if matches!(
                                media.kind,
                                MediaKind::Image | MediaKind::Sticker | MediaKind::Video
                            ) {
                                if let Some(tex) = texture.as_ref() {
                                    let size = tex.resolution_vec2();
                                    let avail_w = (ui.available_width() - 10.0).max(220.0);
                                    let (w, h) = fit_size(size, avail_w, 460.0);
                                    ui.add(
                                        egui::Image::new((tex.id(), egui::vec2(w, h)))
                                            .corner_radius(egui::CornerRadius::same(8)),
                                    );
                                } else {
                                    egui::Frame::new()
                                        .fill(INSET)
                                        .corner_radius(egui::CornerRadius::same(8))
                                        .inner_margin(20)
                                        .show(ui, |ui| {
                                            ui.set_min_width(220.0);
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} belum diunduh",
                                                    media.kind.label()
                                                ))
                                                .color(TEXT),
                                            );
                                        });
                                }
                            } else {
                                ui.label(
                                    RichText::new(format!(
                                        "{} · {}",
                                        media.kind.label(),
                                        format_duration(media.seconds)
                                    ))
                                    .color(TEXT),
                                );
                            }
                            if item.message.local_path.is_none() && !media.direct_path.is_empty() {
                                if downloading {
                                    ui.label(RichText::new("Mengunduh...").size(11.0).color(MUTED));
                                } else if ui.button("Unduh").clicked() {
                                    download = true;
                                }
                            } else if let Some(p) = &item.message.local_path {
                                if ui.button("Buka dengan aplikasi default").clicked() {
                                    open_external = Some(p.clone());
                                }
                            }
                        }
                        if !item.message.text.trim().is_empty() {
                            ui.add_space(8.0);
                            if item.message.media.is_none() {
                                egui::Frame::new()
                                    .fill(Color32::from_rgb(0x1e, 0x6e, 0x4f))
                                    .corner_radius(egui::CornerRadius::same(10))
                                    .inner_margin(16)
                                    .show(ui, |ui| {
                                        ui.set_min_width((ui.available_width() - 4.0).max(220.0));
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&item.message.text)
                                                    .size(19.0)
                                                    .color(Color32::WHITE),
                                            )
                                            .wrap(),
                                        );
                                    });
                            } else {
                                ui.add(
                                    egui::Label::new(RichText::new(&item.message.text).color(TEXT))
                                        .wrap(),
                                );
                            }
                        }
                        ui.add_space(8.0);
                        if ui.button("Tutup").clicked() {
                            close = true;
                        }
                    });
            });

        if download {
            if let Some(media) = item.message.media.clone() {
                if self.downloads.insert(dl_key) {
                    let _ = self.cmd_tx.send(Command::DownloadMedia {
                        chat_id: status_chat,
                        msg_id: item.message.id.clone(),
                        media,
                    });
                }
            }
        }
        if let Some(p) = open_external {
            if let Err(e) = open_path(&p) {
                self.flash = Some((e, false));
            }
        }
        if !open || close {
            self.viewing_status = None;
        }
    }

    fn show_status_create(&mut self, ctx: &egui::Context) {
        if !self.show_status_create {
            return;
        }
        let mut open = self.show_status_create;
        let recipients = self.status_recipients();
        let mut submit = false;
        egui::Window::new("Buat status")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.label(RichText::new("Status teks").size(12.0).strong().color(TEXT));
                ui.add(
                    egui::TextEdit::multiline(&mut self.status_draft)
                        .hint_text("Apa yang sedang terjadi?")
                        .desired_rows(3)
                        .desired_width(f32::INFINITY),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Warna:").size(11.0).color(MUTED));
                    for (name, color) in STATUS_COLORS {
                        if ui
                            .selectable_label(self.status_color == color, name)
                            .clicked()
                        {
                            self.status_color = color;
                        }
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button("Pilih gambar...").clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .set_title("Pilih gambar status")
                            .add_filter("Gambar", &["jpg", "jpeg", "png", "webp", "gif", "bmp"])
                            .pick_file()
                        {
                            self.status_draft_image = Some(path.to_string_lossy().to_string());
                        }
                    }
                    if let Some(img) = &self.status_draft_image {
                        ui.label(RichText::new(short_file_name(img)).size(11.0).color(MUTED));
                        if ui.small_button("Hapus").clicked() {
                            self.status_draft_image = None;
                        }
                    }
                });
                if self.status_sending {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new("Mengunggah status...")
                                .size(12.0)
                                .color(MUTED),
                        );
                    });
                }
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "Dikirim ke {} chat pribadi yang tersimpan di aplikasi ini.",
                        recipients.len()
                    ))
                    .size(11.0)
                    .color(MUTED),
                );
                let has_content =
                    !self.status_draft.trim().is_empty() || self.status_draft_image.is_some();
                let can_send = has_content && !self.status_sending && !recipients.is_empty();
                if ui
                    .add_enabled(
                        can_send,
                        egui::Button::new(RichText::new("Kirim status").strong().color(DARK))
                            .fill(ACCENT),
                    )
                    .clicked()
                {
                    submit = true;
                }
            });
        self.show_status_create = open;
        if submit {
            let recipients_clone = recipients.clone();
            self.status_sending = true;
            if let Some(path) = self.status_draft_image.clone() {
                let _ = self.cmd_tx.send(Command::SendStatusImage {
                    path,
                    caption: self.status_draft.trim().to_string(),
                    recipients: recipients_clone,
                });
            } else {
                let _ = self.cmd_tx.send(Command::SendStatusText {
                    text: self.status_draft.trim().to_string(),
                    background_argb: self.status_color,
                    recipients: recipients_clone,
                });
            }
            self.flash = Some(("Mengunggah status...".into(), true));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn bubble_image_ui(
    ui: &mut egui::Ui,
    msg: &ChatMessage,
    media: &MediaMeta,
    texture: Option<&egui::TextureHandle>,
    downloading: bool,
    max_w: f32,
    max_h: f32,
    sticker: bool,
    actions: &mut Vec<MsgAction>,
) {
    if let Some(tex) = texture {
        let size = tex.resolution_vec2();
        let (w, h) = fit_size(size, max_w, max_h);
        let resp = ui
            .add(
                egui::Image::new((tex.id(), egui::vec2(w, h)))
                    .corner_radius(egui::CornerRadius::same(if sticker { 4 } else { 6 }))
                    .sense(egui::Sense::click()),
            )
            .on_hover_text(if msg.local_path.is_some() {
                "Klik untuk memperbesar"
            } else {
                "Klik untuk mengunduh"
            });
        if resp.clicked() {
            if msg.local_path.is_some() {
                actions.push(MsgAction::ViewMedia(msg.clone()));
            } else if !media.direct_path.is_empty() {
                actions.push(MsgAction::Download {
                    msg_id: msg.id.clone(),
                    media: media.clone(),
                });
            }
        }
    } else {
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(max_w.min(200.0), 90.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(6), INSET);
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            if sticker { "Stiker" } else { "Foto" },
            FontId::proportional(13.0),
            MUTED,
        );
    }
    if msg.local_path.is_none() && !media.direct_path.is_empty() {
        if downloading {
            ui.label(RichText::new("Mengunduh...").size(11.0).color(MUTED));
        } else if ui
            .small_button(if sticker {
                "Unduh stiker"
            } else {
                "Unduh foto"
            })
            .clicked()
        {
            actions.push(MsgAction::Download {
                msg_id: msg.id.clone(),
                media: media.clone(),
            });
        }
    }
    if media.view_once {
        ui.label(RichText::new("Sekali lihat").size(10.0).color(MUTED));
    }
}

fn bubble_video_ui(
    ui: &mut egui::Ui,
    msg: &ChatMessage,
    media: &MediaMeta,
    texture: Option<&egui::TextureHandle>,
    downloading: bool,
    actions: &mut Vec<MsgAction>,
) {
    if let Some(tex) = texture {
        let size = tex.resolution_vec2();
        let (w, h) = fit_size(size, 260.0, 240.0);
        let resp = ui
            .add(
                egui::Image::new((tex.id(), egui::vec2(w, h)))
                    .corner_radius(egui::CornerRadius::same(6))
                    .sense(egui::Sense::click()),
            )
            .on_hover_text(if msg.local_path.is_some() {
                "Buka dengan pemutar default"
            } else {
                "Klik untuk mengunduh video"
            });
        if resp.clicked() {
            if let Some(p) = &msg.local_path {
                actions.push(MsgAction::Open(p.clone()));
            } else if !media.direct_path.is_empty() {
                actions.push(MsgAction::Download {
                    msg_id: msg.id.clone(),
                    media: media.clone(),
                });
            }
        }
    }
    let dur = if media.seconds > 0 {
        format!(" · {}", format_duration(media.seconds))
    } else {
        String::new()
    };
    ui.label(
        RichText::new(format!("▶ Video{dur}"))
            .size(12.0)
            .color(TEXT),
    );
    if msg.local_path.is_none() && !media.direct_path.is_empty() {
        if downloading {
            ui.label(RichText::new("Mengunduh...").size(11.0).color(MUTED));
        } else if ui.small_button("Unduh video").clicked() {
            actions.push(MsgAction::Download {
                msg_id: msg.id.clone(),
                media: media.clone(),
            });
        }
    } else if let Some(p) = &msg.local_path {
        if ui.small_button("Buka video").clicked() {
            actions.push(MsgAction::Open(p.clone()));
        }
    }
}

fn bubble_audio_ui(
    ui: &mut egui::Ui,
    msg: &ChatMessage,
    media: &MediaMeta,
    playing: bool,
    downloading: bool,
    actions: &mut Vec<MsgAction>,
) {
    let is_voice = media.kind == MediaKind::Voice;
    let icon = if is_voice { "Pesan suara" } else { "Audio" };
    ui.horizontal(|ui| {
        if let Some(path) = &msg.local_path {
            if playing {
                if ui.small_button("Stop").clicked() {
                    actions.push(MsgAction::StopVoice);
                }
            } else if ui.small_button("Putar").clicked() {
                actions.push(MsgAction::PlayMedia {
                    msg_id: msg.id.clone(),
                    path: path.clone(),
                });
            }
        } else if !media.direct_path.is_empty() {
            if downloading {
                ui.label(RichText::new("Mengunduh...").size(11.0).color(MUTED));
            } else if ui.small_button("Unduh").clicked() {
                actions.push(MsgAction::Download {
                    msg_id: msg.id.clone(),
                    media: media.clone(),
                });
            }
        }
        let dur = if media.seconds > 0 {
            format_duration(media.seconds)
        } else {
            "--:--".to_string()
        };
        ui.label(
            RichText::new(format!("{icon} · {dur}"))
                .size(12.0)
                .color(TEXT),
        );
    });
}

fn bubble_document_ui(
    ui: &mut egui::Ui,
    msg: &ChatMessage,
    media: &MediaMeta,
    downloading: bool,
    actions: &mut Vec<MsgAction>,
) {
    egui::Frame::new()
        .fill(INSET)
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(8)
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width());
            let name = if media.file_name.trim().is_empty() {
                "Dokumen".to_string()
            } else {
                truncate_chars(&media.file_name, 42)
            };
            ui.add(
                egui::Label::new(
                    RichText::new(format!("Dokumen: {name}"))
                        .strong()
                        .color(TEXT),
                )
                .truncate(),
            );
            let size = if media.file_length > 0 {
                format_size(media.file_length)
            } else {
                media.mimetype.clone()
            };
            ui.label(RichText::new(size).size(10.0).color(MUTED));
            ui.horizontal(|ui| {
                if msg.local_path.is_none() && !media.direct_path.is_empty() {
                    if downloading {
                        ui.label(RichText::new("Mengunduh...").size(11.0).color(MUTED));
                    } else if ui.small_button("Unduh").clicked() {
                        actions.push(MsgAction::Download {
                            msg_id: msg.id.clone(),
                            media: media.clone(),
                        });
                    }
                }
                if let Some(p) = &msg.local_path {
                    if ui.small_button("Buka").clicked() {
                        actions.push(MsgAction::Open(p.clone()));
                    }
                }
            });
        });
}

impl eframe::App for RustWaApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_events(ui.ctx());
        if self.fatal.is_some() || !self.connected {
            self.show_pairing(ui);
        } else {
            self.show_main(ui);
            let ctx = ui.ctx().clone();
            self.show_media_viewer(&ctx);
            self.show_status_viewer(&ctx);
            self.show_status_create(&ctx);
        }
    }
}

impl Drop for RustWaApp {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(Command::Shutdown);
    }
}

fn apply_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = PANEL;
    visuals.window_fill = PANEL_ALT;
    visuals.override_text_color = Some(TEXT);
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, HOVER);
    visuals.widgets.inactive.bg_fill = PANEL_ALT;
    visuals.widgets.inactive.weak_bg_fill = PANEL_ALT;
    visuals.widgets.hovered.bg_fill = HOVER;
    visuals.widgets.hovered.weak_bg_fill = HOVER;
    visuals.widgets.active.bg_fill = HOVER;
    visuals.widgets.active.weak_bg_fill = HOVER;
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = egui::Stroke::new(1.0, TEXT);
    ctx.set_visuals(visuals);

    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(10.0, 6.0);
    });
}

fn cache_path() -> PathBuf {
    data_dir().join("ui_cache.json")
}

fn load_cache() -> BTreeMap<String, Chat> {
    let Ok(text) = std::fs::read_to_string(cache_path()) else {
        return BTreeMap::new();
    };
    match serde_json::from_str::<Vec<Chat>>(&text) {
        Ok(chats) => chats
            .into_iter()
            .map(|mut chat| {
                for msg in &mut chat.messages {
                    if msg.status == MessageStatus::Pending {
                        msg.status = MessageStatus::Failed;
                    }
                }
                (chat.id.clone(), chat)
            })
            .collect(),
        Err(_) => BTreeMap::new(),
    }
}

fn make_qr_texture(ctx: &egui::Context, data: &str) -> Option<egui::TextureHandle> {
    let code = qrcode::QrCode::new(data.as_bytes()).ok()?;
    let width = code.width();
    let colors = code.to_colors();
    let scale = 6usize;
    let quiet = 3usize;
    let size = (width + quiet * 2) * scale;
    let mut rgba = vec![255u8; size * size * 4];

    for y in 0..width {
        for x in 0..width {
            if matches!(colors[y * width + x], qrcode::Color::Dark) {
                for dy in 0..scale {
                    for dx in 0..scale {
                        let px = (x + quiet) * scale + dx;
                        let py = (y + quiet) * scale + dy;
                        let idx = (py * size + px) * 4;
                        rgba[idx] = 0;
                        rgba[idx + 1] = 0;
                        rgba[idx + 2] = 0;
                    }
                }
            }
        }
    }

    let image = egui::ColorImage::from_rgba_unmultiplied([size, size], &rgba);
    Some(ctx.load_texture("wa-qr", image, egui::TextureOptions::NEAREST))
}

fn avatar(ui: &mut egui::Ui, name: &str, size: f32, key: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let color = avatar_color(key);
    ui.painter().circle_filled(rect.center(), size / 2.0, color);
    let initial = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .and_then(|c| c.to_uppercase().next())
        .unwrap_or('?');
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        initial.to_string(),
        FontId::proportional(size * 0.42),
        Color32::WHITE,
    );
}

fn avatar_color(key: &str) -> Color32 {
    const PALETTE: [Color32; 8] = [
        Color32::from_rgb(0x00, 0xa8, 0x84),
        Color32::from_rgb(0x53, 0xb6, 0x5a),
        Color32::from_rgb(0x34, 0xb7, 0xf1),
        Color32::from_rgb(0x7e, 0x57, 0xc2),
        Color32::from_rgb(0xe9, 0x7a, 0x3b),
        Color32::from_rgb(0xd8, 0x3b, 0x5a),
        Color32::from_rgb(0x00, 0x7a, 0x8a),
        Color32::from_rgb(0x9c, 0x6b, 0x1f),
    ];
    let mut hash: u32 = 0;
    for b in key.bytes() {
        hash = hash.wrapping_mul(31).wrapping_add(b as u32);
    }
    PALETTE[(hash as usize) % PALETTE.len()]
}

#[allow(clippy::too_many_arguments)]
fn chat_row(
    ui: &mut egui::Ui,
    id: &str,
    name: &str,
    preview: &str,
    ts: i64,
    unread: u32,
    selected: bool,
) -> bool {
    let mut clicked = false;
    ui.push_id(("chat_row", id), |ui| {
        let fill = if selected {
            HOVER
        } else {
            Color32::TRANSPARENT
        };
        let inner = egui::Frame::new()
            .fill(fill)
            .corner_radius(egui::CornerRadius::same(8))
            .inner_margin(8)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    avatar(ui, name, 42.0, id);
                    ui.add_space(4.0);
                    let w = ui.available_width();
                    ui.allocate_ui_with_layout(
                        egui::vec2(w, 42.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(w);
                            ui.horizontal(|ui| {
                                let name_w = (ui.available_width() - 46.0).max(40.0);
                                ui.allocate_ui_with_layout(
                                    egui::vec2(name_w, 18.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(name).strong().color(TEXT),
                                            )
                                            .truncate(),
                                        );
                                    },
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(format_chat_time(ts)).size(10.0).color(MUTED),
                                    );
                                });
                            });
                            ui.horizontal(|ui| {
                                let reserve = if unread > 0 { 34.0 } else { 0.0 };
                                let preview_w = (ui.available_width() - reserve).max(40.0);
                                ui.allocate_ui_with_layout(
                                    egui::vec2(preview_w, 16.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        let text = if preview.is_empty() {
                                            "Belum ada pesan"
                                        } else {
                                            preview
                                        };
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(text).size(12.0).color(MUTED),
                                            )
                                            .truncate(),
                                        );
                                    },
                                );
                                if unread > 0 {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(unread.to_string())
                                                .size(10.0)
                                                .strong()
                                                .color(ACCENT),
                                        );
                                    });
                                }
                            });
                        },
                    );
                });
            });
        let resp = ui.interact(
            inner.response.rect,
            ui.scope_id().with("row_click"),
            egui::Sense::click(),
        );
        if resp.clicked() {
            clicked = true;
        }
    });
    clicked
}

fn reply_block(ui: &mut egui::Ui, r: &ReplyPreview) {
    let who = if r.from_me {
        "Kamu".to_string()
    } else if !r.sender.trim().is_empty() {
        r.sender.clone()
    } else if !r.sender_id.is_empty() {
        display_name_for_jid(&r.sender_id)
    } else {
        "Pesan".to_string()
    };
    egui::Frame::new()
        .fill(INSET)
        .corner_radius(egui::CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(6, 4))
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width());
            ui.add(
                egui::Label::new(RichText::new(who).size(10.0).strong().color(ACCENT)).truncate(),
            );
            ui.add(
                egui::Label::new(
                    RichText::new(truncate_chars(&r.text, 90))
                        .size(11.0)
                        .color(MUTED),
                )
                .truncate(),
            );
        });
}

fn decode_texture(bytes: &[u8]) -> Option<egui::ColorImage> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = img.thumbnail(900, 900);
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(
        size,
        rgba.as_raw(),
    ))
}

fn fit_size(size: egui::Vec2, max_w: f32, max_h: f32) -> (f32, f32) {
    if size.x <= 0.0 || size.y <= 0.0 {
        return (max_w.min(120.0), 90.0);
    }
    let scale = (max_w / size.x).min(max_h / size.y);
    ((size.x * scale).max(1.0), (size.y * scale).max(1.0))
}

fn truncate_chars(s: &str, max: usize) -> String {
    let count = s.chars().count();
    if count <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

fn short_file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
        .to_string()
}

fn quoted_ref(r: &ReplyPreview) -> QuotedRef {
    QuotedRef {
        id: r.id.clone(),
        participant: r.sender_id.clone(),
        text: r.text.clone(),
        from_me: r.from_me,
    }
}

fn download_key(chat_id: &str, msg_id: &str) -> String {
    format!("{chat_id}|{msg_id}")
}
