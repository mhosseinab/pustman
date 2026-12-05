#!/usr/bin/env bash
# One-time container setup for the design harness (Linux, root). Idempotent.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
out="${DESIGN_HARNESS_DIR:-$here/../../target/design-harness}"
# One CA per machine: the mock on :443 is shared by every checkout, so all must trust the same CA.
ca=/var/tmp/pustman-design-harness-ca
mkdir -p "$ca"
apt-get install -y -q xvfb xdotool faketime imagemagick mesa-vulkan-drivers openssl fonts-jetbrains-mono >/dev/null
for host in api.dev.orbit.example shop.dev.orbit.example self-signed.orbit.test; do
  grep -q " $host\$" /etc/hosts || echo "127.0.0.1 $host" >> /etc/hosts
done
if [ ! -f "$ca/leaf.pem" ]; then
  faketime "2025-01-01 00:00:00" openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=Pustman design harness CA" \
    -keyout "$ca/ca.key" -out "$ca/ca.pem" 2>/dev/null
  openssl req -newkey rsa:2048 -nodes -subj "/CN=api.dev.orbit.example" \
    -keyout "$ca/leaf.key" -out "$ca/leaf.csr" 2>/dev/null
  printf "subjectAltName=DNS:api.dev.orbit.example,DNS:shop.dev.orbit.example\n" > "$ca/ext"
  faketime "2025-01-01 00:00:00" openssl x509 -req -in "$ca/leaf.csr" -CA "$ca/ca.pem" -CAkey "$ca/ca.key" \
    -CAcreateserial -days 3650 -extfile "$ca/ext" -out "$ca/leaf.pem" 2>/dev/null
fi
fc-list : family | grep -qi "^Inter" || echo "warning: Inter font missing" >&2
fc-list : family | grep -qi "JetBrains Mono" || echo "warning: JetBrains Mono font missing" >&2
echo "design harness ready: $out"
