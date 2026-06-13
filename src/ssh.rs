use crossterm::{
    event::{self, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    terminal::{disable_raw_mode, enable_raw_mode},
};
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;
use std::fs;
use std::thread; // ДОБАВЛЕНО: Импорт модуля thread для работы thread::sleep

use crate::config::{get_history_path, register_session, unregister_session, SshConfig};

pub fn open_history_file(name: &str) -> io::Result<()> {
    let path = get_history_path(name);
    if !path.exists() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "Файл истории не найден"));
    }
    
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args(&["/C", &format!("rundll32.exe shell32.dll,OpenAs_RunDLL {}", path.to_string_lossy())])
            .spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()?;
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()?;
    }
    Ok(())
}

pub fn strip_ansi_codes(s: &str) -> String {
    let mut result = String::new();
    let mut in_escape = false;
    let mut in_bracket = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            in_escape = true;
            in_bracket = false;
        } else if in_escape {
            if c == '[' {
                in_bracket = true;
            } else if in_bracket {
                if c.is_ascii_alphabetic() {
                    in_escape = false;
                    in_bracket = false;
                }
            } else {
                if c.is_ascii_alphabetic() || c == '\\' {
                    in_escape = false;
                }
            }
        } else if c == '\r' {
            continue;
        } else if c == '\x08' {
            result.pop();
        } else {
            result.push(c);
        }
    }
    result
}

pub fn clean_history_line(line: &str) -> String {
    let mut result = String::new();
    let mut in_escape = false;
    let mut in_bracket = false;
    let mut chars = line.chars().peekable();
    
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            in_escape = true;
            in_bracket = false;
        } else if in_escape {
            if c == '[' {
                in_bracket = true;
            } else if in_bracket {
                if c.is_ascii_alphabetic() {
                    in_escape = false;
                    in_bracket = false;
                }
            } else {
                if c.is_ascii_alphabetic() || c == '\\' {
                    in_escape = false;
                }
            }
        } else if c == '\t' {
            result.push_str("    ");
        } else if c == '\r' || c == '\n' {
            continue;
        } else if c == '\x08' {
            result.pop();
        } else if c.is_control() {
            continue;
        } else {
            result.push(c);
        }
    }
    result
}

pub fn key_event_to_bytes(key: KeyEvent) -> Option<Vec<u8>> {
    let mut bytes = match key.code {
        KeyCode::Char(c) => {
            if key.modifiers.contains(KeyModifiers::CONTROL) {
                let c_lower = c.to_ascii_lowercase();
                if c_lower >= 'a' && c_lower <= 'z' {
                    vec![c_lower as u8 - b'a' + 1]
                } else {
                    match c {
                        '[' => vec![0x1b],
                        '\\' => vec![0x1c],
                        ']' => vec![0x1d],
                        '^' => vec![0x1e],
                        '_' => vec![0x1f],
                        _ => c.to_string().into_bytes(),
                    }
                }
            } else {
                c.to_string().into_bytes()
            }
        }
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Backspace => vec![0x7f],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::Esc => vec![0x1b],
        KeyCode::Up => {
            if key.modifiers.contains(KeyModifiers::CONTROL) {
                b"\x1b[1;5A".to_vec()
            } else if key.modifiers.contains(KeyModifiers::SHIFT) {
                b"\x1b[1;2A".to_vec()
            } else {
                b"\x1b[A".to_vec()
            }
        }
        KeyCode::Down => {
            if key.modifiers.contains(KeyModifiers::CONTROL) {
                b"\x1b[1;5B".to_vec()
            } else if key.modifiers.contains(KeyModifiers::SHIFT) {
                b"\x1b[1;2B".to_vec()
            } else {
                b"\x1b[B".to_vec()
            }
        }
        KeyCode::Right => {
            if key.modifiers.contains(KeyModifiers::CONTROL) {
                b"\x1b[1;5C".to_vec()
            } else if key.modifiers.contains(KeyModifiers::SHIFT) {
                b"\x1b[1;2C".to_vec()
            } else {
                b"\x1b[C".to_vec()
            }
        }
        KeyCode::Left => {
            if key.modifiers.contains(KeyModifiers::CONTROL) {
                b"\x1b[1;5D".to_vec()
            } else if key.modifiers.contains(KeyModifiers::SHIFT) {
                b"\x1b[1;2D".to_vec()
            } else {
                b"\x1b[D".to_vec()
            }
        }
        KeyCode::Home => b"\x1b[H".to_vec(),
        KeyCode::End => b"\x1b[F".to_vec(),
        KeyCode::PageUp => b"\x1b[5~".to_vec(),
        KeyCode::PageDown => b"\x1b[6~".to_vec(),
        KeyCode::Insert => b"\x1b[2~".to_vec(),
        KeyCode::Delete => b"\x1b[3~".to_vec(),
        _ => return None,
    };

    if key.modifiers.contains(KeyModifiers::ALT) {
        bytes.insert(0, 0x1b);
    }

    Some(bytes)
}

pub fn run_ssh(config: &SshConfig) -> Result<(), Box<dyn std::error::Error>> {
    register_session(&config.name);
    let res = run_ssh_internal(config);
    unregister_session();
    res
}

fn run_ssh_internal(config: &SshConfig) -> Result<(), Box<dyn std::error::Error>> {
    println!("Установка TCP соединения с {}:{}...", config.host, config.port);
    let addr = format!("{}:{}", config.host, config.port);
    
    let socket_addr = addr.to_socket_addrs()?
        .next()
        .ok_or("Не удалось разрешить адрес хоста (DNS lookup failed)")?;

    let tcp = TcpStream::connect_timeout(&socket_addr, Duration::from_secs(10))?;
    
    let mut sess = ssh2::Session::new()?;
    sess.set_tcp_stream(tcp);
    sess.handshake()?;
    sess.userauth_password(&config.user, &config.pass)?;

    if !sess.authenticated() {
        return Err("Ошибка аутентификации (неверный логин/пароль)".into());
    }

    let mut channel = sess.channel_session()?;
    
    let mut last_size = crossterm::terminal::size().unwrap_or((80, 24));
    channel.request_pty(
        "xterm-256color",
        None,
        Some((last_size.0 as u32, last_size.1 as u32, 0, 0)),
    )?;
    channel.shell()?;
    
    sess.set_blocking(false);
    enable_raw_mode()?;

    let history_path = get_history_path(&config.name);
    let mut log_file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&history_path)
        .ok();

    if let Some(ref mut f) = log_file {
        let _ = writeln!(f, "\n=== СЕССИЯ НАЧАТА ===\n");
    }

    let mut stdout = io::stdout();
    let mut buf = [0u8; 4096];
    let mut last_resize_check = std::time::Instant::now();

    loop {
        match channel.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                stdout.write_all(&buf[..n])?;
                stdout.flush()?;
                
                if let Some(ref mut f) = log_file {
                    let text = String::from_utf8_lossy(&buf[..n]);
                    let clean = strip_ansi_codes(&text);
                    let _ = f.write_all(clean.as_bytes());
                    let _ = f.flush();
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e.into()),
        }

        // Опрашиваем события ввода из Crossterm Event Queue напрямую в основном потоке сессии
        while event::poll(Duration::from_millis(5))? {
            match event::read()? {
                event::Event::Key(key) => {
                    if key.kind == KeyEventKind::Press || key.kind == KeyEventKind::Repeat {
                        if let Some(bytes) = key_event_to_bytes(key) {
                            let mut written = 0;
                            while written < bytes.len() {
                                match channel.write(&bytes[written..]) {
                                    Ok(0) => break,
                                    Ok(n) => written += n,
                                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                                        thread::sleep(Duration::from_millis(5));
                                    }
                                    Err(e) => return Err(e.into()),
                                }
                            }
                            let _ = channel.flush();
                        }
                    }
                }
                event::Event::Paste(text) => {
                    let bytes = text.into_bytes();
                    let mut written = 0;
                    while written < bytes.len() {
                        match channel.write(&bytes[written..]) {
                            Ok(0) => break,
                            Ok(n) => written += n,
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                                thread::sleep(Duration::from_millis(5));
                            }
                            Err(e) => return Err(e.into()),
                        }
                    }
                    let _ = channel.flush();
                }
                _ => {}
            }
        }

        if last_resize_check.elapsed() >= Duration::from_millis(500) {
            if let Ok(current_size) = crossterm::terminal::size() {
                if current_size != last_size {
                    let _ = channel.request_pty_size(current_size.0 as u32, current_size.1 as u32, None, None);
                    last_size = current_size;
                }
            }
            last_resize_check = std::time::Instant::now();
        }

        thread::sleep(Duration::from_millis(10));
    }

    disable_raw_mode()?;
    println!("\nСессия SSH завершена.");
    Ok(())
}