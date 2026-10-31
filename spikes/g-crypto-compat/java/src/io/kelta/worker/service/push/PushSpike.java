package io.kelta.worker.service.push;

import java.lang.reflect.Method;
import java.math.BigInteger;
import java.security.KeyFactory;
import java.security.KeyPair;
import java.security.PrivateKey;
import java.security.PublicKey;
import java.security.spec.ECParameterSpec;
import java.security.spec.ECPrivateKeySpec;

/** Spike-only bridge into the reference's package-private push crypto. */
public final class PushSpike {

    private PushSpike() {
    }

    /** {@link WebPushCrypto#encrypt} with a pinned ephemeral key (the RFC 8291 example). */
    public static byte[] webPushEncrypt(byte[] plaintext, byte[] uaPublic, byte[] auth, byte[] salt,
                                        byte[] asPrivateD, byte[] asPublicPoint, int recordSize) throws Exception {
        ECParameterSpec params = WebPushCrypto.p256Params();
        PrivateKey priv = KeyFactory.getInstance("EC")
                .generatePrivate(new ECPrivateKeySpec(new BigInteger(1, asPrivateD), params));
        PublicKey pub = WebPushCrypto.decodePoint(asPublicPoint);
        var ephemeral = new WebPushCrypto.EphemeralKeys(new KeyPair(pub, priv), asPublicPoint);
        return WebPushCrypto.encrypt(plaintext, uaPublic, auth, salt, ephemeral, recordSize);
    }

    public static PrivateKey apnsParse(String pem) {
        return ApnsPushProvider.parseEcPrivateKey(pem);
    }

    /** The provider-token JWT exactly as {@code ApnsPushProvider.createSignedJwt} builds it. */
    public static String apnsJwt(String teamId, String keyId, PrivateKey key) throws Exception {
        ApnsPushProvider provider = new ApnsPushProvider(teamId, keyId, "io.example.app",
                "https://localhost", key, null, null);
        Method m = ApnsPushProvider.class.getDeclaredMethod("createSignedJwt",
                String.class, String.class, PrivateKey.class);
        m.setAccessible(true);
        return (String) m.invoke(provider, teamId, keyId, key);
    }

    public static PrivateKey fcmParse(String pem) {
        return FcmPushProvider.parsePrivateKey(pem);
    }

    /** The service-account assertion exactly as {@code FcmPushProvider.createSignedJwt} builds it. */
    public static String fcmJwt(String clientEmail, PrivateKey key) throws Exception {
        FcmPushProvider provider = new FcmPushProvider("synthetic-project", clientEmail, key, null, null);
        Method m = FcmPushProvider.class.getDeclaredMethod("createSignedJwt", String.class, PrivateKey.class);
        m.setAccessible(true);
        return (String) m.invoke(provider, clientEmail, key);
    }
}
