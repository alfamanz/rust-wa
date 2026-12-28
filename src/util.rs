use chrono::TimeZone;

pub fn display_name_for_jid(jid: &str) -> String {
    if let Some((user, server)) = jid.split_once('@') {
        match server {
            "s.whatsapp.net" => format!("+{}", user),
            "g.us" => format!("Grup {}", user),
            "newsletter" => format!("Saluran {}", user),
            "lid" => format!("Kontak {}", user),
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
