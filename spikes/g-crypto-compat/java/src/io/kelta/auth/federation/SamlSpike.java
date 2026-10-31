package io.kelta.auth.federation;

import java.security.PrivateKey;
import java.security.cert.X509Certificate;

/** Spike-only bridge into the reference's package-private SAML PEM parsing. */
public final class SamlSpike {

    private SamlSpike() {
    }

    public static X509Certificate certificate(String pem) {
        return SamlCertificates.parseCertificate(pem);
    }

    public static PrivateKey privateKey(String pem) {
        return SamlCertificates.parsePrivateKey(pem);
    }
}
