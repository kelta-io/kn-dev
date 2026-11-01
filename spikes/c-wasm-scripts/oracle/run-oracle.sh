#!/usr/bin/env bash
# Ground truth: runs corpus/corpus.json through today's real GraalVmScriptExecutor.
#
# The reference sources (GraalVmScriptExecutor, the ScriptExecutor SPI and the runtime-core
# classes they pull in) are compiled read-only from $KELTA_REF into oracle/build/, against the
# exact GraalVM polyglot version the reference pins (25.0.5, runtime-module-integration/pom.xml).
# The JVM runs with the production image's timezone and locale (eclipse-temurin:25-jre-alpine:
# TZ unset = UTC, LANG=en_US.UTF-8) so Date and Intl output matches a worker pod.
#
# Usage: oracle/run-oracle.sh [extra ScriptOracle args]   (KELTA_REF, KN_JAVA_HOME, M2 overridable)
#   ORACLE_CORPUS  corpus file (default corpus/corpus.json); ORACLE_OUT  result file
#   ORACLE_BUILD   class output dir (default oracle/build); ORACLE_SKIP_COMPILE=1 reuses it
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SPIKE="$(dirname "$HERE")"
KELTA_REF="${KELTA_REF:-/tmp/claude-1000/-home-craig-GitHub-emf/459fbf38-da6a-40ad-9d06-12714e4e8bf8/scratchpad/ref-kelta}"
JAVA_HOME="${KN_JAVA_HOME:-/usr/lib/jvm/java-25-openjdk-amd64}"
M2="${M2:-$HOME/.m2/repository}"
BUILD="${ORACLE_BUILD:-$HERE/build}"
CORPUS="${ORACLE_CORPUS:-$SPIKE/corpus/corpus.json}"
OUT="${ORACLE_OUT:-$HERE/expected.json}"
XMX="${ORACLE_XMX:-1g}"

jar() { # group-path artifact version
  local p="$M2/$1/$2/$3/$2-$3.jar"
  [[ -f "$p" ]] || { echo "missing jar: $p" >&2; exit 1; }
  printf '%s' "$p"
}

G=25.0.5
CP_JARS=(
  "$(jar org/graalvm/polyglot polyglot $G)"
  "$(jar org/graalvm/js js-language $G)"
  "$(jar org/graalvm/regex regex $G)"
  "$(jar org/graalvm/truffle truffle-api $G)"
  "$(jar org/graalvm/truffle truffle-runtime $G)"
  "$(jar org/graalvm/truffle truffle-compiler $G)"
  "$(jar org/graalvm/sdk collections $G)"
  "$(jar org/graalvm/sdk nativeimage $G)"
  "$(jar org/graalvm/sdk word $G)"
  "$(jar org/graalvm/sdk jniutils $G)"
  "$(jar org/graalvm/shadowed icu4j $G)"
  "$(jar org/graalvm/shadowed xz $G)"
  "$(jar org/slf4j slf4j-api 2.0.17)"
  "$(jar io/opentelemetry opentelemetry-context 1.55.0)"
  "$(jar io/opentelemetry opentelemetry-common 1.55.0)"
  "$(jar org/springframework spring-core 7.0.10)"
  "$(jar tools/jackson/core jackson-core 3.1.7)"
  "$(jar tools/jackson/core jackson-databind 3.1.7)"
  "$(jar com/fasterxml/jackson/core jackson-annotations 2.21)"
)
CP="$(IFS=:; echo "${CP_JARS[*]}")"

INTEG="$KELTA_REF/kelta-platform/runtime/runtime-module-integration/src/main/java"
RC="$KELTA_REF/kelta-platform/runtime/runtime-core/src/main/java"

if [[ "${ORACLE_SKIP_COMPILE:-0}" != 1 ]]; then
  rm -rf "$BUILD" && mkdir -p "$BUILD"
  "$JAVA_HOME/bin/javac" -nowarn -proc:none -d "$BUILD" -cp "$CP" \
    -sourcepath "$INTEG:$RC" \
    "$INTEG/io/kelta/runtime/module/integration/spi/graalvm/GraalVmScriptExecutor.java" \
    "$HERE/src/io/kelta/spike/ScriptOracle.java"
fi

"$JAVA_HOME/bin/java" -Xmx"$XMX" -Duser.timezone=UTC -Duser.language=en -Duser.country=US \
  -Dpolyglot.engine.WarnInterpreterOnly=false \
  -cp "$BUILD:$CP" io.kelta.spike.ScriptOracle "$CORPUS" "$OUT" "$@"
