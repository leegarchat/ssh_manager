use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct SshConfig {
    pub name: String,
    pub host: String,
    pub port: String,
    pub user: String,
    pub pass: String,
}

impl SshConfig {
    pub fn make_new() -> Self {
        Self {
            name: String::new(),
            host: String::new(),
            port: "22".to_string(),
            user: String::new(),
            pass: String::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct ActiveSession {
    pub name: String,
    pub pid: u32,
}

pub fn get_config_path() -> PathBuf {
    let mut path = if cfg!(target_os = "windows") {
        dirs::document_dir().expect("Не удалось найти папку Документы")
    } else {
        dirs::home_dir().expect("Не удалось найти домашнюю директорию")
    };
    path.push("ssh_manager");
    fs::create_dir_all(&path).unwrap();
    path.push("config.json");
    path
}

pub fn get_active_sessions_path() -> PathBuf {
    let mut path = if cfg!(target_os = "windows") {
        dirs::document_dir().expect("Не удалось найти папку Документы")
    } else {
        dirs::home_dir().expect("Не удалось найти домашнюю директорию")
    };
    path.push("ssh_manager");
    let _ = fs::create_dir_all(&path);
    path.push("active_sessions.json");
    path
}

pub fn get_history_dir() -> PathBuf {
    let mut path = if cfg!(target_os = "windows") {
        dirs::document_dir().expect("Не удалось найти папку Документы")
    } else {
        dirs::home_dir().expect("Не удалось найти домашнюю директорию")
    };
    path.push("ssh_manager");
    path.push("history");
    let _ = fs::create_dir_all(&path);
    path
}

pub fn get_history_path(name: &str) -> PathBuf {
    let mut path = get_history_dir();
    let clean_name = name.chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect::<String>();
    path.push(format!("{}.log", clean_name));
    path
}

// Безопасное чтение системного буфера обмена без блокирующих зависимостей сборки
pub fn get_clipboard() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW = 0x08000000 предотвращает появление всплывающего окна cmd
        let output = std::process::Command::new("powershell")
            .args(&["-NoProfile", "-Command", "Get-Clipboard"])
            .creation_flags(0x08000000)
            .output()
            .ok()?;
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let output = std::process::Command::new("pbpaste").output().ok()?;
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(output) = std::process::Command::new("wl-paste").output() {
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
        if let Ok(output) = std::process::Command::new("xclip").args(&["-selection", "clipboard", "-o"]).output() {
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
        if let Ok(output) = std::process::Command::new("xsel").args(&["--clipboard", "--output"]).output() {
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
    }
    None
}

pub fn is_pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        if let Ok(mut child) = std::process::Command::new("kill")
            .arg("-0")
            .arg(pid.to_string())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            child.wait().map(|status| status.success()).unwrap_or(false)
        } else {
            false
        }
    }
    #[cfg(windows)]
    {
        if let Ok(output) = std::process::Command::new("tasklist")
            .args(&["/FI", &format!("PID eq {}", pid)])
            .stdout(std::process::Stdio::piped())
            .output()
        {
            let stdout = String::from_utf8_lossy(&output.stdout);
            stdout.contains(&pid.to_string())
        } else {
            false
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        true
    }
}

pub fn register_session(name: &str) {
    let path = get_active_sessions_path();
    let mut sessions: Vec<ActiveSession> = if path.exists() {
        File::open(&path)
            .map(|f| serde_json::from_reader(f).unwrap_or_default())
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let pid = std::process::id();
    sessions.retain(|s| s.pid != pid);
    sessions.push(ActiveSession {
        name: name.to_string(),
        pid,
    });

    if let Ok(file) = File::create(path) {
        let _ = serde_json::to_writer_pretty(file, &sessions);
    }
}

pub fn unregister_session() {
    let path = get_active_sessions_path();
    if path.exists() {
        let mut sessions: Vec<ActiveSession> = File::open(&path)
            .map(|f| serde_json::from_reader(f).unwrap_or_default())
            .unwrap_or_default();

        let pid = std::process::id();
        sessions.retain(|s| s.pid != pid);

        if let Ok(file) = File::create(path) {
            let _ = serde_json::to_writer_pretty(file, &sessions);
        }
    }
}

pub fn get_active_sessions() -> Vec<ActiveSession> {
    let path = get_active_sessions_path();
    if path.exists() {
        let mut sessions: Vec<ActiveSession> = File::open(&path)
            .map(|f| serde_json::from_reader(f).unwrap_or_default())
            .unwrap_or_default();

        let original_len = sessions.len();
        sessions.retain(|s| is_pid_alive(s.pid));

        if sessions.len() != original_len {
            if let Ok(file) = File::create(path) {
                let _ = serde_json::to_writer_pretty(file, &sessions);
            }
        }
        sessions
    } else {
        Vec::new()
    }
}