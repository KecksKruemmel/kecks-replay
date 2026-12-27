use crate::engine::Shared;
use crate::overlay::{self, Note};
use crate::settings::data_dir;
use crate::{games, log, now};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

pub fn port() -> u16 {
    std::env::var("KECKSREPLAY_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(12773)
}

fn token() -> String {
    let file = data_dir().join("cs2.key");
    if let Ok(t) = std::fs::read_to_string(&file)
        && t.len() >= 16
    {
        return t;
    }
    let guid = windows_core::GUID::new().map(|g| format!("{g:?}").replace('-', "")).unwrap_or_default();
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(file, &guid);
    guid
}

pub fn install_cs2(on: bool) {
    if std::env::var_os("KECKSREPLAY_DATA").is_some() {
        return;
    }
    for lib in games::steam_libraries() {
        let cfg = lib.join("steamapps\\common\\Counter-Strike Global Offensive\\game\\csgo\\cfg");
        if !cfg.is_dir() {
            continue;
        }
        let file = cfg.join("gamestate_integration_kecksreplay.cfg");
        if !on {
            let _ = std::fs::remove_file(file);
            continue;
        }
        let text = format!(
            "\"Kecks Replay\"\n{{\n\t\"uri\" \"http://127.0.0.1:{}/\"\n\t\"timeout\" \"1.0\"\n\t\"buffer\" \"0.1\"\n\t\"throttle\" \"0.1\"\n\t\"heartbeat\" \"30.0\"\n\t\"auth\"\n\t{{\n\t\t\"token\" \"{}\"\n\t}}\n\t\"data\"\n\t{{\n\t\t\"provider\" \"1\"\n\t\t\"round\" \"1\"\n\t\t\"player_id\" \"1\"\n\t\t\"player_state\" \"1\"\n\t}}\n}}\n",
            port(),
            token()
        );
        if std::fs::read_to_string(&file).ok().as_deref() != Some(&text)
            && let Err(e) = std::fs::write(&file, text)
        {
            log(&format!("CS2-Datei: {e}"));
        }
    }
}

fn answer(mut s: &TcpStream, code: &str, body: &str) {
    let _ = write!(s, "HTTP/1.1 {code}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
}

fn local_host(host: &str) -> bool {
    let name = host.rsplit_once(':').filter(|(_, port)| port.parse::<u16>().is_ok()).map_or(host, |h| h.0);
    name == "127.0.0.1" || name.eq_ignore_ascii_case("localhost")
}

fn handle(shared: &Arc<Shared>, stream: TcpStream, secret: &str) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut reader = BufReader::new(&stream).take(1 << 20);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut words = line.split_whitespace();
    let (method, path) = (words.next().unwrap_or("").to_string(), words.next().unwrap_or("").to_string());
    let (mut length, mut own, mut local) = (0usize, false, true);
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        let low = header.to_ascii_lowercase();
        if let Some(v) = low.strip_prefix("content-length:") {
            length = v.trim().parse().unwrap_or(0);
        }
        if let Some(v) = low.strip_prefix("host:") {
            local = local_host(v.trim());
        }
        own |= low.starts_with("x-kecks:");
    }
    if !local {
        answer(&stream, "403 Forbidden", "");
        return Ok(());
    }
    match (method.as_str(), path.as_str()) {
        ("POST", "/") => {
            let mut body = vec![0; length.min(1 << 19)];
            reader.read_exact(&mut body)?;
            answer(&stream, "200 OK", "");
            if let Ok(v) = serde_json::from_slice::<Value>(&body)
                && v["auth"]["token"] == secret
            {
                let s = shared.settings.read().unwrap().clone();
                let (done, kills) = {
                    let mut k = shared.kills.lock().unwrap();
                    let before = k.round;
                    let done = k.update(&v, now(), s.min_kills);
                    (done, if k.round > before { k.round } else { 0 })
                };
                if kills >= s.min_kills && s.auto_kills && shared.recording.load(Relaxed) {
                    overlay::show(shared, Note::Kills(kills));
                }
                if let Some(m) = done.filter(|_| s.auto_kills && shared.recording.load(Relaxed)) {
                    shared.save(m);
                }
            }
        }
        _ if !own => answer(&stream, "403 Forbidden", ""),
        ("GET", "/stand") => answer(&stream, "200 OK", &shared.status().to_string()),
        ("POST", command) => {
            answer(&stream, "200 OK", "");
            crate::command(shared, command.trim_start_matches('/'));
        }
        _ => answer(&stream, "404 Not Found", ""),
    }
    Ok(())
}

pub fn run(shared: Arc<Shared>) {
    let listener = match TcpListener::bind(("127.0.0.1", port())) {
        Ok(l) => l,
        Err(e) => return log(&format!("Anschluss {}: {e}", port())),
    };
    let secret = token();
    for stream in listener.incoming().flatten() {
        let _ = handle(&shared, stream, &secret);
    }
}

pub fn ask(method: &str, path: &str) -> Option<String> {
    let mut s = TcpStream::connect_timeout(&([127, 0, 0, 1], port()).into(), Duration::from_millis(300)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(1))).ok()?;
    write!(s, "{method} /{path} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Kecks: 1\r\nConnection: close\r\n\r\n").ok()?;
    let mut text = String::new();
    s.read_to_string(&mut text).ok()?;
    text.split_once("\r\n\r\n").filter(|_| text.starts_with("HTTP/1.1 200")).map(|t| t.1.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_local_hosts() {
        for ok in ["127.0.0.1", "127.0.0.1:12773", "localhost", "localhost:80"] {
            assert!(super::local_host(ok), "{ok}");
        }
        for no in ["", "evil.example", "evil.example:12773", "127.0.0.1.evil.example", "localhost:x"] {
            assert!(!super::local_host(no), "{no}");
        }
    }
}
