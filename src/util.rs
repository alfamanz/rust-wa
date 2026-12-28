use std::path::Path;

use chrono::TimeZone;

use crate::model::MediaKind;

pub fn display_name_for_jid(jid: &str) -> String {
    if let Some((user, server)) = jid.split_once('@') {
        let user = user.split(':').next().unwrap_or(user);
        match server {
            "s.whatsapp.net" => format!("+{user}"),
            "g.us" => format!("Grup {user}"),
            "newsletter" => format!("Saluran {user}"),
            "lid" => format!("Kontak {user}"),
            _ => user.to_string(),
        }
    } else {
        jid.to_string()
    }
}

pub fn format_time(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    match chrono::Local.timestamp_opt(ts, 0).single() {
        Some(dt) => dt.format("%H:%M").to_string(),
        None => String::new(),
    }
}

pub fn format_chat_time(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let Some(dt) = chrono::Local.timestamp_opt(ts, 0).single() else {
        return String::new();
    };
    let now = chrono::Local::now();
    if dt.date_naive() == now.date_naive() {
        dt.format("%H:%M").to_string()
    } else if dt.format("%Y").to_string() == now.format("%Y").to_string() {
        dt.format("%d/%m").to_string()
    } else {
        dt.format("%d/%m/%y").to_string()
    }
}

pub fn format_relative(ts: i64) -> String {
    let now = chrono::Local::now().timestamp();
    let diff = (now - ts).max(0);
    if diff < 60 {
        "baru saja".into()
    } else if diff < 3600 {
        format!("{} menit lalu", diff / 60)
    } else if diff < 86400 {
        format!("{} jam lalu", diff / 3600)
    } else {
        format_chat_time(ts)
    }
}

pub fn format_duration(seconds: u32) -> String {
    let m = seconds / 60;
    let s = seconds % 60;
    format!("{m}:{s:02}")
}

pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

/// Bersihkan nama file agar aman dipakai sebagai komponen path di semua OS.
pub fn sanitize_file_name(name: &str) -> String {
    let base = name
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or("file");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches(|c: char| c == '.' || c == ' ');
    if cleaned.is_empty() {
        "file".into()
    } else {
        cleaned.chars().take(90).collect()
    }
}

pub fn ext_lower(path: &str) -> String {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn mime_for_ext(ext: &str) -> &'static str {
    match ext {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "mp4" | "m4v" => "video/mp4",
        "3gp" => "video/3gpp",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "ogg" | "oga" | "opus" => "audio/ogg; codecs=opus",
        "mp3" => "audio/mpeg",
        "m4a" | "aac" => "audio/mp4",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "rar" => "application/vnd.rar",
        "7z" => "application/x-7z-compressed",
        "txt" => "text/plain",
        "csv" => "text/csv",
        "json" => "application/json",
        "doc" | "docx" => "application/msword",
        "xls" | "xlsx" => "application/vnd.ms-excel",
        "ppt" | "pptx" => "application/vnd.ms-powerpoint",
        "apk" => "application/vnd.android.package-archive",
        _ => "application/octet-stream",
    }
}

pub fn ext_for_mime(mimetype: &str) -> &'static str {
    let mime = mimetype.to_ascii_lowercase();
    if mime.starts_with("image/jpeg") {
        "jpg"
    } else if mime.starts_with("image/png") {
        "png"
    } else if mime.starts_with("image/webp") {
        "webp"
    } else if mime.starts_with("image/gif") {
        "gif"
    } else if mime.starts_with("video/mp4") {
        "mp4"
    } else if mime.starts_with("video/3gpp") {
        "3gp"
    } else if mime.starts_with("video/") {
        "mp4"
    } else if mime.starts_with("audio/ogg") || mime.starts_with("audio/opus") {
        "ogg"
    } else if mime.starts_with("audio/mpeg") {
        "mp3"
    } else if mime.starts_with("audio/mp4") || mime.starts_with("audio/aac") {
        "m4a"
    } else if mime.starts_with("audio/wav") {
        "wav"
    } else if mime == "application/pdf" {
        "pdf"
    } else if mime.starts_with("text/plain") {
        "txt"
    } else {
        "bin"
    }
}

/// Tentukan jenis media dari ekstensi file yang akan dikirim.
pub fn kind_for_path(path: &str) -> (MediaKind, String, String) {
    let ext = ext_lower(path);
    let mime = mime_for_ext(&ext).to_string();
    let kind = match ext.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "bmp" => MediaKind::Image,
        "webp" => MediaKind::Sticker,
        "mp4" | "m4v" | "3gp" | "mov" | "mkv" | "webm" => MediaKind::Video,
        "ogg" | "oga" | "opus" => MediaKind::Voice,
        "mp3" | "m4a" | "aac" | "wav" => MediaKind::Audio,
        _ => MediaKind::Document,
    };
    (kind, mime, ext)
}

/// Buka file dengan aplikasi default OS.
pub fn open_path(path: &str) -> Result<(), String> {
    let p = Path::new(path);
    if !p.exists() {
        return Err("File tidak ditemukan.".into());
    }
    #[cfg(target_os = "windows")]
    let result = std::process::Command::new("explorer").arg(p).spawn();
    #[cfg(target_os = "macos")]
    let result = std::process::Command::new("open").arg(p).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let result = std::process::Command::new("xdg-open").arg(p).spawn();
    #[cfg(not(any(unix, target_os = "windows")))]
    let result: Result<std::process::Child, std::io::Error> =
        Err(std::io::Error::other("OS tidak didukung"));
    result
        .map(|_| ())
        .map_err(|e| format!("Gagal membuka file: {e}"))
}
