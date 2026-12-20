#!/bin/sh
set -eu

root=${CARGO_INSTALL_ROOT:-"$HOME/.local"}
apps=${XDG_DATA_HOME:-"$HOME/.local/share"}/applications

cargo install --locked --path "$(dirname "$0")" --root "$root"

binary=$(realpath "$root/bin/laiturinaytto")
# Desktop entries unescape strings before parsing the quoted Exec argument.
exec_path=$(printf '%s' "$binary" | sed 's/["`$\\]/\\&/g; s/\\/\\\\/g; s/%/%%/g')
mkdir -p "$apps"
cat > "$apps/laiturinaytto.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Laiturinäyttö
Comment=Emulate Helsinki’s old metro platform signs
Exec="$exec_path"
Terminal=false
Categories=Utility;
EOF
