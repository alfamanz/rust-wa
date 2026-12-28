use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::Arc;

use eframe::egui;
use tokio::sync::mpsc::UnboundedReceiver;
use whatsapp_rust::download::{DownloadLimits, DownloadParams, MediaType};
use whatsapp_rust::media::{
    audio_message, document_message, image_message, video_message, AudioOptions, DocumentOptions,
    ImageOptions, VideoOptions,
};
use whatsapp_rust::pair_code::PairCodeOptions;
use whatsapp_rust::prelude::*;
use whatsapp_rust::protobuf::MessageField;
use whatsapp_rust::wacore::types::presence::{ChatActivity, ReceiptType};
use whatsapp_rust::{RevokeType, UploadOptions};

use crate::model::{
    data_dir, media_dir, Chat, ChatMessage, Ingest, LiveMessage, MediaKind, MediaMeta,
    MessageStatus, ReplyPreview, StatusItem, TypingState, UiEvent,
};
use crate::util::{display_name_for_jid, ext_for_mime, kind_for_path, sanitize_file_name};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaMode {
    PhotoVideo,
    Document,
    Sticker,
    Audio,
}

#[derive(Debug, Clone)]
pub struct QuotedRef {
    pub id: String,
    pub participant: String,
    pub text: String,
    pub from_me: bool,
}

#[derive(Debug)]
pub enum Command {
    SendText {
        local_id: String,
        chat_id: String,
        text: String,
        reply: Option<QuotedRef>,
    },
    SendMedia {
        local_id: String,
        chat_id: String,
        path: String,
        mode: MediaMode,
        caption: String,
        reply: Option<QuotedRef>,
    },
    SendVoice {
        local_id: String,
        chat_id: String,
        ogg: Vec<u8>,
        seconds: u32,
        reply: Option<QuotedRef>,
    },
    DownloadMedia {
        chat_id: String,
        msg_id: String,
        media: MediaMeta,
    },
    React {
        chat_id: String,
        target_id: String,
        target_sender: String,
        target_from_me: bool,
        emoji: String,
    },
    Revoke {
        chat_id: String,
        msg_id: String,
    },
    MarkRead {
        chat_id: String,
        items: Vec<(String, String)>,
    },
    Typing {
        chat_id: String,
    },
    Recording {
        chat_id: String,
    },
    Paused {
        chat_id: String,
    },
    SendStatusText {
        text: String,
        background_argb: u32,
        recipients: Vec<String>,
    },
    SendStatusImage {
        path: String,
        caption: String,
        recipients: Vec<String>,
    },
    RequestPairCode {
        phone: String,
    },
    Logout,
    Shutdown,
}

pub fn spawn_backend(
    ctx: egui::Context,
    event_tx: Sender<UiEvent>,
    mut cmd_rx: UnboundedReceiver<Command>,
) {
    let _ = std::thread::Builder::new()
        .name("rust-wa-backend".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ =
                        event_tx.send(UiEvent::Fatal(format!("Gagal membuat runtime Tokio: {e}")));
                    ctx.request_repaint();
                    return;
                }
            };

            let ctx_err = ctx.clone();
            let tx_err = event_tx.clone();
            let result = rt.block_on(async move { run_backend(ctx, event_tx, &mut cmd_rx).await });
            if let Err(e) = result {
                let _ = tx_err.send(UiEvent::Fatal(format!("{e:#}")));
                ctx_err.request_repaint();
            }
        });
}

async fn run_backend(
    ctx: egui::Context,
    tx: Sender<UiEvent>,
    cmd_rx: &mut UnboundedReceiver<Command>,
) -> anyhow::Result<()> {
    let dir: PathBuf = data_dir();
    std::fs::create_dir_all(&dir).ok();
    let db_path = dir.join("whatsapp.db");
    let db_str = db_path.to_string_lossy().to_string();

    let store = SqliteStore::open(&db_str)
        .await
        .map_err(|e| anyhow::anyhow!("gagal membuka database: {e:?}"))?;

    let _ = tx.send(UiEvent::Status("Menghubungkan ke WhatsApp...".into()));
    ctx.request_repaint();

    let (tx_qr, ctx_qr) = (tx.clone(), ctx.clone());
    let (tx_code, ctx_code) = (tx.clone(), ctx.clone());
    let (tx_conn, ctx_conn) = (tx.clone(), ctx.clone());
    let (tx_out, ctx_out) = (tx.clone(), ctx.clone());
    let (tx_msg, ctx_msg) = (tx.clone(), ctx.clone());
    let (tx_hist, ctx_hist) = (tx.clone(), ctx.clone());
    let (tx_ev, ctx_ev) = (tx.clone(), ctx.clone());

    let builder = Bot::builder()
        .with_backend(store)
        .on_qr_code(move |code, timeout| {
            let tx = tx_qr.clone();
            let ctx = ctx_qr.clone();
            async move {
                let _ = tx.send(UiEvent::Qr {
                    code,
                    seconds: timeout.as_secs(),
                });
                ctx.request_repaint();
            }
        })
        .on_pair_code(move |code, timeout| {
            let tx = tx_code.clone();
            let ctx = ctx_code.clone();
            async move {
                let _ = tx.send(UiEvent::PairCode {
                    code,
                    seconds: timeout.as_secs(),
                });
                ctx.request_repaint();
            }
        })
        .on_connected(move |client| {
            let tx = tx_conn.clone();
            let ctx = ctx_conn.clone();
            async move {
                let phone = client
                    .pn()
                    .map(|jid| format!("+{}", jid.user_base()))
                    .unwrap_or_default();
                let name = client.push_name();
                let _ = tx.send(UiEvent::Connected { name, phone });
                ctx.request_repaint();
            }
        })
        .on_logged_out(move |_info| {
            let tx = tx_out.clone();
            let ctx = ctx_out.clone();
            async move {
                let _ = tx.send(UiEvent::LoggedOut(
                    "Akun WhatsApp di perangkat ini telah dikeluarkan.".into(),
                ));
                ctx.request_repaint();
            }
        })
        .on_message(move |mctx| {
            let tx = tx_msg.clone();
            let ctx = ctx_msg.clone();
            let events = handle_incoming(&mctx);
            async move {
                for ev in events {
                    let _ = tx.send(ev);
                }
                ctx.request_repaint();
            }
        })
        .on_event_for(&[EventKind::HistorySync], move |event, _client| {
            let tx = tx_hist.clone();
            let ctx = ctx_hist.clone();
            let chats = match &*event {
                Event::HistorySync(hs) => hs.get().map(parse_history_sync).unwrap_or_default(),
                _ => Vec::new(),
            };
            async move {
                if !chats.is_empty() {
                    let _ = tx.send(UiEvent::History { chats });
                    ctx.request_repaint();
                }
            }
        })
        .on_event_for(
            &[EventKind::Receipt, EventKind::ChatPresence],
            move |event, _client| {
                let tx = tx_ev.clone();
                let ctx = ctx_ev.clone();
                let ingest = match &*event {
                    Event::Receipt(r) => {
                        let status = match r.r#type {
                            ReceiptType::Delivered => Some(MessageStatus::Delivered),
                            ReceiptType::Read
                            | ReceiptType::ReadSelf
                            | ReceiptType::Played
                            | ReceiptType::PlayedSelf => Some(MessageStatus::Read),
                            _ => None,
                        };
                        let ids: Vec<String> = r
                            .message_ids
                            .iter()
                            .map(|id| id.as_str().to_owned())
                            .collect();
                        match status {
                            Some(status) if !ids.is_empty() => Some(Ingest::Receipt {
                                chat_id: r.source.chat.to_string(),
                                message_ids: ids,
                                status,
                            }),
                            _ => None,
                        }
                    }
                    Event::ChatPresence(p) => {
                        if p.source.is_from_me {
                            None
                        } else {
                            let state = match p.state {
                                ChatActivity::Typing => TypingState::Typing,
                                ChatActivity::RecordingAudio => TypingState::Recording,
                                ChatActivity::Idle => TypingState::Stopped,
                                _ => TypingState::Stopped,
                            };
                            Some(Ingest::Typing {
                                chat_id: p.source.chat.to_string(),
                                sender: p.source.sender.to_string(),
                                state,
                            })
                        }
                    }
                    _ => None,
                };
                async move {
                    if let Some(ingest) = ingest {
                        let _ = tx.send(UiEvent::Ingest(ingest));
                        ctx.request_repaint();
                    }
                }
            },
        );

    let bot = builder
        .build()
        .await
        .map_err(|e| anyhow::anyhow!("gagal membangun bot: {e:?}"))?;
    let handle = bot.spawn();
    let client = handle.client();

    while let Some(cmd) = cmd_rx.recv().await {
        let client = Arc::clone(&client);
        let tx = tx.clone();
        let ctx = ctx.clone();
        match cmd {
            Command::SendText {
                local_id,
                chat_id,
                text,
                reply,
            } => {
                tokio::spawn(async move {
                    let result = send_text(&client, &chat_id, text, reply).await;
                    let _ = tx.send(UiEvent::SendResult {
                        local_id,
                        chat_id,
                        result,
                    });
                    ctx.request_repaint();
                });
            }
            Command::SendMedia {
                local_id,
                chat_id,
                path,
                mode,
                caption,
                reply,
            } => {
                tokio::spawn(async move {
                    let result = send_media(&client, &chat_id, &path, mode, caption, reply).await;
                    let _ = tx.send(UiEvent::SendResult {
                        local_id,
                        chat_id,
                        result,
                    });
                    ctx.request_repaint();
                });
            }
            Command::SendVoice {
                local_id,
                chat_id,
                ogg,
                seconds,
                reply,
            } => {
                tokio::spawn(async move {
                    let result = send_voice(&client, &chat_id, ogg, seconds, reply).await;
                    let _ = tx.send(UiEvent::SendResult {
                        local_id,
                        chat_id,
                        result,
                    });
                    ctx.request_repaint();
                });
            }
            Command::DownloadMedia {
                chat_id,
                msg_id,
                media,
            } => {
                tokio::spawn(async move {
                    match download_media(&client, &msg_id, &media).await {
                        Ok(path) => {
                            let _ = tx.send(UiEvent::MediaDownloaded {
                                chat_id,
                                msg_id,
                                path,
                            });
                        }
                        Err(error) => {
                            let _ = tx.send(UiEvent::MediaError {
                                chat_id,
                                msg_id,
                                error,
                            });
                        }
                    }
                    ctx.request_repaint();
                });
            }
            Command::React {
                chat_id,
                target_id,
                target_sender,
                target_from_me,
                emoji,
            } => {
                tokio::spawn(async move {
                    if let Err(e) = send_reaction(
                        &client,
                        &chat_id,
                        &target_id,
                        &target_sender,
                        target_from_me,
                        &emoji,
                    )
                    .await
                    {
                        let _ = tx.send(UiEvent::Flash {
                            text: format!("Gagal mengirim reaksi: {e}"),
                            ok: false,
                        });
                        ctx.request_repaint();
                    }
                });
            }
            Command::Revoke { chat_id, msg_id } => {
                tokio::spawn(async move {
                    if let Err(e) = revoke_message(&client, &chat_id, &msg_id).await {
                        let _ = tx.send(UiEvent::Flash {
                            text: format!("Gagal menghapus pesan: {e}"),
                            ok: false,
                        });
                        ctx.request_repaint();
                    }
                });
            }
            Command::MarkRead { chat_id, items } => {
                tokio::spawn(async move {
                    mark_read(&client, &chat_id, &items).await;
                });
            }
            Command::Typing { chat_id } => {
                tokio::spawn(async move {
                    let _ = send_chatstate(&client, &chat_id, ChatStateAction::Composing).await;
                });
            }
            Command::Recording { chat_id } => {
                tokio::spawn(async move {
                    let _ = send_chatstate(&client, &chat_id, ChatStateAction::Recording).await;
                });
            }
            Command::Paused { chat_id } => {
                tokio::spawn(async move {
                    let _ = send_chatstate(&client, &chat_id, ChatStateAction::Paused).await;
                });
            }
            Command::SendStatusText {
                text,
                background_argb,
                recipients,
            } => {
                tokio::spawn(async move {
                    let result = send_status_text(&client, text, background_argb, recipients).await;
                    let _ = tx.send(UiEvent::StatusSent { result });
                    ctx.request_repaint();
                });
            }
            Command::SendStatusImage {
                path,
                caption,
                recipients,
            } => {
                tokio::spawn(async move {
                    let result = send_status_image(&client, &path, caption, recipients).await;
                    let _ = tx.send(UiEvent::StatusSent { result });
                    ctx.request_repaint();
                });
            }
            Command::RequestPairCode { phone } => {
                tokio::spawn(async move {
                    let digits: String = phone.chars().filter(|c| c.is_ascii_digit()).collect();
                    if digits.is_empty() {
                        let _ = tx.send(UiEvent::PairCodeError(
                            "Nomor telepon tidak valid. Gunakan format kode negara, contoh 6281234567890."
                                .into(),
                        ));
                    } else {
                        let result = client
                            .pair_with_code(PairCodeOptions {
                                phone_number: digits,
                                ..Default::default()
                            })
                            .await;
                        if let Err(e) = result {
                            let _ = tx.send(UiEvent::PairCodeError(format!(
                                "Gagal meminta kode pairing: {e:?}"
                            )));
                        }
                    }
                    ctx.request_repaint();
                });
            }
            Command::Logout => {
                tokio::spawn(async move {
                    let _ = client.logout().await;
                    let _ = tx.send(UiEvent::LoggedOut(
                        "Kamu telah keluar dari akun WhatsApp di perangkat ini.".into(),
                    ));
                    ctx.request_repaint();
                });
            }
            Command::Shutdown => break,
        }
    }

    handle.shutdown().await;
    Ok(())
}

fn build_context(client: &Client, chat_id: &str, q: &QuotedRef) -> wa::ContextInfo {
    let mut ctx = wa::ContextInfo::default();
    ctx.stanza_id = Some(q.id.clone());
    if chat_id.ends_with("@g.us") {
        let participant = if q.from_me {
            client.pn().map(|j| j.to_string()).unwrap_or_default()
        } else {
            q.participant.clone()
        };
        if !participant.is_empty() {
            ctx.participant = Some(participant);
        }
    }
    let preview = if q.text.trim().is_empty() {
        "Pesan"
    } else {
        q.text.trim()
    };
    ctx.quoted_message = MessageField::some(wa::Message::text(preview));
    ctx
}

async fn send_text(
    client: &Arc<Client>,
    chat_id: &str,
    text: String,
    reply: Option<QuotedRef>,
) -> Result<String, String> {
    let jid: Jid = chat_id
        .parse()
        .map_err(|e| format!("JID tidak valid: {e:?}"))?;
    let msg = match reply {
        Some(q) => wa::Message::text_with_context(text, build_context(client, chat_id, &q)),
        None => wa::Message::text(text),
    };
    client
        .send_message(&jid, msg)
        .await
        .map(|r| r.message_id.as_str().to_owned())
        .map_err(|e| format!("{e}"))
}

async fn send_voice(
    client: &Arc<Client>,
    chat_id: &str,
    ogg: Vec<u8>,
    seconds: u32,
    reply: Option<QuotedRef>,
) -> Result<String, String> {
    let jid: Jid = chat_id
        .parse()
        .map_err(|e| format!("JID tidak valid: {e:?}"))?;
    let upload = client
        .upload(ogg, MediaType::Ptt, UploadOptions::new())
        .await
        .map_err(|e| format!("Upload pesan suara gagal: {e}"))?;
    let mut opts = AudioOptions::default()
        .with_mimetype("audio/ogg; codecs=opus")
        .with_ptt(true);
    if seconds > 0 {
        opts = opts.with_duration_seconds(seconds);
    }
    if let Some(q) = reply {
        opts = opts.with_context_info(Box::new(build_context(client, chat_id, &q)));
    }
    let msg = audio_message(upload, opts);
    client
        .send_message(&jid, msg)
        .await
        .map(|r| r.message_id.as_str().to_owned())
        .map_err(|e| format!("{e}"))
}

async fn send_media(
    client: &Arc<Client>,
    chat_id: &str,
    path: &str,
    mode: MediaMode,
    caption: String,
    reply: Option<QuotedRef>,
) -> Result<String, String> {
    let jid: Jid = chat_id
        .parse()
        .map_err(|e| format!("JID tidak valid: {e:?}"))?;
    let data = tokio::fs::read(path)
        .await
        .map_err(|e| format!("Gagal membaca file: {e}"))?;
    if data.is_empty() {
        return Err("File kosong.".into());
    }
    let (kind, mime, ext) = kind_for_path(path);
    let caption_opt = {
        let c = caption.trim();
        if c.is_empty() {
            None
        } else {
            Some(c.to_string())
        }
    };
    let context = reply.clone().map(|q| build_context(client, chat_id, &q));

    match mode {
        MediaMode::Sticker => {
            let (webp, w, h) = make_sticker(&data)?;
            let upload = client
                .upload(webp, MediaType::Sticker, UploadOptions::new())
                .await
                .map_err(|e| format!("Upload stiker gagal: {e}"))?;
            let mut sm = wa::message::StickerMessage::default();
            sm.url = Some(upload.url.clone());
            sm.direct_path = Some(upload.direct_path.clone());
            sm.media_key = Some(upload.media_key.to_vec());
            sm.file_sha256 = Some(upload.file_sha256.to_vec());
            sm.file_enc_sha256 = Some(upload.file_enc_sha256.to_vec());
            sm.file_length = Some(upload.file_length);
            sm.media_key_timestamp = Some(upload.media_key_timestamp);
            sm.mimetype = Some("image/webp".to_string());
            sm.width = Some(w);
            sm.height = Some(h);
            sm.is_animated = Some(false);
            sm.is_lottie = Some(false);
            if let Some(ctx) = context {
                sm.context_info = MessageField::some(ctx);
            }
            let mut msg = wa::Message::default();
            msg.sticker_message = MessageField::some(sm);
            client
                .send_message(&jid, msg)
                .await
                .map(|r| r.message_id.as_str().to_owned())
                .map_err(|e| format!("{e}"))
        }
        MediaMode::PhotoVideo => match kind {
            MediaKind::Image => {
                let (_w, _h, thumb) = image_meta(&data)?;
                let upload = client
                    .upload(data, MediaType::Image, UploadOptions::new())
                    .await
                    .map_err(|e| format!("Upload foto gagal: {e}"))?;
                let mut opts = ImageOptions::default()
                    .with_mimetype(mime.clone())
                    .with_jpeg_thumbnail(thumb);
                if let Some(c) = &caption_opt {
                    opts = opts.with_caption(c.clone());
                }
                if let Some(c) = context {
                    opts = opts.with_context_info(Box::new(c));
                }
                let msg = image_message(upload, opts);
                client
                    .send_message(&jid, msg)
                    .await
                    .map(|r| r.message_id.as_str().to_owned())
                    .map_err(|e| format!("{e}"))
            }
            MediaKind::Video => {
                let upload = client
                    .upload(data, MediaType::Video, UploadOptions::new())
                    .await
                    .map_err(|e| format!("Upload video gagal: {e}"))?;
                let mut opts = VideoOptions::default().with_mimetype(mime.clone());
                if let Some(c) = &caption_opt {
                    opts = opts.with_caption(c.clone());
                }
                if let Some(c) = context {
                    opts = opts.with_context_info(Box::new(c));
                }
                let msg = video_message(upload, opts);
                client
                    .send_message(&jid, msg)
                    .await
                    .map(|r| r.message_id.as_str().to_owned())
                    .map_err(|e| format!("{e}"))
            }
            _ => Err("File bukan foto atau video.".into()),
        },
        MediaMode::Document => {
            let file_name = Path::new(path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file")
                .to_string();
            let upload = client
                .upload(data, MediaType::Document, UploadOptions::new())
                .await
                .map_err(|e| format!("Upload dokumen gagal: {e}"))?;
            let mut opts = DocumentOptions::default()
                .with_mimetype(mime.clone())
                .with_file_name(file_name.clone())
                .with_title(file_name);
            if let Some(c) = &caption_opt {
                opts = opts.with_caption(c.clone());
            }
            if let Some(c) = context {
                opts = opts.with_context_info(Box::new(c));
            }
            let msg = document_message(upload, opts);
            client
                .send_message(&jid, msg)
                .await
                .map(|r| r.message_id.as_str().to_owned())
                .map_err(|e| format!("{e}"))
        }
        MediaMode::Audio => {
            if kind == MediaKind::Voice {
                let seconds = estimate_audio_seconds(&data, &ext);
                send_voice(client, chat_id, data, seconds, reply).await
            } else if kind == MediaKind::Audio {
                let upload = client
                    .upload(data, MediaType::Audio, UploadOptions::new())
                    .await
                    .map_err(|e| format!("Upload audio gagal: {e}"))?;
                let mut opts = AudioOptions::default()
                    .with_mimetype(mime.clone())
                    .with_ptt(false);
                if let Some(c) = context {
                    opts = opts.with_context_info(Box::new(c));
                }
                let msg = audio_message(upload, opts);
                client
                    .send_message(&jid, msg)
                    .await
                    .map(|r| r.message_id.as_str().to_owned())
                    .map_err(|e| format!("{e}"))
            } else {
                Err("File bukan audio.".into())
            }
        }
    }
}

fn estimate_audio_seconds(data: &[u8], ext: &str) -> u32 {
    if matches!(ext, "ogg" | "oga" | "opus") {
        return ((data.len() as u64 * 8) / 24_000).clamp(1, 3600) as u32;
    }
    0
}

fn image_meta(data: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let img = image::load_from_memory(data).map_err(|e| format!("Gambar tidak valid: {e}"))?;
    let (w, h) = (img.width(), img.height());
    let thumb = img.thumbnail(200, 200).to_rgb8();
    let mut out = Vec::new();
    {
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 70);
        enc.encode_image(&thumb)
            .map_err(|e| format!("Gagal membuat thumbnail: {e}"))?;
    }
    Ok((w, h, out))
}

/// Ubah gambar apa pun menjadi stiker WebP 512x512 (latar transparan, ukuran dijaga kecil).
fn make_sticker(data: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    let img = image::load_from_memory(data)
        .map_err(|e| format!("Gambar tidak didukung untuk stiker: {e}"))?;
    let resized = img.resize(512, 512, image::imageops::FilterType::Triangle);
    let rgba = resized.to_rgba8();
    let mut canvas = image::RgbaImage::new(512, 512);
    let ox = ((512u32.saturating_sub(rgba.width())) / 2) as i64;
    let oy = ((512u32.saturating_sub(rgba.height())) / 2) as i64;
    image::imageops::overlay(&mut canvas, &rgba, ox, oy);

    let mut best: Option<Vec<u8>> = None;
    for shift in [0u8, 1, 2, 3, 4, 5, 6] {
        let mut quant = canvas.clone();
        if shift > 0 {
            let mask: u8 = !((1u16 << shift) as u8 - 1);
            for px in quant.pixels_mut() {
                px[0] &= mask;
                px[1] &= mask;
                px[2] &= mask;
            }
        }
        let mut out = Vec::new();
        let encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut out);
        encoder
            .encode(quant.as_raw(), 512, 512, image::ExtendedColorType::Rgba8)
            .map_err(|e| format!("Gagal encode stiker WebP: {e}"))?;
        if out.len() <= 100_000 {
            return Ok((out, 512, 512));
        }
        best = Some(out);
    }
    match best {
        Some(out) => Ok((out, 512, 512)),
        None => Err("Gagal membuat stiker.".into()),
    }
}

async fn download_media(
    client: &Arc<Client>,
    msg_id: &str,
    media: &MediaMeta,
) -> Result<String, String> {
    if media.direct_path.is_empty() || media.media_key.is_empty() {
        return Err("Media ini tidak memiliki informasi unduhan.".into());
    }
    let media_type = match media.kind {
        MediaKind::Image => MediaType::Image,
        MediaKind::Video => MediaType::Video,
        MediaKind::Audio | MediaKind::Voice => MediaType::Audio,
        MediaKind::Sticker => MediaType::Sticker,
        MediaKind::Document => MediaType::Document,
    };
    let params = DownloadParams::encrypted(
        media.direct_path.clone(),
        &media.media_key,
        &media.file_sha256,
        &media.file_enc_sha256,
        media.file_length,
        media_type,
    )
    .map_err(|e| format!("Parameter unduhan tidak valid: {e:?}"))?;
    let bytes = client
        .download(&params, DownloadLimits::default())
        .await
        .map_err(|e| format!("Unduhan gagal: {e:?}"))?;

    let dir = media_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Gagal membuat folder media: {e}"))?;
    let safe_id: String = msg_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(24)
        .collect();
    let file_name = if media.kind == MediaKind::Document && !media.file_name.trim().is_empty() {
        sanitize_file_name(&media.file_name)
    } else {
        let ext = if media.mimetype.trim().is_empty() {
            media.kind.default_ext().to_string()
        } else {
            ext_for_mime(&media.mimetype).to_string()
        };
        let prefix = match media.kind {
            MediaKind::Image => "foto",
            MediaKind::Video => "video",
            MediaKind::Audio | MediaKind::Voice => "audio",
            MediaKind::Sticker => "stiker",
            MediaKind::Document => "dokumen",
        };
        format!("{prefix}_{safe_id}.{ext}")
    };
    let target = dir.join(&file_name);
    tokio::fs::write(&target, &bytes)
        .await
        .map_err(|e| format!("Gagal menyimpan media: {e}"))?;
    Ok(target.to_string_lossy().to_string())
}

async fn send_reaction(
    client: &Arc<Client>,
    chat_id: &str,
    target_id: &str,
    target_sender: &str,
    target_from_me: bool,
    emoji: &str,
) -> Result<(), String> {
    let jid: Jid = chat_id
        .parse()
        .map_err(|e| format!("JID tidak valid: {e:?}"))?;
    let mut key = wa::MessageKey::default();
    key.remote_jid = Some(chat_id.to_string());
    key.from_me = Some(target_from_me);
    key.id = Some(target_id.to_string());
    if chat_id.ends_with("@g.us") {
        let author = if target_from_me {
            client.pn().map(|j| j.to_string()).unwrap_or_default()
        } else {
            target_sender.to_string()
        };
        if !author.is_empty() {
            key.participant = Some(author);
        }
    }
    client
        .send_reaction_raw(jid, key, emoji)
        .await
        .map(|_| ())
        .map_err(|e| format!("{e}"))
}

async fn revoke_message(client: &Arc<Client>, chat_id: &str, msg_id: &str) -> Result<(), String> {
    let jid: Jid = chat_id
        .parse()
        .map_err(|e| format!("JID tidak valid: {e:?}"))?;
    client
        .revoke_message_raw(jid, msg_id.to_string(), RevokeType::Sender)
        .await
        .map(|_| ())
        .map_err(|e| format!("{e}"))
}

async fn mark_read(client: &Arc<Client>, chat_id: &str, items: &[(String, String)]) {
    let Ok(chat) = chat_id.parse::<Jid>() else {
        return;
    };
    let is_group = chat_id.ends_with("@g.us");
    for (sender_id, msg_id) in items {
        if msg_id.is_empty() {
            continue;
        }
        let sender: Option<Jid> = if is_group && !sender_id.is_empty() {
            sender_id.parse::<Jid>().ok()
        } else {
            None
        };
        let _ = client
            .mark_as_read(&chat, sender.as_ref(), &[msg_id.as_str()])
            .await;
    }
}

enum ChatStateAction {
    Composing,
    Recording,
    Paused,
}

async fn send_chatstate(
    client: &Arc<Client>,
    chat_id: &str,
    action: ChatStateAction,
) -> Result<(), String> {
    let jid: Jid = chat_id
        .parse()
        .map_err(|e| format!("JID tidak valid: {e:?}"))?;
    let state = client.chatstate();
    let result = match action {
        ChatStateAction::Composing => state.send_composing(&jid).await,
        ChatStateAction::Recording => state.send_recording(&jid).await,
        ChatStateAction::Paused => state.send_paused(&jid).await,
    };
    result.map_err(|e| format!("{e}"))
}

fn parse_recipients(recipients: &[String]) -> Result<Vec<Jid>, String> {
    let jids: Vec<Jid> = recipients
        .iter()
        .filter_map(|r| r.parse::<Jid>().ok())
        .collect();
    if jids.is_empty() {
        Err("Belum ada kontak tujuan. Buka minimal satu chat pribadi terlebih dahulu.".into())
    } else {
        Ok(jids)
    }
}

async fn send_status_text(
    client: &Arc<Client>,
    text: String,
    background_argb: u32,
    recipients: Vec<String>,
) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("Teks status kosong.".into());
    }
    let jids = parse_recipients(&recipients)?;
    client
        .status()
        .send_text(
            &text,
            background_argb,
            wa::message::extended_text_message::FontType::SYSTEM,
            &jids,
            Default::default(),
        )
        .await
        .map(|_| ())
        .map_err(|e| format!("{e}"))
}

async fn send_status_image(
    client: &Arc<Client>,
    path: &str,
    caption: String,
    recipients: Vec<String>,
) -> Result<(), String> {
    let jids = parse_recipients(&recipients)?;
    let data = tokio::fs::read(path)
        .await
        .map_err(|e| format!("Gagal membaca gambar: {e}"))?;
    let (_, _, thumb) = image_meta(&data)?;
    let upload = client
        .upload(data, MediaType::Image, UploadOptions::new())
        .await
        .map_err(|e| format!("Upload gambar status gagal: {e}"))?;
    let cap = {
        let c = caption.trim();
        if c.is_empty() {
            None
        } else {
            Some(c)
        }
    };
    client
        .status()
        .send_image(upload, thumb, cap, &jids, Default::default())
        .await
        .map(|_| ())
        .map_err(|e| format!("{e}"))
}

fn handle_incoming(mctx: &MessageContext) -> Vec<UiEvent> {
    let info = &mctx.info;
    let chat_id = info.source.chat.to_string();
    let base = mctx.message.get_base_message();
    let mut events = Vec::new();

    if let Some(r) = base.reaction_message.as_option() {
        let target_id = r
            .key
            .as_option()
            .and_then(|k| k.id.clone())
            .unwrap_or_default();
        events.push(UiEvent::Ingest(Ingest::Reaction {
            chat_id,
            target_id,
            emoji: r.text.clone().unwrap_or_default(),
            from_me: info.source.is_from_me,
        }));
        return events;
    }

    if let Some(pm) = base.protocol_message.as_option() {
        match pm.r#type {
            Some(wa::message::protocol_message::Type::REVOKE) => {
                if let Some(k) = pm.key.as_option() {
                    let target = k.id.clone().unwrap_or_default();
                    if !target.is_empty() {
                        events.push(UiEvent::Ingest(Ingest::Revoke {
                            chat_id,
                            target_id: target,
                        }));
                    }
                }
            }
            Some(wa::message::protocol_message::Type::MESSAGE_EDIT) => {
                if let (Some(k), Some(edited)) = (pm.key.as_option(), pm.edited_message.as_option())
                {
                    let target = k.id.clone().unwrap_or_default();
                    let (text, media) = parse_content(edited);
                    if !target.is_empty() && (!text.trim().is_empty() || media.is_some()) {
                        events.push(UiEvent::Ingest(Ingest::Edit {
                            chat_id,
                            target_id: target,
                            text,
                            media,
                        }));
                    }
                }
            }
            _ => {}
        }
        return events;
    }

    if info.is_status_stanza || chat_id == "status@broadcast" {
        let (text, media) = parse_content(&mctx.message);
        if text.trim().is_empty() && media.is_none() {
            return events;
        }
        let push = info.push_name.to_string();
        let sender_id = info.source.sender.to_string();
        let sender_name = if !push.trim().is_empty() {
            push
        } else {
            display_name_for_jid(&sender_id)
        };
        let reply_to = reply_from_message(&mctx.message, info.source.is_from_me);
        let timestamp = info.timestamp.as_secs();
        let message = ChatMessage {
            id: info.id.as_str().to_owned(),
            from_me: info.source.is_from_me,
            sender: sender_name.clone(),
            sender_id: sender_id.clone(),
            text,
            timestamp,
            status: MessageStatus::Sent,
            media,
            local_path: None,
            reaction: None,
            reply_to,
            deleted: false,
        };
        events.push(UiEvent::Ingest(Ingest::Status(StatusItem {
            id: message.id.clone(),
            sender_id,
            sender_name,
            timestamp,
            message,
        })));
        return events;
    }

    if let Some(live) = build_live_message(&mctx.message, info) {
        events.push(UiEvent::Incoming(live));
    }
    events
}

fn build_live_message(msg: &wa::Message, info: &MessageInfo) -> Option<LiveMessage> {
    let (text, media) = parse_content(msg);
    if text.trim().is_empty() && media.is_none() {
        return None;
    }

    let chat_id = info.source.chat.to_string();
    let is_group = info.source.is_group;
    let from_me = info.source.is_from_me;
    let push = info.push_name.to_string();

    let sender = if is_group && !from_me {
        if push.is_empty() {
            display_name_for_jid(&info.source.sender.to_string())
        } else {
            push.clone()
        }
    } else {
        String::new()
    };

    let chat_name_hint = if is_group {
        String::new()
    } else if !push.is_empty() {
        push
    } else {
        display_name_for_jid(&chat_id)
    };

    Some(LiveMessage {
        chat_id,
        chat_name_hint,
        is_group,
        message: ChatMessage {
            id: info.id.as_str().to_owned(),
            from_me,
            sender,
            sender_id: info.source.sender.to_string(),
            text,
            timestamp: info.timestamp.as_secs(),
            status: MessageStatus::Sent,
            media,
            local_path: None,
            reaction: None,
            reply_to: reply_from_message(msg, from_me),
            deleted: false,
        },
    })
}

fn reply_from_message(msg: &wa::Message, own: bool) -> Option<ReplyPreview> {
    let ctx = msg.context_info()?;
    let id = ctx.stanza_id.clone().unwrap_or_default();
    if id.is_empty() {
        return None;
    }
    let sender_id = ctx.participant.clone().unwrap_or_default();
    let mut text = String::new();
    if let Some(quoted) = ctx.quoted_message.as_option() {
        let (qtext, qmedia) = parse_content(quoted);
        if !qtext.trim().is_empty() {
            text = qtext;
        } else if let Some(m) = qmedia {
            text = m.kind.label().to_string();
        }
    }
    if text.trim().is_empty() {
        text = "Pesan".into();
    }
    let sender = if sender_id.is_empty() {
        String::new()
    } else {
        display_name_for_jid(&sender_id)
    };
    Some(ReplyPreview {
        id,
        sender,
        text,
        from_me: own && sender_id.is_empty(),
        sender_id,
    })
}

fn parse_content(msg: &wa::Message) -> (String, Option<MediaMeta>) {
    let base = msg.get_base_message();
    if let Some(media) = media_from_message(base) {
        let text = media.caption.clone();
        return (text, Some(media));
    }
    let text = render_message(base);
    (text, None)
}

fn media_from_message(base: &wa::Message) -> Option<MediaMeta> {
    if let Some(im) = base.image_message.as_option() {
        let mut m = MediaMeta::new_sent(
            MediaKind::Image,
            im.mimetype
                .clone()
                .unwrap_or_else(|| "image/jpeg".to_string()),
            String::new(),
        );
        m.caption = im.caption.clone().unwrap_or_default();
        m.direct_path = im.direct_path.clone().unwrap_or_default();
        m.media_key = im.media_key.clone().unwrap_or_default();
        m.file_sha256 = im.file_sha256.clone().unwrap_or_default();
        m.file_enc_sha256 = im.file_enc_sha256.clone().unwrap_or_default();
        m.file_length = im.file_length.unwrap_or(0);
        m.width = im.width.unwrap_or(0);
        m.height = im.height.unwrap_or(0);
        m.view_once = im.view_once.unwrap_or(false);
        m.thumbnail = im.jpeg_thumbnail.clone().unwrap_or_default();
        return Some(m);
    }
    if let Some(vm) = base.video_message.as_option() {
        let mut m = MediaMeta::new_sent(
            MediaKind::Video,
            vm.mimetype
                .clone()
                .unwrap_or_else(|| "video/mp4".to_string()),
            String::new(),
        );
        m.caption = vm.caption.clone().unwrap_or_default();
        m.direct_path = vm.direct_path.clone().unwrap_or_default();
        m.media_key = vm.media_key.clone().unwrap_or_default();
        m.file_sha256 = vm.file_sha256.clone().unwrap_or_default();
        m.file_enc_sha256 = vm.file_enc_sha256.clone().unwrap_or_default();
        m.file_length = vm.file_length.unwrap_or(0);
        m.width = vm.width.unwrap_or(0);
        m.height = vm.height.unwrap_or(0);
        m.seconds = vm.seconds.unwrap_or(0);
        m.view_once = vm.view_once.unwrap_or(false);
        m.thumbnail = vm.jpeg_thumbnail.clone().unwrap_or_default();
        return Some(m);
    }
    if let Some(am) = base.audio_message.as_option() {
        let ptt = am.ptt.unwrap_or(false);
        let mut m = MediaMeta::new_sent(
            if ptt {
                MediaKind::Voice
            } else {
                MediaKind::Audio
            },
            am.mimetype
                .clone()
                .unwrap_or_else(|| "audio/ogg; codecs=opus".to_string()),
            String::new(),
        );
        m.ptt = ptt;
        m.seconds = am.seconds.unwrap_or(0);
        m.direct_path = am.direct_path.clone().unwrap_or_default();
        m.media_key = am.media_key.clone().unwrap_or_default();
        m.file_sha256 = am.file_sha256.clone().unwrap_or_default();
        m.file_enc_sha256 = am.file_enc_sha256.clone().unwrap_or_default();
        m.file_length = am.file_length.unwrap_or(0);
        return Some(m);
    }
    if let Some(sm) = base.sticker_message.as_option() {
        let mut m = MediaMeta::new_sent(
            MediaKind::Sticker,
            sm.mimetype
                .clone()
                .unwrap_or_else(|| "image/webp".to_string()),
            String::new(),
        );
        m.direct_path = sm.direct_path.clone().unwrap_or_default();
        m.media_key = sm.media_key.clone().unwrap_or_default();
        m.file_sha256 = sm.file_sha256.clone().unwrap_or_default();
        m.file_enc_sha256 = sm.file_enc_sha256.clone().unwrap_or_default();
        m.file_length = sm.file_length.unwrap_or(0);
        m.width = sm.width.unwrap_or(0);
        m.height = sm.height.unwrap_or(0);
        m.thumbnail = sm.png_thumbnail.clone().unwrap_or_default();
        return Some(m);
    }
    if let Some(dm) = base.document_message.as_option() {
        let mut file_name = dm.file_name.clone().unwrap_or_default();
        if file_name.trim().is_empty() {
            file_name = dm.title.clone().unwrap_or_default();
        }
        let mut m = MediaMeta::new_sent(
            MediaKind::Document,
            dm.mimetype
                .clone()
                .unwrap_or_else(|| "application/octet-stream".to_string()),
            file_name,
        );
        m.caption = dm.caption.clone().unwrap_or_default();
        m.direct_path = dm.direct_path.clone().unwrap_or_default();
        m.media_key = dm.media_key.clone().unwrap_or_default();
        m.file_sha256 = dm.file_sha256.clone().unwrap_or_default();
        m.file_enc_sha256 = dm.file_enc_sha256.clone().unwrap_or_default();
        m.file_length = dm.file_length.unwrap_or(0);
        m.thumbnail = dm.jpeg_thumbnail.clone().unwrap_or_default();
        return Some(m);
    }
    None
}

fn parse_history_sync(hs: &wa::HistorySync) -> Vec<Chat> {
    let mut out = Vec::new();

    for conv in &hs.conversations {
        let id = conv.id.clone();
        if id.is_empty() || id == "status@broadcast" {
            continue;
        }
        let is_group = id.ends_with("@g.us");

        let mut name = conv.name.clone().unwrap_or_default();
        if name.trim().is_empty() {
            if let Some(display_name) = &conv.display_name {
                if !display_name.trim().is_empty() {
                    name = display_name.clone();
                }
            }
        }
        if name.trim().is_empty() {
            if let Some(pn_jid) = &conv.pn_jid {
                if !pn_jid.trim().is_empty() {
                    name = display_name_for_jid(pn_jid);
                }
            }
        }
        if name.trim().is_empty() {
            name = display_name_for_jid(&id);
        }

        let mut messages = Vec::new();
        for history_msg in &conv.messages {
            let Some(wmi) = history_msg.message.as_option() else {
                continue;
            };
            let Some(proto_msg) = wmi.message.as_option() else {
                continue;
            };
            let base = proto_msg.get_base_message();
            if base.reaction_message.is_set() || base.protocol_message.is_set() {
                continue;
            }
            let (text, media) = parse_content(proto_msg);
            if text.trim().is_empty() && media.is_none() {
                continue;
            }
            let key = wmi.key.as_option();
            let from_me = key.and_then(|k| k.from_me).unwrap_or(false);
            let msg_id = key.and_then(|k| k.id.clone()).unwrap_or_default();
            let sender_id = key
                .and_then(|k| k.participant.clone())
                .or_else(|| wmi.participant.clone())
                .unwrap_or_default();
            let push = wmi.push_name.clone().unwrap_or_default();
            let sender = if is_group && !from_me {
                if !push.trim().is_empty() {
                    push
                } else if !sender_id.is_empty() {
                    display_name_for_jid(&sender_id)
                } else {
                    String::new()
                }
            } else {
                String::new()
            };
            let timestamp = wmi.message_timestamp.unwrap_or(0) as i64;

            messages.push(ChatMessage {
                id: msg_id,
                from_me,
                sender,
                sender_id,
                text,
                timestamp,
                status: MessageStatus::Sent,
                media,
                local_path: None,
                reaction: None,
                reply_to: reply_from_message(proto_msg, from_me),
                deleted: false,
            });
        }
        messages.sort_by_key(|m| m.timestamp);

        let last_timestamp = conv
            .last_msg_timestamp
            .map(|v| v as i64)
            .unwrap_or_else(|| messages.last().map(|m| m.timestamp).unwrap_or(0));
        let last_message = messages.last().map(|m| m.preview()).unwrap_or_default();

        out.push(Chat {
            id,
            name,
            is_group,
            last_message,
            last_timestamp,
            unread: conv.unread_count.unwrap_or(0),
            messages,
        });
    }

    out
}

pub fn render_message(msg: &wa::Message) -> String {
    let base = msg.get_base_message();

    if let Some(text) = base.text_content() {
        if !text.trim().is_empty() {
            return text.to_string();
        }
    }
    if let Some(caption) = base.get_caption() {
        if !caption.trim().is_empty() {
            return caption.to_string();
        }
    }
    if base.image_message.is_set() {
        return "Foto".into();
    }
    if base.video_message.is_set() {
        return "Video".into();
    }
    if base.audio_message.is_set() {
        let ptt = base
            .audio_message
            .as_option()
            .and_then(|a| a.ptt)
            .unwrap_or(false);
        return if ptt {
            "Pesan suara".into()
        } else {
            "Audio".into()
        };
    }
    if base.sticker_message.is_set() {
        return "Stiker".into();
    }
    if base.document_message.is_set() {
        let file = base
            .document_message
            .as_option()
            .and_then(|d| d.file_name.clone().or_else(|| d.title.clone()))
            .unwrap_or_default();
        return if file.is_empty() {
            "Dokumen".into()
        } else {
            format!("Dokumen: {file}")
        };
    }
    if base.location_message.is_set() {
        return "Lokasi".into();
    }
    if base.contact_message.is_set() {
        return "Kontak".into();
    }
    if base.reaction_message.is_set() {
        if let Some(reaction) = base.reaction_message.as_option() {
            return format!("Reaksi: {}", reaction.text.clone().unwrap_or_default());
        }
    }

    String::new()
}
