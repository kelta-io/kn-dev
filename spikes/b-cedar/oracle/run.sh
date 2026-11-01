#!/usr/bin/env bash
# Compiles and runs the Java oracle (reference CerbosPolicyGenerator, verbatim) on the fixtures.
# KN_ORACLE_SOURCES: .java files / directories to compile (default: oracle/src, the snapshot
# ef8810964 generator). The prod-clone half compiles the deployed generator instead (see
# scripts/prod-oracle.sh). KN_ORACLE_BUILD: class output directory (default oracle/build).
set -euo pipefail
cd "$(dirname "$0")/.."
M=$HOME/.m2/repository
CP=$M/tools/jackson/core/jackson-databind/3.1.7/jackson-databind-3.1.7.jar:$M/tools/jackson/core/jackson-core/3.1.7/jackson-core-3.1.7.jar:$M/com/fasterxml/jackson/core/jackson-annotations/2.21/jackson-annotations-2.21.jar:$M/org/slf4j/slf4j-api/2.0.17/slf4j-api-2.0.17.jar:$M/org/springframework/spring-context/7.0.10/spring-context-7.0.10.jar
# cel-java (CustomRuleCel's syntax check in the deployed generator) and what its parser needs
CP=$CP:$M/dev/cel/compiler/0.12.0/compiler-0.12.0.jar:$M/dev/cel/common/0.12.0/common-0.12.0.jar:$M/com/google/guava/guava/33.7.2-jre/guava-33.7.2-jre.jar:$M/com/google/protobuf/protobuf-java/4.32.0/protobuf-java-4.32.0.jar:$M/org/antlr/antlr4-runtime/4.13.2/antlr4-runtime-4.13.2.jar:$M/com/google/re2j/re2j/1.8/re2j-1.8.jar
J=/usr/lib/jvm/java-25-openjdk-amd64/bin
SOURCES=${KN_ORACLE_SOURCES:-oracle/src}
BUILD=${KN_ORACLE_BUILD:-oracle/build}
rm -rf "$BUILD" && mkdir -p "$BUILD"
# shellcheck disable=SC2086
$J/javac -nowarn -cp "$CP" -d "$BUILD" $(find $SOURCES -name '*.java')
$J/java -cp "$BUILD:$CP" io.kelta.spike.oracle.Oracle "$@"
