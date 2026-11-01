package io.kelta.worker.module;

import java.time.Clock;
import java.time.Instant;
import java.time.ZoneOffset;

/** Spike-only bridge: the reference signer with a fixed clock. */
public final class ModuleSpike {

    private ModuleSpike() {
    }

    public static ModuleAssertionSigner signer(String pem, String issuer, Instant now) {
        return new ModuleAssertionSigner(pem, issuer, Clock.fixed(now, ZoneOffset.UTC));
    }
}
