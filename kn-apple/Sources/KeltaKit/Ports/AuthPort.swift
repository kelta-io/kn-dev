// The Auth port (kn-dev spec p8/02 R21). Native sign-in (`p8/xx-native-auth`, a kn-identity
// security slice with no spec yet) implements it: refresh before expiry, one refresh at a time,
// the refresh token in the keychain and the access token in memory only. This package declares
// only the shape the core and the HTTP port call; it holds no token and implements no sign-in.

/// Why no access token is available.
public enum AuthError: Error, Equatable, Sendable {
    /// No session for this workspace: the user must sign in.
    case signedOut
}

/// What the core and the HTTP port ask of sign-in.
public protocol AuthPort: Sendable {
    /// A current access token, refreshed first when it is about to expire.
    func accessToken() async throws(AuthError) -> String
    /// An answered `401` after a refresh: the session ends and sign-in shows. Nothing retries.
    func unauthorized() async
}
