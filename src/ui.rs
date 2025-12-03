use anyhow::Result;
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Gauge, List, ListItem, Paragraph};
use ratatui::Frame;
use ratatui::Terminal;
use std::io;
use std::time::Instant;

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
    // For smooth position updates between player events
    position_base_ms: u32,
    last_position_update: Option<Instant>,
    search_results: Vec<(String, String, String)>, // (display_name, track_uri, artist_name)
    selected_search_index: usize,
    search_offset: u32,
    search_has_more: bool,
    search_query: String,
    is_searching: bool,
    // Playlist support
    playlists: Vec<(String, String)>, // (playlist_name, playlist_id)
    selected_playlist_index: usize,
    playlists_offset: u32,
    playlists_has_more: bool,
    current_playlist_tracks: Vec<(String, String, String)>, // (display_name, track_uri, artist_name)
    selected_track_index: usize,
    viewing_playlist: bool,
    current_playlist_name: Option<String>,
    // Episode/Podcast support
    saved_podcasts: Vec<(String, String)>, // (podcast_name, podcast_id)
    selected_podcast_index: usize,
    podcasts_offset: u32,
    podcasts_has_more: bool,
    current_podcast_episodes: Vec<(String, String, String)>, // (display_name, episode_uri, podcast_name)
    selected_episode_index: usize,
    viewing_podcast: bool,
    current_podcast_name: Option<String>,
    // Navigation mode
    view_mode: ViewMode,
    // Settings
    config_path: std::path::PathBuf,
    settings_client_id: String,
    settings_redirect_uri: String,
    settings_field_selected: usize, // 0: client_id, 1: redirect_uri, 2: save
    is_editing_settings: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Search,
    Playlists,
    Podcasts,
    Settings,
}

impl App {
    pub async fn new(config: Config) -> Result<Self> {
        let config_path = crate::get_config_path()?;
        // Extract settings values before moving config
        let settings_client_id = config.spotify.client_id.clone().unwrap_or_default();

        // Initialize Spotify client if credentials are available
        // Check for OAuth (client_id or access_token) or legacy username/password
        let has_credentials = config.spotify.client_id.is_some()
            || config.spotify.access_token.is_some()
            || (config.spotify.username.is_some() && config.spotify.password.is_some());

        let (spotify_client, updated_config) = if has_credentials {
            match SpotifyClient::new(&config).await {
                Ok(client) => {
                    log::info!("Spotify client initialized successfully");

                    // Save new token info if we got it
                    let mut config_to_save = config.clone();
                    if let Some((refresh_token, expires_at)) = client.get_new_token_info() {
                        config_to_save.spotify.refresh_token = Some(refresh_token);
                        config_to_save.spotify.token_expires_at = Some(expires_at);
                        // Get access token from client's get_access_token method if available
                        if let Some(token) = client.get_access_token() {
                            config_to_save.spotify.access_token = Some(token);
                        }

                        // Save to config file
                        let config_path = crate::get_config_path()?;
                        if let Err(e) = config_to_save.save(&config_path) {
                            log::warn!("Failed to save updated token to config: {}", e);
                        } else {
                            log::info!("Saved updated token to config file");
                        }
                    }

                    (Some(client), config_to_save)
                }
                Err(e) => {
                    log::warn!("Failed to initialize Spotify client: {}", e);
                    (None, config)
                }
            }
        } else {
            log::warn!("No Spotify credentials configured. Add client_id, access_token, or username/password to config.");
            (None, config)
        };

        Ok(Self {
            config: updated_config,
            spotify_client,
            should_quit: false,
            current_track: None,
            current_artist: None,
            is_playing: false,
            volume: 65535,
            search_results: vec![],
            selected_search_index: 0,
            search_offset: 0,
            search_has_more: false,
            search_query: String::new(),
            is_searching: false,
            position_ms: 0,
            duration_ms: 0,
            position_base_ms: 0,
            last_position_update: None,
            playlists: vec![],
            selected_playlist_index: 0,
            playlists_offset: 0,
            playlists_has_more: false,
            current_playlist_tracks: vec![],
            selected_track_index: 0,
            viewing_playlist: false,
            current_playlist_name: None,
            saved_podcasts: vec![],
            selected_podcast_index: 0,
            podcasts_offset: 0,
            podcasts_has_more: false,
            current_podcast_episodes: vec![],
            selected_episode_index: 0,
            viewing_podcast: false,
            current_podcast_name: None,
            view_mode: ViewMode::Search,
            config_path,
            settings_client_id,
            settings_redirect_uri: "http://localhost:8888/callback".to_string(), // Default redirect URI
            settings_field_selected: 0,
            is_editing_settings: false,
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
            // Update playback position based on wall-clock time for smoother progress
            if self.is_playing {
                if let Some(start) = self.last_position_update {
                    let elapsed = start.elapsed().as_millis() as u32;
                    let new_pos = self.position_base_ms.saturating_add(elapsed);
                    self.position_ms = new_pos.min(self.duration_ms);
                }
            }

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
                self.position_ms = 0;
                self.position_base_ms = 0;
                self.last_position_update = None;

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
                self.position_base_ms = position_ms;
                self.last_position_update = Some(Instant::now());
            }
            PlayerEvent::PositionChanged { position_ms, .. } => {
                self.position_ms = position_ms;
                self.position_base_ms = position_ms;
                self.last_position_update = Some(Instant::now());
            }
            PlayerEvent::Paused { position_ms, .. } => {
                log::debug!("Track paused at {} ms", position_ms);
                self.is_playing = false;
                self.position_ms = position_ms;
                self.position_base_ms = position_ms;
                self.last_position_update = None;
            }
            PlayerEvent::Stopped { .. } => {
                log::debug!("Track stopped");
                self.is_playing = false;
                self.position_ms = 0;
                self.position_base_ms = 0;
                self.last_position_update = None;
            }
            PlayerEvent::EndOfTrack { .. } => {
                log::debug!("End of track");
                self.is_playing = false;
                self.position_ms = 0;
                self.position_base_ms = 0;
                self.last_position_update = None;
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

        // Title bar with simple tabs
        let tabs = ["Home", "Playlists", "Podcasts", "Settings"];
        let active = match self.view_mode {
            ViewMode::Search => 0,
            ViewMode::Playlists => 1,
            ViewMode::Podcasts => 2,
            ViewMode::Settings => 3,
        };
        let tab_line = Line::from(
            tabs.iter()
                .enumerate()
                .map(|(i, title)| {
                    if i == active {
                        Span::styled(
                            format!(" {} ", title),
                            Style::default()
                                .fg(Color::Yellow)
                                .add_modifier(Modifier::BOLD),
                        )
                    } else {
                        Span::styled(format!(" {} ", title), Style::default().fg(Color::DarkGray))
                    }
                })
                .collect::<Vec<_>>(),
        );
        let title = Paragraph::new(tab_line).block(
            Block::default()
                .borders(Borders::ALL)
                .title("rustify-cli - Spotify Player"),
        );
        f.render_widget(title, chunks[0]);

        // Main content area
        let main_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(chunks[1]);

        // Content list (Search/Playlists/Podcasts/Settings)
        let (title, items, selected_index) = match self.view_mode {
            ViewMode::Search => {
                let title = if self.is_searching {
                    format!("Search: {}", self.search_query)
                } else if !self.search_results.is_empty() {
                    format!("Search Results ({} found)", self.search_results.len())
                } else {
                    "Search Results".to_string()
                };

                let mut items: Vec<ListItem> =
                    if self.search_results.is_empty() && !self.is_searching {
                        vec![
                            ListItem::new("Type '/' to search for tracks"),
                            ListItem::new("Press 'p' for Playlists"),
                            ListItem::new("Press 's' for Podcasts"),
                        ]
                    } else {
                        self.search_results
                            .iter()
                            .map(|(name, _, _)| ListItem::new(name.as_str()))
                            .collect()
                    };
                if self.search_has_more && !self.search_results.is_empty() {
                    items.push(ListItem::new("... More"));
                }
                (title, items, self.selected_search_index)
            }
            ViewMode::Playlists => {
                if self.viewing_playlist {
                    let title = format!(
                        "Playlist: {}",
                        self.current_playlist_name.as_deref().unwrap_or("Unknown")
                    );
                    let items: Vec<ListItem> = if self.current_playlist_tracks.is_empty() {
                        vec![ListItem::new("No tracks in playlist")]
                    } else {
                        self.current_playlist_tracks
                            .iter()
                            .map(|(name, _, _)| ListItem::new(name.as_str()))
                            .collect()
                    };
                    (title, items, self.selected_track_index)
                } else {
                    let title = format!("Playlists ({} found)", self.playlists.len());
                    let mut items: Vec<ListItem> = if self.playlists.is_empty() {
                        vec![
                            ListItem::new("Press 'p' to load playlists"),
                            ListItem::new("Press 'b' to go back"),
                        ]
                    } else {
                        self.playlists
                            .iter()
                            .map(|(name, _)| ListItem::new(name.as_str()))
                            .collect()
                    };
                    if self.playlists_has_more && !self.playlists.is_empty() {
                        items.push(ListItem::new("... More"));
                    }
                    (title, items, self.selected_playlist_index)
                }
            }
            ViewMode::Podcasts => {
                if self.viewing_podcast {
                    let title = format!(
                        "Podcast: {}",
                        self.current_podcast_name.as_deref().unwrap_or("Unknown")
                    );
                    let items: Vec<ListItem> = if self.current_podcast_episodes.is_empty() {
                        vec![ListItem::new("No episodes found")]
                    } else {
                        self.current_podcast_episodes
                            .iter()
                            .map(|(name, _, _)| ListItem::new(name.as_str()))
                            .collect()
                    };
                    (title, items, self.selected_episode_index)
                } else {
                    let title = format!("Saved Podcasts ({} found)", self.saved_podcasts.len());
                    let mut items: Vec<ListItem> = if self.saved_podcasts.is_empty() {
                        vec![
                            ListItem::new("Press 's' to load podcasts"),
                            ListItem::new("Press 'b' to go back"),
                        ]
                    } else {
                        self.saved_podcasts
                            .iter()
                            .map(|(name, _)| ListItem::new(name.as_str()))
                            .collect()
                    };
                    if self.podcasts_has_more && !self.saved_podcasts.is_empty() {
                        items.push(ListItem::new("... More"));
                    }
                    (title, items, self.selected_podcast_index)
                }
            }
            ViewMode::Settings => {
                let title = "Settings".to_string();
                let items: Vec<ListItem> = vec![
                    ListItem::new(format!(
                        "Client ID: {}",
                        if self.settings_client_id.is_empty() {
                            "<empty>"
                        } else {
                            "••••••••"
                        }
                    )),
                    ListItem::new(format!("Redirect URI: {}", self.settings_redirect_uri)),
                    ListItem::new("Save Settings"),
                    ListItem::new("Cancel"),
                ];
                (title, items, self.settings_field_selected)
            }
        };

        let mut state = ratatui::widgets::ListState::default();
        if !items.is_empty() {
            state.select(Some(selected_index.min(items.len().saturating_sub(1))));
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
            // Simple wave visualization based on playback position
            Line::from({
                // Pseudo-random oscilloscope-style bar that "wiggles" while playing.
                // We don't have access to real audio samples, so we derive a pattern
                // from the current playback position for visual movement.
                let bars = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
                let mut s = String::from("Scope: ");
                if self.is_playing && self.duration_ms > 0 {
                    let base = self.position_ms / 150; // change speed by tweaking divisor
                    for i in 0..24 {
                        let x = base.wrapping_add(i as u32);
                        // Simple integer hash to get a repeatable but "random-looking" level
                        let h = x ^ (x << 5) ^ (x >> 3);
                        let idx = (h as usize) % bars.len();
                        s.push_str(bars[idx]);
                    }
                } else {
                    // When paused or nothing loaded, show a flat low line
                    s.push_str(&"▁".repeat(24));
                }
                s
            }),
        ];
        let info = Paragraph::new(status_text)
            .block(Block::default().borders(Borders::ALL).title("Now Playing"));
        f.render_widget(info, main_chunks[1]);

        // Controls/Help bar
        let mode_indicator = match self.view_mode {
            ViewMode::Search => "Search",
            ViewMode::Playlists => "Playlists",
            ViewMode::Podcasts => "Podcasts",
            ViewMode::Settings => "Settings",
        };
        let help_text = if self.view_mode == ViewMode::Settings {
            if self.is_editing_settings {
                format!(
                    "Mode: {} | Editing field {} | Type to edit | Enter: Finish | Esc: Cancel",
                    mode_indicator,
                    match self.settings_field_selected {
                        0 => "Client ID",
                        1 => "Redirect URI",
                        _ => "Unknown",
                    }
                )
            } else {
                format!(
                    "Mode: {} | q: Quit | c: Settings | ↑↓: Navigate | Enter: Edit | b: Back",
                    mode_indicator
                )
            }
        } else {
            format!(
                    "Mode: {} | q: Quit | /: Search | p: Playlists | s: Podcasts | c: Settings | b: Back | Space: Play/Pause | ↑↓: Navigate | Enter: Play | +/-: Volume | ←→: Seek | Esc: Cancel",
                    mode_indicator
                )
        };
        let help = Paragraph::new(help_text)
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
        // If editing settings, handle input
        if self.is_editing_settings {
            match key {
                KeyCode::Enter => {
                    self.is_editing_settings = false;
                }
                KeyCode::Esc => {
                    self.is_editing_settings = false;
                    // Reset to original values
                    self.settings_client_id =
                        self.config.spotify.client_id.clone().unwrap_or_default();
                }
                KeyCode::Backspace => match self.settings_field_selected {
                    0 => {
                        self.settings_client_id.pop();
                    }
                    1 => {
                        self.settings_redirect_uri.pop();
                    }
                    _ => {}
                },
                KeyCode::Char(c) => {
                    if !c.is_control() {
                        match self.settings_field_selected {
                            0 => {
                                self.settings_client_id.push(c);
                            }
                            1 => {
                                self.settings_redirect_uri.push(c);
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            return Ok(());
        }

        // If in search mode, handle search input first
        if self.is_searching {
            match key {
                KeyCode::Enter => {
                    // Perform search
                    if !self.search_query.is_empty() {
                        if let Some(ref client) = self.spotify_client {
                            match client.search_tracks(&self.search_query, 20, 0).await {
                                Ok((results, has_more)) => {
                                    self.search_results = results;
                                    self.search_offset = self.search_results.len() as u32;
                                    self.search_has_more = has_more;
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
                                    self.search_has_more = false;
                                    self.search_offset = 0;
                                    self.selected_search_index = 0;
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
            KeyCode::Up => match self.view_mode {
                ViewMode::Search => {
                    let max_index = if self.search_has_more && !self.search_results.is_empty() {
                        self.search_results.len()
                    } else if !self.search_results.is_empty() {
                        self.search_results.len().saturating_sub(1)
                    } else {
                        0
                    };
                    if max_index > 0 && self.selected_search_index > 0 {
                        self.selected_search_index -= 1;
                    }
                }
                ViewMode::Playlists => {
                    if self.viewing_playlist {
                        if !self.current_playlist_tracks.is_empty() && self.selected_track_index > 0
                        {
                            self.selected_track_index -= 1;
                        }
                    } else if !self.playlists.is_empty() && self.selected_playlist_index > 0 {
                        self.selected_playlist_index -= 1;
                    }
                }
                ViewMode::Podcasts => {
                    if self.viewing_podcast {
                        if !self.current_podcast_episodes.is_empty()
                            && self.selected_episode_index > 0
                        {
                            self.selected_episode_index -= 1;
                        }
                    } else if !self.saved_podcasts.is_empty() && self.selected_podcast_index > 0 {
                        self.selected_podcast_index -= 1;
                    }
                }
                ViewMode::Settings => {
                    if !self.is_editing_settings && self.settings_field_selected > 0 {
                        self.settings_field_selected -= 1;
                    }
                }
            },
            KeyCode::Down => match self.view_mode {
                ViewMode::Search => {
                    let max_index = if self.search_has_more && !self.search_results.is_empty() {
                        self.search_results.len() // includes "... More"
                    } else if !self.search_results.is_empty() {
                        self.search_results.len().saturating_sub(1)
                    } else {
                        0
                    };
                    if self.selected_search_index < max_index {
                        self.selected_search_index += 1;
                    }
                }
                ViewMode::Playlists => {
                    if self.viewing_playlist {
                        if !self.current_playlist_tracks.is_empty()
                            && self.selected_track_index < self.current_playlist_tracks.len() - 1
                        {
                            self.selected_track_index += 1;
                        }
                    } else if !self.playlists.is_empty() {
                        let max_index = if self.playlists_has_more {
                            self.playlists.len() // includes \"... More\"
                        } else {
                            self.playlists.len().saturating_sub(1)
                        };
                        if self.selected_playlist_index < max_index {
                            self.selected_playlist_index += 1;
                        }
                    }
                }
                ViewMode::Podcasts => {
                    if self.viewing_podcast {
                        if !self.current_podcast_episodes.is_empty()
                            && self.selected_episode_index < self.current_podcast_episodes.len() - 1
                        {
                            self.selected_episode_index += 1;
                        }
                    } else if !self.saved_podcasts.is_empty() {
                        let max_index = if self.podcasts_has_more {
                            self.saved_podcasts.len() // includes \"... More\"
                        } else {
                            self.saved_podcasts.len().saturating_sub(1)
                        };
                        if self.selected_podcast_index < max_index {
                            self.selected_podcast_index += 1;
                        }
                    }
                }
                ViewMode::Settings => {
                    if !self.is_editing_settings && self.settings_field_selected < 3 {
                        self.settings_field_selected += 1;
                    }
                }
            },
            KeyCode::Enter => {
                match self.view_mode {
                    ViewMode::Search => {
                        if !self.search_results.is_empty() {
                            // If last item is "... More", load next page
                            let is_more = self.search_has_more
                                && self.selected_search_index == self.search_results.len();
                            if is_more {
                                if let Some(ref client) = self.spotify_client {
                                    match client
                                        .search_tracks(&self.search_query, 20, self.search_offset)
                                        .await
                                    {
                                        Ok((more_results, has_more)) => {
                                            self.search_results.extend(more_results);
                                            self.search_offset = self.search_results.len() as u32;
                                            self.search_has_more = has_more;
                                        }
                                        Err(e) => {
                                            log::error!("Search pagination failed: {}", e);
                                            self.search_has_more = false;
                                        }
                                    }
                                }
                            } else if let Some(ref client) = self.spotify_client {
                                let (_, uri, _) = &self.search_results[self.selected_search_index];
                                if let Err(e) = client.play_track(uri).await {
                                    log::error!("Failed to play track: {}", e);
                                }
                            }
                        }
                    }
                    ViewMode::Playlists => {
                        if self.viewing_playlist {
                            // Play track from playlist
                            if !self.current_playlist_tracks.is_empty() {
                                if let Some(ref client) = self.spotify_client {
                                    let (_, uri, _) =
                                        &self.current_playlist_tracks[self.selected_track_index];
                                    if let Err(e) = client.play_track(uri).await {
                                        log::error!("Failed to play track: {}", e);
                                    }
                                }
                            }
                        } else {
                            // Load playlist tracks or more playlists
                            if !self.playlists.is_empty() {
                                let is_more = self.playlists_has_more
                                    && self.selected_playlist_index == self.playlists.len();
                                if is_more {
                                    // Load more playlists
                                    if let Some(ref client) = self.spotify_client {
                                        match client.get_user_playlists(self.playlists_offset).await
                                        {
                                            Ok((more, has_more)) => {
                                                self.playlists.extend(more);
                                                self.playlists_offset = self.playlists.len() as u32;
                                                self.playlists_has_more = has_more;
                                            }
                                            Err(e) => {
                                                log::error!("Failed to load more playlists: {}", e);
                                                self.playlists_has_more = false;
                                            }
                                        }
                                    }
                                } else if let Some(ref client) = self.spotify_client {
                                    let (name, id) = &self.playlists[self.selected_playlist_index];
                                    match client.get_playlist_tracks(id).await {
                                        Ok(tracks) => {
                                            self.current_playlist_tracks = tracks;
                                            self.current_playlist_name = Some(name.clone());
                                            self.viewing_playlist = true;
                                            self.selected_track_index = 0;
                                        }
                                        Err(e) => {
                                            log::error!("Failed to load playlist tracks: {}", e);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    ViewMode::Podcasts => {
                        if self.viewing_podcast {
                            // Play episode
                            if !self.current_podcast_episodes.is_empty() {
                                if let Some(ref client) = self.spotify_client {
                                    let (_, uri, _) =
                                        &self.current_podcast_episodes[self.selected_episode_index];
                                    if let Err(e) = client.play_episode(uri).await {
                                        log::error!("Failed to play episode: {}", e);
                                    }
                                }
                            }
                        } else {
                            // Load podcast episodes or more podcasts
                            if !self.saved_podcasts.is_empty() {
                                let is_more = self.podcasts_has_more
                                    && self.selected_podcast_index == self.saved_podcasts.len();
                                if is_more {
                                    if let Some(ref client) = self.spotify_client {
                                        match client.get_saved_shows(self.podcasts_offset).await {
                                            Ok((more, has_more)) => {
                                                self.saved_podcasts.extend(more);
                                                self.podcasts_offset =
                                                    self.saved_podcasts.len() as u32;
                                                self.podcasts_has_more = has_more;
                                            }
                                            Err(e) => {
                                                log::error!("Failed to load more podcasts: {}", e);
                                                self.podcasts_has_more = false;
                                            }
                                        }
                                    }
                                } else if let Some(ref client) = self.spotify_client {
                                    let (name, id) =
                                        &self.saved_podcasts[self.selected_podcast_index];
                                    match client.get_show_episodes(id).await {
                                        Ok(episodes) => {
                                            self.current_podcast_episodes = episodes;
                                            self.current_podcast_name = Some(name.clone());
                                            self.viewing_podcast = true;
                                            self.selected_episode_index = 0;
                                        }
                                        Err(e) => {
                                            log::error!("Failed to load podcast episodes: {}", e);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    ViewMode::Settings => {
                        if self.is_editing_settings {
                            // Finish editing
                            self.is_editing_settings = false;
                        } else {
                            match self.settings_field_selected {
                                0..=1 => {
                                    // Start editing the selected field
                                    self.is_editing_settings = true;
                                }
                                2 => {
                                    // Save settings
                                    self.config.spotify.client_id =
                                        if self.settings_client_id.is_empty() {
                                            None
                                        } else {
                                            Some(self.settings_client_id.clone())
                                        };

                                    // Save to config file
                                    if let Err(e) = self.config.save(&self.config_path) {
                                        log::error!("Failed to save config: {}", e);
                                    } else {
                                        log::info!("Settings saved successfully");
                                        // Go back to search view
                                        self.view_mode = ViewMode::Search;
                                    }
                                }
                                3 => {
                                    // Cancel
                                    self.view_mode = ViewMode::Search;
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            KeyCode::Char('/') => {
                // Go to Home/Search tab and start search mode from any view
                self.view_mode = ViewMode::Search;
                self.is_searching = true;
                self.search_query.clear();
                self.search_results.clear();
                self.search_offset = 0;
                self.search_has_more = false;
            }
            KeyCode::Char('p') => {
                // Switch to playlists view
                self.view_mode = ViewMode::Playlists;
                if self.playlists.is_empty() {
                    // Load playlists if not already loaded
                    if let Some(ref client) = self.spotify_client {
                        match client.get_user_playlists(0).await {
                            Ok((playlists, has_more)) => {
                                self.playlists = playlists;
                                self.playlists_offset = self.playlists.len() as u32;
                                self.playlists_has_more = has_more;
                                self.selected_playlist_index = 0;
                            }
                            Err(e) => {
                                log::error!("Failed to load playlists: {}", e);
                            }
                        }
                    }
                }
            }
            KeyCode::Char('s') => {
                // Switch to podcasts view
                self.view_mode = ViewMode::Podcasts;
                if self.saved_podcasts.is_empty() {
                    // Load podcasts if not already loaded
                    if let Some(ref client) = self.spotify_client {
                        match client.get_saved_shows(0).await {
                            Ok((shows, has_more)) => {
                                // The API returns shows (which are podcasts)
                                self.saved_podcasts = shows;
                                self.podcasts_offset = self.saved_podcasts.len() as u32;
                                self.podcasts_has_more = has_more;
                                self.selected_podcast_index = 0;
                            }
                            Err(e) => {
                                log::error!("Failed to load podcasts: {}", e);
                            }
                        }
                    }
                }
            }
            KeyCode::Char('b') => {
                // Go back from playlist/show view to list view
                if self.view_mode == ViewMode::Playlists && self.viewing_playlist {
                    self.viewing_playlist = false;
                    self.current_playlist_name = None;
                    self.current_playlist_tracks.clear();
                    self.selected_playlist_index = 0;
                } else if self.view_mode == ViewMode::Podcasts && self.viewing_podcast {
                    self.viewing_podcast = false;
                    self.current_podcast_name = None;
                    self.current_podcast_episodes.clear();
                    self.selected_podcast_index = 0;
                } else if self.view_mode == ViewMode::Settings {
                    // Go back to search view
                    self.view_mode = ViewMode::Search;
                } else {
                    // Go back to search view
                    self.view_mode = ViewMode::Search;
                }
            }
            KeyCode::Char('c') => {
                // Switch to settings view
                if self.view_mode != ViewMode::Settings {
                    // Initialize settings values from config
                    self.settings_client_id =
                        self.config.spotify.client_id.clone().unwrap_or_default();
                    self.settings_redirect_uri = "http://localhost:8888/callback".to_string(); // Default
                    self.settings_field_selected = 0;
                    self.view_mode = ViewMode::Settings;
                }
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
                // Seek backward 10 seconds (only if a track is loaded)
                if self.current_track.is_some() && self.duration_ms > 0 {
                    if let Some(ref client) = self.spotify_client {
                        let new_position = self.position_ms.saturating_sub(10000);
                        client.seek(new_position);
                    }
                }
            }
            KeyCode::Right => {
                // Seek forward 10 seconds (only if a track is loaded)
                if self.current_track.is_some() && self.duration_ms > 0 {
                    if let Some(ref client) = self.spotify_client {
                        let new_position = (self.position_ms as u32 + 10000).min(self.duration_ms);
                        client.seek(new_position);
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}
