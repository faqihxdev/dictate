#!/bin/zsh
# Builds Dictate on the Mac, signs it with the local signing identity and
# installs it to /Applications. Reads the signing keychain password from stdin.
# A stable signature keeps macOS's Microphone and Accessibility grants across rebuilds.
set -euo pipefail
read -r PW
export PATH="/opt/homebrew/bin:$HOME/.cargo/bin:$PATH"
eval "$(fnm env)"
cd "$(dirname "$0")/.."

pnpm install --frozen-lockfile >/dev/null
pnpm tauri build --bundles app

APP=src-tauri/target/release/bundle/macos/Dictate.app
KC="$HOME/Library/Keychains/dictate-signing.keychain-db"
security unlock-keychain -p "$PW" "$KC"
# codesign finds identities only in keychains on the search list.
security list-keychains -d user | grep -q dictate-signing ||
  security list-keychains -d user -s "$HOME/Library/Keychains/login.keychain-db" "$KC"
codesign --force --sign "Dictate Local Signing" "$APP" || { security lock-keychain "$KC"; exit 1; }
security lock-keychain "$KC"
codesign --verify --strict "$APP"

pkill -x dictate || true
while pgrep -xq dictate; do sleep 0.2; done
rm -rf /Applications/Dictate.app
cp -R "$APP" /Applications/Dictate.app
open /Applications/Dictate.app
echo "installed and started /Applications/Dictate.app"
