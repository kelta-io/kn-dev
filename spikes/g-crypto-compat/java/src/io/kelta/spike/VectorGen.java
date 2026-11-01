package io.kelta.spike;

import com.nimbusds.jose.JOSEObjectType;
import com.nimbusds.jose.JWSAlgorithm;
import com.nimbusds.jose.JWSHeader;
import com.nimbusds.jose.crypto.ECDSASigner;
import com.nimbusds.jose.crypto.MACSigner;
import com.nimbusds.jose.crypto.RSASSASigner;
import com.nimbusds.jose.jwk.Curve;
import com.nimbusds.jose.jwk.JWKSet;
import com.nimbusds.jose.jwk.KeyUse;
import com.nimbusds.jose.jwk.RSAKey;
import com.nimbusds.jwt.JWTClaimsSet;
import com.nimbusds.jwt.SignedJWT;
import dev.samstevens.totp.code.CodeGenerator;
import dev.samstevens.totp.code.DefaultCodeGenerator;
import dev.samstevens.totp.code.DefaultCodeVerifier;
import dev.samstevens.totp.code.HashingAlgorithm;
import dev.samstevens.totp.secret.DefaultSecretGenerator;
import io.kelta.auth.federation.SamlSpike;
import io.kelta.crypto.EncryptionService;
import io.kelta.modules.billing.StripeSpike;
import io.kelta.runtime.service.FieldEncryptionService;
import io.kelta.worker.config.CampaignProperties;
import io.kelta.worker.module.ModuleAssertionSigner;
import io.kelta.worker.module.ModuleSignatureVerifier;
import io.kelta.worker.module.ModuleSpike;
import io.kelta.worker.security.SnsSignatureVerifier;
import io.kelta.worker.security.SnsSpike;
import io.kelta.worker.service.FlowWebhookPolicy;
import io.kelta.worker.service.PortalTokens;
import io.kelta.worker.service.campaign.TrackingTokenService;
import io.kelta.worker.service.mailbox.MailboxVerpService;
import io.kelta.worker.service.mailbox.inbound.GenericHmacInboundAdapter;
import io.kelta.worker.service.mailbox.inbound.InboundMailAdapter;
import io.kelta.worker.service.push.PushSpike;
import io.kelta.worker.service.telehealth.LiveKitTokenService;
import io.kelta.worker.service.telehealth.VisitTokenService;
import org.springframework.security.crypto.argon2.Argon2PasswordEncoder;
import org.springframework.security.crypto.bcrypt.BCryptPasswordEncoder;
import org.springframework.security.crypto.factory.PasswordEncoderFactories;
import org.springframework.security.crypto.password.DelegatingPasswordEncoder;
import org.springframework.security.crypto.password.PasswordEncoder;

import javax.crypto.Mac;
import javax.crypto.spec.SecretKeySpec;
import java.io.FileInputStream;
import java.math.BigInteger;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.KeyFactory;
import java.security.KeyPair;
import java.security.KeyPairGenerator;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.security.PrivateKey;
import java.security.PublicKey;
import java.security.SecureRandom;
import java.security.Signature;
import java.security.cert.X509Certificate;
import java.security.interfaces.ECPrivateKey;
import java.security.interfaces.ECPublicKey;
import java.security.interfaces.RSAPrivateCrtKey;
import java.security.interfaces.RSAPublicKey;
import java.security.spec.ECGenParameterSpec;
import java.security.spec.ECPrivateKeySpec;
import java.time.Instant;
import java.util.ArrayList;
import java.util.Base64;
import java.util.Date;
import java.util.HexFormat;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.TreeMap;
import java.util.UUID;

/**
 * Writes vectors/*.json from the reference's own classes (see gen-vectors.sh). Every vector is
 * checked against the reference implementation before it is written: a vector that Java itself
 * does not accept, or accepts differently from what the file says, aborts the run.
 *
 * <p>Where a format is produced by a private method of a heavyweight bean (a controller, a
 * JdbcTemplate-backed service) it is transcribed here and the vector says {@code "transcribed"}.
 */
public final class VectorGen {

    private static final HexFormat HEX = HexFormat.of();
    private static final Base64.Encoder B64 = Base64.getEncoder();
    private static final Base64.Encoder B64URL = Base64.getUrlEncoder().withoutPadding();
    private static final Base64.Decoder B64URL_D = Base64.getUrlDecoder();

    /** Fixed "now" so time-bound vectors are reproducible: 2026-10-31T12:00:00Z. */
    static final long NOW = 1_793_448_000L;

    private final SecureRandom rnd;
    private final Path out;
    private final Path keys;

    private VectorGen(Path out, Path keys) throws Exception {
        this.out = out;
        this.keys = keys;
        this.rnd = SecureRandom.getInstance("SHA1PRNG");
        this.rnd.setSeed("kn-spike-g-crypto-compat".getBytes(StandardCharsets.UTF_8));
    }

    public static void main(String[] args) throws Exception {
        VectorGen gen = new VectorGen(Path.of(args[0]), Path.of(args[1]));
        gen.encryptionService();
        gen.fieldEncryption();
        gen.passwordHashes();
        gen.sha256Tokens();
        gen.hmacTokens();
        gen.webhooks();
        gen.jwts();
        gen.totp();
        gen.webPush();
        gen.sns();
        gen.moduleJarSignatures();
        gen.saml();
        gen.canonicalJson();
        System.out.println("vectors written to " + gen.out);
    }

    // ── 1. EncryptionService (enc:v1) ───────────────────────────────────────────────────────

    private void encryptionService() throws Exception {
        String keyB64 = B64.encodeToString(bytes(32));
        EncryptionService svc = new EncryptionService(keyB64);
        String otherKey = B64.encodeToString(bytes(32));

        List<Object> cases = new ArrayList<>();
        List<String> plaintexts = List.of(
                "",
                "hello",
                "Grüße – 東京 🎉 with a NUL \u0000 and colons a:b:c",
                "{\"apiKey\":\"sk_test_synthetic_0000\",\"password\":\"p@ss:w0rd\"}",
                "{\"secret\":\"" + B64URL.encodeToString(bytes(32)) + "\"}",
                "{\"username\":\"smtp-user\",\"password\":\"smtp-pass\"}",
                "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP",
                "x".repeat(5000));
        for (String p : plaintexts) {
            String ct = svc.encrypt(p);
            check(svc.decrypt(ct).equals(p), "enc:v1 round trip");
            cases.add(map("plaintext", p, "stored", ct));
        }

        // Inputs Java's decoder accepts although EncryptionService never writes them.
        String sample = svc.encrypt("lenient-base64");
        String unpadded = sample.substring(0, "enc:v1:".length())
                + String.join(":", sample.substring("enc:v1:".length()).replace("=", ""));
        List<Object> lenient = new ArrayList<>();
        lenient.add(map("note", "padding stripped from iv and ciphertext",
                "stored", unpadded, "java_plaintext", javaDecrypt(svc, unpadded)));

        List<Object> invalid = new ArrayList<>();
        String good = svc.encrypt("tamper-me");
        String[] parts = good.substring("enc:v1:".length()).split(":", 2);
        byte[] ctBytes = Base64.getDecoder().decode(parts[1]);
        ctBytes[0] ^= 0x01;
        invalid.add(map("why", "flipped ciphertext bit", "stored",
                "enc:v1:" + parts[0] + ":" + B64.encodeToString(ctBytes)));
        byte[] tagCut = Base64.getDecoder().decode(parts[1]);
        invalid.add(map("why", "truncated tag", "stored", "enc:v1:" + parts[0] + ":"
                + B64.encodeToString(java.util.Arrays.copyOf(tagCut, tagCut.length - 1))));
        invalid.add(map("why", "encrypted under another key", "stored",
                new EncryptionService(otherKey).encrypt("tamper-me")));
        invalid.add(map("why", "unknown version prefix", "stored", good.replace("enc:v1:", "enc:v2:")));
        invalid.add(map("why", "no iv separator", "stored", "enc:v1:" + parts[0] + parts[1]));
        invalid.add(map("why", "plaintext, not encrypted", "stored", "tamper-me"));
        for (Object o : invalid) {
            String stored = (String) ((Map<?, ?>) o).get("stored");
            check(javaDecrypt(svc, stored) == null, "invalid enc:v1 must fail in Java: " + stored);
        }

        write("encryption_service.json", map(
                "format", "enc:v1:<base64 iv>:<base64 ciphertext||tag>",
                "reference", "kelta-platform/runtime/runtime-core/src/main/java/io/kelta/crypto/EncryptionService.java",
                "generated_with", "reference class io.kelta.crypto.EncryptionService",
                "key_b64", keyB64,
                "cases", cases,
                "java_lenient_inputs", lenient,
                "invalid", invalid));
    }

    private static String javaDecrypt(EncryptionService svc, String stored) {
        try {
            return svc.decrypt(stored);
        } catch (RuntimeException e) {
            return null;
        }
    }

    // ── 2. FieldEncryptionService (dormant ENCRYPTED field type) ─────────────────────────────

    private void fieldEncryption() throws Exception {
        List<Object> sets = new ArrayList<>();
        for (int keyLen : new int[] {32, 48}) {
            String masterB64 = B64.encodeToString(bytes(keyLen));
            FieldEncryptionService svc = new FieldEncryptionService(masterB64);
            List<Object> cases = new ArrayList<>();
            for (String tenant : List.of(UUID.nameUUIDFromBytes(bytes(8)).toString(), "default")) {
                for (String p : List.of("", "4111 1111 1111 1111", "été 🔒")) {
                    byte[] blob = svc.encrypt(p, tenant);
                    check(svc.decrypt(blob, tenant).equals(p), "field enc round trip");
                    cases.add(map("tenant_id", tenant, "plaintext", p, "blob_hex", HEX.formatHex(blob)));
                }
            }
            sets.add(map("master_key_b64", masterB64, "cases", cases));
        }
        write("field_encryption.json", map(
                "format", "BYTEA: iv(12) || AES-256-GCM(HMAC-SHA256(master, tenantId)) ciphertext||tag",
                "reference", "kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/service/FieldEncryptionService.java",
                "generated_with", "reference class io.kelta.runtime.service.FieldEncryptionService",
                "note", "DORMANT: KeltaRuntimeAutoConfiguration passes null to DefaultQueryEngine, so no row holds this format today",
                "sets", sets));
    }

    // ── 3. Password / secret hashes ─────────────────────────────────────────────────────────

    private void passwordHashes() throws Exception {
        // Exactly AuthorizationServerConfig.passwordEncoder().
        DelegatingPasswordEncoder auth =
                (DelegatingPasswordEncoder) PasswordEncoderFactories.createDelegatingPasswordEncoder();
        auth.setDefaultPasswordEncoderForMatches(new BCryptPasswordEncoder());
        // Exactly ModuleServicePrincipalService.secretHasher / SandboxProvisioningService.passwordEncoder.
        BCryptPasswordEncoder bare = new BCryptPasswordEncoder();

        List<Object> cases = new ArrayList<>();
        String userPw = "correct horse battery staple";
        String userHash = auth.encode(userPw);
        cases.add(hashCase(auth, "user_credential.password_hash / password_history.password_hash "
                + "(DelegatingPasswordEncoder.encode)", userPw, userHash, userHash));
        cases.add(hashCase(auth, "wrong password", "Correct horse battery staple", userHash, userHash));

        String uni = "pässwörd-日本-🔑";
        String uniHash = auth.encode(uni);
        cases.add(hashCase(auth, "non-ASCII password (UTF-8 bytes)", uni, uniHash, uniHash));

        String recovery = "k3x9-q7mz";
        String recoveryHash = auth.encode(recovery);
        cases.add(hashCase(auth, "user_recovery_code.code_hash (TotpService)", recovery, recoveryHash, recoveryHash));

        String appSecret = B64URL.encodeToString(bytes(32));
        String appHash = bare.encode(appSecret);
        cases.add(hashCase(auth, "connected_app.client_secret_hash (bare; kelta-auth matches \"{bcrypt}\"+hash)",
                appSecret, appHash, "{bcrypt}" + appHash));
        cases.add(hashCase(auth, "bare bcrypt hash through the default-for-matches path",
                appSecret, appHash, appHash));

        String sandboxPw = B64URL.encodeToString(bytes(18));
        String sandboxHash = "{bcrypt}" + bare.encode(sandboxPw);
        cases.add(hashCase(auth, "sandbox admin (SandboxProvisioningService: \"{bcrypt}\"+bare)",
                sandboxPw, sandboxHash, sandboxHash));

        String internalSecret = HEX.formatHex(bytes(24));
        String internalHash = auth.encode(internalSecret);
        cases.add(hashCase(auth, "oauth2_registered_client.client_secret (InternalClientRegistrar / ConnectedAppRegistrar)",
                internalSecret, internalHash, internalHash));

        String baseline = "$2a$10$zAQaSHX1XSR1bwUL3pz9EOzecplsxInVizZc9HwLf7xPluSiE1EP6";
        cases.add(hashCase(auth, "seeded BASELINE_HASH (V1__baseline / V204), public value", "password",
                baseline, baseline));

        cases.add(hashCase(auth, "unusable credential (TenantProvisioningHook / V204: empty hash)",
                "anything", "", ""));

        String b2b = new BCryptPasswordEncoder(BCryptPasswordEncoder.BCryptVersion.$2B, 4).encode("v2b-pw");
        cases.add(hashCase(auth, "$2b$ cost 4 (accepted by Java, never written)", "v2b-pw", b2b, "{bcrypt}" + b2b));
        String b2y = new BCryptPasswordEncoder(BCryptPasswordEncoder.BCryptVersion.$2Y, 4).encode("v2y-pw");
        cases.add(hashCase(auth, "$2y$ cost 4 (accepted by Java, never written)", "v2y-pw", b2y, b2y));
        String c12 = new BCryptPasswordEncoder(12).encode("cost-12");
        cases.add(hashCase(auth, "$2a$ cost 12", "cost-12", c12, "{bcrypt}" + c12));

        String max72 = "a".repeat(72);
        String max72Hash = auth.encode(max72);
        cases.add(hashCase(auth, "72-byte password (bcrypt limit)", max72, max72Hash, max72Hash));
        String over = "a".repeat(72) + "-tail-beyond-72";
        cases.add(hashCase(auth, "73+ byte password against the hash of its first 72 bytes", over, max72Hash, max72Hash));
        String overEncode;
        try {
            overEncode = "hash:" + (auth.encode(over) != null);
        } catch (RuntimeException e) {
            overEncode = "error:" + e.getClass().getSimpleName();
        }

        cases.add(hashCase(auth, "unknown {id} prefix", "secret", "{foo}" + bare.encode("secret"),
                "{foo}" + bare.encode("secret")));
        cases.add(hashCase(auth, "{noop} (Spring-supported, never written by Kelta)", "plain", "{noop}plain", "{noop}plain"));
        String argon = "{argon2}" + Argon2PasswordEncoder.defaultsForSpringSecurity_v5_8().encode("argon-pw");
        cases.add(hashCase(auth, "{argon2} Spring v5_8 defaults (never written; candidate Kelta Next format)",
                "argon-pw", argon, argon));

        write("password_hashes.json", map(
                "reference", "kelta-auth/src/main/java/io/kelta/auth/config/AuthorizationServerConfig.java:423 "
                        + "(DelegatingPasswordEncoder, default-for-matches BCrypt)",
                "generated_with", "spring-security-crypto 7.0.8 (the reference's resolved version)",
                "encode_over_72_bytes", overEncode,
                "recovery_code_normalization", map(
                        "rule", "TotpService.verifyRecoveryCode: code.trim().toLowerCase() before matching",
                        "presented", "  K3X9-Q7MZ ", "normalized", "  K3X9-Q7MZ ".trim().toLowerCase(),
                        "hash", recoveryHash, "java_matches", auth.matches("  K3X9-Q7MZ ".trim().toLowerCase(), recoveryHash)),
                "cases", cases));
    }

    private static Map<String, Object> hashCase(PasswordEncoder enc, String source, String password,
                                                String stored, String presentedToEncoder) {
        Object result;
        try {
            result = enc.matches(password, presentedToEncoder);
        } catch (RuntimeException e) {
            result = "error:" + e.getClass().getSimpleName();
        }
        return map("source", source, "password", password, "stored", stored,
                "presented_to_encoder", presentedToEncoder, "java_matches", result);
    }

    // ── 4. Unkeyed SHA-256 token/secret hashes ──────────────────────────────────────────────

    private void sha256Tokens() throws Exception {
        List<Object> pats = new ArrayList<>();
        String chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
        for (int n = 0; n < 3; n++) {
            StringBuilder sb = new StringBuilder("klt_");
            for (int i = 0; i < 40; i++) {
                sb.append(chars.charAt(rnd.nextInt(chars.length())));
            }
            String token = sb.toString();
            pats.add(map("token", token, "token_hash", sha256Hex(token),
                    "token_prefix", token.substring(0, Math.min(token.length(), 8))));
        }
        List<Object> portal = new ArrayList<>();
        for (int n = 0; n < 2; n++) {
            String raw = PortalTokens.generate();
            portal.add(map("token", raw, "token_hash", PortalTokens.sha256(raw)));
        }
        String scim = B64URL.encodeToString(bytes(32));
        String jti = UUID.nameUUIDFromBytes(bytes(16)).toString();
        String sms = "482916";
        String endpoint = "https://fcm.googleapis.com/fcm/send/synthetic-" + HEX.formatHex(bytes(8));
        byte[] body = "{\"event\":\"room_finished\",\"room\":{\"name\":\"visit-1\"}}".getBytes(StandardCharsets.UTF_8);

        write("sha256_tokens.json", map(
                "format", "lowercase hex SHA-256 of the UTF-8 token text (no key, no salt)",
                "pat", map("reference", "kelta-worker/.../controller/PersonalAccessTokenController.java:226 "
                        + "(klt_ + 40 [A-Za-z0-9]; sha256 hex; prefix = first 8 chars); gateway PatAuthenticationFilter.java:136",
                        "generated_with", "transcribed (controller is a heavyweight bean)",
                        "cases", pats),
                "portal_login_token", map("reference", "kelta-worker/.../service/PortalTokens.java + "
                        + "kelta-auth/.../service/PortalLoginService.java:229",
                        "generated_with", "reference class io.kelta.worker.service.PortalTokens",
                        "cases", portal),
                "scim_client", map("reference", "kelta-worker/.../scim/filter/ScimAuthenticationFilter.java:96",
                        "generated_with", "transcribed", "token", scim, "token_hash", sha256Hex(scim)),
                "connected_app_token", map("reference", "kelta-auth/.../service/ConnectedAppTokenRecorder.java:109 (sha256 of jti)",
                        "generated_with", "transcribed", "jti", jti, "token_hash", sha256Hex(jti)),
                "sms_verification", map("reference", "kelta-worker/.../service/sms/DefaultSmsService.java:73",
                        "generated_with", "transcribed", "code", sms, "code_hash", sha256Hex(sms)),
                "push_device_web_token", map("reference", "kelta-worker/.../service/push/DefaultPushService.java:112",
                        "generated_with", "transcribed", "endpoint", endpoint, "device_token", sha256Hex(endpoint)),
                "module_body_sha256", map("reference", "kelta-worker/.../module/ModuleAssertionSigner.java:199 "
                        + "(base64url, unpadded)",
                        "generated_with", "reference static ModuleAssertionSigner.bodySha256",
                        "body_b64", B64.encodeToString(body), "digest", ModuleAssertionSigner.bodySha256(body),
                        "empty_digest", ModuleAssertionSigner.bodySha256(null)),
                "livekit_body_sha256", map("reference", "kelta-worker/.../telehealth/LiveKitTokenService.java:119 "
                        + "(standard base64, padded)",
                        "body_b64", B64.encodeToString(body),
                        "digest", B64.encodeToString(MessageDigest.getInstance("SHA-256").digest(body)))));
    }

    // ── 5. HMAC-signed tokens embedded in URLs / emails ─────────────────────────────────────

    private void hmacTokens() throws Exception {
        // Secrets are env strings used as raw UTF-8 bytes — NOT base64-decoded, although the
        // Makefile generates them with `openssl rand -base64 48`.
        String trackingSecret = B64.encodeToString(bytes(48));
        TrackingTokenService tracking = new TrackingTokenService(
                new CampaignProperties(false, 0, 0, 0, 0, null, trackingSecret));
        String recipientId = UUID.nameUUIDFromBytes(bytes(16)).toString();
        String campaignToken = tracking.sign(recipientId);
        check(tracking.verify(campaignToken).orElseThrow().equals(recipientId), "tracking verify");
        String tenant = UUID.nameUUIDFromBytes(bytes(16)).toString();
        String addrToken = tracking.signAddress(tenant, "  Jane.Doe@Example.COM ");
        TrackingTokenService.SignedAddress sa = tracking.verifyAddress(addrToken).orElseThrow();
        check(tracking.verifyAddress(campaignToken).isEmpty(), "campaign token must not verify as address token");
        check(tracking.verify(addrToken).isEmpty(), "address token must not verify as campaign token");

        String visitSecret = B64.encodeToString(bytes(48));
        VisitTokenService visit = new VisitTokenService(visitSecret);
        String appt = UUID.nameUUIDFromBytes(bytes(16)).toString();
        String portalUser = UUID.nameUUIDFromBytes(bytes(16)).toString();
        Instant exp = Instant.ofEpochSecond(NOW + 7 * 86400);
        String visitToken = visit.sign(tenant, appt, portalUser, exp);
        check(visit.verify(visitToken, Instant.ofEpochSecond(NOW)).isPresent(), "visit verify");
        check(visit.verify(visitToken, exp.plusSeconds(1)).isEmpty(), "visit expiry");

        String verpSecret = B64.encodeToString(bytes(48));
        MailboxVerpService verp = new MailboxVerpService(verpSecret);
        String thread = UUID.nameUUIDFromBytes(bytes(16)).toString();
        String replyTo = verp.replyToAddress("support", "help.example.test", thread).orElseThrow();
        String header = "\"Support\" <" + replyTo.toUpperCase(Locale.ROOT) + ">, other@example.test";
        check(verp.threadIdFrom(header).orElseThrow().equals(thread), "verp verify");
        String forged = replyTo.replaceFirst("\\.([0-9a-f]{8})@", ".00000000@");
        check(verp.threadIdFrom(forged).isEmpty(), "verp forged");

        // Altcha (kelta-auth bot challenge): issue() transcribed with a pinned number + salt.
        String altchaKey = B64.encodeToString(bytes(32));
        String salt = HEX.formatHex(bytes(12)) + "?expires=" + (NOW + 600);
        int number = 31_337;
        String challenge = sha256Hex(salt + number);
        String signature = hmacHex(altchaKey.getBytes(StandardCharsets.UTF_8), challenge);
        Map<String, Object> solution = new LinkedHashMap<>();
        solution.put("algorithm", "SHA-256");
        solution.put("challenge", challenge);
        solution.put("number", number);
        solution.put("salt", salt);
        solution.put("signature", signature);
        String solutionPayload = B64.encodeToString(com.nimbusds.jose.util.JSONObjectUtils
                .toJSONString(solution).getBytes(StandardCharsets.UTF_8));

        write("hmac_tokens.json", map(
                "key_rule", "every secret is the env string's UTF-8 bytes, used as the HMAC-SHA256 key as-is",
                "campaign_tracking", map(
                        "reference", "kelta-worker/.../service/campaign/TrackingTokenService.java",
                        "generated_with", "reference class",
                        "env", "CAMPAIGN_TRACKING_SECRET (kelta.campaigns.tracking-secret)",
                        "secret", trackingSecret,
                        "recipient_token", map("recipient_id", recipientId, "token", campaignToken),
                        "address_token", map("tenant_id", tenant, "email_in", "  Jane.Doe@Example.COM ",
                                "token", addrToken, "tenant_out", sa.tenantId(), "email_out", sa.email()),
                        "domain_prefix", "email-unsub:v1:"),
                "telehealth_visit", map(
                        "reference", "kelta-worker/.../service/telehealth/VisitTokenService.java",
                        "generated_with", "reference class",
                        "env", "KELTA_TELEHEALTH_VISIT_SECRET",
                        "secret", visitSecret, "tenant_id", tenant, "appointment_id", appt,
                        "portal_user_id", portalUser, "exp", exp.getEpochSecond(), "token", visitToken,
                        "valid_at", NOW, "expired_at", exp.getEpochSecond() + 1),
                "mailbox_verp", map(
                        "reference", "kelta-worker/.../service/mailbox/MailboxVerpService.java",
                        "generated_with", "reference class",
                        "env", "KELTA_MAILBOX_VERP_SECRET",
                        "secret", verpSecret, "thread_id", thread, "local_part", "support",
                        "verp_domain", "help.example.test", "reply_to", replyTo,
                        "inbound_header", header, "forged", forged),
                "altcha", map(
                        "reference", "kelta-auth/.../service/botchallenge/AltchaBotChallengeVerifier.java",
                        "generated_with", "transcribed issue(); not persisted (10 min TTL, Redis replay key)",
                        "env", "kelta.auth.bot-challenge.hmac-key",
                        "hmac_key", altchaKey, "now", NOW, "payload", solutionPayload,
                        "challenge", challenge, "salt", salt, "number", number, "signature", signature)));
    }

    // ── 6. Inbound / outbound webhook signatures ────────────────────────────────────────────

    private void webhooks() throws Exception {
        // Stripe (billing module).
        String whsec = "whsec_" + B64.encodeToString(bytes(24));
        String stripeBody = "{\n  \"id\": \"evt_synthetic\",\n  \"type\": \"invoice.paid\",\n  \"data\": {\"amount\": 1200}\n}";
        long t = NOW;
        String v1 = hmacHex(whsec.getBytes(StandardCharsets.UTF_8), t + "." + stripeBody);
        String rotated = hmacHex("whsec_old".getBytes(StandardCharsets.UTF_8), t + "." + stripeBody);
        String stripeHeader = "t=" + t + ",v1=" + rotated + ",v1=" + v1 + ",v0=deadbeef";
        check(StripeSpike.verify(stripeHeader, stripeBody, whsec, NOW), "stripe verify");
        check(!StripeSpike.verify(stripeHeader, stripeBody, whsec, NOW + 301), "stripe tolerance");
        check(!StripeSpike.verify(stripeHeader, stripeBody + " ", whsec, NOW), "stripe body tamper");

        // Generic HMAC inbound mail (support mailbox), checked against Instant.now() by the
        // reference, so its timestamp is the real clock and the Rust test passes it as "now".
        GenericHmacInboundAdapter adapter = new GenericHmacInboundAdapter();
        String current = B64URL.encodeToString(bytes(32));
        String previous = B64URL.encodeToString(bytes(32));
        byte[] mime = ("From: a@example.test\r\nTo: support@example.test\r\nSubject: hi\r\n\r\nbody\r\n")
                .getBytes(StandardCharsets.UTF_8);
        long nowReal = Instant.now().getEpochSecond();
        byte[] signed = concat((nowReal + ".").getBytes(StandardCharsets.UTF_8), mime);
        String sigPrev = hmacHexBytes(previous.getBytes(StandardCharsets.UTF_8), signed).toUpperCase(Locale.ROOT);
        String mailHeader = "t=" + nowReal + ",v1=" + sigPrev;
        var mailbox = new InboundMailAdapter.MailboxRef("mbx", "tenant", "GENERIC_HMAC", null, null, 0, 0, 0);
        check(adapter.verify(new InboundMailAdapter.InboundRequest(mime,
                        Map.of("x-kelta-signature", mailHeader), "192.0.2.1"), mailbox,
                new InboundMailAdapter.InboundSecrets(current, previous)), "generic hmac verify (previous secret)");
        check(!adapter.verify(new InboundMailAdapter.InboundRequest(mime,
                        Map.of("X-Kelta-Signature", mailHeader), "192.0.2.1"), mailbox,
                new InboundMailAdapter.InboundSecrets(current, null)), "generic hmac wrong secret");

        // Flow webhook ?sig= over the canonical query.
        String flowSecret = "flow-" + B64URL.encodeToString(bytes(16));
        String rawQuery = "b=2&a=1&a=0&c=hello+world%21&e=&%C3%A9t%C3%A9=%E2%9C%93&Z=upper";
        Map<String, List<String>> params = FlowWebhookPolicy.decodeParameters(rawQuery);
        String canonical = FlowWebhookPolicy.canonicalQuery(params);
        String sig = FlowWebhookPolicy.sign(flowSecret, canonical);
        Map<String, List<String>> withSig = FlowWebhookPolicy.decodeParameters(rawQuery + "&sig=" + sig.toUpperCase(Locale.ROOT));
        FlowWebhookPolicy policy = new FlowWebhookPolicy(java.util.Set.of("GET"),
                java.util.Set.of(FlowWebhookPolicy.BodyType.JSON), flowSecret, null);
        check(policy.authenticates(null, withSig), "flow sig verify");
        check(policy.authenticates(flowSecret, Map.of()), "flow header secret");

        write("webhooks.json", map(
                "stripe", map(
                        "reference", "kelta-modules/billing/src/main/java/io/kelta/modules/billing/StripeSignatureVerifier.java",
                        "generated_with", "reference class (verify checked with fixed clock)",
                        "signing_secret", whsec, "body", stripeBody, "header", stripeHeader,
                        "now", NOW, "tolerance_seconds", 300),
                "generic_hmac_mail", map(
                        "reference", "kelta-worker/.../service/mailbox/inbound/GenericHmacInboundAdapter.java",
                        "generated_with", "reference class",
                        "header_name", GenericHmacInboundAdapter.SIGNATURE_HEADER,
                        "current_secret", current, "previous_secret", previous,
                        "body_b64", B64.encodeToString(mime), "header", mailHeader, "now", nowReal,
                        "max_skew_seconds", 300,
                        "note", "secrets are minted 32-byte base64url strings, stored enc:v1 as {\"secret\":...} in credential.data_enc"),
                "flow_webhook", map(
                        "reference", "kelta-worker/.../service/FlowWebhookPolicy.java:158",
                        "generated_with", "reference static methods decodeParameters/canonicalQuery/sign + authenticates",
                        "secret", flowSecret, "raw_query", rawQuery, "canonical", canonical, "sig", sig,
                        "secret_header", FlowWebhookPolicy.SECRET_HEADER)));
    }

    // ── 7. JWTs: OIDC, module assertions, push providers, LiveKit, PKCE ─────────────────────

    private void jwts() throws Exception {
        Map<String, Object> outMap = new LinkedHashMap<>();

        // OIDC signing key: JWK_SET env (Makefile gen-keys shape) -> JWKSet.parse -> RS256.
        KeyPairGenerator rsaGen = KeyPairGenerator.getInstance("RSA");
        rsaGen.initialize(2048, rnd);
        KeyPair rsa = rsaGen.generateKeyPair();
        RSAKey rsaJwk = new RSAKey.Builder((RSAPublicKey) rsa.getPublic())
                .privateKey((RSAPrivateCrtKey) rsa.getPrivate())
                .keyID("spike-rs256").keyUse(KeyUse.SIGNATURE).algorithm(JWSAlgorithm.RS256).build();
        String jwkSetJson = new JWKSet(rsaJwk).toString(false);
        RSAKey parsed = (RSAKey) JWKSet.parse(jwkSetJson).getKeys().get(0); // AuthorizationServerConfig.jwkSource
        JWTClaimsSet claims = new JWTClaimsSet.Builder()
                .issuer("https://auth.example.test/acme")
                .subject(UUID.nameUUIDFromBytes(bytes(16)).toString())
                .audience("kelta-ui")
                .issueTime(new Date(NOW * 1000))
                .expirationTime(new Date((NOW + 3600) * 1000))
                .claim("tenant_id", UUID.nameUUIDFromBytes(bytes(16)).toString())
                .claim("scope", "openid profile")
                .jwtID(UUID.nameUUIDFromBytes(bytes(16)).toString())
                .build();
        SignedJWT access = new SignedJWT(new JWSHeader.Builder(JWSAlgorithm.RS256).keyID(parsed.getKeyID()).build(), claims);
        access.sign(new RSASSASigner(parsed));
        outMap.put("oidc_rs256", map(
                "reference", "kelta-auth/.../config/AuthorizationServerConfig.java:384 (JWK_SET env -> ImmutableJWKSet -> NimbusJwtEncoder)",
                "generated_with", "nimbus-jose-jwt 10.4 RSASSASigner (the signer NimbusJwtEncoder uses)",
                "jwk_set_json", jwkSetJson, "token", access.serialize(),
                "now", NOW, "issuer", "https://auth.example.test/acme", "audience", "kelta-ui"));

        // External-module request assertion (ES256, kid = RFC 7638 thumbprint).
        KeyPair ec1 = ecKeyPair();
        KeyPair ec2 = ecKeyPair();
        String pem1 = pem("PRIVATE KEY", ec1.getPrivate().getEncoded());
        String pem2 = pem("PRIVATE KEY", ec2.getPrivate().getEncoded());
        String bothEscaped = (pem1 + pem2).replace("\n", "\\n");
        ModuleAssertionSigner signer = ModuleSpike.signer(bothEscaped, "https://api.example.test/api/modules", Instant.ofEpochSecond(NOW));
        byte[] body = "{\"record\":{\"id\":\"r1\"}}".getBytes(StandardCharsets.UTF_8);
        String assertion = signer.sign(new ModuleAssertionSigner.Assertion("com.example.billing",
                UUID.nameUUIDFromBytes(bytes(16)).toString(), UUID.nameUUIDFromBytes(bytes(16)).toString(), "acme",
                new ModuleAssertionSigner.Actor("user-1", "INTERNAL", null),
                "post", "https://module.example.test/hooks/record-created?x=1#frag", body));
        String jwks = com.nimbusds.jose.util.JSONObjectUtils.toJSONString(signer.jwks());
        check(SignedJWT.parse(assertion).verify(new com.nimbusds.jose.crypto.ECDSAVerifier((ECPublicKey) ec1.getPublic())),
                "module assertion verify");
        outMap.put("module_assertion_es256", map(
                "reference", "kelta-worker/.../module/ModuleAssertionSigner.java",
                "generated_with", "reference class (fixed clock)",
                "env", "KELTA_MODULE_SIGNING_KEY (kelta.modules.platform-signing-key): PKCS#8 PEM, literal \\n allowed, first key signs",
                "signing_key_env_value", bothEscaped,
                "current_kid", signer.currentKeyId(), "jwks_json", jwks, "token", assertion,
                "body_b64", B64.encodeToString(body), "now", NOW));

        // APNs provider token (ES256; DER -> JOSE conversion done by the reference).
        KeyPair apnsKey = ecKeyPair();
        String apnsPem = pem("PRIVATE KEY", apnsKey.getPrivate().getEncoded());
        PrivateKey apnsParsed = PushSpike.apnsParse(apnsPem);
        String apnsJwt = PushSpike.apnsJwt("TEAM123456", "KEY1234567", apnsParsed);
        check(SignedJWT.parse(apnsJwt).verify(new com.nimbusds.jose.crypto.ECDSAVerifier((ECPublicKey) apnsKey.getPublic())),
                "apns verify");
        outMap.put("apns_es256", map(
                "reference", "kelta-worker/.../service/push/ApnsPushProvider.java:236",
                "generated_with", "reference class (createSignedJwt via reflection)",
                "key_source", "kelta.push.apns.auth-key-path file, or PLAINTEXT tenant.settings.push.apns.authKey",
                "auth_key_pem", apnsPem, "token", apnsJwt,
                "public_x_b64url", b64url32(((ECPublicKey) apnsKey.getPublic()).getW().getAffineX()),
                "public_y_b64url", b64url32(((ECPublicKey) apnsKey.getPublic()).getW().getAffineY())));

        // FCM service-account assertion (RS256 — deterministic, reproducible byte-for-byte).
        KeyPair fcmKey = rsaGen.generateKeyPair();
        String fcmPem = pem("PRIVATE KEY", fcmKey.getPrivate().getEncoded());
        String fcmJwt = PushSpike.fcmJwt("push@synthetic-project.iam.gserviceaccount.com", PushSpike.fcmParse(fcmPem));
        outMap.put("fcm_rs256", map(
                "reference", "kelta-worker/.../service/push/FcmPushProvider.java:273",
                "generated_with", "reference class (createSignedJwt via reflection)",
                "key_source", "service-account JSON private_key, or PLAINTEXT tenant.settings.push.fcm.privateKey",
                "private_key_pem", fcmPem, "token", fcmJwt));

        // VAPID (web push): raw d + uncompressed point from env; JWT transcribed from vapidToken().
        KeyPair vapid = ecKeyPair();
        ECPrivateKey vapidPriv = (ECPrivateKey) vapid.getPrivate();
        String vapidD = b64url32(vapidPriv.getS());
        ECPublicKey vapidPub = (ECPublicKey) vapid.getPublic();
        byte[] point = new byte[65];
        point[0] = 4;
        System.arraycopy(fixed32(vapidPub.getW().getAffineX()), 0, point, 1, 32);
        System.arraycopy(fixed32(vapidPub.getW().getAffineY()), 0, point, 33, 32);
        PrivateKey vapidParsed = KeyFactory.getInstance("EC").generatePrivate(
                new ECPrivateKeySpec(new BigInteger(1, B64URL_D.decode(vapidD)), vapidPriv.getParams()));
        SignedJWT vapidJwt = new SignedJWT(new JWSHeader(JWSAlgorithm.ES256), new JWTClaimsSet.Builder()
                .audience("https://fcm.googleapis.com")
                .expirationTime(new Date((NOW + 12 * 3600) * 1000))
                .subject("mailto:admin@example.test").build());
        vapidJwt.sign(new ECDSASigner(vapidParsed, Curve.P_256));
        outMap.put("vapid_es256", map(
                "reference", "kelta-worker/.../service/push/WebPushProvider.java:221",
                "generated_with", "transcribed vapidToken() with nimbus ECDSASigner",
                "env", "KELTA_PUSH_VAPID_PRIVATE_KEY (base64url d), KELTA_PUSH_VAPID_PUBLIC_KEY (base64url 0x04||X||Y)",
                "private_d_b64url", vapidD, "public_point_b64url", B64URL.encodeToString(point),
                "token", vapidJwt.serialize()));

        // LiveKit: HS256 access token + webhook Authorization JWT with sha256 body claim.
        String lkKey = "APIsynthetic";
        String lkSecret = B64.encodeToString(bytes(32));
        LiveKitTokenService lk = new LiveKitTokenService("wss://livekit.example.test", lkKey, lkSecret);
        LiveKitTokenService.MintedToken minted = lk.mint("user-1", "Dr. Example", "visit-123",
                Instant.now().plusSeconds(3600));
        String lkBody = "{\"event\":\"room_finished\",\"room\":{\"name\":\"visit-123\"}}";
        SignedJWT hook = new SignedJWT(new JWSHeader(JWSAlgorithm.HS256), new JWTClaimsSet.Builder()
                .issuer(lkKey)
                .claim("sha256", B64.encodeToString(MessageDigest.getInstance("SHA-256")
                        .digest(lkBody.getBytes(StandardCharsets.UTF_8))))
                .expirationTime(new Date((Instant.now().getEpochSecond() + 600) * 1000))
                .build());
        hook.sign(new MACSigner(lkSecret.getBytes(StandardCharsets.UTF_8)));
        check(lk.verifyWebhook(hook.serialize(), lkBody).orElseThrow().equals(lkKey), "livekit webhook");
        check(lk.verifyWebhook(hook.serialize(), lkBody + " ").isEmpty(), "livekit webhook body tamper");
        outMap.put("livekit_hs256", map(
                "reference", "kelta-worker/.../service/telehealth/LiveKitTokenService.java",
                "generated_with", "reference class (mint + verifyWebhook)",
                "env", "KELTA_LIVEKIT_API_KEY / KELTA_LIVEKIT_API_SECRET (secret = UTF-8 bytes)",
                "api_key", lkKey, "api_secret", lkSecret, "access_token", minted.token(),
                "webhook_body", lkBody, "webhook_authorization", hook.serialize()));

        // PKCE S256 (Spring Authorization Server CodeVerifierAuthenticator) — RFC 7636 App. B.
        String verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        String challenge = B64URL.encodeToString(MessageDigest.getInstance("SHA-256")
                .digest(verifier.getBytes(StandardCharsets.US_ASCII)));
        check(challenge.equals("E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"), "pkce rfc vector");
        outMap.put("pkce_s256", map("reference", "RFC 7636 Appendix B; kelta-web/packages/cli/src/auth/pkce.ts",
                "code_verifier", verifier, "code_challenge", challenge));

        write("jwt.json", outMap);
    }

    // ── 8. TOTP ─────────────────────────────────────────────────────────────────────────────

    private void totp() throws Exception {
        String keyB64 = B64.encodeToString(bytes(32));
        EncryptionService enc = new EncryptionService(keyB64);
        CodeGenerator gen = new DefaultCodeGenerator(HashingAlgorithm.SHA1);
        List<Object> secrets = new ArrayList<>();
        List<String> raw = List.of(new DefaultSecretGenerator().generate(), new DefaultSecretGenerator().generate(),
                "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        for (String secret : raw) {
            List<Object> codes = new ArrayList<>();
            for (long time : new long[] {59L, 1_111_111_109L, 1_234_567_890L, 2_000_000_000L, NOW}) {
                codes.add(map("time", time, "code", gen.generate(secret, Math.floorDiv(time, 30))));
            }
            // DefaultCodeVerifier with TotpService's settings (SHA1, 6 digits, 30 s, ±1 period).
            List<Object> checks = new ArrayList<>();
            for (long offset : new long[] {-60, -30, 0, 30, 60}) {
                String code = gen.generate(secret, Math.floorDiv(NOW + offset, 30));
                DefaultCodeVerifier v = new DefaultCodeVerifier(gen, () -> NOW);
                v.setAllowedTimePeriodDiscrepancy(1);
                checks.add(map("code_from_time", NOW + offset, "verify_at", NOW, "code", code,
                        "java_valid", v.isValidCode(secret, code)));
            }
            String stored = enc.encrypt(secret);
            check(enc.decrypt(stored).equals(secret), "totp secret enc");
            secrets.add(map("secret_base32", secret, "stored_secret", stored, "codes", codes, "verify", checks));
        }
        write("totp.json", map(
                "reference", "kelta-auth/.../service/TotpService.java (dev.samstevens.totp 1.7.1)",
                "generated_with", "dev.samstevens.totp 1.7.1 DefaultSecretGenerator/DefaultCodeGenerator(SHA1)/DefaultCodeVerifier",
                "params", map("algorithm", "SHA1", "digits", 6, "period", 30, "allowed_discrepancy", 1),
                "storage", "user_totp_secret.secret = EncryptionService enc:v1 of the base32 secret text",
                "encryption_key_b64", keyB64,
                "otpauth_uri_example", String.format(
                        "otpauth://totp/%s:%s?secret=%s&issuer=%s&algorithm=SHA1&digits=6&period=30",
                        "Kelta", "jane@example.test", raw.get(0), "Kelta"),
                "secrets", secrets));
    }

    // ── 9. Web Push payload encryption (RFC 8291) ───────────────────────────────────────────

    private void webPush() throws Exception {
        String plaintext = "When I grow up, I want to be a watermelon";
        String uaPublic = "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
        String auth = "BTBZMqHH6r4Tts7J_aSIgg";
        String asPublic = "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8";
        String asPrivate = "yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw";
        String salt = "DGv6ra1nlYgDCS1FRnbzlw";
        byte[] bodyBytes = PushSpike.webPushEncrypt(plaintext.getBytes(StandardCharsets.UTF_8),
                B64URL_D.decode(uaPublic), B64URL_D.decode(auth), B64URL_D.decode(salt),
                B64URL_D.decode(asPrivate), B64URL_D.decode(asPublic), 4096);
        write("webpush.json", map(
                "reference", "kelta-worker/.../service/push/WebPushCrypto.java (RFC 8291 / RFC 8188 aes128gcm)",
                "generated_with", "reference class with the RFC 8291 §5 inputs",
                "plaintext", plaintext, "ua_public", uaPublic, "auth_secret", auth,
                "as_public", asPublic, "as_private", asPrivate, "salt", salt, "record_size", 4096,
                "body_b64url", B64URL.encodeToString(bodyBytes)));
    }

    // ── 10. SNS (SES inbound mail + bounce/complaint notifications) ─────────────────────────

    private void sns() throws Exception {
        KeyStore ks = KeyStore.getInstance("PKCS12");
        try (FileInputStream in = new FileInputStream(keys.resolve("sns.p12").toFile())) {
            ks.load(in, "changeit".toCharArray());
        }
        PrivateKey key = (PrivateKey) ks.getKey("sns", "changeit".toCharArray());
        X509Certificate cert = (X509Certificate) ks.getCertificate("sns");
        String certUrl = "https://sns.eu-west-1.amazonaws.com/SimpleNotificationService-synthetic.pem";
        SnsSignatureVerifier verifier = SnsSpike.verifier(certUrl, cert);
        tools.jackson.databind.ObjectMapper mapper = new tools.jackson.databind.ObjectMapper();

        List<Object> messages = new ArrayList<>();
        String topic = "arn:aws:sns:eu-west-1:000000000000:synthetic-inbound";
        String sesMessage = "{\"notificationType\":\"Received\",\"mail\":{\"messageId\":\"abc\"},\n\"content\":\"From: a@example.test\\r\\n\"}";
        for (String version : List.of("1", "2")) {
            for (boolean withSubject : List.of(true, false)) {
                Map<String, Object> m = new LinkedHashMap<>();
                m.put("Type", "Notification");
                m.put("MessageId", UUID.nameUUIDFromBytes(bytes(16)).toString());
                m.put("TopicArn", topic);
                if (withSubject) {
                    m.put("Subject", "Amazon SES Email Receipt Notification");
                }
                m.put("Message", sesMessage);
                m.put("Timestamp", "2026-10-31T12:00:00.000Z");
                m.put("SignatureVersion", version);
                StringBuilder sts = new StringBuilder();
                for (String f : withSubject
                        ? List.of("Message", "MessageId", "Subject", "Timestamp", "TopicArn", "Type")
                        : List.of("Message", "MessageId", "Timestamp", "TopicArn", "Type")) {
                    sts.append(f).append('\n').append(m.get(f)).append('\n');
                }
                m.put("Signature", rsaSign("2".equals(version) ? "SHA256withRSA" : "SHA1withRSA", key, sts.toString()));
                m.put("SigningCertURL", certUrl);
                m.put("UnsubscribeURL", "https://sns.eu-west-1.amazonaws.com/?Action=Unsubscribe");
                String json = com.nimbusds.jose.util.JSONObjectUtils.toJSONString(m);
                boolean ok = verifier.verify(mapper.readTree(json), topic);
                check(ok, "sns verify v" + version);
                messages.add(map("json", json, "java_valid", ok));
            }
        }
        // SubscriptionConfirmation
        Map<String, Object> sub = new LinkedHashMap<>();
        sub.put("Type", "SubscriptionConfirmation");
        sub.put("MessageId", UUID.nameUUIDFromBytes(bytes(16)).toString());
        sub.put("Token", HEX.formatHex(bytes(32)));
        sub.put("TopicArn", topic);
        sub.put("Message", "You have chosen to subscribe to the topic " + topic);
        sub.put("SubscribeURL", "https://sns.eu-west-1.amazonaws.com/?Action=ConfirmSubscription&Token=x");
        sub.put("Timestamp", "2026-10-31T12:00:00.000Z");
        sub.put("SignatureVersion", "1");
        StringBuilder sts = new StringBuilder();
        for (String f : List.of("Message", "MessageId", "SubscribeURL", "Timestamp", "Token", "TopicArn", "Type")) {
            sts.append(f).append('\n').append(sub.get(f)).append('\n');
        }
        sub.put("Signature", rsaSign("SHA1withRSA", key, sts.toString()));
        sub.put("SigningCertURL", certUrl);
        String subJson = com.nimbusds.jose.util.JSONObjectUtils.toJSONString(sub);
        check(verifier.verify(mapper.readTree(subJson)), "sns subscription verify");
        messages.add(map("json", subJson, "java_valid", true));
        String tampered = ((String) ((Map<?, ?>) messages.get(0)).get("json")).replace("abc", "abd");
        boolean tamperedOk = verifier.verify(mapper.readTree(tampered));
        check(!tamperedOk, "sns tamper");
        messages.add(map("json", tampered, "java_valid", false));

        write("sns.json", map(
                "reference", "kelta-worker/.../security/SnsSignatureVerifier.java",
                "generated_with", "reference class (cert cache pre-seeded; synthetic self-signed cert from keytool)",
                "cert_url", certUrl, "cert_pem", pem("CERTIFICATE", cert.getEncoded()),
                "topic_arn", topic, "messages", messages));
    }

    // ── 11. Module JAR detached signatures + key fingerprints ───────────────────────────────

    private void moduleJarSignatures() throws Exception {
        byte[] jar = bytes(4096);
        List<Object> cases = new ArrayList<>();
        for (String[] alg : new String[][] {{"Ed25519", "Ed25519"}, {"SHA256withRSA", "RSA"}, {"SHA256withECDSA", "EC"}}) {
            KeyPairGenerator g = KeyPairGenerator.getInstance(alg[1]);
            if ("RSA".equals(alg[1])) {
                g.initialize(2048, rnd);
            } else if ("EC".equals(alg[1])) {
                g.initialize(new ECGenParameterSpec("secp256r1"), rnd);
            }
            KeyPair kp = g.generateKeyPair();
            String pubPem = pem("PUBLIC KEY", kp.getPublic().getEncoded());
            Signature s = Signature.getInstance(alg[0]);
            s.initSign(kp.getPrivate());
            s.update(jar);
            String sig = B64.encodeToString(s.sign());
            Signature v = Signature.getInstance(alg[0]);
            v.initVerify(ModuleSignatureVerifier.parsePublicKey(pubPem, alg[0]));
            v.update(jar);
            check(v.verify(Base64.getDecoder().decode(sig)), "jar sig " + alg[0]);
            cases.add(map("algorithm", alg[0], "public_key_pem", pubPem,
                    "fingerprint", ModuleSignatureVerifier.fingerprint(pubPem, alg[0]), "signature_b64", sig));
        }
        write("module_jar_signatures.json", map(
                "reference", "kelta-worker/.../module/ModuleSignatureVerifier.java (tenant_module_signing_key, tenant_module.jar_signature)",
                "generated_with", "reference static fingerprint/parsePublicKey + JCA Signature",
                "note", "JAR SPI is being removed (external modules); kept so the migrator can still read the rows",
                "jar_b64", B64.encodeToString(jar), "cases", cases));
    }

    // ── 12. SAML SP credential + IdP certificate ────────────────────────────────────────────

    private void saml() throws Exception {
        KeyStore ks = KeyStore.getInstance("PKCS12");
        try (FileInputStream in = new FileInputStream(keys.resolve("saml.p12").toFile())) {
            ks.load(in, "changeit".toCharArray());
        }
        PrivateKey key = (PrivateKey) ks.getKey("saml", "changeit".toCharArray());
        X509Certificate cert = (X509Certificate) ks.getCertificate("saml");
        String certPem = pem("CERTIFICATE", cert.getEncoded());
        String keyPem = pem("PRIVATE KEY", key.getEncoded());
        X509Certificate parsedCert = SamlSpike.certificate(certPem);
        PrivateKey parsedKey = SamlSpike.privateKey(keyPem);
        String probe = "saml-probe";
        String sig = rsaSign("SHA256withRSA", parsedKey, probe);
        Signature v = Signature.getInstance("SHA256withRSA");
        v.initVerify(parsedCert.getPublicKey());
        v.update(probe.getBytes(StandardCharsets.UTF_8));
        check(v.verify(Base64.getDecoder().decode(sig)), "saml key pair");
        write("saml.json", map(
                "reference", "kelta-auth/.../federation/SamlCertificates.java, SamlSpCredentials.java; saml_provider.idp_certificate",
                "generated_with", "reference class (SamlCertificates) on a keytool self-signed cert",
                "sp_signing_certificate_pem", certPem, "sp_signing_private_key_pem", keyPem,
                "probe", probe, "probe_signature_b64", sig));
    }

    // ── 13. Telehealth archive canonical JSON + SHA-256 pin ─────────────────────────────────

    private void canonicalJson() throws Exception {
        Map<String, Object> participant = new LinkedHashMap<>();
        participant.put("userId", "u1");
        participant.put("role", "PROVIDER");
        participant.put("joinedAt", "2026-10-31T11:59:00Z");
        Map<String, Object> message = new LinkedHashMap<>();
        message.put("id", "m1");
        message.put("senderId", null);
        message.put("body", "Line 1\nTab\there \"quoted\" back\\slash \u0001 ctrl / slash   sep é 😀");
        message.put("sentAt", "2026-10-31T12:00:00Z");
        Map<String, Object> canonical = new LinkedHashMap<>();
        canonical.put("schemaVersion", 1);
        canonical.put("sourceType", "CONVERSATION");
        canonical.put("durationSeconds", 1234L);
        canonical.put("recordingConsent", Boolean.TRUE);
        canonical.put("participants", List.of(participant));
        canonical.put("messages", List.of(message));
        canonical.put("attachments", List.of());
        canonical.put("statusHistory", Map.of("closedAt", "2026-10-31T12:30:00Z"));
        // Keys whose UTF-16 order differs from code-point order (U+FB01 vs U+1F600).
        Map<String, Object> ordering = new LinkedHashMap<>();
        ordering.put("ﬁ", "fi-ligature");
        ordering.put("😀", "emoji");
        ordering.put("Z", "upper");
        ordering.put("a", "lower");
        canonical.put("zOrdering", ordering);
        String json = toCanonicalJson(canonical);
        byte[] bytes = json.getBytes(StandardCharsets.UTF_8);
        write("canonical_json.json", map(
                "reference", "kelta-worker/.../service/telehealth/ArchiveService.java:276 (toCanonicalJson + sha256Hex)",
                "generated_with", "transcribed static serializer (ArchiveService is a JdbcTemplate bean)",
                "input_note", "the Rust test rebuilds the same structure; key order = Java String.compareTo (UTF-16 code units)",
                "canonical", json, "sha256", sha256HexBytes(bytes)));
    }

    /** Verbatim copy of ArchiveService.toCanonicalJson / writeJson / writeString. */
    static String toCanonicalJson(Object value) {
        StringBuilder sb = new StringBuilder();
        writeJson(sb, value);
        return sb.toString();
    }

    private static void writeJson(StringBuilder sb, Object value) {
        if (value == null) {
            sb.append("null");
        } else if (value instanceof Map<?, ?> map) {
            TreeMap<String, Object> sorted = new TreeMap<>();
            for (Map.Entry<?, ?> entry : map.entrySet()) {
                sorted.put(String.valueOf(entry.getKey()), entry.getValue());
            }
            sb.append('{');
            boolean first = true;
            for (Map.Entry<String, Object> entry : sorted.entrySet()) {
                if (!first) {
                    sb.append(',');
                }
                first = false;
                writeString(sb, entry.getKey());
                sb.append(':');
                writeJson(sb, entry.getValue());
            }
            sb.append('}');
        } else if (value instanceof List<?> list) {
            sb.append('[');
            boolean first = true;
            for (Object element : list) {
                if (!first) {
                    sb.append(',');
                }
                first = false;
                writeJson(sb, element);
            }
            sb.append(']');
        } else if (value instanceof Number || value instanceof Boolean) {
            sb.append(value);
        } else {
            writeString(sb, String.valueOf(value));
        }
    }

    private static void writeString(StringBuilder sb, String value) {
        sb.append('"');
        for (int i = 0; i < value.length(); i++) {
            char c = value.charAt(i);
            switch (c) {
                case '"' -> sb.append("\\\"");
                case '\\' -> sb.append("\\\\");
                case '\n' -> sb.append("\\n");
                case '\r' -> sb.append("\\r");
                case '\t' -> sb.append("\\t");
                case '\b' -> sb.append("\\b");
                case '\f' -> sb.append("\\f");
                default -> {
                    if (c < 0x20) {
                        sb.append(String.format("\\u%04x", (int) c));
                    } else {
                        sb.append(c);
                    }
                }
            }
        }
        sb.append('"');
    }

    // ── helpers ─────────────────────────────────────────────────────────────────────────────

    private byte[] bytes(int n) {
        byte[] b = new byte[n];
        rnd.nextBytes(b);
        return b;
    }

    private KeyPair ecKeyPair() throws Exception {
        KeyPairGenerator g = KeyPairGenerator.getInstance("EC");
        g.initialize(new ECGenParameterSpec("secp256r1"), rnd);
        return g.generateKeyPair();
    }

    private static String rsaSign(String alg, PrivateKey key, String data) throws Exception {
        Signature s = Signature.getInstance(alg);
        s.initSign(key);
        s.update(data.getBytes(StandardCharsets.UTF_8));
        return B64.encodeToString(s.sign());
    }

    static String sha256Hex(String s) throws Exception {
        return sha256HexBytes(s.getBytes(StandardCharsets.UTF_8));
    }

    static String sha256HexBytes(byte[] b) throws Exception {
        return HEX.formatHex(MessageDigest.getInstance("SHA-256").digest(b));
    }

    static String hmacHex(byte[] key, String data) throws Exception {
        return hmacHexBytes(key, data.getBytes(StandardCharsets.UTF_8));
    }

    static String hmacHexBytes(byte[] key, byte[] data) throws Exception {
        Mac mac = Mac.getInstance("HmacSHA256");
        mac.init(new SecretKeySpec(key, "HmacSHA256"));
        return HEX.formatHex(mac.doFinal(data));
    }

    private static byte[] concat(byte[] a, byte[] b) {
        byte[] r = java.util.Arrays.copyOf(a, a.length + b.length);
        System.arraycopy(b, 0, r, a.length, b.length);
        return r;
    }

    private static byte[] fixed32(BigInteger v) {
        byte[] raw = v.toByteArray();
        byte[] out = new byte[32];
        int len = Math.min(raw.length, 32);
        System.arraycopy(raw, raw.length - len, out, 32 - len, len);
        return out;
    }

    private static String b64url32(BigInteger v) {
        return B64URL.encodeToString(fixed32(v));
    }

    private static String pem(String type, byte[] der) {
        return "-----BEGIN " + type + "-----\n"
                + Base64.getMimeEncoder(64, "\n".getBytes(StandardCharsets.US_ASCII)).encodeToString(der)
                + "\n-----END " + type + "-----\n";
    }

    private static void check(boolean ok, String what) {
        if (!ok) {
            throw new IllegalStateException("reference self-check failed: " + what);
        }
    }

    static Map<String, Object> map(Object... kv) {
        Map<String, Object> m = new LinkedHashMap<>();
        for (int i = 0; i < kv.length; i += 2) {
            m.put((String) kv[i], kv[i + 1]);
        }
        return m;
    }

    private void write(String name, Map<String, Object> content) throws Exception {
        Map<String, Object> doc = new LinkedHashMap<>();
        doc.put("_synthetic", "All keys, secrets and data in this file are synthetic test material.");
        doc.put("_reference_commit", "ef88109646df22b979fea913a0791732a4f6e0df");
        doc.putAll(content);
        Files.writeString(out.resolve(name), Json.write(doc), StandardCharsets.UTF_8);
    }

}
