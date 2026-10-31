package io.kelta.spike;

import io.kelta.runtime.module.integration.spi.ScriptExecutor.ScriptExecutionRequest;
import io.kelta.runtime.module.integration.spi.ScriptExecutor.ScriptExecutionResult;
import io.kelta.runtime.module.integration.spi.graalvm.GraalVmScriptExecutor;
import tools.jackson.databind.JsonNode;
import tools.jackson.databind.ObjectMapper;
import tools.jackson.databind.json.JsonMapper;
import tools.jackson.databind.node.ArrayNode;
import tools.jackson.databind.node.ObjectNode;

import java.io.File;
import java.math.BigDecimal;
import java.time.Instant;
import java.time.LocalDate;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.UUID;

/**
 * Runs every corpus case through today's real {@code GraalVmScriptExecutor} (compiled from the
 * read-only reference snapshot) and records what it returns. This is the ground truth the Wasm
 * and rquickjs runners are compared against.
 *
 * <p>Usage: {@code ScriptOracle <corpus.json> <out.json> [--only id,id] [--skip-tag tag]
 * [--bench iterations]}
 *
 * <p>Bindings arrive as JSON. Jackson turns them into the same {@code LinkedHashMap} /
 * {@code ArrayList} / {@code Integer} / {@code Long} / {@code Double} / {@code Boolean} /
 * {@code String} values the consumers build from request JSON. A {@code {"$java": T, "v": s}}
 * object becomes a JDBC-style Java value instead (BigDecimal, Instant, java.sql.Date, UUID,
 * Long, Double), which is what a record read back from Postgres carries today.
 */
public final class ScriptOracle {

    private static final ObjectMapper MAPPER = JsonMapper.builder().build();

    private ScriptOracle() {}

    public static void main(String[] args) throws Exception {
        File corpusFile = new File(args[0]);
        File outFile = new File(args[1]);
        Set<String> only = null;
        Set<String> skipTags = new HashSet<>();
        int benchIterations = 0;
        for (int i = 2; i < args.length; i++) {
            switch (args[i]) {
                case "--only" -> only = new HashSet<>(Arrays.asList(args[++i].split(",")));
                case "--skip-tag" -> skipTags.add(args[++i]);
                case "--bench" -> benchIterations = Integer.parseInt(args[++i]);
                default -> throw new IllegalArgumentException("unknown arg " + args[i]);
            }
        }

        JsonNode corpus = MAPPER.readTree(corpusFile);
        int defaultTimeout = corpus.get("defaultTimeoutSeconds").asInt();
        GraalVmScriptExecutor executor = new GraalVmScriptExecutor(defaultTimeout);

        ObjectNode out = MAPPER.createObjectNode();
        out.put("reference", corpus.get("reference").asString());
        out.put("graalvmPolyglot", "25.0.5");
        out.put("javaVersion", System.getProperty("java.version"));
        out.put("javaVm", System.getProperty("java.vm.name"));
        out.put("userTimezone", java.util.TimeZone.getDefault().getID());
        out.put("userLocale", java.util.Locale.getDefault().toLanguageTag());
        out.put("defaultTimeoutSeconds", defaultTimeout);
        ArrayNode results = out.putArray("results");

        List<long[]> benchRows = new ArrayList<>();
        for (JsonNode c : corpus.get("cases")) {
            String id = c.get("id").asString();
            if (only != null && !only.contains(id)) {
                continue;
            }
            if (only == null && hasAnyTag(c, skipTags)) {
                continue;
            }
            ScriptExecutionRequest request = toRequest(c);
            ScriptExecutionResult r = executor.execute(request);

            ObjectNode row = results.addObject();
            row.put("id", id);
            row.put("success", r.success());
            row.put("outputJson", MAPPER.writeValueAsString(r.output()));
            row.set("outputTypes", MAPPER.valueToTree(describeTypes(r.output())));
            if (r.errorMessage() == null) {
                row.putNull("errorMessage");
            } else {
                row.put("errorMessage", r.errorMessage());
            }
            row.put("executionTimeMs", r.executionTimeMs());

            if (benchIterations > 0 && !hasAnyTag(c, Set.of("limit", "slow"))) {
                long[] ns = new long[benchIterations];
                for (int w = 0; w < 5; w++) {
                    executor.execute(toRequest(c));
                }
                for (int k = 0; k < benchIterations; k++) {
                    ScriptExecutionRequest req = toRequest(c);
                    long t0 = System.nanoTime();
                    executor.execute(req);
                    ns[k] = System.nanoTime() - t0;
                }
                benchRows.add(ns);
            }
        }

        if (!benchRows.isEmpty()) {
            List<Long> all = new ArrayList<>();
            for (long[] row : benchRows) {
                for (long v : row) {
                    all.add(v);
                }
            }
            all.sort(Long::compare);
            ObjectNode bench = out.putObject("bench");
            bench.put("invocations", all.size());
            bench.put("p50Micros", all.get(all.size() / 2) / 1000.0);
            bench.put("p90Micros", all.get((int) (all.size() * 0.90)) / 1000.0);
            bench.put("p99Micros", all.get((int) (all.size() * 0.99)) / 1000.0);
            bench.put("maxMicros", all.get(all.size() - 1) / 1000.0);
        }

        executor.close();
        MAPPER.writerWithDefaultPrettyPrinter().writeValue(outFile, out);
        System.out.println("oracle: " + results.size() + " cases -> " + outFile);
        // GraalVM keeps non-daemon threads alive after a timed-out context; exit explicitly.
        System.exit(0);
    }

    private static boolean hasAnyTag(JsonNode c, Set<String> tags) {
        JsonNode t = c.get("tags");
        if (t == null) {
            return false;
        }
        for (JsonNode tag : t) {
            if (tags.contains(tag.asString())) {
                return true;
            }
        }
        return false;
    }

    private static ScriptExecutionRequest toRequest(JsonNode c) {
        JsonNode src = c.get("source");
        String source = src == null || src.isNull() ? null : src.asString();
        JsonNode b = c.get("bindings");
        Map<String, Object> bindings = null;
        if (b != null && !b.isNull()) {
            bindings = new LinkedHashMap<>();
            for (Map.Entry<String, JsonNode> e : b.properties()) {
                bindings.put(e.getKey(), toJava(e.getValue()));
            }
        }
        int timeout = c.has("timeoutSeconds") ? c.get("timeoutSeconds").asInt() : 0;
        return new ScriptExecutionRequest(source, bindings, timeout);
    }

    private static Object toJava(JsonNode n) {
        if (n.isObject() && n.has("$java")) {
            String v = n.get("v").asString();
            return switch (n.get("$java").asString()) {
                case "BigDecimal" -> new BigDecimal(v);
                case "Instant" -> Instant.parse(v);
                case "SqlDate" -> java.sql.Date.valueOf(v);
                case "LocalDate" -> LocalDate.parse(v);
                case "UUID" -> UUID.fromString(v);
                case "Long" -> Long.valueOf(v);
                case "Double" -> Double.valueOf(v);
                default -> throw new IllegalArgumentException("unknown $java " + n);
            };
        }
        if (n.isObject()) {
            Map<String, Object> m = new LinkedHashMap<>();
            for (Map.Entry<String, JsonNode> e : n.properties()) {
                m.put(e.getKey(), toJava(e.getValue()));
            }
            return m;
        }
        if (n.isArray()) {
            List<Object> l = new ArrayList<>();
            for (JsonNode e : n) {
                l.add(toJava(e));
            }
            return l;
        }
        return MAPPER.convertValue(n, Object.class);
    }

    /** Java class of every leaf, so int/long/double distinctions are visible in the report. */
    private static Object describeTypes(Object v) {
        if (v instanceof Map<?, ?> m) {
            Map<String, Object> out = new java.util.TreeMap<>();
            for (Map.Entry<?, ?> e : m.entrySet()) {
                out.put(String.valueOf(e.getKey()), describeTypes(e.getValue()));
            }
            return out;
        }
        if (v instanceof List<?> l) {
            List<Object> out = new ArrayList<>();
            for (Object e : l) {
                out.add(describeTypes(e));
            }
            return out;
        }
        return v == null ? "null" : v.getClass().getSimpleName();
    }
}
