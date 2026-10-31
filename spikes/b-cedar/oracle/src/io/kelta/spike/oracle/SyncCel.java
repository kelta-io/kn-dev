package io.kelta.spike.oracle;

import tools.jackson.databind.ObjectMapper;

import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Verbatim copies of the static CEL helpers in the reference
 * {@code io.kelta.worker.service.CerbosPolicySyncService} (snapshot ef8810964), so the
 * oracle derives custom-rule CEL exactly as {@code syncTenant} does. Only the class wrapper,
 * the package and the {@code objectMapper} field are new; method bodies are copied with sed.
 */
final class SyncCel {

    private static final ObjectMapper objectMapper = new ObjectMapper();

    /** The caller's {@code platform_user.id} UUID on every Cerbos principal (gateway and worker). */
    static final String PRINCIPAL_USER_ID = "P.attr.userId";
    private static final Set<String> SYSTEM_UUID_FIELDS = Set.of("createdBy", "updatedBy");
    private static final Pattern LEGACY_PRINCIPAL_ID = Pattern.compile("(?<![\\w.])P\\.id(?![\\w.])");
    private static final Pattern ATTR_THEN_PRINCIPAL_ID = Pattern.compile(
            "(?<![\\w.])R\\.attr\\.([A-Za-z_][A-Za-z0-9_]*)(\\s*[!=]=\\s*)P\\.id(?![\\w.])");
    private static final Pattern PRINCIPAL_ID_THEN_ATTR = Pattern.compile(
            "(?<![\\w.])P\\.id(\\s*[!=]=\\s*)R\\.attr\\.([A-Za-z_][A-Za-z0-9_]*)(?![\\w.])");

    @SuppressWarnings("unchecked")
    static String extractCelExpression(String conditionJson) {
        if (conditionJson == null || conditionJson.isBlank()) return null;
        try {
            Map<String, Object> condition = objectMapper.readValue(conditionJson, Map.class);
            // CEL type: {expression: "..."}
            if (condition.containsKey("expression")) {
                return (String) condition.get("expression");
            }
            // Visual type: {field, operator, value} — convert to CEL
            String field = (String) condition.get("field");
            String operator = (String) condition.get("operator");
            Object value = condition.get("value");
            if (field != null && operator != null) {
                return convertVisualToCel(field, operator, value);
            }
        } catch (Exception e) {
            System.err.println("Failed to parse condition JSON: " + e.getMessage());
        }
        return null;
    }

    /**
     * Fields of a collection that hold a {@code platform_user.id} UUID: the system audit
     * fields plus every relationship field. A relationship value is always a record UUID, so
     * comparing one with the email {@code P.id} could never have matched — rewriting it is safe.
     */
    static Set<String> loadUuidFieldNames(List<Map<String, Object>> collectionFields) {
        // Oracle-only replacement for the JDBC query: same set (system audit fields plus
        // active LOOKUP / MASTER_DETAIL / REFERENCE fields), read from the fixture.
        Set<String> names = new java.util.HashSet<>(SYSTEM_UUID_FIELDS);
        for (Map<String, Object> f : collectionFields) {
            String type = String.valueOf(f.get("type")).toUpperCase();
            if (type.equals("LOOKUP") || type.equals("MASTER_DETAIL") || type.equals("REFERENCE")) {
                names.add((String) f.get("name"));
            }
        }
        return names;
    }

    static boolean hasLegacyPrincipalId(String cel) {
        return LEGACY_PRINCIPAL_ID.matcher(cel).find();
    }

    /**
     * Rewrites legacy own-record comparisons {@code R.attr.<f> == P.id} (either operand order,
     * {@code ==} or {@code !=}) to {@code P.attr.userId} — but only where {@code <f>} is one of
     * {@code uuidFields}. {@code P.id} is the caller's <em>email</em>, so the "Restrict to own
     * records" helper and {@code $CURRENT_USER} used to compare a UUID column with an email and
     * never matched. A comparison against any other field is left alone: a tenant rule such as
     * {@code R.attr.ownerEmail == P.id} compares two emails and works today.
     */
    static String rewriteLegacyPrincipalId(String cel, Set<String> uuidFields) {
        String rewritten = replaceAll(ATTR_THEN_PRINCIPAL_ID, cel, m ->
                uuidFields.contains(m.group(1))
                        ? "R.attr." + m.group(1) + m.group(2) + PRINCIPAL_USER_ID
                        : m.group());
        return replaceAll(PRINCIPAL_ID_THEN_ATTR, rewritten, m ->
                uuidFields.contains(m.group(2))
                        ? PRINCIPAL_USER_ID + m.group(1) + "R.attr." + m.group(2)
                        : m.group());
    }

    private static String replaceAll(Pattern pattern, String input,
                                     java.util.function.Function<Matcher, String> replacement) {
        Matcher m = pattern.matcher(input);
        StringBuilder out = new StringBuilder();
        while (m.find()) {
            m.appendReplacement(out, Matcher.quoteReplacement(replacement.apply(m)));
        }
        m.appendTail(out);
        return out.toString();
    }

    static String convertVisualToCel(String field, String operator, Object value) {
        String attrRef = "R.attr." + field;
        return switch (operator) {
            case "equals" -> {
                if ("$CURRENT_USER".equals(value)) yield attrRef + " == " + PRINCIPAL_USER_ID;
                yield attrRef + " == \"" + value + "\"";
            }
            case "not_equals" -> attrRef + " != \"" + value + "\"";
            case "in" -> {
                if (value instanceof List<?> list) {
                    String items = list.stream()
                            .map(v -> "\"" + v + "\"")
                            .reduce((a, b) -> a + ", " + b)
                            .orElse("");
                    yield attrRef + " in [" + items + "]";
                }
                yield attrRef + " in " + value;
            }
            case "greater_than" -> "double(" + attrRef + ") > " + value;
            case "less_than" -> "double(" + attrRef + ") < " + value;
            case "contains" -> attrRef + ".contains(\"" + value + "\")";
            default -> attrRef + " == \"" + value + "\"";
        };
    }
}
