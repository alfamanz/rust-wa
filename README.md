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
- **Kirim & terima media**: foto, video (dengan thumbnail + caption), dokumen, dan file audio.
- **Stiker**: gambar apa pun (JPG/PNG/GIF/BMP/WebP) dikonversi otomatis ke WebP 512×512
  dengan latar transparan, atau kirim WebP yang sudah jadi.
- **Pesan suara (VN)**: rekam dari mikrofon langsung di aplikasi (Format OGG Opus, tanpa
  ffmpeg/libopus), diputar ulang di dalam aplikasi, atau kirim file `.ogg`/`.opus` yang ada.
- **Unduh media** dari chat maupun status ke folder data aplikasi (`media/`), lalu buka dengan
  aplikasi default OS; gambar/video/stiker bisa diperbesar di penampil media bawaan.
- **Balas (reply)**, **reaksi emoji** (kirim & hapus), **hapus pesan untuk semua orang**
  (`revoke`), edit pesan masuk ditampilkan.
- **Status (SW)**: lihat status 24 jam terakhir dari kontak (teks/gambar/video), unduh
  medianya, dan buat status teks atau gambar ke chat pribadi yang tersimpan.
- Indikator **mengetik/merekam** di header chat, centang pengiriman (terkirim/dibaca).
- Bubble pesan bergaya WhatsApp (hijau untuk pesan keluar), nama pengirim di grup.
- Tombol keluar (logout) dari perangkat tertaut.

## Keterbatasan saat ini

- Status hanya dikirim ke chat pribadi (`@s.whatsapp.net`/`@lid`) yang sudah tersimpan
  di aplikasi; belum membaca daftar kontak server.
- Reaksi/balasan/hapus diedit lokal dari event masuk; error dari server ditampilkan sebagai
  flash message di sidebar.
- Video diputar lewat pemutar default OS (tidak ada dekoder video di dalam aplikasi).
- Belum ada notifikasi desktop, panggilan suara/video, komunitas, pesan sementara (disappearing),
  atau manajemen kontak.
- Pairing setelah logout memerlukan restart aplikasi.

## Build lokal

Butuh Rust 1.95+ (MSRV `whatsapp-rust` 0.9). Di Linux juga butuh paket sistem:

```bash
sudo apt-get install -y libgtk-3-dev libxcb-render0-dev libxcb-shape0-dev \
  libxcb-xfixes0-dev libxkbcommon-dev libssl-dev libwayland-dev libgl1-mesa-dev \
  libasound2-dev pkg-config
cargo run --release
```

## Build lewat GitHub Actions

Workflow ada di `.github/workflows/build.yml` dan otomatis jalan saat push ke `main`,
pull request, atau manual (`workflow_dispatch`). Workflow akan:

1. Build release Windows untuk tiga arsitektur:
   - `rust-wa-windows-x86_64.zip` — Windows 64-bit Intel/AMD (paling umum).
   - `rust-wa-windows-x86.zip` — Windows 32-bit (jalan juga di Windows 64-bit).
   - `rust-wa-windows-arm64.zip` — Windows on ARM.
2. Mengunggah artifact di tab Actions.
3. Saat push tag `v*` (contoh `git tag v0.2.0 && git push origin v0.2.0`), membuat
   GitHub Release dan melampirkan semua artifact.

## Kompatibilitas Windows

- **Windows 10 / 11** (64-bit, 32-bit, dan ARM64): didukung dengan binary MSVC di atas.
  Pengguna Windows 11 ARM64 juga bisa menjalankan binary x86_64/x86 lewat emulasi.
- **Visual C++ Redistributable tidak wajib**: CRT di-link statis (`+crt-static`).
- **Windows 7 / 8 / 8.1 tidak didukung**: Rust modern dan `whatsapp-rust` (MSRV 1.95)
  hanya menargetkan Windows 10+, jadi tidak bisa dikompilasi untuk Windows lama.
- Butuh driver GPU dengan dukungan OpenGL 2.0+ (umumnya sudah ada di Windows 10/11;
  VM/RDP tanpa akselerasi GPU bisa gagal menampilkan jendela).

## Struktur

```
src/main.rs      entry point eframe
src/app.rs       UI egui: pairing, sidebar chat/status, bubble media, penampil, composer
src/audio.rs     rekam & putar pesan suara (cpal + opus-pure, OGG Opus)
src/backend.rs   thread Tokio + Bot whatsapp-rust, kirim/unduh media, status, event
src/model.rs     tipe data chat/pesan/media/status dan event UI
src/util.rs      formatting, MIME/ekstensi, buka file dengan aplikasi default
```
