package io.kelta.spike.oracle;

import io.kelta.worker.service.CerbosPolicyGenerator;
import io.kelta.worker.service.CerbosPolicyGenerator.CustomRule;
import io.kelta.worker.service.CerbosPolicyGenerator.ProfileData;
import tools.jackson.databind.JsonNode;
import tools.jackson.databind.ObjectMapper;

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * Spike (b) oracle: runs the reference {@link CerbosPolicyGenerator} (verbatim copy) on a
 * fixture, the way {@code CerbosPolicySyncService.syncTenant} assembles its inputs, and writes
 * the Cerbos policies it would push.
 *
 * <p>Usage: {@code Oracle <out-dir> <fixture.json>... [--golden <golden-dir>]}
 */
public final class Oracle {

    private static final ObjectMapper MAPPER = new ObjectMapper();

    public static void main(String[] args) throws Exception {
        Path out = Path.of(args[0]);
        Path goldenDir = null;
        List<Path> fixtures = new ArrayList<>();
        for (int i = 1; i < args.length; i++) {
            if (args[i].equals("--golden")) {
                goldenDir = Path.of(args[++i]);
            } else {
                fixtures.add(Path.of(args[i]));
            }
        }
        Files.createDirectories(out);
        CerbosPolicyGenerator generator = new CerbosPolicyGenerator(MAPPER);

        for (String kind : List.of("system_feature", "collection", "field", "record")) {
            write(out.resolve("base_" + kind + ".json"), generator.generateBaseResourcePolicy(kind));
        }

        for (Path fixturePath : fixtures) {
            generateTenant(generator, fixturePath, out, goldenDir);
        }
    }

    @SuppressWarnings("unchecked")
    private static void generateTenant(CerbosPolicyGenerator generator, Path fixturePath, Path out,
                                       Path goldenDir) throws Exception {
        Map<String, Object> fixture = MAPPER.readValue(Files.readString(fixturePath), Map.class);
        String tenantId = (String) fixture.get("tenantId");

        List<ProfileData> profiles = new ArrayList<>();
        for (Map<String, Object> p : (List<Map<String, Object>>) fixture.get("profiles")) {
            Map<String, Boolean> systemPerms = new LinkedHashMap<>();
            Map<String, Object> sys = (Map<String, Object>) p.getOrDefault("systemPermissions", Map.of());
            for (Map.Entry<String, Object> e : sys.entrySet()) {
                // loadProfileSystemPerms keeps granted=true rows only
                if (Boolean.TRUE.equals(e.getValue())) {
                    systemPerms.put(e.getKey(), true);
                }
            }
            Map<String, Map<String, Boolean>> objectPerms = new LinkedHashMap<>();
            Map<String, Object> obj = (Map<String, Object>) p.getOrDefault("objectPermissions", Map.of());
            for (Map.Entry<String, Object> e : obj.entrySet()) {
                Map<String, Object> row = (Map<String, Object>) e.getValue();
                Map<String, Boolean> perms = new LinkedHashMap<>();
                // loadProfileObjectPerms always fills the four keys (toBoolean(null) = false)
                for (String k : List.of("canCreate", "canRead", "canEdit", "canDelete")) {
                    perms.put(k, Boolean.TRUE.equals(row.get(k)));
                }
                objectPerms.put(e.getKey(), perms);
            }
            Map<String, Map<String, String>> fieldPerms = new LinkedHashMap<>();
            Map<String, Object> fld = (Map<String, Object>) p.getOrDefault("fieldPermissions", Map.of());
            for (Map.Entry<String, Object> e : fld.entrySet()) {
                Map<String, String> byField = new LinkedHashMap<>();
                for (Map.Entry<String, Object> f : ((Map<String, Object>) e.getValue()).entrySet()) {
                    byField.put(f.getKey(), (String) f.getValue());
                }
                fieldPerms.put(e.getKey(), byField);
            }
            profiles.add(new ProfileData((String) p.get("id"), (String) p.get("name"),
                    systemPerms, objectPerms, fieldPerms));
        }

        List<Map<String, Object>> collections = (List<Map<String, Object>>) fixture.get("collections");
        List<String> collectionIds = new ArrayList<>();
        Map<String, String> idToName = new LinkedHashMap<>();
        Map<String, List<Map<String, Object>>> fieldsById = new LinkedHashMap<>();
        for (Map<String, Object> c : collections) {
            fieldsById.put((String) c.get("id"),
                    (List<Map<String, Object>>) c.getOrDefault("fields", List.of()));
            if (Boolean.FALSE.equals(c.get("active"))) continue; // findActiveCollections
            collectionIds.add((String) c.get("id"));
            idToName.put((String) c.get("id"), (String) c.get("name"));
        }

        List<CustomRule> customRules = new ArrayList<>();
        Map<String, Object> derivedCel = new LinkedHashMap<>();
        for (Map<String, Object> r : (List<Map<String, Object>>) fixture.getOrDefault("customRules", List.of())) {
            Object condition = r.get("condition");
            String conditionJson = condition == null ? null : MAPPER.writeValueAsString(condition);
            String cel = SyncCel.extractCelExpression(conditionJson);
            String collectionId = (String) r.get("collectionId");
            if (cel != null && collectionId != null && SyncCel.hasLegacyPrincipalId(cel)) {
                Set<String> uuidFields = SyncCel.loadUuidFieldNames(
                        fieldsById.getOrDefault(collectionId, List.of()));
                cel = SyncCel.rewriteLegacyPrincipalId(cel, uuidFields);
            }
            derivedCel.put((String) r.get("id"), cel);
            customRules.add(new CustomRule((String) r.get("id"), (String) r.get("profileId"),
                    collectionId, (String) r.get("action"), (String) r.get("effect"), cel,
                    !Boolean.FALSE.equals(r.get("enabled"))));
        }

        Path dir = out.resolve(tenantId);
        Files.createDirectories(dir);
        Map<String, Map<String, Object>> generated = new LinkedHashMap<>();
        generated.put("derived_roles", generator.generateDerivedRoles(tenantId, profiles));
        generated.put("system_feature", generator.generateSystemFeaturePolicy(tenantId, profiles));
        generated.put("collection", generator.generateCollectionPolicy(tenantId, profiles, collectionIds));
        generated.put("field", generator.generateFieldPolicy(tenantId, profiles));
        generated.put("record", generator.generateRecordPolicy(
                tenantId, profiles, collectionIds, customRules, idToName));
        for (Map.Entry<String, Map<String, Object>> e : generated.entrySet()) {
            write(dir.resolve(e.getKey() + ".json"), e.getValue());
        }
        write(dir.resolve("derived_cel.json"), derivedCel);

        if (goldenDir != null && tenantId.equals("tenant-golden")) {
            for (String name : List.of("derived_roles", "collection", "record")) {
                compareGolden(goldenDir.resolve(name + ".json"), generated.get(name));
            }
            compareGolden(goldenDir.resolve("base_collection.json"),
                    generator.generateBaseResourcePolicy("collection"));
            compareGolden(goldenDir.resolve("base_record.json"),
                    generator.generateBaseResourcePolicy("record"));
        }
        System.out.println("generated " + tenantId + " (" + profiles.size() + " profiles, "
                + collectionIds.size() + " collections, " + customRules.size() + " custom rules)");
    }

    private static void compareGolden(Path golden, Map<String, Object> policy) throws Exception {
        JsonNode expected = MAPPER.readTree(Files.readString(golden));
        JsonNode actual = MAPPER.valueToTree(policy);
        System.out.println("golden " + golden.getFileName() + ": "
                + (expected.equals(actual) ? "MATCH" : "DIFF"));
        if (!expected.equals(actual)) {
            System.exit(3);
        }
    }

    private static void write(Path path, Object value) throws Exception {
        Files.writeString(path, MAPPER.writerWithDefaultPrettyPrinter().writeValueAsString(value));
    }
}
