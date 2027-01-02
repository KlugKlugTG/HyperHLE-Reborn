#!/bin/bash
# Installs the achievement server on a Debian or Ubuntu of your own, or brings
# it up to date. Run it as root. See docs/self-hosting.md.
# It makes: the user "hyperhle", /opt/hyperhle (the program and its own
# Node.js), /var/lib/hyperhle (the data) and the service "hyperhle".
# It opens no port: the server only answers on this computer.
set -euo pipefail

REPOSITORY="${REPOSITORY:-https://github.com/KlugKlugTG/HyperHLE-Reborn.git}"
BRANCH="${BRANCH:-trunk}"
PORT="${PORT:-8787}"
NODE=22.24.0
HOME_DIR="${HOME_DIR:-/opt/hyperhle}"

[ "$(id -u)" = 0 ] || { echo "Please run this as root."; exit 1; }
# Before anything is changed. A phone with Termux and proot has none, too.
if [ "${ONLY_FILES:-}" != 1 ] && ! [ -d /run/systemd/system ]; then
    echo "This isn't the right place: no services can run here (there is no systemd)."
    echo "If this is an app on a phone, log in to the server first."
    exit 1
fi
case "$(uname -m)" in
    x86_64) ARCH=x64 ;;
    aarch64) ARCH=arm64 ;;
    *) echo "This processor isn't supported: $(uname -m)"; exit 1 ;;
esac

echo "== Programs"
if ! command -v git curl xz > /dev/null || ! [ -e /etc/ssl/certs/ca-certificates.crt ]; then
    apt-get update -q
    apt-get install -y -q git curl xz-utils ca-certificates
fi
id hyperhle > /dev/null 2>&1 || useradd --system --home-dir "$HOME_DIR" --shell /usr/sbin/nologin hyperhle
mkdir -p "$HOME_DIR"

echo "== Node.js $NODE"
if [ "$("$HOME_DIR/node/bin/node" -v 2> /dev/null || true)" != "v$NODE" ]; then
    FILE="node-v$NODE-linux-$ARCH.tar.xz"
    TEMPORARY="$(mktemp -d)"
    trap 'rm -rf "$TEMPORARY"' EXIT
    curl -fsSL "https://nodejs.org/dist/v$NODE/$FILE" -o "$TEMPORARY/$FILE"
    curl -fsSL "https://nodejs.org/dist/v$NODE/SHASUMS256.txt" -o "$TEMPORARY/sums"
    (cd "$TEMPORARY" && grep " $FILE\$" sums | sha256sum -c -)
    rm -rf "$HOME_DIR/node"
    mkdir "$HOME_DIR/node"
    tar -xJf "$TEMPORARY/$FILE" -C "$HOME_DIR/node" --strip-components=1
fi
export PATH="$HOME_DIR/node/bin:$PATH"

echo "== The server"
# BRANCH can also be the full hash of a commit, to install exactly that one.
SOURCE="$HOME_DIR/source"
if ! [ -d "$SOURCE/.git" ]; then
    git init -q "$SOURCE"
    git -C "$SOURCE" remote add origin "$REPOSITORY"
fi
git -C "$SOURCE" sparse-checkout set achievement-server achievement-database
git -C "$SOURCE" fetch -q --depth 1 --filter=blob:none origin "$BRANCH"
git -C "$SOURCE" checkout -q --detach FETCH_HEAD
echo "Commit: $(git -C "$SOURCE" rev-parse HEAD)"
cd "$HOME_DIR/source/achievement-server"
npm ci --no-audit --no-fund --loglevel=error

[ "${ONLY_FILES:-}" = 1 ] && { echo "Only the files, as wanted."; exit 0; }

echo "== The service"
cat > /etc/systemd/system/hyperhle.service <<UNIT
[Unit]
Description=HyperHLE achievement server
After=network-online.target
Wants=network-online.target

[Service]
User=hyperhle
StateDirectory=hyperhle
StateDirectoryMode=0700
WorkingDirectory=$HOME_DIR/source/achievement-server
Environment=DATA=/var/lib/hyperhle PORT=$PORT HOME=/var/lib/hyperhle
# For settings of your own, such as ADMIN_ACCOUNT_IDS=...
EnvironmentFile=-/etc/hyperhle.env
ExecStart=$HOME_DIR/node/bin/node scripts/self-host.mjs
Restart=always
RestartSec=5
NoNewPrivileges=yes
PrivateTmp=yes
ProtectHome=yes

[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable -q hyperhle
systemctl restart hyperhle
for _ in $(seq 30); do
    if curl -fsS "http://127.0.0.1:$PORT/v1/health" 2> /dev/null; then
        printf '\n\nIt works. The data is in /var/lib/hyperhle.\n'
        exit 0
    fi
    sleep 2
done
echo "It doesn't answer. These are its last messages:"
journalctl -u hyperhle -n 30 --no-pager
exit 1
