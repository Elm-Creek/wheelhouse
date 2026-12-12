#!/bin/sh
# macOS: sign a program with this machine's own "Wheelhouse Local" identity,
# creating the identity the first time. The keychain decides which program
# may read the daemon's keys by its signature; an unsigned build looks like a
# new program after every upgrade and the keychain asks again. A fixed
# identity makes every build the same program.
#
# The identity lives in its own keychain file beside the daemon's data, with
# a random password kept next to it, so signing never needs a prompt. It
# proves nothing to anyone else and is used for nothing else.
set -eu
[ "$(uname)" = Darwin ] || exit 0
PROGRAM="$1"
IDENTIFIER="$2"
# A released build signed with a Developer ID is already the same program
# from one version to the next. Leave its signature alone.
if /usr/bin/codesign -dvv "$PROGRAM" 2>&1 | grep -q "Authority=Developer ID Application"; then
  exit 0
fi
DIR="${WHEELHOUSE_SIGNING_DIR:-$HOME/Library/Application Support/wheelhouse}"
KC="$DIR/signing.keychain-db"
PASS_FILE="$DIR/signing.pass"
NAME="Wheelhouse Local"
mkdir -p "$DIR"
chmod 700 "$DIR"

if [ ! -f "$KC" ] || [ ! -f "$PASS_FILE" ]; then
  rm -f "$KC" "$PASS_FILE"
  T=$(mktemp -d)
  trap 'rm -rf "$T"' EXIT
  (umask 077; /usr/bin/openssl rand -hex 24 > "$PASS_FILE")
  PASS=$(cat "$PASS_FILE")
  cat > "$T/cert.conf" <<CONF
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no
[dn]
CN = $NAME
[ext]
basicConstraints = critical,CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
CONF
  /usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 7300 -config "$T/cert.conf" -keyout "$T/key.pem" -out "$T/cert.pem" 2>/dev/null
  /usr/bin/openssl pkcs12 -export -inkey "$T/key.pem" -in "$T/cert.pem" -name "$NAME" -out "$T/id.p12" -passout "pass:$PASS"
  security create-keychain -p "$PASS" "$KC"
  security set-keychain-settings "$KC"
  security unlock-keychain -p "$PASS" "$KC"
  security import "$T/id.p12" -k "$KC" -P "$PASS" -T /usr/bin/codesign >/dev/null
  security set-key-partition-list -S apple-tool:,apple: -s -k "$PASS" "$KC" >/dev/null
  echo "Created the signing identity \"$NAME\" in $KC"
fi
security unlock-keychain -p "$(cat "$PASS_FILE")" "$KC"
HASH=$(security find-certificate -c "$NAME" -Z "$KC" | awk '/SHA-1/{print $NF}')
codesign --force --keychain "$KC" -s "$HASH" --identifier "$IDENTIFIER" "$PROGRAM"
