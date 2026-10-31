package io.kelta.worker.security;

import java.lang.reflect.Field;
import java.security.cert.X509Certificate;
import java.util.Map;

/** Spike-only bridge: the reference SNS verifier with its cert cache pre-seeded (no fetch). */
public final class SnsSpike {

    private SnsSpike() {
    }

    @SuppressWarnings("unchecked")
    public static SnsSignatureVerifier verifier(String certUrl, X509Certificate cert) throws Exception {
        SnsSignatureVerifier verifier = new SnsSignatureVerifier(null);
        Field f = SnsSignatureVerifier.class.getDeclaredField("certCache");
        f.setAccessible(true);
        ((Map<String, X509Certificate>) f.get(verifier)).put(certUrl, cert);
        return verifier;
    }
}
