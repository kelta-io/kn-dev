#!/usr/bin/env bash
# Mints an ID token and an access token with the Rust signer (fixtures/jwk_set.json, today's
# Nimbus JWK_SET shape), then verifies both with Spring Security's NimbusJwtDecoder.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SPIKE="$(dirname "$HERE")"
JAVA_HOME="${KN_JAVA_HOME:-/usr/lib/jvm/java-25-openjdk-amd64}"
M2="${M2:-$HOME/.m2/repository}"
jar() { local p="$M2/$1/$2/$3/$2-$3.jar"; [[ -f "$p" ]] || { echo "missing jar: $p" >&2; exit 1; }; printf '%s' "$p"; }
CP_JARS=(
  "$(jar org/springframework/security spring-security-oauth2-jose 7.0.8)"
  "$(jar org/springframework/security spring-security-oauth2-core 7.0.8)"
  "$(jar org/springframework/security spring-security-core 7.0.8)"
  "$(jar org/springframework/security spring-security-crypto 7.0.8)"
  "$(jar com/nimbusds nimbus-jose-jwt 10.4)"
  "$(jar org/springframework spring-core 7.0.10)"
  "$(jar org/springframework spring-web 7.0.10)"
  "$(jar org/springframework spring-beans 7.0.10)"
  "$(jar commons-logging commons-logging 1.3.5)"
  "$(jar org/jspecify jspecify 1.0.0)"
)
CP="$(IFS=:; echo "${CP_JARS[*]}")"
mkdir -p "$HERE/classes" "$SPIKE/out/compat"
(cd "$SPIKE" && CARGO_BUILD_JOBS=6 ~/.cargo/bin/cargo run -q --release --bin mint -- \
  fixtures/jwk_set.json https://op.example.test out/compat/tokens.json)
"$JAVA_HOME/bin/javac" -d "$HERE/classes" -cp "$CP" "$HERE/VerifyWithSpring.java"
"$JAVA_HOME/bin/java" -cp "$HERE/classes:$CP" VerifyWithSpring "$SPIKE/out/compat/tokens.json" | tee "$SPIKE/out/compat/verify.txt"
