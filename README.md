# rustify-cli

A terminal-based Spotify player built with Rust.

## Features

- 🎵 Stream music from Spotify using librespot
- 🎨 Hacky terminal UI powered by ratatui
- 🔊 Audio output via rodio or cpal
- ⚙️ Configuration management with TOML
- ⚡ Async runtime with tokio

## Stack

- **Spotify streaming**: [librespot](https://github.com/librespot-org/librespot)
- **Audio output**: [rodio](https://github.com/RustAudio/rodio) / [cpal](https://github.com/RustAudio/cpal)
- **Terminal UI**: [ratatui](https://github.com/ratatui-org/ratatui)
- **Configuration**: [serde](https://github.com/serde-rs/serde) / [toml](https://github.com/toml-rs/toml)
- **Async runtime**: [tokio](https://tokio.rs/)

## Installation

### Prerequisites

- Rust 1.88+ (latest stable version recommended)
- Spotify Premium account (required for librespot)

**Note:** If you encounter build errors related to `home` crate, you may need to upgrade your Rust toolchain:
```bash
rustup update stable
```

### Build from source

```bash
git clone <repository-url>
cd rustify-cli
cargo build --release
```

The binary will be located at `target/release/rustify-cli`.

## Configuration

On first run, rustify-cli will create a configuration file at:

- **Linux**: `~/.config/rustify-cli/config.toml`
- **macOS**: `~/Library/Application Support/rustify-cli/config.toml`
- **Windows**: `%APPDATA%\rustify-cli\config.toml`

Edit the configuration file to add your Spotify credentials. **OAuth2 is recommended** as Spotify has deprecated username/password authentication:

```toml
[spotify]
# OAuth2 credentials (recommended)
client_id = "your_spotify_client_id"  # Get from https://developer.spotify.com/dashboard
# Optionally, if you already have tokens:
# access_token = "your_access_token"
# refresh_token = "your_refresh_token"

# Legacy username/password (deprecated, may not work)
# username = "your_spotify_username"
# password = "your_spotify_password"

device_name = "rustify-cli"
bitrate = "320"  # Options: "96", "160", "320"
volume = 65535   # 0-65535

[audio]
backend = "rodio"  # Options: "rodio", "cpal"
device = null      # Optional: specific audio device name

[ui]
theme = "default"
```

### Setting up OAuth2

1. Go to [Spotify Developer Dashboard](https://developer.spotify.com/dashboard)
2. Create a new app or select an existing one
3. Add `http://localhost:8888/callback` as a Redirect URI in your app settings
4. Copy your Client ID and add it to the config file as `client_id`
5. Run the application - it will open a browser for authentication on first run

## Usage

```bash
rustify-cli
```

### Controls

- `q` - Quit the application
- `Space` - Play/Pause
- `↑`/`↓` - Navigate tracks
- `Enter` - Select track

## Development

```bash
# Run in development mode
cargo run

# Run with logging
RUST_LOG=debug cargo run
```

## License

MIT

