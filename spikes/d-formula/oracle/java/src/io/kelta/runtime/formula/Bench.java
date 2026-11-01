package io.kelta.runtime.formula;

import tools.jackson.databind.JsonNode;
import tools.jackson.databind.ObjectMapper;

import java.io.File;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * Throughput + large-expression parse time of the reference Java engine over the shared
 * bench/workloads.json. Plain timing loop with a long JIT warm-up (no JMH: spike scope).
 * Usage: Bench <workloads.json> <out.json>
 */
public final class Bench {

    private static volatile Object sink;

    private static double nsPerOp(Runnable f) {
        long warmEnd = System.nanoTime() + 2_000_000_000L;
        while (System.nanoTime() < warmEnd) f.run();
        long n = 0;
        long start = System.nanoTime();
        while (true) {
            for (int i = 0; i < 64; i++) f.run();
            n += 64;
            long el = System.nanoTime() - start;
            if (el >= 2_000_000_000L) return (double) el / n;
        }
    }

    private static Object medianMs(int reps, Runnable f) {
        List<Double> t = new ArrayList<>();
        for (int i = 0; i < reps; i++) {
            long s = System.nanoTime();
            try {
                f.run();
            } catch (Throwable e) {
                return "throws " + e.getClass().getSimpleName();
            }
            t.add((System.nanoTime() - s) / 1e6);
        }
        Collections.sort(t);
        return t.get(reps / 2);
    }

    private static String exprOf(JsonNode w) {
        if (!w.has("exprParts")) return w.get("expr").asString();
        StringBuilder sb = new StringBuilder();
        for (JsonNode p : w.get("exprParts")) sb.append(p.get(0).asString().repeat(p.get(1).asInt()));
        return sb.toString();
    }

    public static void main(String[] args) throws Exception {
        ObjectMapper mapper = new ObjectMapper();
        JsonNode doc = mapper.readTree(new File(args[0]));
        Map<String, Object> out = new LinkedHashMap<>();
        FormulaEvaluator ev = new FormulaEvaluator(Oracle.builtins());
        System.out.println("eval\tevaluate ns\tcold parse+eval ns\tresult");
        for (JsonNode w : doc.get("eval")) {
            String id = w.get("id").asString();
            String expr = w.get("expr").asString();
            Map<String, Object> ctx = Oracle.ctx(w.get("ctx"));
            Object result = ev.evaluate(expr, ctx);
            double evalNs = nsPerOp(() -> sink = ev.evaluate(expr, ctx));
            double coldNs = nsPerOp(() -> {
                ev.clearCache();
                sink = ev.evaluate(expr, ctx);
            });
            System.out.printf("%s\t%.0f\t%.0f\t%s%n", id, evalNs, coldNs, result);
            Map<String, Object> r = new LinkedHashMap<>();
            r.put("evaluateNs", evalNs);
            r.put("coldParseEvalNs", coldNs);
            r.put("result", String.valueOf(result));
            out.put(id, r);
        }
        System.out.println("\nparse\tchars\tparse ms");
        for (JsonNode w : doc.get("parse")) {
            String id = w.get("id").asString();
            String expr = exprOf(w);
            for (int i = 0; i < 20; i++) {
                try {
                    sink = new FormulaParser().parse(expr);
                } catch (Throwable ignored) {
                    break;
                }
            }
            Object ms = medianMs(21, () -> sink = new FormulaParser().parse(expr));
            System.out.printf("%s\t%d\t%s%n", id, expr.length(), ms);
            Map<String, Object> r = new LinkedHashMap<>();
            r.put("chars", expr.length());
            r.put("parseMs", ms);
            out.put(id, r);
        }
        mapper.writerWithDefaultPrettyPrinter().writeValue(new File(args[1]), out);
    }
}
