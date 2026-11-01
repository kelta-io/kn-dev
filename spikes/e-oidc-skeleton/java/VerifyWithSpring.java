import com.nimbusds.jose.jwk.JWKSet;
import com.nimbusds.jose.jwk.source.ImmutableJWKSet;
import com.nimbusds.jose.util.JSONObjectUtils;
import org.springframework.security.oauth2.jwt.Jwt;
import org.springframework.security.oauth2.jwt.JwtException;
import org.springframework.security.oauth2.jwt.JwtValidators;
import org.springframework.security.oauth2.jwt.NimbusJwtDecoder;

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import java.util.Map;

/**
 * Verifies tokens signed by the Rust skeleton with today's verifier stack: Spring Security's
 * NimbusJwtDecoder (spring-security-oauth2-jose 7.0.8 on nimbus-jose-jwt 10.4, the versions
 * the reference resolves), fed the public JWK set the Rust provider serves, with the default
 * validators plus the issuer check. The gateway builds the reactive twin of this decoder
 * (NimbusReactiveJwtDecoder.withJwkSetUri); both run the same Nimbus processor: RS256 key
 * selection by kid, JWT typ verifier, signature, then the validators.
 *
 * Usage: java VerifyWithSpring tokens.json   (written by `cargo run --bin mint`)
 */
public class VerifyWithSpring {
    @SuppressWarnings("unchecked")
    public static void main(String[] args) throws Exception {
        Map<String, Object> doc = JSONObjectUtils.parse(Files.readString(Path.of(args[0])));
        String issuer = (String) doc.get("issuer");
        JWKSet jwks = JWKSet.parse((Map<String, Object>) doc.get("jwks"));
        NimbusJwtDecoder decoder = NimbusJwtDecoder.withJwkSource(new ImmutableJWKSet<>(jwks)).build();
        decoder.setJwtValidator(JwtValidators.createDefaultWithIssuer(issuer));

        int failures = 0;
        for (String name : List.of("id_token", "access_token")) {
            String token = (String) doc.get(name);
            Jwt jwt = decoder.decode(token);
            System.out.printf("ACCEPTED %s: alg=%s kid=%s sub=%s iss=%s%n", name,
                    jwt.getHeaders().get("alg"), jwt.getHeaders().get("kid"), jwt.getSubject(), jwt.getIssuer());
            // Negative control: a token with one flipped signature character must be refused.
            char last = token.charAt(token.length() - 2);
            String tampered = token.substring(0, token.length() - 2) + (last == 'A' ? 'B' : 'A') + token.charAt(token.length() - 1);
            try {
                decoder.decode(tampered);
                System.out.printf("UNEXPECTED: tampered %s was accepted%n", name);
                failures++;
            } catch (JwtException expected) {
                System.out.printf("REFUSED tampered %s: %s%n", name, expected.getMessage());
            }
        }
        System.exit(failures == 0 ? 0 : 1);
    }
}
