package io.kelta.runtime.formula;

import tools.jackson.databind.JsonNode;
import tools.jackson.databind.ObjectMapper;

import java.io.File;
import java.math.BigDecimal;
import java.time.Instant;
import java.time.LocalDate;
import java.time.LocalDateTime;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * Runs vectors and divergence probes against the reference Java formula engine, compiled from
 * the Kelta snapshot sources (never copied). Lives in the reference package to reach the
 * package-private cache-size constructor, exactly as FormulaEvaluatorTest does.
 *
 * Usage: Oracle vectors <file.vectors.json>...   |   Oracle probes <probes.json> <out.json>
 */
public final class Oracle {

    private static final ObjectMapper MAPPER = new ObjectMapper();

    static List<FormulaFunction> builtins() {
        return List.of(
            new BuiltInFunctions.Today(), new BuiltInFunctions.Now(), new BuiltInFunctions.IsBlank(),
            new BuiltInFunctions.BlankValue(), new BuiltInFunctions.If(), new BuiltInFunctions.And(),
            new BuiltInFunctions.Or(), new BuiltInFunctions.Not(), new BuiltInFunctions.Len(),
            new BuiltInFunctions.Contains(), new BuiltInFunctions.Upper(), new BuiltInFunctions.Lower(),
            new BuiltInFunctions.Trim(), new BuiltInFunctions.Text(), new BuiltInFunctions.Value(),
            new BuiltInFunctions.Round(), new BuiltInFunctions.Abs(), new BuiltInFunctions.Max(),
            new BuiltInFunctions.Min(), new BuiltInFunctions.Regex(), new BuiltInFunctions.DateDiff());
    }

    /** JSON → the Java types a record map carries; same as FormulaEvaluatorParityTest plus tags. */
    static Object toJava(JsonNode n) {
        if (n == null || n.isNull()) return null;
        if (n.isObject() && n.has("$t")) {
            String t = n.get("$t").asString();
            JsonNode v = n.get("v");
            return switch (t) {
                case "Double" -> v.asDouble();
                case "Integer" -> v.asInt();
                case "Long" -> Long.parseLong(v.asString());
                case "BigDecimal" -> new BigDecimal(v.asString());
                case "Instant" -> Instant.parse(v.asString());
                case "LocalDate" -> LocalDate.parse(v.asString());
                case "LocalDateTime" -> LocalDateTime.parse(v.asString());
                case "List" -> {
                    List<Object> l = new ArrayList<>();
                    v.forEach(x -> l.add(toJava(x)));
                    yield l;
                }
                case "Map" -> toJava(v);
                default -> throw new IllegalArgumentException("unknown tag " + t);
            };
        }
        if (n.isObject()) {
            Map<String, Object> m = new LinkedHashMap<>();
            n.propertyStream().forEach(e -> m.put(e.getKey(), toJava(e.getValue())));
            return m;
        }
        if (n.isArray()) {
            List<Object> l = new ArrayList<>();
            n.forEach(x -> l.add(toJava(x)));
            return l;
        }
        if (n.isInt() || n.isShort()) return n.intValue();
        if (n.isLong()) return n.longValue();
        if (n.isNumber()) return n.doubleValue();
        if (n.isBoolean()) return n.asBoolean();
        if (n.isString()) return n.asString();
        return n.toString();
    }

    @SuppressWarnings("unchecked")
    static Map<String, Object> ctx(JsonNode n) {
        Object o = toJava(n);
        return o instanceof Map ? (Map<String, Object>) o : new LinkedHashMap<>();
    }

    /** Same acceptance rules as FormulaEvaluatorParityTest.assertResultMatches. */
    static String check(Object actual, Throwable error, JsonNode expect) {
        boolean throwsExpected = expect.has("throws") && expect.get("throws").asBoolean();
        if (error != null) {
            if (!throwsExpected) return "unexpected " + error.getClass().getSimpleName() + ": " + error.getMessage();
            if (!(error instanceof FormulaException)) return "threw " + error.getClass().getSimpleName() + " (not FormulaException)";
            return null;
        }
        if (throwsExpected) return "expected FormulaException, got " + actual;
        JsonNode e = expect.has("value") ? expect.get("value") : expect.get("approx");
        if (e == null) return null;
        if (e.isNull()) return actual == null ? null : "expected null, got " + actual;
        if (e.isBoolean()) return Boolean.valueOf(e.asBoolean()).equals(actual) ? null : "got " + actual + ", expected " + e;
        if (e.isNumber()) {
            if (!(actual instanceof Number num)) return "expected Number, got " + (actual == null ? "null" : actual.getClass().getSimpleName());
            return Math.abs(num.doubleValue() - e.doubleValue()) <= 1e-9 ? null : "got " + actual + ", expected " + e;
        }
        if (e.isString()) {
            String s = actual == null ? null : actual.toString();
            if (!e.asString().equals(s)) return "got " + s + ", expected " + e.asString();
            if (expect.has("type") && "string".equals(expect.get("type").asString()) && !(actual instanceof String)) return "expected String";
            return null;
        }
        return null;
    }

    static String runCase(JsonNode c) {
        String op = c.get("op").asString();
        JsonNode expect = c.get("expect");
        String expr = c.has("expr") ? c.get("expr").asString() : "";
        FormulaEvaluator ev = new FormulaEvaluator(builtins());
        Object result = null;
        Throwable err = null;
        try {
            switch (op) {
                case "eval" -> result = ev.evaluate(expr, ctx(c.get("ctx")));
                case "evalBool" -> result = ev.evaluateBoolean(expr, ctx(c.get("ctx")));
                case "validate" -> ev.validate(expr);
                case "session" -> {
                    return runSession(c);
                }
                default -> {
                    return "SKIP";
                }
            }
        } catch (Throwable t) {
            err = t;
        }
        return check(result, err, expect);
    }

    static String runSession(JsonNode c) {
        JsonNode opts = c.get("options");
        if (opts != null && opts.has("functions")) return "SKIP";
        int max = opts != null && opts.has("cacheMaxSize") ? opts.get("cacheMaxSize").asInt() : 1000;
        FormulaEvaluator ev = new FormulaEvaluator(builtins(), max);
        for (JsonNode s : c.get("steps")) {
            switch (s.get("do").asString()) {
                case "evaluate" -> {
                    Object r = null;
                    Throwable t = null;
                    try {
                        r = ev.evaluate(s.get("expr").asString(), ctx(s.get("ctx")));
                    } catch (Throwable x) {
                        t = x;
                    }
                    if (s.has("expect")) {
                        String m = check(r, t, s.get("expect"));
                        if (m != null) return m;
                    } else if (t != null) {
                        return "step failed: " + t;
                    }
                }
                case "cacheSize" -> {
                    if (ev.cacheSize() != s.get("expect").asInt()) return "cacheSize " + ev.cacheSize();
                }
                case "evict" -> ev.evict(s.get("expr").asString());
                case "clearCache" -> ev.clearCache();
                default -> {
                    return "SKIP";
                }
            }
        }
        return null;
    }

    /** Observed outcome of one probe: class + string form, or the exception class + message. */
    static Map<String, Object> observe(JsonNode p) {
        Map<String, Object> out = new LinkedHashMap<>();
        FormulaEvaluator ev = new FormulaEvaluator(builtins());
        String op = p.has("op") ? p.get("op").asString() : "eval";
        String expr = p.has("expr") ? p.get("expr").asString() : "";
        if (p.has("exprParts")) {
            StringBuilder sb = new StringBuilder();
            for (JsonNode part : p.get("exprParts")) sb.append(part.get(0).asString().repeat(part.get(1).asInt()));
            expr = sb.toString();
        }
        try {
            Object v = switch (op) {
                case "validate" -> {
                    ev.validate(expr);
                    yield "valid";
                }
                case "evalBool" -> ev.evaluateBoolean(expr, ctx(p.get("ctx")));
                default -> ev.evaluate(expr, ctx(p.get("ctx")));
            };
            out.put("ok", true);
            out.put("javaType", v == null ? "null" : v.getClass().getSimpleName());
            String s = String.valueOf(v);
            out.put("value", s.length() > 120 ? s.substring(0, 120) + "…" : s);
        } catch (Throwable t) {
            out.put("ok", false);
            out.put("error", t.getClass().getSimpleName());
            String m = String.valueOf(t.getMessage());
            out.put("message", m.length() > 160 ? m.substring(0, 160) + "…" : m);
            out.put("formulaException", t instanceof FormulaException);
        }
        return out;
    }

    public static void main(String[] args) throws Exception {
        if (args.length >= 2 && args[0].equals("vectors")) {
            int failed = 0;
            Map<String, Object> summary = new LinkedHashMap<>();
            for (int i = 1; i < args.length; i++) {
                JsonNode doc = MAPPER.readTree(new File(args[i]));
                int total = 0, pass = 0, skip = 0;
                List<String> fails = new ArrayList<>();
                for (JsonNode c : doc.get("cases")) {
                    String r = runCase(c);
                    if ("SKIP".equals(r)) {
                        skip++;
                        continue;
                    }
                    total++;
                    if (r == null) pass++;
                    else fails.add(c.get("id").asString() + ": " + r);
                }
                failed += fails.size();
                String name = new File(args[i]).getName();
                System.out.printf("[java-ref] %s: %d run, %d pass, %d FAIL, %d skipped (TS-only API surface)%n", name, total, pass, fails.size(), skip);
                fails.forEach(f -> System.out.println("  FAIL " + f));
                Map<String, Object> t = new LinkedHashMap<>();
                t.put("run", total);
                t.put("pass", pass);
                t.put("skipped", skip);
                t.put("failed", fails);
                summary.put(name, t);
            }
            System.out.println(MAPPER.writeValueAsString(summary).length() > 0 ? "" : "");
            System.exit(failed == 0 ? 0 : 1);
        } else if (args.length == 3 && args[0].equals("probes")) {
            JsonNode doc = MAPPER.readTree(new File(args[1]));
            Map<String, Object> out = new LinkedHashMap<>();
            for (JsonNode p : doc.get("cases")) {
                out.put(p.get("id").asString(), observe(p));
            }
            MAPPER.writerWithDefaultPrettyPrinter().writeValue(new File(args[2]), out);
            System.out.println("[java-ref] observed " + out.size() + " probes");
        } else {
            System.err.println("usage: Oracle vectors <files...> | Oracle probes <probes.json> <out.json>");
            System.exit(2);
        }
    }
}
