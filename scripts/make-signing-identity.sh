#!/usr/bin/env bash
# Creates, once, the self-signed code-signing identity "Meetings Tracker Local Signing" in the login keychain and
# trusts it for code signing. scripts/build-mac.sh then signs every build with it, so macOS keeps the Microphone,
# Screen Recording and Accessibility grants across rebuilds (an ad hoc signature is a new app to TCC every time).
#
# The key never leaves the keychain; nothing is written into the repo. macOS may show a password dialog for the
# trust step. Re-running is safe: it stops if the identity already exists.
#
#   scripts/make-signing-identity.sh
set -euo pipefail
NAME="Meetings Tracker Local Signing"
KEYCHAIN="$HOME/Library/Keychains/login.keychain-db"
if security find-identity -v -p codesigning | grep -q "\"$NAME\""; then
  echo "[signing] '$NAME' already exists:"; security find-identity -v -p codesigning | grep "\"$NAME\""; exit 0
fi
TMP="$(mktemp -d)"; chmod 700 "$TMP"; trap 'rm -rf "$TMP"' EXIT
cat > "$TMP/req.cnf" <<CNF
[req]
distinguished_name = dn
x509_extensions = v3
prompt = no
[dn]
CN = $NAME
[v3]
basicConstraints = critical,CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
subjectKeyIdentifier = hash
CNF
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -keyout "$TMP/key.pem" -out "$TMP/cert.pem" -days 3650 -config "$TMP/req.cnf" 2>/dev/null
PW="$(/usr/bin/openssl rand -hex 16)"
/usr/bin/openssl pkcs12 -export -inkey "$TMP/key.pem" -in "$TMP/cert.pem" -out "$TMP/id.p12" -name "$NAME" -passout "pass:$PW"
security import "$TMP/id.p12" -k "$KEYCHAIN" -P "$PW" -T /usr/bin/codesign -T /usr/bin/security
# Trust it for code signing (user trust settings; this is the step that may ask for your password).
security add-trusted-cert -p codeSign -k "$KEYCHAIN" "$TMP/cert.pem"
echo "[signing] created:"
security find-identity -v -p codesigning | grep "\"$NAME\"" || { echo "[signing] identity not valid yet; check Keychain Access > login > My Certificates" >&2; exit 1; }
echo "[signing] next: MT_INSTALL=1 scripts/build-mac.sh, then grant the permissions once more."
