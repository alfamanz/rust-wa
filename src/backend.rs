use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::Arc;

use eframe::egui;
use tokio::sync::mpsc::UnboundedReceiver;
use whatsapp_rust::pair_code::PairCodeOptions;
use whatsapp_rust::prelude::*;

use crate::model::{data_dir, Chat, ChatMessage, LiveMessage, MessageStatus, UiEvent};
use crate::util::display_name_for_jid;

#[derive(Debug)]
pub enum Command {
    SendText {
        local_id: String,
        chat_id: String,
        text: String,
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
            let live = build_live_message(&mctx);
            async move {
                if let Some(live) = live {
                    let _ = tx.send(UiEvent::Incoming(live));
                    ctx.request_repaint();
                }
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
        });

    let bot = builder
        .build()
        .await
        .map_err(|e| anyhow::anyhow!("gagal membangun bot: {e:?}"))?;
    let handle = bot.spawn();
    let client = handle.client();

    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
            Command::SendText {
                local_id,
                chat_id,
                text,
            } => {
                let client = Arc::clone(&client);
                let tx = tx.clone();
                let ctx = ctx.clone();
                tokio::spawn(async move {
                    let result = send_text(&client, &chat_id, text).await;
                    let _ = tx.send(UiEvent::SendResult {
                        local_id,
                        chat_id,
                        result,
                    });
                    ctx.request_repaint();
                });
            }
            Command::RequestPairCode { phone } => {
                let client = Arc::clone(&client);
                let tx = tx.clone();
                let ctx = ctx.clone();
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
                let client = Arc::clone(&client);
                let tx = tx.clone();
                let ctx = ctx.clone();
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

async fn send_text(client: &Arc<Client>, chat_id: &str, text: String) -> Result<(), String> {
    let jid: Jid = chat_id
        .parse()
        .map_err(|e| format!("JID tidak valid: {e:?}"))?;
    client
        .send_message(&jid, wa::Message::text(text))
        .await
        .map(|_| ())
        .map_err(|e| format!("{e}"))
}

fn build_live_message(ctx: &MessageContext) -> Option<LiveMessage> {
    let text = render_message(&ctx.message);
    if text.is_empty() {
        return None;
    }

    let info = &ctx.info;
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
            text,
            timestamp: info.timestamp.as_secs(),
            status: MessageStatus::Sent,
        },
    })
}

fn parse_history_sync(hs: &wa::HistorySync) -> Vec<Chat> {
    let mut out = Vec::new();

    for conv in &hs.conversations {
        let id = conv.id.clone();
        if id.is_empty() {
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
            let text = render_message(proto_msg);
            if text.is_empty() {
                continue;
            }
            let key = wmi.key.as_option();
            let from_me = key.and_then(|k| k.from_me).unwrap_or(false);
            let msg_id = key.and_then(|k| k.id.clone()).unwrap_or_default();
            let push = wmi.push_name.clone().unwrap_or_default();
            let sender = if is_group && !from_me {
                push
            } else {
                String::new()
            };
            let timestamp = wmi.message_timestamp.unwrap_or(0) as i64;

            messages.push(ChatMessage {
                id: msg_id,
                from_me,
                sender,
                text,
                timestamp,
                status: MessageStatus::Sent,
            });
        }
        messages.sort_by_key(|m| m.timestamp);

        let last_timestamp = conv
            .last_msg_timestamp
            .map(|v| v as i64)
            .unwrap_or_else(|| messages.last().map(|m| m.timestamp).unwrap_or(0));
        let last_message = messages.last().map(|m| m.text.clone()).unwrap_or_default();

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
        return "Pesan suara".into();
    }
    if base.sticker_message.is_set() {
        return "Stiker".into();
    }
    if base.document_message.is_set() {
        let file = base
            .document_message
            .as_option()
            .and_then(|d| d.file_name.clone())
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
