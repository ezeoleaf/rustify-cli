use anyhow::Result;
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, Paragraph};
use ratatui::Frame;
use ratatui::Terminal;
use std::io;

use crate::config::Config;
use crate::spotify::SpotifyClient;

pub struct App {
    config: Config,
    spotify_client: Option<SpotifyClient>,
    should_quit: bool,
    current_track: Option<String>,
    current_artist: Option<String>,
    is_playing: bool,
    volume: u16,
    position_ms: u32,
    duration_ms: u32,
    search_results: Vec<(String, String, String)>, // (display_name, track_uri, artist_name)
    selected_search_index: usize,
    search_query: String,
    is_searching: bool,
}

impl App {
    pub async fn new(config: Config) -> Result<Self> {
        // Initialize Spotify client if credentials are available
        // Check for OAuth (client_id or access_token) or legacy username/password
        let has_credentials = config.spotify.client_id.is_some()
            || config.spotify.access_token.is_some()
            || (config.spotify.username.is_some() && config.spotify.password.is_some());

        let spotify_client = if has_credentials {
            match SpotifyClient::new(&config).await {
                Ok(client) => {
                    log::info!("Spotify client initialized successfully");
                    Some(client)
                }
                Err(e) => {
                    log::warn!("Failed to initialize Spotify client: {}", e);
                    None
                }
            }
        } else {
            log::warn!("No Spotify credentials configured. Add client_id, access_token, or username/password to config.");
            None
        };

        Ok(Self {
            config,
            spotify_client,
            should_quit: false,
            current_track: None,
            current_artist: None,
            is_playing: false,
            volume: 65535,
            search_results: vec![],
            selected_search_index: 0,
            search_query: String::new(),
            is_searching: false,
            position_ms: 0,
            duration_ms: 0,
        })
    }

    pub async fn run(&mut self) -> Result<()> {
        // Setup terminal
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
        let backend = CrosstermBackend::new(stdout);
        let mut terminal = Terminal::new(backend)?;

        // Store event receiver reference
        // Note: We need to access it through the client, so we'll handle it differently

        loop {
            terminal.draw(|f| self.ui(f))?;

            // Check for player events (non-blocking)
            if let Some(ref mut client) = self.spotify_client {
                use tokio::sync::mpsc::error::TryRecvError;
                match client.get_event_receiver().try_recv() {
                    Ok(event) => self.handle_player_event(event),
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => {
                        log::warn!("Player event channel disconnected");
                    }
                }
            }

            // Handle keyboard input
            if crossterm::event::poll(std::time::Duration::from_millis(50))? {
                if let Event::Key(key) = event::read()? {
                    if key.kind == KeyEventKind::Press {
                        self.handle_key(key.code).await?;
                    }
                }
            }

            if self.should_quit {
                break;
            }
        }

        // Restore terminal
        disable_raw_mode()?;
        execute!(
            terminal.backend_mut(),
            LeaveAlternateScreen,
            DisableMouseCapture
        )?;
        terminal.show_cursor()?;

        Ok(())
    }

    fn handle_player_event(&mut self, event: librespot::playback::player::PlayerEvent) {
        use librespot::playback::player::PlayerEvent;
        use librespot_metadata::audio::UniqueFields;
        match event {
            PlayerEvent::TrackChanged { audio_item } => {
                log::debug!("Track changed: {:?}", audio_item);
                // Extract track name and artist from audio_item
                self.current_track = Some(audio_item.name.clone());
                self.duration_ms = audio_item.duration_ms;

                // Extract artist name from unique_fields
                self.current_artist = match &audio_item.unique_fields {
                    UniqueFields::Track { artists, .. } => {
                        // Get first artist name
                        artists.0.first().map(|awr| awr.name.clone())
                    }
                    UniqueFields::Local { artists, .. } => artists.clone(),
                    UniqueFields::Episode { show_name, .. } => Some(show_name.clone()),
                };
            }
            PlayerEvent::Playing { position_ms, .. } => {
                log::debug!("Track playing at {} ms", position_ms);
                self.is_playing = true;
                self.position_ms = position_ms;
            }
            PlayerEvent::PositionChanged { position_ms, .. } => {
                self.position_ms = position_ms;
            }
            PlayerEvent::Paused { position_ms, .. } => {
                log::debug!("Track paused at {} ms", position_ms);
                self.is_playing = false;
                self.position_ms = position_ms;
            }
            PlayerEvent::Stopped { .. } => {
                log::debug!("Track stopped");
                self.is_playing = false;
                self.position_ms = 0;
            }
            PlayerEvent::EndOfTrack { .. } => {
                log::debug!("End of track");
                self.is_playing = false;
                self.position_ms = 0;
            }
            PlayerEvent::VolumeChanged { volume } => {
                self.volume = volume;
            }
            _ => {}
        }
    }

    fn ui(&self, f: &mut Frame) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Min(0),
                Constraint::Length(3),
            ])
            .split(f.size());

        // Title bar
        let title = Paragraph::new("rustify-cli - Spotify Player")
            .style(
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )
            .block(Block::default().borders(Borders::ALL));
        f.render_widget(title, chunks[0]);

        // Main content area
        let main_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(chunks[1]);

        // Playlist/Search results list
        let title = if self.is_searching {
            format!("Search: {}", self.search_query)
        } else if !self.search_results.is_empty() {
            format!("Search Results ({} found)", self.search_results.len())
        } else {
            "Search Results".to_string()
        };

        let items: Vec<ListItem> = if self.search_results.is_empty() && !self.is_searching {
            vec![
                ListItem::new("Type '/' to search for tracks"),
                ListItem::new("Use ↑↓ to navigate"),
                ListItem::new("Press Enter to play"),
            ]
        } else {
            self.search_results
                .iter()
                .map(|(name, _, _)| ListItem::new(name.as_str()))
                .collect()
        };
        let mut state = ratatui::widgets::ListState::default();
        if !self.search_results.is_empty() {
            state.select(Some(
                self.selected_search_index
                    .min(self.search_results.len().saturating_sub(1)),
            ));
        }
        let list = List::new(items)
            .block(Block::default().borders(Borders::ALL).title(title))
            .highlight_style(
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            );
        f.render_stateful_widget(list, main_chunks[0], &mut state);

        // Now playing / Info
        let status = if let Some(track) = &self.current_track {
            if let Some(artist) = &self.current_artist {
                format!("{} - {}", artist, track)
            } else {
                track.clone()
            }
        } else {
            "No track playing".to_string()
        };
        let status_text = vec![
            Line::from(vec![
                Span::styled("Status: ", Style::default().fg(Color::White)),
                Span::styled(
                    if self.is_playing { "Playing" } else { "Paused" },
                    Style::default().fg(if self.is_playing {
                        Color::Green
                    } else {
                        Color::Yellow
                    }),
                ),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled("Now Playing: ", Style::default().fg(Color::Cyan)),
                Span::styled(&status, Style::default().fg(Color::White)),
            ]),
            Line::from(""),
            Line::from(format!(
                "Volume: {}%",
                (self.volume as f32 / 65535.0 * 100.0) as u16
            )),
            Line::from(""),
            Line::from(if self.duration_ms > 0 {
                format!(
                    "Position: {} / {}",
                    Self::format_duration(self.position_ms),
                    Self::format_duration(self.duration_ms)
                )
            } else {
                String::new()
            }),
        ];
        let info = Paragraph::new(status_text)
            .block(Block::default().borders(Borders::ALL).title("Now Playing"));
        f.render_widget(info, main_chunks[1]);

        // Controls/Help bar
        let help = Paragraph::new(
            "q: Quit | /: Search | Space: Play/Pause | ↑↓: Navigate | Enter: Play | +/-: Volume | ←→: Seek | Esc: Cancel",
        )
        .style(Style::default().fg(Color::DarkGray))
        .block(Block::default().borders(Borders::ALL).title("Controls"));
        f.render_widget(help, chunks[2]);
    }

    fn format_duration(ms: u32) -> String {
        let total_seconds = ms / 1000;
        let minutes = total_seconds / 60;
        let seconds = total_seconds % 60;
        format!("{:02}:{:02}", minutes, seconds)
    }

    async fn handle_key(&mut self, key: KeyCode) -> Result<()> {
        // If in search mode, handle search input first
        if self.is_searching {
            match key {
                KeyCode::Enter => {
                    // Perform search
                    if !self.search_query.is_empty() {
                        if let Some(ref client) = self.spotify_client {
                            match client.search_tracks(&self.search_query, 20).await {
                                Ok(results) => {
                                    self.search_results = results;
                                    self.selected_search_index = 0;
                                    self.is_searching = false;
                                }
                                Err(e) => {
                                    log::error!("Search failed: {}", e);
                                    self.search_results = vec![(
                                        format!("Search error: {}", e),
                                        String::new(),
                                        String::new(),
                                    )];
                                    self.is_searching = false;
                                }
                            }
                        }
                    }
                }
                KeyCode::Esc => {
                    // Cancel search mode
                    self.is_searching = false;
                    self.search_query.clear();
                }
                KeyCode::Backspace => {
                    self.search_query.pop();
                }
                KeyCode::Char(c) => {
                    // Allow spaces and most printable characters in search
                    if !c.is_control() {
                        self.search_query.push(c);
                    }
                }
                _ => {}
            }
            return Ok(());
        }

        // Normal mode key handling
        match key {
            KeyCode::Char('q') => {
                self.should_quit = true;
            }
            KeyCode::Char(' ') => {
                if let Some(ref client) = self.spotify_client {
                    if self.is_playing {
                        client.pause();
                    } else {
                        client.resume();
                    }
                }
            }
            KeyCode::Up => {
                if !self.search_results.is_empty() && self.selected_search_index > 0 {
                    self.selected_search_index -= 1;
                }
            }
            KeyCode::Down => {
                if !self.search_results.is_empty()
                    && self.selected_search_index < self.search_results.len() - 1
                {
                    self.selected_search_index += 1;
                }
            }
            KeyCode::Enter => {
                if !self.search_results.is_empty() {
                    if let Some(ref client) = self.spotify_client {
                        let (_, uri, _) = &self.search_results[self.selected_search_index];
                        if let Err(e) = client.play_track(uri).await {
                            log::error!("Failed to play track: {}", e);
                        }
                    }
                }
            }
            KeyCode::Char('/') => {
                // Start search mode
                self.is_searching = true;
                self.search_query.clear();
            }
            KeyCode::Char('+') | KeyCode::Char('=') => {
                // Increase volume
                if self.volume < 65535 {
                    let new_volume = (self.volume as u32 + 3276).min(65535) as u16;
                    if let Some(ref client) = self.spotify_client {
                        client.set_volume(new_volume);
                    }
                    self.volume = new_volume;
                }
            }
            KeyCode::Char('-') | KeyCode::Char('_') => {
                // Decrease volume
                if self.volume > 0 {
                    let new_volume = self.volume.saturating_sub(3276);
                    if let Some(ref client) = self.spotify_client {
                        client.set_volume(new_volume);
                    }
                    self.volume = new_volume;
                }
            }
            KeyCode::Left => {
                // Seek backward 10 seconds
                if let Some(ref client) = self.spotify_client {
                    let new_position = self.position_ms.saturating_sub(10000);
                    client.seek(new_position);
                }
            }
            KeyCode::Right => {
                // Seek forward 10 seconds
                if let Some(ref client) = self.spotify_client {
                    let new_position = (self.position_ms as u32 + 10000).min(self.duration_ms);
                    client.seek(new_position);
                }
            }
            _ => {}
        }
        Ok(())
    }
}
