use anyhow::Result;
use std::path::PathBuf;

mod audio;
mod config;
mod spotify;
mod ui;

use config::Config;
use ui::App;

#[tokio::main]
async fn main() -> Result<()> {
    // Only initialize logger if RUST_LOG is set, and use stderr to avoid interfering with TUI
    let env = env_logger::Env::default()
        .filter_or("RUST_LOG", "warn"); // Default to warn to reduce noise
    env_logger::Builder::from_env(env)
        .target(env_logger::Target::Stderr) // Log to stderr, not stdout
        .init();

    log::info!("Starting rustify-cli...");

    // Load configuration
    let config_path = get_config_path()?;
    let config = Config::load_or_create(&config_path)?;
    log::info!("Configuration loaded from: {:?}", config_path);

    // Initialize the application
    let mut app = App::new(config).await?;

    // Run the UI
    app.run().await?;

    Ok(())
}

pub fn get_config_path() -> Result<PathBuf> {
    // Try to get config directory from environment or use defaults
    let config_dir = if let Ok(home) = std::env::var("HOME") {
        // Unix-like systems (Linux, macOS)
        PathBuf::from(home).join(".config").join("rustify-cli")
    } else if let Ok(appdata) = std::env::var("APPDATA") {
        // Windows
        PathBuf::from(appdata).join("rustify-cli")
    } else {
        // Fallback to current directory
        PathBuf::from(".").join("rustify-cli")
    };
    
    Ok(config_dir.join("config.toml"))
}

