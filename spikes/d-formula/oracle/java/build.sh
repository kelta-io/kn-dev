#!/usr/bin/env bash
# Compiles the reference Java formula engine straight from the Kelta snapshot (read-only) plus
# Spring annotation stubs and the Oracle runner. Usage: KELTA_REF=/path/to/snapshot ./build.sh
set -euo pipefail
cd "$(dirname "$0")"
: "${KELTA_REF:?set KELTA_REF to the Kelta snapshot root}"
JAVA_HOME="${ORACLE_JAVA_HOME:-/usr/lib/jvm/java-25-openjdk-amd64}"
M2="$HOME/.m2/repository"
CP="$M2/tools/jackson/core/jackson-databind/3.1.7/jackson-databind-3.1.7.jar:$M2/tools/jackson/core/jackson-core/3.1.7/jackson-core-3.1.7.jar:$M2/com/fasterxml/jackson/core/jackson-annotations/2.21/jackson-annotations-2.21.jar"
REF_SRC="$KELTA_REF/kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/formula"
rm -rf out && mkdir -p out/classes
"$JAVA_HOME/bin/javac" -d out/classes -cp "$CP" \
  $(find stubs -name '*.java') "$REF_SRC"/*.java src/io/kelta/runtime/formula/Oracle.java src/io/kelta/runtime/formula/Bench.java
echo "$CP" > out/classpath
echo "built reference Java formula engine from $REF_SRC"
