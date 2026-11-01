#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
JAVA_HOME="${ORACLE_JAVA_HOME:-/usr/lib/jvm/java-25-openjdk-amd64}"
# MAIN=Bench runs the benchmark instead of the vector/probe oracle.
exec "$JAVA_HOME/bin/java" -cp "out/classes:$(cat out/classpath)" "io.kelta.runtime.formula.${MAIN:-Oracle}" "$@"
