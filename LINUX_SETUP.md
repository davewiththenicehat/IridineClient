# IridineClient - Linux Setup Guide

## Prerequisites

This project is a Tauri + React application that requires Node.js, Rust, and system dependencies.

## Installation Steps

### 1. Update System Packages
```bash
sudo apt-get update
sudo apt-get upgrade -y
```

### 2. Install System Dependencies for Tauri
Tauri on Linux requires GTK, WebKit2, and development tools:

```bash
sudo apt-get install -y \
    build-essential \
    curl \
    wget \
    libssl-dev \
    openssl \
    pkg-config \
    libgtk-3-dev \
    libwebkit2gtk-4.1-dev \
    libappindicator3-dev \
    librsvg2-dev \
    patchelf
```

### 3. Install Rust

If you don't have Rust installed:
```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
source $HOME/.cargo/env
```

Update Rust if already installed:
```bash
rustup update
```

### 4. Install Node.js and npm

If you don't have Node.js installed:
```bash
curl -fsSL https://deb.nodesource.com/setup_20.x | sudo -E bash -
sudo apt-get install -y nodejs
```

### 5. Install Project Dependencies

```bash
cd /home/dave/Documents/SourceCode/IridineClient
npm install
```

## Building the Application

### Development Build (with hot reload)
```bash
npm run tauri dev
```

### Production Build
```bash
npm run tauri build
```

This creates an executable at: `src-tauri/target/release/terragona`

### Web Build Only (without Tauri)
```bash
npm run build
```

## Verification

After setup, verify everything is installed:
```bash
node --version      # Should show v20.x or higher
npm --version       # Should show 10.x or higher
rustc --version     # Should show 1.7x or higher
cargo --version     # Should show matching Rust version
```

## Troubleshooting

### "libwebkit2gtk-4.0-dev not found"
Update your package list and try again:
```bash
sudo apt-get update
sudo apt-get install -y libwebkit2gtk-4.1-dev
```

### "pkg-config not found during build"
Install pkg-config:
```bash
sudo apt-get install -y pkg-config
```

### "Failed to compile openssl"
Install SSL development headers:
```bash
sudo apt-get install -y libssl-dev
```

## Project Structure

- `src/` - React frontend code
- `src-tauri/` - Rust backend code
- `public/` - Static assets
- `index.html` - Entry point
- `package.json` - Node dependencies
- `src-tauri/Cargo.toml` - Rust dependencies
- `tauri.conf.json` - Tauri configuration

## Notes

- The project uses Vite for bundling
- TypeScript is configured for type safety
- The Rust backend handles system-level operations
- The executable will be named "terragona"
