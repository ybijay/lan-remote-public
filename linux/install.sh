#!/bin/sh
# Installs lan-remote for this user only (no admin): the app in
# ~/.local/bin, and an entry with its icon in the app list.
#   ./install.sh               install or update
#   ./install.sh --uninstall   remove it again
set -eu
here=$(cd "$(dirname "$0")" && pwd)
bin="$HOME/.local/bin"
icons="$HOME/.local/share/icons"
apps="$HOME/.local/share/applications"

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$bin/lan-remote" "$icons/lan-remote.png" "$apps/lan-remote.desktop"
    echo "lan-remote removed. (Its settings stay in ~/.config/lan-remote; delete that folder too if you like.)"
    exit 0
fi

mkdir -p "$bin" "$icons" "$apps"
# Copy beside it, then rename over it: works even while lan-remote is
# open (copying onto a running program fails with "Text file busy").
cp "$here/lan-remote" "$bin/.lan-remote.new"
mv -f "$bin/.lan-remote.new" "$bin/lan-remote"
chmod +x "$bin/lan-remote"
cp "$here/lan-remote.png" "$icons/lan-remote.png"
cat > "$apps/lan-remote.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=lan-remote
Comment=See and control your other computer on your home network
Exec=$bin/lan-remote
Icon=$icons/lan-remote.png
Terminal=false
Categories=Network;RemoteAccess;
StartupWMClass=lan-remote
DESKTOP
update-desktop-database "$apps" 2>/dev/null || true

echo "Installed: $("$bin/lan-remote" --version 2>/dev/null)"
echo "Open it from your app list (search for lan-remote)."
if ! command -v zenity >/dev/null 2>&1; then
    echo "Note: its start window needs zenity: sudo apt install zenity"
fi
