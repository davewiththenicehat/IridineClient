#!/bin/bash
# IridineClient Linux Setup Script
# This script sets up the development environment for building IridineClient on Linux

set -e

echo "=== IridineClient Linux Setup ==="
echo ""
echo "This script requires sudo access. You will be prompted once."
sudo -v

# Step 1: Update system packages
echo "Step 1: Updating system packages..."
sudo apt-get update
sudo apt-get upgrade -y

# Step 2: Install system dependencies for Tauri
echo "Step 2: Installing system dependencies..."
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

# Step 3: Install Rust (if not already installed)
echo "Step 3: Installing Rust toolchain..."
if ! command -v rustc &> /dev/null; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
    source $HOME/.cargo/env
else
    echo "Rust is already installed: $(rustc --version)"
fi

# Step 4: Install Node.js and npm (if not already installed)
echo "Step 4: Installing Node.js and npm..."
if ! command -v node &> /dev/null; then
    curl -fsSL https://deb.nodesource.com/setup_20.x | sudo -E bash -
    sudo apt-get install -y nodejs
else
    echo "Node.js is already installed: $(node --version)"
fi

# Step 5: Install npm dependencies
echo "Step 5: Installing npm dependencies..."
npm install

# Step 6: Update Rust
echo "Step 6: Updating Rust..."
rustup update

# Step 7: Create application data directories
echo "Step 7: Creating application data directories..."
mkdir -p "$HOME/.local/share/iridine-client/logs/raw"
mkdir -p "$HOME/.local/share/iridine-client/logs/screen"

# Step 8: Verify installation
echo ""
echo "=== Verifying Installation ==="
echo "Node.js: $(node --version)"
echo "npm: $(npm --version)"
echo "Rust: $(rustc --version)"
echo "Cargo: $(cargo --version)"

echo ""
echo "=== Setup Complete! ==="
echo ""
echo "Application data directories created at:"
echo "  $HOME/.local/share/iridine-client/logs/"
echo ""
echo "To build the application:"
echo "  npm run build"
echo ""
echo "To run in development mode:"
echo "  npm run dev"
echo ""
echo "To run the Tauri desktop app:"
echo "  npm run tauri dev"
echo ""
