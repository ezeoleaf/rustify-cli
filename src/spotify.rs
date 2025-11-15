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
use std::sync::Arc;
use tokio::sync::mpsc;

use crate::config::Config;

pub struct SpotifyClient {
    session: Arc<Session>,
    player: Arc<Player>,
    event_receiver: mpsc::UnboundedReceiver<PlayerEvent>,
    access_token: Option<String>, // Store access token for API calls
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

        let (credentials, stored_token) = if let Some(access_token) = &config.spotify.access_token {
            // Use existing access token if available
            log::info!("Using existing access token for authentication");
            (
                Credentials::with_access_token(access_token.clone()),
                Some(access_token.clone()),
            )
        } else if let Some(client_id) = &config.spotify.client_id {
            // Use OAuth flow to get access token
            log::info!("Initiating OAuth flow to get access token");

            let redirect_uri = "http://localhost:8888/callback";
            let scopes = vec![
                "streaming",
                "user-read-playback-state",
                "user-modify-playback-state",
                "user-read-email", // Needed for Web API access
            ];

            let oauth_client = OAuthClientBuilder::new(client_id, redirect_uri, scopes)
                .open_in_browser()
                .with_custom_message("Authentication successful! You can close this page and return to the terminal.")
                .build()
                .context("Failed to create OAuth client. Make sure your client_id is valid.")?;

            // Note: get_access_token() is synchronous and will:
            // 1. Generate auth URL and print it (or open browser if open_in_browser() was called)
            // 2. Wait for callback on localhost:8888
            let token_info = oauth_client
                .get_access_token()
                .context("Failed to get access token via OAuth. Make sure you authorized the app and the redirect URI matches your Spotify app settings.")?;

            log::info!("Successfully obtained access token via OAuth");
            let token = token_info.access_token.clone();
            (Credentials::with_access_token(token.clone()), Some(token))
        } else if let (Some(username), Some(password)) =
            (&config.spotify.username, &config.spotify.password)
        {
            // Fallback to username/password (may not work anymore)
            log::warn!("Using username/password authentication (deprecated by Spotify)");
            (Credentials::with_password(username, password), None)
        } else {
            return Err(anyhow::anyhow!(
                "No authentication method configured. Please provide either:\n\
                1. OAuth credentials (client_id and client_secret) in config, or\n\
                2. An existing access_token in config"
            ));
        };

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
        })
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

    pub async fn search_tracks(
        &self,
        query: &str,
        limit: u32,
    ) -> Result<Vec<(String, String, String)>> {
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
            "https://api.spotify.com/v1/search?q={}&type=track&limit={}",
            urlencoding::encode(query),
            limit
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

        Ok(results)
    }
}
