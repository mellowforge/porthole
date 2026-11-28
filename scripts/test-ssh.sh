#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
export PORTHOLE_SSH_FIXTURE_DIR
PORTHOLE_SSH_FIXTURE_DIR=$(mktemp -d /tmp/porthole-ssh-fixture.XXXXXX)
compose=(docker compose -p "porthole-ssh-$$" -f src-tauri/tests/fixtures/ssh/compose.yml)
agent_pid=
cleanup() {
  if [[ -n "$agent_pid" ]]; then kill "$agent_pid" 2>/dev/null || true; fi
  "${compose[@]}" down --volumes --rmi local >/dev/null || true
  rm -rf -- "$PORTHOLE_SSH_FIXTURE_DIR"
}
trap cleanup EXIT

ssh-keygen -q -t ed25519 -C porthole-fixture -N fixture-passphrase -f "$PORTHOLE_SSH_FIXTURE_DIR/encrypted-key"
ssh-keygen -q -t ed25519 -C porthole-fixture -N '' -f "$PORTHOLE_SSH_FIXTURE_DIR/agent-key"
export SSH_AUTH_SOCK="$PORTHOLE_SSH_FIXTURE_DIR/agent.sock"
ssh-agent -D -a "$SSH_AUTH_SOCK" >/dev/null &
agent_pid=$!
for _ in {1..50}; do
  if [[ -S "$SSH_AUTH_SOCK" ]]; then break; fi
  sleep 0.1
done
ssh-add "$PORTHOLE_SSH_FIXTURE_DIR/agent-key"

(
  cd "$PORTHOLE_SSH_FIXTURE_DIR"
  openssl req -x509 -newkey rsa:2048 -nodes -keyout ca.key -out ca.crt -days 2 -subj '/CN=Porthole fixture CA'
  for server in pg-ssh-fixture mysql-ssh-fixture; do
    printf 'subjectAltName=DNS:%s\nextendedKeyUsage=serverAuth\n' "$server" > "$server.ext"
    openssl req -new -newkey rsa:2048 -nodes -keyout "$server.key" -out "$server.csr" -subj "/CN=$server"
    openssl x509 -req -in "$server.csr" -CA ca.crt -CAkey ca.key -CAcreateserial -out "$server.crt" -days 2 -extfile "$server.ext"
  done
) >"$PORTHOLE_SSH_FIXTURE_DIR/certificates.log" 2>&1 || {
  cat "$PORTHOLE_SSH_FIXTURE_DIR/certificates.log" >&2
  exit 1
}

"${compose[@]}" up -d --build --wait
bastion=$("${compose[@]}" port ssh-bastion 22)
export PORTHOLE_SSH_FIXTURE_PORT="${bastion##*:}"
if [[ "${1:-}" == --manual ]]; then
  printf 'SSH host 127.0.0.1, port %s, username porthole\n' "$PORTHOLE_SSH_FIXTURE_PORT"
  "${compose[@]}" exec -T ssh-bastion ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub
  printf 'PostgreSQL host pg-ssh-fixture, port 5432, database app_test, username postgres, password test\n'
  printf 'CA file %s/ca.crt\nSSH key %s/encrypted-key, passphrase fixture-passphrase\n' \
    "$PORTHOLE_SSH_FIXTURE_DIR" "$PORTHOLE_SSH_FIXTURE_DIR"
  read -r -p 'Press Return to stop the fixture. ' _
  exit
fi
cargo test --manifest-path src-tauri/Cargo.toml --locked --test ssh_integration -- --ignored
