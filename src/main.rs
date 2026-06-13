mod config;
mod ssh;
mod ui;
mod sftp;

use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, EnableMouseCapture, DisableMouseCapture, MouseButton, MouseEventKind, KeyModifiers},
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
    cursor::{Show, Hide},
    execute,
};
use ratatui::prelude::*;
use std::fs::File;
use std::io::{self, Read};
use std::time::Duration;
use std::collections::HashSet;

use config::{get_config_path, get_history_path, get_clipboard, SshConfig};
use ssh::{clean_history_line, open_history_file, run_ssh};
use ui::draw_ui;

#[derive(PartialEq, Eq, Clone)]
pub enum Mode {
    List,
    Edit(InputField),
    HistoryViewer,
    SftpFileManager,
    SftpPrompt(SftpPromptType),
    LocalExplorer(SftpPromptType), // Режим локального проводника
    SftpGoTo,                      // Режим ручного ввода пути SFTP
    LocalGoTo(SftpPromptType),     // Режим ручного ввода локального пути
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SftpPromptType {
    Pull,
    Push,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum InputField {
    Name,
    Host,
    Port,
    User,
    Pass,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Size,
    Type,
}

#[derive(Clone, PartialEq, Eq)]
pub struct LocalItem {
    pub name: String,
    pub is_dir: bool,
}

pub struct App {
    pub connections: Vec<SshConfig>,
    pub selected_index: usize,
    pub mode: Mode,
    pub edit_buf: SshConfig,
    pub history_lines: Vec<String>,
    pub history_scroll_offset: usize,
    pub history_search_query: String,
    pub is_history_searching: bool,
    
    // SFTP Состояние
    pub sftp_cwd: String,
    pub sftp_items: Vec<sftp::SftpItem>,
    pub sftp_selected_index: usize,
    pub sftp_scroll_offset: usize,
    pub sftp_prompt_input: String,
    pub sftp_status: String,
    pub sftp_rx: Option<std::sync::mpsc::Receiver<String>>,
    
    // Локальный Проводник Состояние
    pub local_cwd: std::path::PathBuf,
    pub local_items: Vec<LocalItem>,
    pub local_selected_index: usize,
    pub local_scroll_offset: usize,

    // Переменные для динамического расчета высоты вьюпорта
    pub history_visible_lines: usize,
    pub sftp_visible_lines: usize,

    // Новые функции: Мульти-выбор и Сортировка
    pub sftp_marked: HashSet<String>,
    pub local_marked: HashSet<String>,
    pub sftp_sort_by: SortBy,
    pub local_sort_by: SortBy,
}

impl App {
    pub fn load() -> Self {
        let path = get_config_path();
        let connections = if path.exists() {
            let file = File::open(path).unwrap();
            serde_json::from_reader(file).unwrap_or_default()
        } else {
            Vec::new()
        };
        Self {
            connections,
            selected_index: 0,
            mode: Mode::List,
            edit_buf: SshConfig::default(),
            history_lines: Vec::new(),
            history_scroll_offset: 0,
            history_search_query: String::new(),
            is_history_searching: false,
            sftp_cwd: "/".to_string(),
            sftp_items: Vec::new(),
            sftp_selected_index: 0,
            sftp_scroll_offset: 0,
            sftp_prompt_input: String::new(),
            sftp_status: String::new(),
            sftp_rx: None,
            local_cwd: std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
            local_items: Vec::new(),
            local_selected_index: 0,
            local_scroll_offset: 0,
            history_visible_lines: 20,
            sftp_visible_lines: 15,
            sftp_marked: HashSet::new(),
            local_marked: HashSet::new(),
            sftp_sort_by: SortBy::Name,
            local_sort_by: SortBy::Name,
        }
    }

    pub fn save(&self) {
        let path = get_config_path();
        let file = File::create(path).unwrap();
        serde_json::to_writer_pretty(file, &self.connections).unwrap();
    }

    pub fn load_history_for_selected(&mut self) {
        if self.connections.is_empty() {
            self.history_lines = vec!["История сессий пуста.".to_string()];
            return;
        }
        let name = &self.connections[self.selected_index].name;
        let path = get_history_path(name);
        self.history_lines = if path.exists() {
            if let Ok(mut file) = File::open(path) {
                let mut contents = String::new();
                if file.read_to_string(&mut contents).is_ok() {
                    contents.lines().map(|s| clean_history_line(s)).collect()
                } else {
                    vec!["Ошибка чтения файла истории.".to_string()]
                }
            } else {
                vec!["Не удалось открыть файл истории.".to_string()]
            }
        } else {
            vec!["История сессий пуста. Подключитесь к серверу для начала логирования.".to_string()]
        };
        self.history_scroll_offset = 0;
    }

    // Загрузка директории через SFTP с учетом сортировки и добавлением ".."
    pub fn load_sftp_list_current(&mut self) {
        if self.connections.is_empty() { return; }
        let config = self.connections[self.selected_index].clone();
        let cwd = self.sftp_cwd.clone();
        self.sftp_status = "Получение списка файлов...".to_string();
        match sftp::list_dir(&config, &cwd) {
            Ok(mut items) => {
                // Применение выбранной сортировки
                match self.sftp_sort_by {
                    SortBy::Name => {
                        items.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                    }
                    SortBy::Size => {
                        items.sort_by(|a, b| b.size.cmp(&a.size));
                    }
                    SortBy::Type => {
                        items.sort_by(|a, b| {
                            if a.is_dir == b.is_dir {
                                a.name.to_lowercase().cmp(&b.name.to_lowercase())
                            } else if a.is_dir {
                                std::cmp::Ordering::Less
                            } else {
                                std::cmp::Ordering::Greater
                            }
                        });
                    }
                }
                // ФУНКЦИЯ 4: Виртуальный элемент ".." в самом верху списка файлов
                if self.sftp_cwd != "/" {
                    items.insert(0, sftp::SftpItem {
                        name: "..".to_string(),
                        is_dir: true,
                        size: 0,
                    });
                }
                self.sftp_items = items;
                self.sftp_selected_index = 0;
                self.sftp_scroll_offset = 0;
                self.sftp_status = "Список файлов обновлен.".to_string();
            }
            Err(e) => {
                self.sftp_items = Vec::new();
                self.sftp_status = format!("Ошибка: {}", e);
            }
        }
    }

    // Загрузка локальной директории ПК с учетом сортировки и добавлением ".."
    pub fn load_local_list(&mut self) {
        let mut items = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&self.local_cwd) {
            for entry in entries {
                if let Ok(entry) = entry {
                    let file_type = entry.file_type();
                    let is_dir = file_type.map(|t| t.is_dir()).unwrap_or(false);
                    items.push(LocalItem {
                        name: entry.file_name().to_string_lossy().to_string(),
                        is_dir,
                    });
                }
            }
        }
        // Применение локальной сортировки
        match self.local_sort_by {
            SortBy::Name | SortBy::Size => {
                items.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            }
            SortBy::Type => {
                items.sort_by(|a, b| {
                    if a.is_dir == b.is_dir {
                        a.name.to_lowercase().cmp(&b.name.to_lowercase())
                    } else if a.is_dir {
                        std::cmp::Ordering::Less
                    } else {
                        std::cmp::Ordering::Greater
                    }
                });
            }
        }
        // ФУНКЦИЯ 4: Виртуальный элемент ".." в самом верху локального проводника
        if self.local_cwd.parent().is_some() {
            items.insert(0, LocalItem {
                name: "..".to_string(),
                is_dir: true,
            });
        }
        self.local_items = items;
        self.local_selected_index = 0;
        self.local_scroll_offset = 0;
    }

    // ИСПРАВЛЕНО (E0599): Метод filter_history сделан публичным для доступа во всех модулях
    pub fn filter_history(&mut self) {
        self.load_history_for_selected();
        if !self.history_search_query.is_empty() {
            let query = self.history_search_query.to_lowercase();
            self.history_lines.retain(|line| line.to_lowercase().contains(&query));
        }
        self.history_scroll_offset = 0;
    }
}

// Интеллектуальное управление прокруткой с поддержкой модификаторов Shift и Ctrl
fn handle_history_scroll(app: &mut App, direction_up: bool, modifiers: KeyModifiers) {
    let step = if modifiers.contains(KeyModifiers::SHIFT | KeyModifiers::CONTROL) {
        if direction_up {
            app.history_scroll_offset = 0;
            return;
        } else {
            let max_offset = app.history_lines.len().saturating_sub(app.history_visible_lines);
            app.history_scroll_offset = max_offset;
            return;
        }
    } else if modifiers.contains(KeyModifiers::CONTROL) {
        10
    } else if modifiers.contains(KeyModifiers::SHIFT) {
        2
    } else {
        1
    };

    if direction_up {
        app.history_scroll_offset = app.history_scroll_offset.saturating_sub(step);
    } else {
        if !app.history_lines.is_empty() {
            // Ограничение скролла, чтобы внизу не оставалось пустого пространства
            let max_offset = app.history_lines.len().saturating_sub(app.history_visible_lines);
            app.history_scroll_offset = std::cmp::min(app.history_scroll_offset + step, max_offset);
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture, Hide)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::load();

    loop {
        terminal.draw(|f| draw_ui(f, &mut app))?;

        // Проверяем статус фоновых SFTP потоков без конфликтов заимствования
        let mut sftp_messages = Vec::new();
        if let Some(ref rx) = app.sftp_rx {
            while let Ok(msg) = rx.try_recv() {
                sftp_messages.push(msg);
            }
        }
        
        // Обрабатываем сообщения, когда неизменяемое заимствование app.sftp_rx уже завершилось
        for msg in sftp_messages {
            app.sftp_status = msg.clone();
            if msg == "Успешно загружено!" || msg == "Все выбранные файлы обработаны!" {
                app.load_sftp_list_current();
            }
        }

        // Уменьшено время опроса для мгновенного отображения статуса закачки в UI
        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(key) => {
                    if key.kind != KeyEventKind::Press { continue; }

                    // Клонируем режим, чтобы избежать конфликтов множественного заимствования структуры 'app'
                    let current_mode = app.mode.clone();
                    match current_mode {
                        Mode::List => match key.code {
                            KeyCode::Char('q') | KeyCode::Char('й') | KeyCode::Char('Й') => break,
                            KeyCode::Up => {
                                if !app.connections.is_empty() && app.selected_index > 0 {
                                    app.selected_index -= 1;
                                }
                            }
                            KeyCode::Down => {
                                if !app.connections.is_empty() && app.selected_index < app.connections.len() - 1 {
                                    app.selected_index += 1;
                                }
                            }
                            KeyCode::Char('a') | KeyCode::Char('ф') | KeyCode::Char('Ф') => {
                                app.edit_buf = SshConfig::make_new();
                                app.mode = Mode::Edit(InputField::Name);
                            }
                            KeyCode::Char('e') | KeyCode::Char('у') | KeyCode::Char('У') => {
                                if !app.connections.is_empty() {
                                    app.edit_buf = app.connections[app.selected_index].clone();
                                    app.mode = Mode::Edit(InputField::Name);
                                }
                            }
                            KeyCode::Char('d') | KeyCode::Char('в') | KeyCode::Char('В') => {
                                if !app.connections.is_empty() {
                                    app.connections.remove(app.selected_index);
                                    if app.selected_index > 0 { app.selected_index -= 1; }
                                    app.save();
                                }
                            }
                            KeyCode::Char('h') | KeyCode::Char('р') | KeyCode::Char('Р') => {
                                if !app.connections.is_empty() {
                                    app.is_history_searching = false;
                                    app.history_search_query.clear();
                                    app.load_history_for_selected();
                                    app.mode = Mode::HistoryViewer;
                                }
                            }
                            // Вход в режим SFTP Файлового Менеджера (RU: а / А)
                            KeyCode::Char('f') | KeyCode::Char('а') | KeyCode::Char('А') => {
                                if !app.connections.is_empty() {
                                    let config = app.connections[app.selected_index].clone();
                                    app.sftp_status = "Подключение к SFTP...".to_string();
                                    app.sftp_items = Vec::new();
                                    app.sftp_marked.clear();
                                    
                                    app.sftp_cwd = sftp::get_home_dir(&config).unwrap_or_else(|_| "/".to_string());
                                    app.load_sftp_list_current();
                                    app.mode = Mode::SftpFileManager;
                                }
                            }
                            KeyCode::Enter => {
                                if !app.connections.is_empty() {
                                    let config = app.connections[app.selected_index].clone();
                                    execute!(io::stdout(), LeaveAlternateScreen, DisableMouseCapture, Show)?;
                                    disable_raw_mode()?;

                                    if let Err(e) = run_ssh(&config) {
                                        println!("\n\x1b[31mОшибка SSH:\x1b[0m {}", e);
                                        println!("Нажмите Enter для возврата...");
                                        let mut buf = [0; 1];
                                        let _ = io::stdin().read(&mut buf);
                                    }

                                    enable_raw_mode()?;
                                    execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture, Hide)?;
                                    terminal.clear()?;
                                }
                            }
                            _ => {}
                        },
                        Mode::Edit(field) => {
                            // Проверка на горячую комбинацию Ctrl+V / Ctrl+Shift+V / Ctrl+м / Ctrl+М (русская)
                            let is_paste = (key.code == KeyCode::Char('v') || key.code == KeyCode::Char('V') ||
                                            key.code == KeyCode::Char('м') || key.code == KeyCode::Char('М')) 
                                            && key.modifiers.contains(KeyModifiers::CONTROL);
                            
                            // Сохранение из любого поля ввода
                            let is_save = (key.code == KeyCode::Char('s') || key.code == KeyCode::Char('S') ||
                                           key.code == KeyCode::Char('ы') || key.code == KeyCode::Char('Ы'))
                                           && key.modifiers.contains(KeyModifiers::CONTROL);

                            if is_paste {
                                if let Some(clip) = get_clipboard() {
                                    match field {
                                        InputField::Name => app.edit_buf.name.push_str(&clip),
                                        InputField::Host => app.edit_buf.host.push_str(&clip),
                                        InputField::Port => app.edit_buf.port.push_str(&clip),
                                        InputField::User => app.edit_buf.user.push_str(&clip),
                                        InputField::Pass => app.edit_buf.pass.push_str(&clip),
                                    }
                                }
                            } else if is_save {
                                if let Some(pos) = app.connections.iter().position(|c| c.name == app.edit_buf.name) {
                                    app.connections[pos] = app.edit_buf.clone();
                                } else {
                                    app.connections.push(app.edit_buf.clone());
                                    app.selected_index = app.connections.len() - 1;
                                }
                                app.save();
                                app.mode = Mode::List;
                            } else {
                                match key.code {
                                    KeyCode::Esc => app.mode = Mode::List,
                                    // Переключение по полям через Up/Down (произвольное выполнение)
                                    KeyCode::Up => {
                                        match field {
                                            InputField::Name => app.mode = Mode::Edit(InputField::Pass),
                                            InputField::Host => app.mode = Mode::Edit(InputField::Name),
                                            InputField::Port => app.mode = Mode::Edit(InputField::Host),
                                            InputField::User => app.mode = Mode::Edit(InputField::Port),
                                            InputField::Pass => app.mode = Mode::Edit(InputField::User),
                                        }
                                    }
                                    KeyCode::Down => {
                                        match field {
                                            InputField::Name => app.mode = Mode::Edit(InputField::Host),
                                            InputField::Host => app.mode = Mode::Edit(InputField::Port),
                                            InputField::Port => app.mode = Mode::Edit(InputField::User),
                                            InputField::User => app.mode = Mode::Edit(InputField::Pass),
                                            InputField::Pass => app.mode = Mode::Edit(InputField::Name),
                                        }
                                    }
                                    KeyCode::Tab | KeyCode::Enter => {
                                        match field {
                                            InputField::Name => app.mode = Mode::Edit(InputField::Host),
                                            InputField::Host => app.mode = Mode::Edit(InputField::Port),
                                            InputField::Port => app.mode = Mode::Edit(InputField::User),
                                            InputField::User => app.mode = Mode::Edit(InputField::Pass),
                                            InputField::Pass => {
                                                if let Some(pos) = app.connections.iter().position(|c| c.name == app.edit_buf.name) {
                                                    app.connections[pos] = app.edit_buf.clone();
                                                } else {
                                                    app.connections.push(app.edit_buf.clone());
                                                    app.selected_index = app.connections.len() - 1;
                                                }
                                                app.save();
                                                app.mode = Mode::List;
                                            }
                                        }
                                    }
                                    KeyCode::Char(c) => {
                                        // БЕЗОПАСНЫЙ ГВАРД 6: Игнорируем меню-команды в фокусе ввода
                                        if !key.modifiers.contains(KeyModifiers::CONTROL) && !key.modifiers.contains(KeyModifiers::ALT) {
                                            match field {
                                                InputField::Name => app.edit_buf.name.push(c),
                                                InputField::Host => app.edit_buf.host.push(c),
                                                InputField::Port => app.edit_buf.port.push(c),
                                                InputField::User => app.edit_buf.user.push(c),
                                                InputField::Pass => app.edit_buf.pass.push(c),
                                            }
                                        }
                                    }
                                    KeyCode::Backspace => match field {
                                        InputField::Name => { app.edit_buf.name.pop(); }
                                        InputField::Host => { app.edit_buf.host.pop(); }
                                        InputField::Port => { app.edit_buf.port.pop(); }
                                        InputField::User => { app.edit_buf.user.pop(); }
                                        InputField::Pass => { app.edit_buf.pass.pop(); }
                                    },
                                    _ => {}
                                }
                            }
                        },
                        Mode::HistoryViewer => {
                            if app.is_history_searching {
                                match key.code {
                                    KeyCode::Esc => {
                                        app.is_history_searching = false;
                                        app.history_search_query.clear();
                                        app.load_history_for_selected();
                                    }
                                    KeyCode::Enter => {
                                        app.is_history_searching = false;
                                    }
                                    KeyCode::Char(c) => {
                                        app.history_search_query.push(c);
                                        app.filter_history();
                                    }
                                    KeyCode::Backspace => {
                                        app.history_search_query.pop();
                                        app.filter_history();
                                    }
                                    _ => {}
                                }
                            } else {
                                match key.code {
                                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('й') | KeyCode::Char('Й') => {
                                        app.mode = Mode::List;
                                    }
                                    KeyCode::Up => {
                                        handle_history_scroll(&mut app, true, key.modifiers);
                                    }
                                    KeyCode::Down => {
                                        handle_history_scroll(&mut app, false, key.modifiers);
                                    }
                                    KeyCode::Char('/') | KeyCode::Char('.') | KeyCode::Char(',') | KeyCode::Char('ю') | KeyCode::Char('б') => {
                                        app.is_history_searching = true;
                                        app.history_search_query.clear();
                                    }
                                    KeyCode::Char('o') | KeyCode::Char('щ') | KeyCode::Char('Щ') => {
                                        if !app.connections.is_empty() {
                                            let name = &app.connections[app.selected_index].name;
                                            let _ = open_history_file(name);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Mode::SftpFileManager => {
                            // ФУНКЦИЯ 5: Изменение сортировки с клавиатуры (Ctrl+T)
                            let is_sort_cycle = (key.code == KeyCode::Char('t') || key.code == KeyCode::Char('T') ||
                                                 key.code == KeyCode::Char('е') || key.code == KeyCode::Char('Е'))
                                                 && key.modifiers.contains(KeyModifiers::CONTROL);
                            
                            if is_sort_cycle {
                                app.sftp_sort_by = match app.sftp_sort_by {
                                    SortBy::Name => SortBy::Size,
                                    SortBy::Size => SortBy::Type,
                                    SortBy::Type => SortBy::Name,
                                };
                                app.load_sftp_list_current();
                            } else {
                                match key.code {
                                    KeyCode::Esc => app.mode = Mode::List,
                                    KeyCode::Up => {
                                        if !app.sftp_items.is_empty() && app.sftp_selected_index > 0 {
                                            app.sftp_selected_index -= 1;
                                        }
                                    }
                                    KeyCode::Down => {
                                        if !app.sftp_items.is_empty() && app.sftp_selected_index < app.sftp_items.len() - 1 {
                                            app.sftp_selected_index += 1;
                                        }
                                    }
                                    // Мульти-выбор Space
                                    KeyCode::Char(' ') => {
                                        if !app.sftp_items.is_empty() {
                                            let selected_name = app.sftp_items[app.sftp_selected_index].name.clone();
                                            if selected_name != ".." {
                                                if app.sftp_marked.contains(&selected_name) {
                                                    app.sftp_marked.remove(&selected_name);
                                                } else {
                                                    app.sftp_marked.insert(selected_name);
                                                }
                                            }
                                        }
                                    }
                                    KeyCode::Char('g') | KeyCode::Char('G') | KeyCode::Char('п') | KeyCode::Char('П') => {
                                        app.sftp_prompt_input = app.sftp_cwd.clone();
                                        app.mode = Mode::SftpGoTo;
                                    }
                                    KeyCode::Enter => {
                                        if !app.sftp_items.is_empty() {
                                            let selected = app.sftp_items[app.sftp_selected_index].clone();
                                            if selected.name == ".." {
                                                // Виртуальный переход наверх по списку файлов (ФУНКЦИЯ 4)
                                                if app.sftp_cwd != "/" {
                                                    let mut parts: Vec<&str> = app.sftp_cwd.split('/').collect();
                                                    parts.pop();
                                                    let mut parent = parts.join("/");
                                                    if parent.is_empty() { parent = "/".to_string(); }
                                                    app.sftp_cwd = parent;
                                                    app.sftp_marked.clear();
                                                    app.load_sftp_list_current();
                                                }
                                            } else if selected.is_dir {
                                                let new_cwd = if app.sftp_cwd == "/" {
                                                    format!("/{}", selected.name)
                                                } else {
                                                    format!("{}/{}", app.sftp_cwd, selected.name)
                                                };
                                                app.sftp_cwd = new_cwd;
                                                app.sftp_marked.clear();
                                                app.load_sftp_list_current();
                                            }
                                        }
                                    }
                                    KeyCode::Backspace | KeyCode::Char('u') | KeyCode::Char('г') | KeyCode::Char('Г') => {
                                        if app.sftp_cwd != "/" {
                                            let mut parts: Vec<&str> = app.sftp_cwd.split('/').collect();
                                            parts.pop();
                                            let mut parent = parts.join("/");
                                            if parent.is_empty() { parent = "/".to_string(); }
                                            app.sftp_cwd = parent;
                                            app.sftp_marked.clear();
                                            app.load_sftp_list_current();
                                        }
                                    }
                                    // Запуск Pull (скачивание) строго на 'p' / 'P'
                                    KeyCode::Char('p') | KeyCode::Char('з') | KeyCode::Char('P') | KeyCode::Char('З') => {
                                        if !app.sftp_items.is_empty() {
                                            app.sftp_prompt_input = String::new();
                                            app.mode = Mode::SftpPrompt(SftpPromptType::Pull);
                                        }
                                    }
                                    // Запуск Push (загрузка) строго на 'd' / 'D'
                                    KeyCode::Char('d') | KeyCode::Char('в') | KeyCode::Char('D') | KeyCode::Char('В') => {
                                        app.sftp_prompt_input = String::new();
                                        app.mode = Mode::SftpPrompt(SftpPromptType::Push);
                                    }
                                    // Обновить список файлов
                                    KeyCode::Char('r') | KeyCode::Char('к') | KeyCode::Char('К') => {
                                        app.load_sftp_list_current();
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Mode::SftpPrompt(prompt_type) => {
                            // Проверка на горячую комбинацию Ctrl+V / Ctrl+Shift+V / Ctrl+м / Ctrl+М (русская)
                            let is_paste = (key.code == KeyCode::Char('v') || key.code == KeyCode::Char('V') ||
                                            key.code == KeyCode::Char('м') || key.code == KeyCode::Char('М')) 
                                            && key.modifiers.contains(KeyModifiers::CONTROL);

                            // Запуск локального проводника ПК на Tab или Ctrl+O
                            let is_explorer_trigger = key.code == KeyCode::Tab ||
                                                      ((key.code == KeyCode::Char('o') || key.code == KeyCode::Char('O') ||
                                                        key.code == KeyCode::Char('щ') || key.code == KeyCode::Char('Щ'))
                                                       && key.modifiers.contains(KeyModifiers::CONTROL));
                            
                            if is_paste {
                                if let Some(clip) = get_clipboard() {
                                    app.sftp_prompt_input.push_str(&clip);
                                }
                            } else if is_explorer_trigger {
                                app.load_local_list();
                                app.mode = Mode::LocalExplorer(prompt_type);
                            } else {
                                match key.code {
                                    KeyCode::Esc => app.mode = Mode::SftpFileManager,
                                    KeyCode::Enter => {
                                        let config = app.connections[app.selected_index].clone();
                                        let prompt_input = app.sftp_prompt_input.clone();
                                        let cwd = app.sftp_cwd.clone();
                                        
                                        let (tx, rx) = std::sync::mpsc::channel();
                                        app.sftp_rx = Some(rx);
                                        app.sftp_status = "Инициализация фоновой задачи...".to_string();
                                        
                                        match prompt_type {
                                            SftpPromptType::Pull => {
                                                // ФУНКЦИЯ 2: Работа с группой выделенных файлов при Pull
                                                if !app.sftp_marked.is_empty() {
                                                    let marked_items: Vec<String> = app.sftp_marked.iter().cloned().collect();
                                                    std::thread::spawn(move || {
                                                        for (idx, item_name) in marked_items.iter().enumerate() {
                                                            let remote_path = if cwd == "/" {
                                                                format!("/{}", item_name)
                                                            } else {
                                                                format!("{}/{}", cwd, item_name)
                                                            };
                                                            let _ = tx.send(format!("[{}/{}] Скачивание: {}", idx + 1, marked_items.len(), item_name));
                                                            
                                                            let (sub_tx, sub_rx) = std::sync::mpsc::channel();
                                                            let config_clone = config.clone();
                                                            let remote_path_clone = remote_path.clone();
                                                            let prompt_input_clone = prompt_input.clone();
                                                            
                                                            std::thread::spawn(move || {
                                                                sftp::download_item(&config_clone, &remote_path_clone, &prompt_input_clone, sub_tx);
                                                            });
                                                            
                                                            while let Ok(msg) = sub_rx.recv() {
                                                                let _ = tx.send(format!("[{}/{}] {}", idx + 1, marked_items.len(), msg));
                                                                if msg == "Успешно скачано!" || msg.starts_with("Ошибка:") {
                                                                    break;
                                                                }
                                                            }
                                                        }
                                                        let _ = tx.send("Все выбранные файлы обработаны!".to_string());
                                                    });
                                                } else if !app.sftp_items.is_empty() {
                                                    let selected = app.sftp_items[app.sftp_selected_index].clone();
                                                    let remote_path = if cwd == "/" {
                                                        format!("/{}", selected.name)
                                                    } else {
                                                        format!("{}/{}", cwd, selected.name)
                                                    };
                                                    std::thread::spawn(move || {
                                                        sftp::download_item(&config, &remote_path, &prompt_input, tx);
                                                    });
                                                }
                                            }
                                            SftpPromptType::Push => {
                                                // ФУНКЦИЯ 2: Работа с группой выделенных файлов при Push
                                                if !app.local_marked.is_empty() {
                                                    let marked_items: Vec<String> = app.local_marked.iter().cloned().collect();
                                                    let local_cwd = app.local_cwd.clone();
                                                    std::thread::spawn(move || {
                                                        for (idx, item_name) in marked_items.iter().enumerate() {
                                                            let local_path = local_cwd.join(&item_name).to_string_lossy().to_string();
                                                            let _ = tx.send(format!("[{}/{}] Загрузка: {}", idx + 1, marked_items.len(), item_name));
                                                            
                                                            let (sub_tx, sub_rx) = std::sync::mpsc::channel();
                                                            let config_clone = config.clone();
                                                            let cwd_clone = cwd.clone();
                                                            
                                                            std::thread::spawn(move || {
                                                                sftp::upload_item(&config_clone, &local_path, &cwd_clone, sub_tx);
                                                            });
                                                            
                                                            while let Ok(msg) = sub_rx.recv() {
                                                                let _ = tx.send(format!("[{}/{}] {}", idx + 1, marked_items.len(), msg));
                                                                if msg == "Успешно загружено!" || msg.starts_with("Ошибка:") {
                                                                    break;
                                                                }
                                                            }
                                                        }
                                                        let _ = tx.send("Все выбранные файлы обработаны!".to_string());
                                                    });
                                                } else {
                                                    std::thread::spawn(move || {
                                                        sftp::upload_item(&config, &prompt_input, &cwd, tx);
                                                    });
                                                }
                                            }
                                        }
                                        app.mode = Mode::SftpFileManager;
                                    }
                                    KeyCode::Char(c) => {
                                        // БЕЗОПАСНЫЙ ГВАРД 6: Блокируем буквенные горячие клавиши в фокусе
                                        if !key.modifiers.contains(KeyModifiers::CONTROL) && !key.modifiers.contains(KeyModifiers::ALT) {
                                            app.sftp_prompt_input.push(c);
                                        }
                                    }
                                    KeyCode::Backspace => { app.sftp_prompt_input.pop(); }
                                    _ => {}
                                }
                            }
                        }
                        Mode::LocalExplorer(prompt_type) => match key.code {
                            KeyCode::Esc => app.mode = Mode::SftpPrompt(prompt_type),
                            KeyCode::Up => {
                                if app.local_selected_index > 0 {
                                    app.local_selected_index -= 1;
                                }
                            }
                            KeyCode::Down => {
                                if !app.local_items.is_empty() && app.local_selected_index < app.local_items.len() - 1 {
                                    app.local_selected_index += 1;
                                }
                            }
                            // Мульти-выбор Space
                            KeyCode::Char(' ') => {
                                if !app.local_items.is_empty() {
                                    let selected_name = app.local_items[app.local_selected_index].name.clone();
                                    if selected_name != ".." {
                                        if app.local_marked.contains(&selected_name) {
                                            app.local_marked.remove(&selected_name);
                                        } else {
                                            app.local_marked.insert(selected_name);
                                        }
                                    }
                                }
                            }
                            KeyCode::Char('g') | KeyCode::Char('G') | KeyCode::Char('п') | KeyCode::Char('П') => {
                                app.sftp_prompt_input = app.local_cwd.to_string_lossy().to_string();
                                app.mode = Mode::LocalGoTo(prompt_type);
                            }
                            KeyCode::Enter => {
                                if !app.local_items.is_empty() {
                                    let selected = app.local_items[app.local_selected_index].clone();
                                    if selected.name == ".." {
                                        // Виртуальный переход наверх по списку файлов (ФУНКЦИЯ 4)
                                        if let Some(parent) = app.local_cwd.parent() {
                                            app.local_cwd = parent.to_path_buf();
                                            app.local_marked.clear();
                                            app.load_local_list();
                                        }
                                    } else if selected.is_dir {
                                        app.local_cwd = app.local_cwd.join(selected.name);
                                        app.local_marked.clear();
                                        app.load_local_list();
                                    }
                                }
                            }
                            KeyCode::Backspace | KeyCode::Char('u') | KeyCode::Char('г') | KeyCode::Char('Г') => {
                                if let Some(parent) = app.local_cwd.parent() {
                                    app.local_cwd = parent.to_path_buf();
                                    app.local_marked.clear();
                                    app.load_local_list();
                                }
                            }
                            KeyCode::Tab | KeyCode::F(2) => {
                                if !app.local_items.is_empty() {
                                    let selected = app.local_items[app.local_selected_index].clone();
                                    let full_path = app.local_cwd.join(selected.name);
                                    app.sftp_prompt_input = full_path.to_string_lossy().to_string();
                                } else {
                                    app.sftp_prompt_input = app.local_cwd.to_string_lossy().to_string();
                                }
                                app.mode = Mode::SftpPrompt(prompt_type);
                            }
                            _ => {}
                        }
                        Mode::SftpGoTo => {
                            let is_paste = (key.code == KeyCode::Char('v') || key.code == KeyCode::Char('V') ||
                                            key.code == KeyCode::Char('м') || key.code == KeyCode::Char('М')) 
                                            && key.modifiers.contains(KeyModifiers::CONTROL);
                            if is_paste {
                                if let Some(clip) = get_clipboard() {
                                    app.sftp_prompt_input.push_str(&clip);
                                }
                            } else {
                                match key.code {
                                    KeyCode::Esc => {
                                        app.mode = Mode::SftpFileManager;
                                    }
                                    KeyCode::Enter => {
                                        app.sftp_cwd = app.sftp_prompt_input.clone();
                                        app.load_sftp_list_current();
                                        app.sftp_marked.clear();
                                        app.mode = Mode::SftpFileManager;
                                    }
                                    KeyCode::Char(c) => {
                                        if !key.modifiers.contains(KeyModifiers::CONTROL) && !key.modifiers.contains(KeyModifiers::ALT) {
                                            app.sftp_prompt_input.push(c);
                                        }
                                    }
                                    KeyCode::Backspace => {
                                        app.sftp_prompt_input.pop();
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Mode::LocalGoTo(prompt_type) => {
                            let is_paste = (key.code == KeyCode::Char('v') || key.code == KeyCode::Char('V') ||
                                            key.code == KeyCode::Char('м') || key.code == KeyCode::Char('М')) 
                                            && key.modifiers.contains(KeyModifiers::CONTROL);
                            if is_paste {
                                if let Some(clip) = get_clipboard() {
                                    app.sftp_prompt_input.push_str(&clip);
                                }
                            } else {
                                match key.code {
                                    KeyCode::Esc => {
                                        app.mode = Mode::LocalExplorer(prompt_type);
                                    }
                                    KeyCode::Enter => {
                                        let new_path = std::path::PathBuf::from(&app.sftp_prompt_input);
                                        if new_path.exists() && new_path.is_dir() {
                                            app.local_cwd = new_path;
                                            app.load_local_list();
                                            app.local_marked.clear();
                                            app.mode = Mode::LocalExplorer(prompt_type);
                                        } else {
                                            app.sftp_status = "Ошибка: Путь не существует или не является директорией!".to_string();
                                        }
                                    }
                                    KeyCode::Char(c) => {
                                        if !key.modifiers.contains(KeyModifiers::CONTROL) && !key.modifiers.contains(KeyModifiers::ALT) {
                                            app.sftp_prompt_input.push(c);
                                        }
                                    }
                                    KeyCode::Backspace => {
                                        app.sftp_prompt_input.pop();
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                }
                Event::Paste(text) => {
                    let current_mode = app.mode.clone();
                    match current_mode {
                        Mode::Edit(field) => {
                            match field {
                                InputField::Name => app.edit_buf.name.push_str(&text),
                                InputField::Host => app.edit_buf.host.push_str(&text),
                                InputField::Port => app.edit_buf.port.push_str(&text),
                                InputField::User => app.edit_buf.user.push_str(&text),
                                InputField::Pass => app.edit_buf.pass.push_str(&text),
                            }
                        }
                        Mode::SftpPrompt(_) | Mode::SftpGoTo | Mode::LocalGoTo(_) => {
                            app.sftp_prompt_input.push_str(&text);
                        }
                        _ => {}
                    }
                }
                Event::Mouse(mouse_event) => {
                    let col = mouse_event.column;
                    let row = mouse_event.row;
                    let size = terminal.size()?;
                    let left_panel_width = (size.width as f32 * 0.3) as u16;

                    match mouse_event.kind {
                        MouseEventKind::ScrollUp => {
                            if app.mode == Mode::HistoryViewer && col >= left_panel_width {
                                handle_history_scroll(&mut app, true, mouse_event.modifiers);
                            } else if app.mode == Mode::SftpFileManager && col >= left_panel_width {
                                if app.sftp_selected_index > 0 {
                                    app.sftp_selected_index -= 1;
                                }
                            } else if let Mode::LocalExplorer(_) = app.mode {
                                if col >= left_panel_width && app.local_selected_index > 0 {
                                    app.local_selected_index -= 1;
                                }
                            }
                        }
                        MouseEventKind::ScrollDown => {
                            if app.mode == Mode::HistoryViewer && col >= left_panel_width {
                                handle_history_scroll(&mut app, false, mouse_event.modifiers);
                            } else if app.mode == Mode::SftpFileManager && col >= left_panel_width {
                                if !app.sftp_items.is_empty() && app.sftp_selected_index < app.sftp_items.len() - 1 {
                                    app.sftp_selected_index += 1;
                                }
                            } else if let Mode::LocalExplorer(_) = app.mode {
                                if col >= left_panel_width && !app.local_items.is_empty() && app.local_selected_index < app.local_items.len() - 1 {
                                    app.local_selected_index += 1;
                                }
                            }
                        }
                        MouseEventKind::Down(MouseButton::Left) => {
                            if col < left_panel_width {
                                if row >= 4 && row < size.height - 3 {
                                    let item_idx = (row - 4) as usize;
                                    if item_idx < app.connections.len() {
                                        app.selected_index = item_idx;
                                        
                                        if app.mode == Mode::HistoryViewer {
                                            app.is_history_searching = false;
                                            app.history_search_query.clear();
                                            app.load_history_for_selected();
                                        } else if app.mode == Mode::SftpFileManager {
                                            app.sftp_cwd = "/".to_string();
                                            app.load_sftp_list_current();
                                        } else {
                                            app.mode = Mode::List;
                                        }
                                    }
                                }
                            } else {
                                let current_mode = app.mode.clone();
                                match current_mode {
                                    Mode::SftpFileManager => {
                                        // ФУНКЦИЯ 3: Клик по заголовку открывает ручной ввод пути
                                        if row >= 3 && row < 6 {
                                            app.sftp_prompt_input = app.sftp_cwd.clone();
                                            app.mode = Mode::SftpGoTo;
                                        } else if row >= 6 && row < size.height - 3 {
                                            let item_idx_in_slice = (row - 6) as usize;
                                            let absolute_idx = app.sftp_scroll_offset + item_idx_in_slice;
                                            if absolute_idx < app.sftp_items.len() {
                                                app.sftp_selected_index = absolute_idx;
                                            }
                                        }
                                    }
                                    Mode::LocalExplorer(prompt_type) => {
                                        // ФУНКЦИЯ 3: Клик по заголовку открывает ручной ввод пути
                                        if row >= 3 && row < 6 {
                                            app.sftp_prompt_input = app.local_cwd.to_string_lossy().to_string();
                                            app.mode = Mode::LocalGoTo(prompt_type);
                                        } else if row >= 6 && row < size.height - 3 {
                                            let item_idx_in_slice = (row - 6) as usize;
                                            let absolute_idx = app.local_scroll_offset + item_idx_in_slice;
                                            if absolute_idx < app.local_items.len() {
                                                app.local_selected_index = absolute_idx;
                                            }
                                        }
                                    }
                                    Mode::List | Mode::Edit(_) => {
                                        let clicked_field = if row >= 3 && row < 6 {
                                            Some(InputField::Name)
                                        } else if row >= 6 && row < 9 {
                                            Some(InputField::Host)
                                        } else if row >= 9 && row < 12 {
                                            Some(InputField::Port)
                                        } else if row >= 12 && row < 15 {
                                            Some(InputField::User)
                                        } else if row >= 15 && row < 18 {
                                            Some(InputField::Pass)
                                        } else {
                                            None
                                        };

                                        if let Some(field) = clicked_field {
                                            if let Mode::List = app.mode {
                                                if !app.connections.is_empty() {
                                                    app.edit_buf = app.connections[app.selected_index].clone();
                                                } else {
                                                    app.edit_buf = SshConfig::make_new();
                                                }
                                            }
                                            app.mode = Mode::Edit(field);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }
                _ => {} 
            }
        }
    }

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen, DisableMouseCapture, Show)?;
    Ok(())
}