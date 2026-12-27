use crate::kit::keep;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct Settings {
    pub active: bool,
    pub seconds: u32,
    pub height: u32,
    pub fps: u32,
    pub mbit: u32,
    pub codec: String,
    pub mic: bool,
    pub voice: bool,
    pub auto_kills: bool,
    pub min_kills: u32,
    pub auto_loud: bool,
    pub sound: bool,
    pub mark: bool,
    pub overlay: String,
    pub mic_device: String,
    pub voice_app: String,
    pub hotkey: u32,
    pub key_menu: u32,
    pub key_reel: u32,
    pub key_photo: u32,
    pub medal: bool,
    pub folder: PathBuf,
    pub extra_games: Vec<String>,
    pub ignored: Vec<String>,
    pub theme: String,
    #[serde(skip_serializing)]
    pub other: String,
    pub language: String,
}

impl Default for Settings {
    fn default() -> Self {
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
        Self {
            active: true,
            seconds: 30,
            height: 1440,
            fps: 60,
            mbit: 30,
            codec: "hevc".into(),
            mic: true,
            voice: false,
            auto_kills: true,
            min_kills: 3,
            auto_loud: false,
            sound: true,
            mark: true,
            overlay: "rechts".into(),
            mic_device: String::new(),
            voice_app: String::new(),
            hotkey: 0x77,
            key_menu: 0x76,
            key_reel: 0x78,
            key_photo: 0x79,
            medal: true,
            folder: home.join("Videos").join("Kecks Replay"),
            extra_games: Vec::new(),
            ignored: Vec::new(),
            theme: "dunkel".into(),
            other: String::new(),
            language: "auto".into(),
        }
    }
}

pub fn data_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("KECKSREPLAY_DATA") {
        return p.into();
    }
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("KecksReplay")
}

impl Settings {
    pub fn load() -> Self {
        Self::read().unwrap_or_else(|e| {
            crate::log(&format!("Einstellungen: {e}"));
            let s = Self::default();
            crate::kit::sprache::set(&s.language);
            s
        })
    }

    pub fn read() -> std::io::Result<Self> {
        let mut s = Self::read_file(&data_dir().join("settings.json"))?;
        s.folder = s.folder.to_string_lossy().replace('/', "\\").into();
        s.seconds = s.seconds.clamp(10, 300);
        s.fps = if s.fps >= 120 { 120 } else if s.fps >= 60 { 60 } else { 30 };
        s.height = s.height.clamp(480, 2160) & !1;
        s.mbit = s.mbit.clamp(4, 120);
        s.theme = keep(&s.theme, &s.other);
        s.min_kills = s.min_kills.clamp(1, 5);
        if !["links", "aus"].contains(&s.overlay.as_str()) {
            s.overlay = "rechts".into();
        }
        crate::kit::sprache::set(&s.language);
        Ok(s)
    }

    fn read_file(file: &std::path::Path) -> std::io::Result<Self> {
        let mut tries = 0;
        let bytes = loop {
            match std::fs::read(file) {
                Ok(b) => break b,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
                Err(e) if tries == 10 => return Err(e),
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(50)),
            }
            tries += 1;
        };
        serde_json::from_slice(&bytes).map_err(|e| {
            let _ = std::fs::write(file.with_file_name("settings.kaputt.json"), &bytes);
            e.into()
        })
    }

    pub fn save(&self) -> std::io::Result<()> {
        let dir = data_dir();
        std::fs::create_dir_all(&dir)?;
        let part = dir.join(format!("settings.json.{}.part", std::process::id()));
        std::fs::write(&part, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(part, dir.join("settings.json"))
    }

    pub fn keys(&self) -> [u32; 4] {
        [self.hotkey, self.key_menu, self.key_reel, self.key_photo]
    }

    pub fn key_mut(&mut self, i: usize) -> &mut u32 {
        [&mut self.hotkey, &mut self.key_menu, &mut self.key_reel, &mut self.key_photo].into_iter().nth(i).unwrap()
    }

    pub fn keep_seconds(&self) -> u32 {
        self.seconds.max(if self.auto_kills { 45 } else { 0 }) + 6
    }
}

#[cfg(test)]
mod tests {
    use super::Settings;

    #[test]
    fn broken_file_is_kept() {
        let dir = std::env::temp_dir().join(format!("kecksreplay-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        assert_eq!(Settings::read_file(&file).unwrap(), Settings::default());
        std::fs::write(&file, "{\"seconds\":").unwrap();
        assert!(Settings::read_file(&file).is_err());
        assert_eq!(std::fs::read_to_string(dir.join("settings.kaputt.json")).unwrap(), "{\"seconds\":");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
