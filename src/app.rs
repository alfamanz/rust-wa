use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use eframe::egui::{self, Align, Color32, FontId, Layout, RichText};
use tokio::sync::mpsc::UnboundedSender;

use crate::backend::{spawn_backend, Command};
use crate::model::{data_dir, Chat, ChatMessage, MessageStatus, UiEvent};
use crate::util::{display_name_for_jid, format_chat_time, format_time};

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

struct QrState {
    texture: egui::TextureHandle,
    seconds: u64,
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
    flash_error: Option<String>,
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
            flash_error: None,
        }
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.ev_rx.try_recv() {
            self.handle_event(ctx, ev);
        }
        ctx.request_repaint_after(Duration::from_millis(500));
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
                        chat.last_message = live.message.text.clone();
                        chat.last_timestamp = live.message.timestamp;
                        if !live.message.from_me && !is_active {
                            chat.unread = chat.unread.saturating_add(1);
                        }
                        chat.messages.push(live.message);
                        changed = true;
                    }
                }
                if changed {
                    self.save_cache();
                }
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
                    }
                }
                if let Err(err) = result {
                    self.flash_error = Some(format!("Gagal mengirim pesan: {err}"));
                } else {
                    self.flash_error = None;
                }
                self.save_cache();
            }
            UiEvent::Fatal(err) => {
                self.fatal = Some(err);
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
        self.active_chat = Some(id.to_string());
        if let Some(chat) = self.chats.get_mut(id) {
            if chat.unread != 0 {
                chat.unread = 0;
                self.save_cache();
            }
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

        self.local_counter += 1;
        let local_id = format!("local-{}", self.local_counter);
        let now = chrono::Local::now().timestamp();
        let msg = ChatMessage {
            id: local_id.clone(),
            from_me: true,
            sender: String::new(),
            text: text.clone(),
            timestamp: now,
            status: MessageStatus::Pending,
        };
        if let Some(chat) = self.chats.get_mut(&chat_id) {
            chat.last_message = text.clone();
            chat.last_timestamp = now;
            chat.messages.push(msg);
        }
        self.composer.clear();

        if self
            .cmd_tx
            .send(Command::SendText {
                local_id,
                chat_id,
                text,
            })
            .is_err()
        {
            self.flash_error = Some("Backend WhatsApp tidak berjalan.".into());
        }
        self.save_cache();
    }

    fn save_cache(&self) {
        let _ = std::fs::create_dir_all(data_dir());
        let chats: Vec<&Chat> = self.chats.values().collect();
        if let Ok(json) = serde_json::to_string(&chats) {
            let _ = std::fs::write(cache_path(), json);
        }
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

        if let Some(err) = &self.flash_error {
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.add(egui::Label::new(RichText::new(err).size(11.0).color(DANGER)).truncate());
            });
        }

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
                    RichText::new("Pilih chat di kiri untuk mulai mengirim pesan").color(MUTED),
                );
            });
            return;
        };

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
                        let sub = if chat.is_group {
                            format!("Grup · {}", chat.id)
                        } else {
                            chat.id.clone()
                        };
                        ui.label(RichText::new(sub).size(11.0).color(MUTED));
                    });
                });
            });

        let composer_h = 74.0;
        let messages_h = (ui.available_height() - composer_h - 10.0).max(120.0);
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
                                message_bubble(ui, msg, chat.is_group, max_w);
                            });
                        }
                        ui.add_space(4.0);
                    });
            },
        );

        ui.separator();
        if self.composer_ui(ui) {
            self.send_current();
        }
    }

    fn composer_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let mut send = false;
        egui::Frame::new()
            .fill(PANEL)
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let btn_w = 76.0;
                    let edit_w = (ui.available_width() - btn_w - 10.0).max(120.0);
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
                    let enter = resp.has_focus()
                        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                    if enter && !self.composer.trim().is_empty() {
                        send = true;
                    }
                    let send_clicked = ui
                        .add_sized(
                            [btn_w, 34.0],
                            egui::Button::new(RichText::new("Kirim").strong().color(DARK))
                                .fill(ACCENT),
                        )
                        .clicked();
                    if send_clicked && !self.composer.trim().is_empty() {
                        send = true;
                    }
                });
            });
        send
    }
}

impl eframe::App for RustWaApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_events(ui.ctx());
        if self.fatal.is_some() || !self.connected {
            self.show_pairing(ui);
        } else {
            self.show_main(ui);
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

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(10.0, 6.0);
    ctx.set_style(style);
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
            ui.id().with("row_click"),
            egui::Sense::click(),
        );
        if resp.clicked() {
            clicked = true;
        }
    });
    clicked
}

fn message_bubble(ui: &mut egui::Ui, msg: &ChatMessage, is_group: bool, max_w: f32) {
    let fill = if msg.from_me { OUT_BG } else { PANEL_ALT };
    let layout = if msg.from_me {
        Layout::right_to_left(Align::TOP)
    } else {
        Layout::left_to_right(Align::TOP)
    };
    ui.with_layout(layout, |ui| {
        ui.allocate_ui_with_layout(egui::vec2(max_w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_max_width(max_w);
            egui::Frame::new()
                .fill(fill)
                .corner_radius(egui::CornerRadius::same(8))
                .inner_margin(8)
                .show(ui, |ui| {
                    ui.set_max_width((max_w - 16.0).max(80.0));
                    if is_group && !msg.from_me && !msg.sender.is_empty() {
                        ui.label(
                            RichText::new(&msg.sender)
                                .size(11.0)
                                .strong()
                                .color(Color32::from_rgb(0x53, 0xb6, 0x5a)),
                        );
                    }
                    ui.add(egui::Label::new(RichText::new(&msg.text).color(TEXT)).wrap());
                    let meta = match msg.status {
                        MessageStatus::Pending => {
                            format!("{} · mengirim", format_time(msg.timestamp))
                        }
                        MessageStatus::Failed => format!("{} · gagal", format_time(msg.timestamp)),
                        MessageStatus::Sent => format_time(msg.timestamp),
                    };
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(meta).size(10.0).color(MUTED));
                    });
                });
        });
    });
    ui.add_space(2.0);
}
