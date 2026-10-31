package io.kelta.modules.billing;

import java.time.Instant;

/** Spike-only bridge: the reference Stripe verifier with a fixed clock. */
public final class StripeSpike {

    private StripeSpike() {
    }

    public static boolean verify(String header, String body, String secret, long nowEpochSeconds) {
        return new StripeSignatureVerifier().verify(header, body, secret,
                StripeSignatureVerifier.DEFAULT_TOLERANCE, Instant.ofEpochSecond(nowEpochSeconds));
    }
}
