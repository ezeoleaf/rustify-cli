use anyhow::{Context, Result};
use librespot::core::authentication::Credentials;
use librespot::core::config::SessionConfig;
use librespot::core::session::Session;
use librespot::core::spotify_id::SpotifyId;
use librespot::core::SpotifyUri;
use librespot::playback::audio_backend::Sink;
use librespot::playback::config::{AudioFormat, Bitrate, PlayerConfig};
use librespot::playback::player::{Player, PlayerEvent};
use librespot_oauth::OAuthClientBuilder;
use log::info;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

use crate::config::Config;

pub struct SpotifyClient {
    session: Arc<Session>,
    player: Arc<Player>,
    event_receiver: mpsc::UnboundedReceiver<PlayerEvent>,
    access_token: Option<String>, // Store access token for API calls
    new_token_info: Option<(String, i64)>, // (refresh_token, expires_at) - should be saved to config
}

impl SpotifyClient {
    pub async fn new(config: &Config) -> Result<Self> {
        log::debug!("Checking authentication methods...");
        log::debug!(
            "Has access_token: {}",
            config.spotify.access_token.is_some()
        );
        log::debug!("Has client_id: {}", config.spotify.client_id.is_some());
        log::debug!("Has username: {}", config.spotify.username.is_some());

        // Check if we need to refresh the token
        let token_needs_refresh = if let (Some(expires_at), Some(_refresh_token)) = (
            config.spotify.token_expires_at,
            &config.spotify.refresh_token,
        ) {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64;
            let time_until_expiry = expires_at - now;
            // Refresh if expired or will expire in less than 5 minutes
            time_until_expiry < 300
        } else {
            false
        };
        log::info!("Token needs refresh: {}", token_needs_refresh);
        // Try to refresh token if needed, otherwise fall through to other methods.
        // IMPORTANT: use the async refresh API to avoid blocking the Tokio runtime.
        let refresh_result = if token_needs_refresh
            && config.spotify.refresh_token.is_some()
            && config.spotify.client_id.is_some()
        {
            log::info!("Access token expired or expiring soon, attempting refresh...");
            let client_id = config.spotify.client_id.as_ref().unwrap();
            let refresh_token = config.spotify.refresh_token.as_ref().unwrap();
            let redirect_uri = "http://localhost:8888/callback";
            let scopes = vec![
                "streaming",
                "user-read-playback-state",
                "user-modify-playback-state",
                "user-read-email",
                "user-library-read", // Required for saved shows/podcasts
            ];

            let oauth_client = OAuthClientBuilder::new(client_id, redirect_uri, scopes)
                .build()
                .context("Failed to create OAuth client for refresh")?;

            info!("Refreshing token (async): {}", refresh_token);
            match oauth_client.refresh_token_async(refresh_token).await {
                Ok(token_info) => {
                    log::info!("Successfully refreshed access token");
                    let new_token = token_info.access_token.clone();
                    let now = std::time::Instant::now();
                    let expires_in = if token_info.expires_at > now {
                        token_info.expires_at.duration_since(now).as_secs() as i64
                    } else {
                        3600 // Default to 1 hour if already expired
                    };
                    let expires_at = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_secs() as i64
                        + expires_in;

                    Some((
                        Credentials::with_access_token(new_token.clone()),
                        Some(new_token),
                        Some((token_info.refresh_token.clone(), expires_at)),
                    ))
                }
                Err(e) => {
                    log::warn!(
                        "Failed to refresh token asynchronously: {:?}, will try new OAuth flow",
                        e
                    );
                    None // Fall through to OAuth flow
                }
            }
        } else {
            None // No refresh needed or not possible
        };

        let (credentials, stored_token, refresh_token_value) = if let Some(result) = refresh_result
        {
            result
        } else if let Some(access_token) = &config.spotify.access_token {
            // Use existing access token if available and not expired
            log::info!("Using existing access token for authentication");
            (
                Credentials::with_access_token(access_token.clone()),
                Some(access_token.clone()),
                None,
            )
        } else if let Some(client_id) = &config.spotify.client_id {
            // Use OAuth flow to get access token (only opens browser if no valid token).
            // IMPORTANT: use the async OAuth API to avoid blocking the Tokio runtime.
            log::info!("Initiating OAuth flow (async) to get access token");

            let redirect_uri = "http://localhost:8888/callback";
            let scopes = vec![
                "streaming",
                "user-read-playback-state",
                "user-modify-playback-state",
                "user-read-email",   // Needed for Web API access
                "user-library-read", // Required for saved shows/podcasts
            ];

            let oauth_client = OAuthClientBuilder::new(client_id, redirect_uri, scopes)
                .open_in_browser()
                .with_custom_message(
                    "Authentication successful! You can close this page and return to the terminal.",
                )
                .build()
                .context("Failed to create OAuth client. Make sure your client_id is valid.")?;

            // Use async OAuth flow to avoid blocking the runtime.
            // 1. Generate auth URL and open browser (if configured)
            // 2. Wait for callback on localhost:8888 asynchronously
            let token_info = oauth_client
                .get_access_token_async()
                .await
                .context("Failed to get access token via OAuth. Make sure you authorized the app and the redirect URI matches your Spotify app settings.")?;

            log::info!("Successfully obtained access token via OAuth");
            let token = token_info.access_token.clone();
            let now = std::time::Instant::now();
            let expires_in = if token_info.expires_at > now {
                token_info.expires_at.duration_since(now).as_secs() as i64
            } else {
                3600 // Default to 1 hour if already expired
            };
            let expires_at = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64
                + expires_in;

            (
                Credentials::with_access_token(token.clone()),
                Some(token),
                Some((token_info.refresh_token.clone(), expires_at)),
            )
        } else if let (Some(username), Some(password)) =
            (&config.spotify.username, &config.spotify.password)
        {
            // Fallback to username/password (may not work anymore)
            log::warn!("Using username/password authentication (deprecated by Spotify)");
            (Credentials::with_password(username, password), None, None)
        } else {
            return Err(anyhow::anyhow!(
                "No authentication method configured. Please provide either:\n\
                1. OAuth credentials (client_id) in config, or\n\
                2. An existing access_token in config"
            ));
        };

        // If we got new token info, we need to update the config
        // We'll return this info so the caller can save it
        let new_token_info = refresh_token_value;

        let session_config = SessionConfig::default();
        let session = Session::new(session_config, None);

        log::debug!("Attempting to connect to Spotify...");
        match session.connect(credentials, false).await {
            Ok(_) => {
                log::info!("Successfully connected to Spotify");
            }
            Err(e) => {
                log::error!("Failed to connect to Spotify: {:?}", e);

                let error_msg = format!(
                    "Connection failed: {:?}. \
                    This usually indicates one of the following issues:\n\
                    1. Invalid or expired access token (try OAuth flow again)\n\
                    2. Incorrect OAuth credentials\n\
                    3. Your Spotify account doesn't have Premium (required for librespot)\n\
                    4. Network connectivity issues\n\n\
                    Error details: {:?}",
                    e, e
                );

                return Err(anyhow::anyhow!("{}", error_msg))
                    .context("Failed to connect to Spotify");
            }
        }

        let session = Arc::new(session);

        let bitrate = match config.spotify.bitrate.as_str() {
            "96" => Bitrate::Bitrate96,
            "160" => Bitrate::Bitrate160,
            _ => Bitrate::Bitrate320,
        };

        let player_config = PlayerConfig {
            bitrate,
            ..PlayerConfig::default()
        };

        let audio_format = AudioFormat::default();

        // Clone backend name for the closure
        let backend_name = config.audio.backend.clone();

        let sink_builder = move || -> Box<dyn Sink> {
            // Create audio sink based on config
            if backend_name == "cpal" {
                librespot::playback::audio_backend::find(Some("cpal".to_string())).unwrap()(
                    None,
                    audio_format,
                )
            } else {
                librespot::playback::audio_backend::find(Some("rodio".to_string())).unwrap()(
                    None,
                    audio_format,
                )
            }
        };

        // Create a simple volume controller
        struct SimpleVolume {
            volume: std::sync::Mutex<u16>,
        }

        impl librespot::playback::mixer::VolumeGetter for SimpleVolume {
            fn attenuation_factor(&self) -> f64 {
                (*self.volume.lock().unwrap() as f64) / 65535.0
            }
        }

        let volume = Box::new(SimpleVolume {
            volume: std::sync::Mutex::new(config.spotify.volume),
        }) as Box<dyn librespot::playback::mixer::VolumeGetter + Send>;

        let player = Player::new(player_config, (*session).clone(), volume, sink_builder);

        let event_receiver = player.get_player_event_channel();

        Ok(Self {
            session,
            player,
            event_receiver,
            access_token: stored_token,
            new_token_info,
        })
    }

    /// Get new token information that should be saved to config
    pub fn get_new_token_info(&self) -> Option<(String, i64)> {
        self.new_token_info.clone()
    }

    /// Get the current access token
    pub fn get_access_token(&self) -> Option<String> {
        self.access_token.clone()
    }

    pub async fn play_track(&self, track_uri: &str) -> Result<()> {
        // Parse Spotify URI (e.g., spotify:track:4iV5W9uYEdYUVa79Axb7Rh)
        // In librespot 0.8, we use SpotifyId::from() or parse the URI manually
        let spotify_id = if track_uri.starts_with("spotify:") {
            // Extract the ID from URI format: spotify:track:4iV5W9uYEdYUVa79Axb7Rh
            let parts: Vec<&str> = track_uri.split(':').collect();
            if parts.len() >= 3 {
                let id_str = parts[2];
                SpotifyId::from_base62(id_str)
                    .or_else(|_| SpotifyId::from_base16(id_str))
                    .context("Failed to parse Spotify ID from URI")?
            } else {
                return Err(anyhow::anyhow!("Invalid Spotify URI format: {}", track_uri));
            }
        } else {
            // Try as base62 or base16 ID
            SpotifyId::from_base62(track_uri)
                .or_else(|_| SpotifyId::from_base16(track_uri))
                .context("Failed to parse Spotify ID. Expected URI (spotify:track:...) or base62/base16 ID")?
        };

        // In librespot 0.8, we need to wrap the ID in a SpotifyUri::Track
        let uri = SpotifyUri::Track { id: spotify_id };
        self.player.load(uri, true, 0);
        Ok(())
    }

    pub fn pause(&self) {
        self.player.pause();
    }

    pub fn resume(&self) {
        self.player.play();
    }

    pub fn stop(&self) {
        self.player.stop();
    }

    pub fn set_volume(&self, volume: u16) {
        // Emit volume change event to update the volume getter
        self.player.emit_volume_changed_event(volume);
    }

    pub fn seek(&self, position_ms: u32) {
        self.player.seek(position_ms);
    }

    pub fn get_event_receiver(&mut self) -> &mut mpsc::UnboundedReceiver<PlayerEvent> {
        &mut self.event_receiver
    }

    /// Get user's playlists with pagination support.
    /// Returns (playlists, has_more).
    pub async fn get_user_playlists(&self, offset: u32) -> Result<(Vec<(String, String)>, bool)> {
        // (playlist_name, playlist_id)
        let access_token = self.access_token.as_ref().ok_or_else(|| {
            anyhow::anyhow!(
                "Access token not available for API calls. Please use OAuth authentication."
            )
        })?;

        let client = reqwest::Client::new();
        let url = format!(
            "https://api.spotify.com/v1/me/playlists?limit=50&offset={}",
            offset
        );

        let response = client
            .get(url)
            .header("Authorization", format!("Bearer {}", access_token))
            .send()
            .await
            .context("Failed to send playlists request")?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!(
                "Failed to fetch playlists: {} - {}",
                status,
                body
            ));
        }

        let json: serde_json::Value = response
            .json()
            .await
            .context("Failed to parse playlists response")?;

        let mut playlists = Vec::new();
        if let Some(items) = json["items"].as_array() {
            for item in items {
                let name = item["name"]
                    .as_str()
                    .unwrap_or("Unknown Playlist")
                    .to_string();
                let id = item["id"].as_str().unwrap_or("").to_string();
                if !id.is_empty() {
                    playlists.push((name, id));
                }
            }
        }

        let has_more = json.get("next").and_then(|n| n.as_str()).is_some();

        Ok((playlists, has_more))
    }

    pub async fn get_playlist_tracks(
        &self,
        playlist_id: &str,
    ) -> Result<Vec<(String, String, String)>> {
        // (display_name, track_uri, artist_name)
        let access_token = self.access_token.as_ref().ok_or_else(|| {
            anyhow::anyhow!(
                "Access token not available for API calls. Please use OAuth authentication."
            )
        })?;

        let client = reqwest::Client::new();
        let url = format!(
            "https://api.spotify.com/v1/playlists/{}/tracks?limit=100",
            playlist_id
        );

        let response = client
            .get(&url)
            .header("Authorization", format!("Bearer {}", access_token))
            .send()
            .await
            .context("Failed to send playlist tracks request")?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!(
                "Failed to fetch playlist tracks: {} - {}",
                status,
                body
            ));
        }

        let json: serde_json::Value = response
            .json()
            .await
            .context("Failed to parse playlist tracks response")?;

        let mut tracks = Vec::new();
        if let Some(items) = json["items"].as_array() {
            for item in items {
                if let Some(track) = item["track"].as_object() {
                    if track["type"].as_str() != Some("track") {
                        continue; // Skip non-track items (local tracks, etc.)
                    }

                    let name = track["name"]
                        .as_str()
                        .unwrap_or("Unknown Track")
                        .to_string();

                    let id = track["id"].as_str().unwrap_or("").to_string();

                    if id.is_empty() {
                        continue;
                    }

                    let artist_name = track["artists"]
                        .as_array()
                        .and_then(|artists| artists.first())
                        .and_then(|artist| artist["name"].as_str())
                        .unwrap_or("Unknown Artist")
                        .to_string();

                    let uri = format!("spotify:track:{}", id);
                    let display_name = format!("{} - {}", artist_name, name);
                    tracks.push((display_name, uri, artist_name));
                }
            }
        }

        Ok(tracks)
    }

    /// Get user's saved podcasts (shows) with pagination support.
    /// Returns (podcasts, has_more).
    pub async fn get_saved_shows(&self, offset: u32) -> Result<(Vec<(String, String)>, bool)> {
        // (podcast_name, podcast_id) - Spotify API uses "shows" for podcasts
        let access_token = self.access_token.as_ref().ok_or_else(|| {
            anyhow::anyhow!(
                "Access token not available for API calls. Please use OAuth authentication."
            )
        })?;

        let client = reqwest::Client::new();
        let url = format!(
            "https://api.spotify.com/v1/me/shows?limit=50&offset={}",
            offset
        );

        let response = client
            .get(url)
            .header("Authorization", format!("Bearer {}", access_token))
            .send()
            .await
            .context("Failed to send saved shows request")?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!(
                "Failed to fetch saved shows: {} - {}",
                status,
                body
            ));
        }

        let json: serde_json::Value = response
            .json()
            .await
            .context("Failed to parse saved shows response")?;

        let mut shows = Vec::new();
        if let Some(items) = json["items"].as_array() {
            for item in items {
                if let Some(show) = item["show"].as_object() {
                    let name = show["name"].as_str().unwrap_or("Unknown Show").to_string();
                    let id = show["id"].as_str().unwrap_or("").to_string();
                    if !id.is_empty() {
                        shows.push((name, id));
                    }
                }
            }
        }

        let has_more = json.get("next").and_then(|n| n.as_str()).is_some();

        Ok((shows, has_more))
    }

    pub async fn get_show_episodes(&self, show_id: &str) -> Result<Vec<(String, String, String)>> {
        // (display_name, episode_uri, show_name)
        let access_token = self.access_token.as_ref().ok_or_else(|| {
            anyhow::anyhow!(
                "Access token not available for API calls. Please use OAuth authentication."
            )
        })?;

        let client = reqwest::Client::new();
        let url = format!(
            "https://api.spotify.com/v1/shows/{}/episodes?limit=50&market=US",
            show_id
        );

        let response = client
            .get(&url)
            .header("Authorization", format!("Bearer {}", access_token))
            .send()
            .await
            .context("Failed to send show episodes request")?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!(
                "Failed to fetch show episodes: {} - {}",
                status,
                body
            ));
        }

        let json: serde_json::Value = response
            .json()
            .await
            .context("Failed to parse show episodes response")?;

        let mut episodes = Vec::new();
        if let Some(items) = json["items"].as_array() {
            for item in items {
                let name = item["name"]
                    .as_str()
                    .unwrap_or("Unknown Episode")
                    .to_string();

                let id = item["id"].as_str().unwrap_or("").to_string();

                if id.is_empty() {
                    continue;
                }

                let show_name = item["show"]
                    .as_object()
                    .and_then(|show| show["name"].as_str())
                    .unwrap_or("Unknown Show")
                    .to_string();

                let uri = format!("spotify:episode:{}", id);
                let display_name = format!("{} - {}", show_name, name);
                episodes.push((display_name, uri, show_name));
            }
        }

        Ok(episodes)
    }

    pub async fn play_episode(&self, episode_uri: &str) -> Result<()> {
        // Parse Spotify URI (e.g., spotify:episode:4iV5W9uYEdYUVa79Axb7Rh)
        let spotify_id = if episode_uri.starts_with("spotify:") {
            let parts: Vec<&str> = episode_uri.split(':').collect();
            if parts.len() >= 3 {
                let id_str = parts[2];
                SpotifyId::from_base62(id_str)
                    .or_else(|_| SpotifyId::from_base16(id_str))
                    .context("Failed to parse Spotify ID from URI")?
            } else {
                return Err(anyhow::anyhow!(
                    "Invalid Spotify URI format: {}",
                    episode_uri
                ));
            }
        } else {
            SpotifyId::from_base62(episode_uri)
                .or_else(|_| SpotifyId::from_base16(episode_uri))
                .context("Failed to parse Spotify ID. Expected URI (spotify:episode:...) or base62/base16 ID")?
        };

        // In librespot 0.8, we need to wrap the ID in a SpotifyUri::Episode
        let uri = SpotifyUri::Episode { id: spotify_id };
        self.player.load(uri, true, 0);
        Ok(())
    }

    /// Search tracks via Spotify Web API.
    /// Returns (results, has_more) where has_more indicates if more results are available.
    pub async fn search_tracks(
        &self,
        query: &str,
        limit: u32,
        offset: u32,
    ) -> Result<(Vec<(String, String, String)>, bool)> {
        // Use Spotify Web API for search
        // Get access token from stored token or try to get from session
        let access_token = if let Some(token) = &self.access_token {
            token.clone()
        } else {
            // Try to get from session - this might not be available in librespot
            return Err(anyhow::anyhow!(
                "Access token not available for API calls. Please use OAuth authentication."
            ));
        };

        let client = reqwest::Client::new();
        let url = format!(
            "https://api.spotify.com/v1/search?q={}&type=track&limit={}&offset={}",
            urlencoding::encode(query),
            limit,
            offset
        );

        let response = client
            .get(&url)
            .header("Authorization", format!("Bearer {}", access_token))
            .send()
            .await
            .context("Failed to send search request")?;

        let json: serde_json::Value = response
            .json()
            .await
            .context("Failed to parse search response")?;

        let mut results = Vec::new();
        if let Some(tracks) = json.get("tracks").and_then(|t| t.get("items")) {
            if let Some(items) = tracks.as_array() {
                for item in items {
                    if let (Some(name), Some(id), Some(artists)) = (
                        item.get("name").and_then(|n| n.as_str()),
                        item.get("id").and_then(|i| i.as_str()),
                        item.get("artists").and_then(|a| a.as_array()),
                    ) {
                        let artist_name = artists
                            .first()
                            .and_then(|a| a.get("name"))
                            .and_then(|n| n.as_str())
                            .unwrap_or("Unknown Artist");

                        let uri = format!("spotify:track:{}", id);
                        let display_name = format!("{} - {}", artist_name, name);
                        results.push((display_name, uri, artist_name.to_string()));
                    }
                }
            }
        }

        // Determine if there are more results available
        let has_more = json
            .get("tracks")
            .and_then(|t| t.get("next"))
            .and_then(|n| n.as_str())
            .is_some();

        Ok((results, has_more))
    }
}
