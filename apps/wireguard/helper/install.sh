#!/bin/bash
# Install (or remove) the root-owned helper the wireguard sidecar uses.
#
#   sudo ./install.sh              install or refresh (rerun after `brew upgrade wireguard-tools`)
#   sudo ./install.sh --uninstall  remove everything this script installed
#
# Installs:
#   /usr/local/sbin/bricolo-wg            the helper (root:wheel 755)
#   /usr/local/libexec/bricolo-wg/        root-owned copies of bash, wg-quick, wg, wireguard-go
#   /etc/sudoers.d/bricolo-wg             <you> may run only /usr/local/sbin/bricolo-wg without a password
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
SBIN=/usr/local/sbin/bricolo-wg
LIBEXEC=/usr/local/libexec/bricolo-wg
SUDOERS=/etc/sudoers.d/bricolo-wg
BREW=/opt/homebrew

[[ $EUID -eq 0 ]] || { echo "run with sudo: sudo $0 $*" >&2; exit 1; }
USER_NAME="${SUDO_USER:-}"
[[ -n $USER_NAME && $USER_NAME != root ]] || { echo "run with sudo from your own account" >&2; exit 1; }

if [[ ${1:-} == --uninstall ]]; then
	[[ -x $SBIN ]] && "$SBIN" killswitch off >/dev/null 2>&1 || true
	[[ -x $SBIN ]] && "$SBIN" down >/dev/null 2>&1 || true
	rm -f "$SUDOERS" "$SBIN" /etc/wireguard/bricolo.conf
	rm -rf "$LIBEXEC"
	echo "removed bricolo-wg helper, tools, sudo rule and config"
	exit 0
fi

for f in "$BREW/bin/wg" "$BREW/bin/wg-quick" "$BREW/bin/wireguard-go" "$BREW/bin/bash"; do
	[[ -x $f ]] || { echo "missing $f: run 'brew install wireguard-tools bash'" >&2; exit 1; }
done

# Root-owned copies, so nothing in the user's account changes what runs as root.
mkdir -p "$LIBEXEC"
install -o root -g wheel -m 755 "$(realpath "$BREW/bin/bash")" "$LIBEXEC/bash"
install -o root -g wheel -m 755 "$(realpath "$BREW/bin/wg")" "$LIBEXEC/wg"
install -o root -g wheel -m 755 "$(realpath "$BREW/bin/wireguard-go")" "$LIBEXEC/wireguard-go"
install -o root -g wheel -m 755 "$(realpath "$BREW/bin/wg-quick")" "$LIBEXEC/wg-quick"
chown root:wheel "$LIBEXEC"; chmod 755 "$LIBEXEC"
mkdir -p /usr/local/sbin
install -o root -g wheel -m 755 "$HERE/bricolo-wg" "$SBIN"

# The sudo rule, checked before it goes live.
TMP="$(mktemp)"
printf '%s ALL=(root) NOPASSWD: %s\n' "$USER_NAME" "$SBIN" >"$TMP"
visudo -cf "$TMP" >/dev/null
install -o root -g wheel -m 440 "$TMP" "$SUDOERS"
rm -f "$TMP"
visudo -c >/dev/null

# Retire the manual tunnel from before, if it is still up.
if [[ -f /var/run/wireguard/MS-only-US-MA.name ]]; then
	OLD="/Users/$USER_NAME/other/wireguard/MS-only-US-MA.conf"
	[[ -f $OLD ]] && "$LIBEXEC/bash" "$LIBEXEC/wg-quick" down "$OLD" >/dev/null 2>&1 && echo "brought down the old MS-only-US-MA tunnel"
fi

echo "installed: $SBIN, $LIBEXEC, $SUDOERS (for $USER_NAME)"
sudo -u "$USER_NAME" sudo -n "$SBIN" show >/dev/null && echo "check: $USER_NAME can run bricolo-wg without a password"
