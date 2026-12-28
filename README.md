# rust-wa

Klien WhatsApp desktop **tidak resmi** yang ditulis dengan Rust. Antarmukanya memakai
[`egui`/`eframe`](https://github.com/emilk/egui), sedangkan protokol WhatsApp-nya memakai
library open-source [`whatsapp-rust`](https://github.com/oxidezap/whatsapp-rust) (MIT).

> **Penting:** project ini **bukan** hasil clone, decompile, atau rewrite dari aplikasi
> WhatsApp Desktop milik Meta. WhatsApp Desktop asli bersifat proprietary, jadi project ini
> dibangun ulang dari nol sebagai klien independen. Klien tidak resmi dapat melanggar
> Ketentuan Layanan WhatsApp dan berisiko membuat akun dibatasi. Gunakan nomor cadangan
> dengan risiko sendiri.

## Fitur

- Login dengan scan QR (dirender langsung di aplikasi) atau pairing code lewat nomor telepon.
- Sesi tersimpan di SQLite (`whatsapp.db`) sehingga tidak perlu scan ulang tiap membuka aplikasi.
- Daftar chat dengan pencarian, preview pesan terakhir, timestamp, dan unread count.
- Riwayat chat dari history sync WhatsApp plus cache lokal (`ui_cache.json`).
- Kirim dan terima pesan teks; `Enter` untuk kirim, `Shift+Enter` untuk baris baru.
- Bubble pesan bergaya WhatsApp (hijau untuk pesan keluar), nama pengirim di grup.
- Status pengiriman: mengirim / terkirim / gagal.
- Tombol keluar (logout) dari perangkat tertaut.

## Keterbatasan saat ini

- Hanya pesan teks yang bisa dikirim; media/voice note/stiker baru ditampilkan sebagai
  placeholder (belum ada upload/download media).
- Belum ada notifikasi desktop, panggilan, status, komunitas, atau manajemen kontak.
- Pairing setelah logout memerlukan restart aplikasi.

## Build lokal

Butuh Rust 1.95+ (MSRV `whatsapp-rust` 0.9). Di Linux juga butuh paket sistem:

```bash
sudo apt-get install -y libgtk-3-dev libxcb-render0-dev libxcb-shape0-dev \
  libxcb-xfixes0-dev libxkbcommon-dev libssl-dev libwayland-dev libgl1-mesa-dev pkg-config
cargo run --release
```

## Build lewat GitHub Actions

Workflow ada di `.github/workflows/build.yml` dan otomatis jalan saat push ke `main`,
pull request, atau manual (`workflow_dispatch`). Workflow akan:

1. Build release untuk Linux x86_64 dan Windows x86_64 (macOS bisa di-build dari source,
   tetapi runner macOS tidak tersedia untuk akun ini sehingga belum masuk matrix).
2. Mengunggah artifact `rust-wa-<platform>` di tab Actions.
3. Saat push tag `v*` (contoh `git tag v0.1.0 && git push origin v0.1.0`), membuat
   GitHub Release dan melampirkan semua artifact.

## Struktur

```
src/main.rs      entry point eframe
src/app.rs       UI egui: layar pairing, sidebar chat, bubble pesan, composer
src/backend.rs   thread Tokio + Bot whatsapp-rust, event & command channel
src/model.rs     tipe data chat/pesan dan event UI
src/util.rs      formatting nama JID dan waktu
```
