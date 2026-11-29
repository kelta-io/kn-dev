// The Auth port (kn-dev spec p8/02 R21, p8/03 R35). Native sign-in (spec p8/03) implements it in
// `Auth/WorkspaceAuth.swift`: refresh before expiry, one refresh at a time, the refresh token in
// the keychain and the access token in memory only. p2/46 carries this contract over uniffi as a
// foreign trait unchanged.

/// Why no access token is available.
public enum AuthError: Error, Equatable, Sendable {
    /// No session for this workspace: the user must sign in.
    case signedOut
    /// No network, a timeout or a `503`: the screen keeps its last answer (p8/02 R47).
    case unavailable
}

/// What the core and the HTTP port ask of sign-in.
public protocol AuthPort: Sendable {
    /// A current access token, refreshed first when it is about to expire.
    func accessToken() async throws(AuthError) -> String
    /// An answered `401` for `token` (p8/03 R37): one forced refresh when `token` is still the
    /// current one, else the newer token.
    func rejected(token: String) async throws(AuthError) -> String
    /// A second `401` after a refresh: the session ends and sign-in shows. Nothing retries.
    func unauthorized() async
}
