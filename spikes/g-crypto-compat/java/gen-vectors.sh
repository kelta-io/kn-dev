#!/usr/bin/env bash
# Regenerates vectors/*.json from today's Kelta (the reference) using its own classes.
#
# The reference sources are compiled read-only from $KELTA_REF (javac reads them, writes class
# files under java/build/), together with the exact library versions the reference resolves
# (Spring Boot 4.0.9 BOM: spring-security-crypto 7.0.8, nimbus-jose-jwt 10.4, samstevens totp
# 1.7.1, Jackson 3.1.7). Every key, secret and plaintext is synthetic and generated on the fly.
#
# Usage: java/gen-vectors.sh            (KELTA_REF, KN_JAVA_HOME and M2 may be overridden)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SPIKE="$(dirname "$HERE")"
KELTA_REF="${KELTA_REF:-/tmp/claude-1000/-home-craig-GitHub-emf/459fbf38-da6a-40ad-9d06-12714e4e8bf8/scratchpad/ref-kelta}"
JAVA_HOME="${KN_JAVA_HOME:-/usr/lib/jvm/java-25-openjdk-amd64}"
M2="${M2:-$HOME/.m2/repository}"
BUILD="$HERE/build"

if [[ ! -d "$KELTA_REF/kelta-worker" ]]; then
  echo "KELTA_REF=$KELTA_REF is not a Kelta checkout" >&2
  exit 1
fi

jar() { # group-path artifact version
  local p="$M2/$1/$2/$3/$2-$3.jar"
  [[ -f "$p" ]] || { echo "missing jar: $p" >&2; exit 1; }
  printf '%s' "$p"
}

CP_JARS=(
  "$(jar org/springframework/security spring-security-crypto 7.0.8)"
  "$(jar com/nimbusds nimbus-jose-jwt 10.4)"
  "$(jar dev/samstevens/totp totp 1.7.1)"
  "$(jar commons-codec commons-codec 1.19.0)"
  "$(jar commons-logging commons-logging 1.3.5)"
  "$(jar org/bouncycastle bcprov-jdk18on 1.82)"
  "$(jar org/slf4j slf4j-api 2.0.20)"
  "$(jar org/springframework spring-core 7.0.10)"
  "$(jar org/springframework spring-beans 7.0.10)"
  "$(jar org/springframework spring-context 7.0.10)"
  "$(jar org/springframework spring-web 7.0.10)"
  "$(jar org/springframework spring-jdbc 7.0.10)"
  "$(jar org/springframework/boot spring-boot 4.0.9)"
  "$(jar org/springframework/boot spring-boot-autoconfigure 4.0.9)"
  "$(jar tools/jackson/core jackson-core 3.1.7)"
  "$(jar tools/jackson/core jackson-databind 3.1.7)"
  "$(jar com/fasterxml/jackson/core jackson-annotations 2.21)"
  "$(jar com/github/ben-manes/caffeine caffeine 3.2.4)"
  "$(jar org/jspecify jspecify 1.0.0)"
)
CP="$(IFS=:; echo "${CP_JARS[*]}")"

W="$KELTA_REF/kelta-worker/src/main/java"
RC="$KELTA_REF/kelta-platform/runtime/runtime-core/src/main/java"
RE="$KELTA_REF/kelta-platform/runtime/runtime-events/src/main/java"
AU="$KELTA_REF/kelta-auth/src/main/java"
BI="$KELTA_REF/kelta-modules/billing/src/main/java"

# The reference classes the vectors are produced with. Anything they reference from the same
# repo is resolved from the source path below and compiled implicitly.
REF_SOURCES=(
  "$RC/io/kelta/crypto/EncryptionService.java"
  "$RC/io/kelta/crypto/EncryptionException.java"
  "$RC/io/kelta/runtime/service/FieldEncryptionService.java"
  "$W/io/kelta/worker/service/PortalTokens.java"
  "$W/io/kelta/worker/service/campaign/TrackingTokenService.java"
  "$W/io/kelta/worker/config/CampaignProperties.java"
  "$W/io/kelta/worker/service/telehealth/VisitTokenService.java"
  "$W/io/kelta/worker/service/telehealth/LiveKitTokenService.java"
  "$W/io/kelta/worker/service/mailbox/MailboxVerpService.java"
  "$W/io/kelta/worker/service/mailbox/inbound/GenericHmacInboundAdapter.java"
  "$W/io/kelta/worker/service/FlowWebhookPolicy.java"
  "$W/io/kelta/worker/service/push/WebPushCrypto.java"
  "$W/io/kelta/worker/service/push/ApnsPushProvider.java"
  "$W/io/kelta/worker/service/push/FcmPushProvider.java"
  "$W/io/kelta/worker/security/SnsSignatureVerifier.java"
  "$W/io/kelta/worker/module/ModuleAssertionSigner.java"
  "$W/io/kelta/worker/module/ModuleSignatureVerifier.java"
  "$AU/io/kelta/auth/federation/SamlCertificates.java"
  "$BI/io/kelta/modules/billing/StripeSignatureVerifier.java"
)

rm -rf "$BUILD"
mkdir -p "$BUILD/classes" "$BUILD/keys"

# Synthetic X.509 material (SNS signing cert, SAML SP credential). keytool is the only JDK tool
# that writes a certificate without BouncyCastle; the harness reads the private key back out of
# the PKCS#12 store.
for alias in sns saml; do
  "$JAVA_HOME/bin/keytool" -genkeypair -alias "$alias" -keyalg RSA -keysize 2048 \
    -sigalg SHA256withRSA -dname "CN=kn-spike-g-$alias, O=Synthetic" -validity 3650 \
    -keystore "$BUILD/keys/$alias.p12" -storetype PKCS12 -storepass changeit -keypass changeit \
    >/dev/null 2>&1
done

mapfile -t HARNESS < <(find "$HERE/src" -name '*.java' | sort)

"$JAVA_HOME/bin/javac" --release 25 -proc:none -nowarn -XDsuppressNotes -encoding UTF-8 \
  -d "$BUILD/classes" -cp "$CP" \
  -sourcepath "$W:$RC:$RE:$AU:$BI" -implicit:class \
  "${REF_SOURCES[@]}" "${HARNESS[@]}"

mkdir -p "$SPIKE/vectors"
"$JAVA_HOME/bin/java" -Dslf4j.internal.verbosity=WARN -cp "$BUILD/classes:$CP" \
  io.kelta.spike.VectorGen "$SPIKE/vectors" "$BUILD/keys"
