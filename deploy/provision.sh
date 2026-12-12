#!/usr/bin/env bash
# One-time provisioning of the OFDBox Reader web deployment. Run **as root** on the host.
#
# It exists to hand the deploy account just enough rights to publish builds, and no more:
# after this script has run, a deploy is a plain tar/scp upload as that account and needs no
# sudo at all. The nginx configuration stays root-owned, so the deploy account cannot change
# server behaviour no matter what it uploads.
#
#   sudo bash provision.sh <site> <account> [group]
#
set -euo pipefail

SITE="${1:?usage: provision.sh <site> <account> [group]}"
OWNER="${2:?usage: provision.sh <site> <account> [group]}"
GROUP="${3:-www-data}"

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SNIPPET_SRC="$HERE/nginx/ofdbox.conf"
SNIPPET_DST=/etc/nginx/snippets/ofdbox.conf
DEFAULT=/etc/nginx/sites-available/default

if [ "$(id -u)" -ne 0 ]; then
  echo "provision.sh must run as root" >&2
  exit 1
fi
if [ ! -f "$SNIPPET_SRC" ]; then
  echo "missing $SNIPPET_SRC (run this from the repository's deploy/ directory)" >&2
  exit 1
fi
if ! grep -qE '^[[:space:]]*root[[:space:]]+/var/www/html;' "$DEFAULT"; then
  echo "warning: $DEFAULT no longer serves /var/www/html; the snippet assumes it does" >&2
fi

echo "== 1/4 site directory =="
install -d -o "$OWNER" -g "$GROUP" -m 0755 "$SITE"
# nginx workers only need read/execute; the deploy account owns the tree.
chown -R "$OWNER:$GROUP" "$SITE"
find "$SITE" -type d -exec chmod 0755 {} +
find "$SITE" -type f -exec chmod 0644 {} +

echo "== 2/4 nginx snippet =="
install -d -m 0755 /etc/nginx/snippets
install -m 0644 "$SNIPPET_SRC" "$SNIPPET_DST"
# A checkout on Windows may carry CRLF, which nginx does not always parse as whitespace.
sed -i 's/\r$//' "$SNIPPET_DST"

echo "== 3/4 include into the default server =="
if grep -qF "snippets/ofdbox.conf" "$DEFAULT"; then
  echo "already included"
else
  cp -a "$DEFAULT" "$DEFAULT.ofdbox.bak"
  awk 'BEGIN{done=0} {print} /^[[:space:]]*server[[:space:]]*\{/ && !done {print "\tinclude /etc/nginx/snippets/ofdbox.conf;"; done=1}' \
    "$DEFAULT.ofdbox.bak" > "$DEFAULT"
fi

echo "== 4/4 validate and reload =="
if ! nginx -t; then
  # Never leave a config on disk that the next reload would pick up.
  if [ -f "$DEFAULT.ofdbox.bak" ]; then
    cp -a "$DEFAULT.ofdbox.bak" "$DEFAULT"
    echo "restored $DEFAULT from backup; nothing was reloaded" >&2
  fi
  exit 1
fi
systemctl reload nginx

cat <<EOF

done. The deploy account now owns $SITE and needs no sudo.

Deploy from the repository root:
  pwsh ./scripts/deploy-web.ps1

Optional, to read the access log while debugging:
  usermod -aG adm $OWNER
EOF
