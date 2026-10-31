#!/usr/bin/env bash
# Compiles and runs the Java oracle (reference CerbosPolicyGenerator, verbatim) on the fixtures.
set -euo pipefail
cd "$(dirname "$0")/.."
M=$HOME/.m2/repository
CP=$M/tools/jackson/core/jackson-databind/3.1.7/jackson-databind-3.1.7.jar:$M/tools/jackson/core/jackson-core/3.1.7/jackson-core-3.1.7.jar:$M/com/fasterxml/jackson/core/jackson-annotations/2.21/jackson-annotations-2.21.jar:$M/org/slf4j/slf4j-api/2.0.17/slf4j-api-2.0.17.jar:$M/org/springframework/spring-context/7.0.10/spring-context-7.0.10.jar
J=/usr/lib/jvm/java-25-openjdk-amd64/bin
rm -rf oracle/build && mkdir -p oracle/build
$J/javac -nowarn -cp "$CP" -d oracle/build $(find oracle/src -name '*.java')
$J/java -cp "oracle/build:$CP" io.kelta.spike.oracle.Oracle "$@"
