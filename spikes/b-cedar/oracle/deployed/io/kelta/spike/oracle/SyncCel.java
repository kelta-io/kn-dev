package io.kelta.spike.oracle;

import io.kelta.worker.service.CustomRuleCel;
import tools.jackson.databind.ObjectMapper;

import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * The deployed ({@code f10ce99}) variant of {@code SyncCel}: the same static API the oracle
 * calls, with the bodies of {@code CerbosPolicySyncService} at that commit. Since PR #2124 a
 * stored condition is compiled through {@link CustomRuleCel#compile} (escaped values, {@code in}
 * over comma-separated text, numbers checked); a condition it rejects yields {@code null}, and
 * the generator then drops an allow rule or denies the whole collection for a deny rule.
 * The legacy {@code P.id} rewrite is unchanged. Compiled together with the deployed
 * {@code CerbosPolicyGenerator} and {@code CustomRuleCel} (see {@code scripts/prod-oracle.sh}).
 */
final class SyncCel {

    private static final ObjectMapper objectMapper = new ObjectMapper();

    static final String PRINCIPAL_USER_ID = CustomRuleCel.PRINCIPAL_USER_ID;
    private static final Set<String> SYSTEM_UUID_FIELDS = Set.of("createdBy", "updatedBy");
    private static final Pattern LEGACY_PRINCIPAL_ID = Pattern.compile("(?<![\\w.])P\\.id(?![\\w.])");
    private static final Pattern ATTR_THEN_PRINCIPAL_ID = Pattern.compile(
            "(?<![\\w.])R\\.attr\\.([A-Za-z_][A-Za-z0-9_]*)(\\s*[!=]=\\s*)P\\.id(?![\\w.])");
    private static final Pattern PRINCIPAL_ID_THEN_ATTR = Pattern.compile(
            "(?<![\\w.])P\\.id(\\s*[!=]=\\s*)R\\.attr\\.([A-Za-z_][A-Za-z0-9_]*)(?![\\w.])");

    /** {@code CerbosPolicySyncService.extractCelExpression} at f10ce99 (logging dropped). */
    static String extractCelExpression(String conditionJson) {
        if (conditionJson == null || conditionJson.isBlank()) return null;
        try {
            Map<?, ?> condition = objectMapper.readValue(conditionJson, Map.class);
            if (condition.containsKey("expression")) {
                return CustomRuleCel.compile(CustomRuleCel.TYPE_CEL, condition);
            }
            return CustomRuleCel.compile(CustomRuleCel.TYPE_VISUAL, condition);
        } catch (CustomRuleCel.InvalidConditionException e) {
            System.err.println("unusable condition at " + e.pointer() + ": " + e.getMessage());
        } catch (Exception e) {
            System.err.println("Failed to parse condition JSON: " + e.getMessage());
        }
        return null;
    }

    static Set<String> loadUuidFieldNames(List<Map<String, Object>> collectionFields) {
        // Same set as the JDBC query (system audit fields plus active LOOKUP / MASTER_DETAIL /
        // REFERENCE fields), read from the fixture, which holds active fields only.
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
}
