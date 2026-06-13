use ratatui::{prelude::*, widgets::*};
use crate::config::get_active_sessions;
use crate::{Mode, InputField, App, SftpPromptType};

fn format_size(bytes: u64) -> String {
    if bytes == 0 {
        return "-".to_string();
    }
    let kb = bytes as f64 / 1024.0;
    if kb < 1024.0 {
        format!("{:.1} KB", kb)
    } else {
        format!("{:.1} MB", kb / 1024.0)
    }
}

pub fn draw_ui(f: &mut Frame, app: &mut App) {
    // Динамический расчет высоты подвала подсказок
    let help_height = if f.size().width < 80 {
        5
    } else if f.size().width < 110 {
        4
    } else {
        3
    };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(10), Constraint::Length(help_height)])
        .split(f.size());

    let title = Paragraph::new(" Modern Rust SSH Manager ")
        .alignment(Alignment::Center)
        .block(Block::default().borders(Borders::ALL).border_type(BorderType::Rounded).style(Style::default().fg(Color::Cyan)));
    f.render_widget(title, chunks[0]);

    let main_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(30), Constraint::Percentage(70)])
        .split(chunks[1]);

    let active_sessions = get_active_sessions();

    let items: Vec<ListItem> = app.connections.iter().enumerate().map(|(i, c)| {
        let is_active = active_sessions.iter().any(|s| s.name == c.name);
        
        let prefix = if is_active { "● " } else { "○ " };
        let status_color = if is_active { Color::Green } else { Color::DarkGray };
        
        let mut spans = vec![
            Span::styled(prefix, Style::default().fg(status_color)),
            Span::raw(c.name.clone()),
        ];
        
        if is_active {
            spans.push(Span::styled(" [Активен]", Style::default().fg(Color::Green).add_modifier(Modifier::DIM)));
        }

        let style = if i == app.selected_index {
            Style::default().bg(Color::Blue).fg(Color::White).add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        
        ListItem::new(Line::from(spans)).style(style)
    }).collect();

    let list = List::new(items)
        .block(Block::default().title(" Сохраненные сессии ").borders(Borders::ALL));
    f.render_widget(list, main_chunks[0]);

    match &app.mode {
        Mode::HistoryViewer => {
            let name = if !app.connections.is_empty() { &app.connections[app.selected_index].name } else { "Unknown" };
            
            let max_visible_lines = main_chunks[1].height.saturating_sub(2) as usize;
            app.history_visible_lines = max_visible_lines;

            // Корректируем и ограничиваем скролл-смещение
            let max_offset = app.history_lines.len().saturating_sub(max_visible_lines);
            if app.history_scroll_offset > max_offset {
                app.history_scroll_offset = max_offset;
            }

            let start = app.history_scroll_offset;
            let end = std::cmp::min(start + max_visible_lines, app.history_lines.len());
            
            let displayed_lines: Vec<ListItem> = if app.history_lines.is_empty() {
                vec![ListItem::new("Совпадений не найдено.")]
            } else {
                app.history_lines[start..end]
                    .iter()
                    .map(|l| ListItem::new(l.clone()))
                    .collect()
            };

            let title_str = if app.is_history_searching {
                format!(" История сессий: {} [ПОИСК: {}] (Строки: {} - {} из {}) ", name, app.history_search_query, start, end, app.history_lines.len())
            } else if !app.history_search_query.is_empty() {
                format!(" История сессий: {} [Фильтр: {}] (Строки: {} - {} из {}) ", name, app.history_search_query, start, end, app.history_lines.len())
            } else {
                format!(" История сессий: {} (Строки: {} - {} из {}) ", name, start, end, app.history_lines.len())
            };
            
            let history_box = List::new(displayed_lines)
                .block(Block::default()
                    .title(title_str)
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::Yellow)));
            f.render_widget(history_box, main_chunks[1]);
        }
        Mode::SftpFileManager | Mode::SftpPrompt(_) => {
            let name = if !app.connections.is_empty() { &app.connections[app.selected_index].name } else { "Unknown" };
            
            let sftp_layout = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3), // CWD header
                    Constraint::Min(5),    // Directory listing
                    Constraint::Length(3), // Input / Progress / Status в самом низу!
                ])
                .split(main_chunks[1]);

            let sftp_header = Paragraph::new(format!(" 📁 Текущая папка: {}", app.sftp_cwd))
                .block(Block::default().borders(Borders::ALL).title(format!(" SFTP Файловый Менеджер: {} ", name)).border_style(Style::default().fg(Color::Cyan)));
            f.render_widget(sftp_header, sftp_layout[0]);

            let max_visible_sftp = sftp_layout[1].height.saturating_sub(2) as usize;
            app.sftp_visible_lines = max_visible_sftp;

            // Динамический вьюпорт скролла (удерживает выбранную строку в фокусе)
            if app.sftp_selected_index < app.sftp_scroll_offset {
                app.sftp_scroll_offset = app.sftp_selected_index;
            } else if app.sftp_selected_index >= app.sftp_scroll_offset + max_visible_sftp {
                app.sftp_scroll_offset = app.sftp_selected_index + 1 - max_visible_sftp;
            }

            let max_sftp_offset = app.sftp_items.len().saturating_sub(max_visible_sftp);
            if app.sftp_scroll_offset > max_sftp_offset {
                app.sftp_scroll_offset = max_sftp_offset;
            }

            let start = app.sftp_scroll_offset;
            let end = std::cmp::min(start + max_visible_sftp, app.sftp_items.len());
            let displayed_items = &app.sftp_items[start..end];

            let sftp_item_list: Vec<ListItem> = if app.sftp_items.is_empty() {
                vec![ListItem::new("  Папка пуста или загрузка...")]
            } else {
                displayed_items.iter().enumerate().map(|(idx_in_slice, item)| {
                    let absolute_idx = start + idx_in_slice;
                    let icon = if item.is_dir { "📁 " } else { "📄 " };
                    
                    let is_marked = app.sftp_marked.contains(&item.name);
                    let prefix = if is_marked { "✔ " } else { "" };
                    
                    let detail = if item.is_dir {
                        "[папка]".to_string()
                    } else {
                        format_size(item.size)
                    };
                    
                    let spans = vec![
                        Span::styled(prefix, Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)),
                        Span::styled(icon, Style::default().fg(if item.is_dir { Color::Yellow } else { Color::White })),
                        Span::raw(format!("{:<40}", item.name)),
                        Span::styled(format!("  {}", detail), Style::default().fg(Color::DarkGray)),
                    ];

                    let style = if absolute_idx == app.sftp_selected_index {
                        Style::default().bg(Color::Blue).fg(Color::White).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                    };

                    ListItem::new(Line::from(spans)).style(style)
                }).collect()
            };

            let directory_box = List::new(sftp_item_list)
                .block(Block::default().borders(Borders::ALL).title(" Файлы на сервере (Enter - войти, Backspace/u - вверх, r - обновить) "));
            f.render_widget(directory_box, sftp_layout[1]);

            let status_widget = if let Mode::SftpPrompt(prompt_type) = &app.mode {
                let prompt_title = match prompt_type {
                    SftpPromptType::Pull => " 📥 Локальный путь назначения (Нажмите Tab/Ctrl+O для проводника): ",
                    SftpPromptType::Push => " 📤 Локальный путь источника (Нажмите Tab/Ctrl+O для проводника): ",
                };

                let warning_text = if let SftpPromptType::Push = prompt_type {
                    format!("{} (⚠️ Будет загружено в текущую папку: {})", app.sftp_prompt_input, app.sftp_cwd)
                } else {
                    app.sftp_prompt_input.clone()
                };

                Paragraph::new(warning_text)
                    .block(Block::default().borders(Borders::ALL).title(prompt_title).border_style(Style::default().fg(Color::Yellow)))
            } else {
                let status_text = if app.sftp_status.is_empty() {
                    " Готов к передаче файлов ".to_string()
                } else {
                    format!(" ⚡ Статус: {} ", app.sftp_status)
                };
                Paragraph::new(status_text)
                    .block(Block::default().borders(Borders::ALL).border_style(Style::default().fg(Color::Green)))
            };
            
            f.render_widget(status_widget, sftp_layout[2]);
        }
        Mode::LocalExplorer(prompt_type) => {
            let sftp_layout = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3), // Local CWD header
                    Constraint::Min(5),    // Directory listing
                    Constraint::Length(3), // Footer info
                ])
                .split(main_chunks[1]);

            let local_header = Paragraph::new(format!(" 💻 Локальный путь на ПК: {}", app.local_cwd.display()))
                .block(Block::default().borders(Borders::ALL).title(" Локальный Проводник ПК ").border_style(Style::default().fg(Color::Yellow)));
            f.render_widget(local_header, sftp_layout[0]);

            let max_visible_local = sftp_layout[1].height.saturating_sub(2) as usize;

            if app.local_selected_index < app.local_scroll_offset {
                app.local_scroll_offset = app.local_selected_index;
            } else if app.local_selected_index >= app.local_scroll_offset + max_visible_local {
                app.local_scroll_offset = app.local_selected_index + 1 - max_visible_local;
            }

            let max_local_offset = app.local_items.len().saturating_sub(max_visible_local);
            if app.local_scroll_offset > max_local_offset {
                app.local_scroll_offset = max_local_offset;
            }

            let start = app.local_scroll_offset;
            let end = std::cmp::min(start + max_visible_local, app.local_items.len());
            let displayed_items = &app.local_items[start..end];

            let local_item_list: Vec<ListItem> = if app.local_items.is_empty() {
                vec![ListItem::new("  Папка пуста...")]
            } else {
                displayed_items.iter().enumerate().map(|(idx_in_slice, item)| {
                    let absolute_idx = start + idx_in_slice;
                    let icon = if item.is_dir { "📁 " } else { "📄 " };
                    
                    let is_marked = app.local_marked.contains(&item.name);
                    let prefix = if is_marked { "✔ " } else { "" };
                    
                    let spans = vec![
                        Span::styled(prefix, Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)),
                        Span::styled(icon, Style::default().fg(if item.is_dir { Color::Yellow } else { Color::White })),
                        Span::raw(item.name.clone()),
                    ];

                    let style = if absolute_idx == app.local_selected_index {
                        Style::default().bg(Color::Blue).fg(Color::White).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                    };

                    ListItem::new(Line::from(spans)).style(style)
                }).collect()
            };

            let directory_box = List::new(local_item_list)
                .block(Block::default().title(" Нажмите Tab или F2 на элементе для подтверждения выбора пути ").borders(Borders::ALL));
            f.render_widget(directory_box, sftp_layout[1]);

            let desc = match prompt_type {
                SftpPromptType::Pull => "Куда сохранить скачиваемый файл/папку",
                SftpPromptType::Push => "Что загрузить на сервер (выбранный файл/папка)",
            };
            let status_box = Paragraph::new(format!(" Выберите: {} ", desc))
                .block(Block::default().borders(Borders::ALL).border_style(Style::default().fg(Color::Cyan)));
            f.render_widget(status_box, sftp_layout[2]);
        }
        Mode::SftpGoTo | Mode::LocalGoTo(_) => {
            // ФУНКЦИЯ 3: Отрисовка режима ручного ввода пути
            let sftp_layout = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3), // GoTo header
                    Constraint::Min(5),    // Background
                    Constraint::Length(3), // Info
                ])
                .split(main_chunks[1]);

            let input_field = Paragraph::new(format!("{}█", app.sftp_prompt_input))
                .block(Block::default().borders(Borders::ALL).title(" 📂 Введите абсолютный путь: ").border_style(Style::default().fg(Color::Yellow)));
            f.render_widget(input_field, sftp_layout[0]);

            let background_box = Paragraph::new(" Нажмите Enter для перехода к указанной папке на сервере или ПК. \n Нажмите Esc для выхода. ")
                .block(Block::default().borders(Borders::ALL));
            f.render_widget(background_box, sftp_layout[1]);

            let status_box = Paragraph::new(" Режим ручного ввода пути ")
                .block(Block::default().borders(Borders::ALL).border_style(Style::default().fg(Color::Cyan)));
            f.render_widget(status_box, sftp_layout[2]);
        }
        _ => {
            let (is_edit, active_field) = match &app.mode {
                Mode::List => (false, InputField::Name),
                Mode::Edit(f) => (true, *f),
                _ => (false, InputField::Name),
            };

            let display_data = if is_edit { &app.edit_buf } else if !app.connections.is_empty() { &app.connections[app.selected_index] } else { &app.edit_buf };

            let get_border_style = |field_target: InputField| {
                if is_edit && active_field == field_target {
                    Style::default().fg(Color::Yellow)
                } else {
                    Style::default().fg(Color::Gray)
                }
            };

            let form_layout = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Length(3),
                    Constraint::Length(3),
                    Constraint::Length(3),
                    Constraint::Length(3),
                    Constraint::Min(0),
                ])
                .split(main_chunks[1]);

            f.render_widget(Paragraph::new(display_data.name.as_str()).block(Block::default().title(" Название (кликните для ред.) ").borders(Borders::ALL).border_style(get_border_style(InputField::Name))), form_layout[0]);
            f.render_widget(Paragraph::new(display_data.host.as_str()).block(Block::default().title(" IP / Хост (кликните для ред.) ").borders(Borders::ALL).border_style(get_border_style(InputField::Host))), form_layout[1]);
            f.render_widget(Paragraph::new(display_data.port.as_str()).block(Block::default().title(" Порт (кликните для ред.) ").borders(Borders::ALL).border_style(get_border_style(InputField::Port))), form_layout[2]);
            f.render_widget(Paragraph::new(display_data.user.as_str()).block(Block::default().title(" Пользователь (кликните для ред.) ").borders(Borders::ALL).border_style(get_border_style(InputField::User))), form_layout[3]);
            
            let stars = "*".repeat(display_data.pass.len());
            f.render_widget(Paragraph::new(stars).block(Block::default().title(" Пароль (кликните для ред.) ").borders(Borders::ALL).border_style(get_border_style(InputField::Pass))), form_layout[4]);
        }
    }

    let help_text = match app.mode {
        Mode::List => " [Enter/Click]: Старт  [a]: Новое  [e]: Ред.  [d]: Удал.  [f]: SFTP Клиент  [h]: История  [q]: Выход ",
        Mode::Edit(_) => " [Up/Down]: Выбор поля  [Ctrl+S]: Сохранить  [Esc]: Отмена ",
        Mode::HistoryViewer => {
            if app.is_history_searching {
                " [Печатайте для поиска]  [Enter]: Зафиксировать  [Esc]: Сбросить поиск "
            } else {
                " [Up/Down (Ctrl x10, Shift x2)]: Прокрутка  [/]: Поиск  [o]: Открыть в редакторе  [Esc/q]: Назад "
            }
        }
        Mode::SftpFileManager => " [Up/Down]: Выбор  [Space]: Пометить  [Enter]: Войти  [Backspace]: Наверх  [p]: Скачать  [d]: Загрузить  [Ctrl+T]: Сорт  [Esc]: Назад ",
        Mode::SftpPrompt(_) => " [Печатайте путь]  [Tab/Ctrl+O]: Проводник ПК  [Enter]: Начать передачу  [Esc]: Отмена ввода ",
        Mode::LocalExplorer(_) => " [Up/Down]: Выбор  [Space]: Пометить  [Enter]: Войти  [Backspace]: Наверх  [Tab/F2]: Выбрать  [Ctrl+T]: Сорт  [Esc]: Назад ",
        // ИСПРАВЛЕНО (E0004): Обработка режимов ввода пути для полной компиляции программы!
        Mode::SftpGoTo | Mode::LocalGoTo(_) => " [Печатайте абсолютный путь]  [Enter]: Перейти к директории  [Esc]: Отмена ввода ",
    };
    
    let help = Paragraph::new(help_text)
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true }) 
        .block(Block::default().borders(Borders::ALL));
    f.render_widget(help, chunks[2]);
}