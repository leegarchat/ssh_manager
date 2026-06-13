use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;
use std::sync::mpsc;
use std::path::{Path, PathBuf}; // Добавлен PathBuf
use std::fs;

use crate::config::SshConfig;

#[derive(Clone)]
pub struct SftpItem {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
}

pub fn get_home_dir(config: &SshConfig) -> Result<String, String> {
    let addr = format!("{}:{}", config.host, config.port);
    let socket_addr = addr.to_socket_addrs()
        .map_err(|e| e.to_string())?
        .next()
        .ok_or_else(|| "DNS lookup failed".to_string())?;
    let tcp = TcpStream::connect_timeout(&socket_addr, Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    let mut sess = ssh2::Session::new().map_err(|e| e.to_string())?;
    sess.set_tcp_stream(tcp);
    sess.handshake().map_err(|e| e.to_string())?;
    sess.userauth_password(&config.user, &config.pass).map_err(|e| e.to_string())?;
    
    let sftp = sess.sftp().map_err(|e| e.to_string())?;
    let resolved = sftp.realpath(Path::new(".")).map_err(|e| e.to_string())?;
    Ok(resolved.to_string_lossy().to_string())
}

pub fn list_dir(config: &SshConfig, remote_path: &str) -> Result<Vec<SftpItem>, String> {
    let addr = format!("{}:{}", config.host, config.port);
    let socket_addr = addr.to_socket_addrs()
        .map_err(|e| e.to_string())?
        .next()
        .ok_or_else(|| "DNS lookup failed".to_string())?;
    let tcp = TcpStream::connect_timeout(&socket_addr, Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    let mut sess = ssh2::Session::new().map_err(|e| e.to_string())?;
    sess.set_tcp_stream(tcp);
    sess.handshake().map_err(|e| e.to_string())?;
    sess.userauth_password(&config.user, &config.pass).map_err(|e| e.to_string())?;
    
    let sftp = sess.sftp().map_err(|e| e.to_string())?;
    let paths = sftp.readdir(Path::new(remote_path)).map_err(|e| e.to_string())?;
    
    let mut items = Vec::new();
    for (path, stat) in paths {
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
        if name == "." || name == ".." {
            continue;
        }
        items.push(SftpItem {
            name,
            is_dir: stat.is_dir(),
            size: stat.size.unwrap_or(0),
        });
    }

    // Сортировка: папки первые, файлы вторые, по алфавиту
    items.sort_by(|a, b| {
        if a.is_dir == b.is_dir {
            a.name.to_lowercase().cmp(&b.name.to_lowercase())
        } else if a.is_dir {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        }
    });
    Ok(items)
}

pub fn download_item(config: &SshConfig, remote_path: &str, local_path: &str, tx: mpsc::Sender<String>) {
    let handle_err = |e: String| {
        let _ = tx.send(format!("Ошибка: {}", e));
    };
    
    let addr = format!("{}:{}", config.host, config.port);
    let socket_addr = match addr.to_socket_addrs().map(|mut i| i.next()) {
        Ok(Some(a)) => a,
        _ => return handle_err("DNS lookup failed".to_string()),
    };
    let tcp = match TcpStream::connect_timeout(&socket_addr, Duration::from_secs(5)) {
        Ok(t) => t,
        Err(e) => return handle_err(e.to_string()),
    };
    let mut sess = match ssh2::Session::new() {
        Ok(s) => s,
        Err(e) => return handle_err(e.to_string()),
    };
    sess.set_tcp_stream(tcp);
    if let Err(e) = sess.handshake() { return handle_err(e.to_string()); }
    if let Err(e) = sess.userauth_password(&config.user, &config.pass) { return handle_err(e.to_string()); }
    let sftp = match sess.sftp() {
        Ok(s) => s,
        Err(e) => return handle_err(e.to_string()),
    };
    
    let _ = tx.send("Начало скачивания...".to_string());
    
    // ИСПРАВЛЕНО (Умный автокомплет файлов):
    let stat = match sftp.stat(Path::new(remote_path)) {
        Ok(s) => s,
        Err(e) => return handle_err(e.to_string()),
    };
    
    let mut final_local = PathBuf::from(local_path);
    if stat.is_file() {
        let is_dir_or_ends_with_slash = local_path.ends_with('/') 
            || local_path.ends_with('\\') 
            || final_local.is_dir();
        if is_dir_or_ends_with_slash {
            if let Some(file_name) = Path::new(remote_path).file_name() {
                final_local = final_local.join(file_name);
            }
        }
    }

    if let Err(e) = download_recursive(&sftp, Path::new(remote_path), &final_local, &tx) {
        handle_err(e);
    } else {
        let _ = tx.send("Успешно скачано!".to_string());
    }
}

fn download_recursive(sftp: &ssh2::Sftp, remote: &Path, local: &Path, tx: &mpsc::Sender<String>) -> Result<(), String> {
    let stat = sftp.stat(remote).map_err(|e| e.to_string())?;
    if stat.is_dir() {
        fs::create_dir_all(local).map_err(|e| e.to_string())?;
        let files = sftp.readdir(remote).map_err(|e| e.to_string())?;
        for (remote_sub, _stat_sub) in files {
            let file_name = remote_sub.file_name().ok_or_else(|| "No filename".to_string())?;
            let name_str = file_name.to_string_lossy().to_string();
            if name_str == "." || name_str == ".." {
                continue;
            }
            let local_sub = local.join(file_name);
            download_recursive(sftp, &remote_sub, &local_sub, tx)?;
        }
    } else {
        let _ = tx.send(format!("Скачивание: {}", remote.display()));
        let mut remote_file = sftp.open(remote).map_err(|e| e.to_string())?;
        let mut local_file = fs::File::create(local).map_err(|e| e.to_string())?;
        let mut buf = [0u8; 16384];
        loop {
            let n = remote_file.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 { break; }
            local_file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn upload_item(config: &SshConfig, local_path: &str, remote_dir: &str, tx: mpsc::Sender<String>) {
    let handle_err = |e: String| {
        let _ = tx.send(format!("Ошибка: {}", e));
    };
    
    let addr = format!("{}:{}", config.host, config.port);
    let socket_addr = match addr.to_socket_addrs().map(|mut i| i.next()) {
        Ok(Some(a)) => a,
        _ => return handle_err("DNS lookup failed".to_string()),
    };
    let tcp = match TcpStream::connect_timeout(&socket_addr, Duration::from_secs(5)) {
        Ok(t) => t,
        Err(e) => return handle_err(e.to_string()),
    };
    let mut sess = match ssh2::Session::new() {
        Ok(s) => s,
        Err(e) => return handle_err(e.to_string()),
    };
    sess.set_tcp_stream(tcp);
    if let Err(e) = sess.handshake() { return handle_err(e.to_string()); }
    if let Err(e) = sess.userauth_password(&config.user, &config.pass) { return handle_err(e.to_string()); }
    let sftp = match sess.sftp() {
        Ok(s) => s,
        Err(e) => return handle_err(e.to_string()),
    };
    
    let _ = tx.send("Начало загрузки...".to_string());
    let local_path_obj = Path::new(local_path);
    let remote_dest = Path::new(remote_dir).join(local_path_obj.file_name().unwrap_or_default());
    if let Err(e) = upload_recursive(&sftp, local_path_obj, &remote_dest, &tx) {
        handle_err(e);
    } else {
        let _ = tx.send("Успешно загружено!".to_string());
    }
}

fn upload_recursive(sftp: &ssh2::Sftp, local: &Path, remote: &Path, tx: &mpsc::Sender<String>) -> Result<(), String> {
    if local.is_dir() {
        let _ = sftp.mkdir(remote, 0o755); 
        for entry in fs::read_dir(local).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let local_sub = entry.path();
            let remote_sub = remote.join(local_sub.file_name().unwrap());
            upload_recursive(sftp, &local_sub, &remote_sub, tx)?;
        }
    } else {
        let _ = tx.send(format!("Загрузка: {}", local.display()));
        let mut local_file = fs::File::open(local).map_err(|e| e.to_string())?;
        let mut remote_file = sftp.create(remote).map_err(|e| e.to_string())?;
        let mut buf = [0u8; 16384];
        loop {
            let n = local_file.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 { break; }
            remote_file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}