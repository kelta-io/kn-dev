// Sign-in in the system browser session (kn-dev spec p8/03 R26–R28; RFC 8252, RFC 9207). The app
// never draws a sign-in form: every method of the tenant's sign-in data, MFA, federation and
// magic links run on the issuer's pages. The app makes the workspace's key, a PKCE verifier, a
// `state` and a `nonce` in memory, opens the authorization endpoint, checks the callback, redeems
// the code with a DPoP proof and checks the ID token. Nothing here is logged or stored but the
// record the caller writes.
import Foundation

/// Why sign-in stopped. Each case maps to one `shell.native.signIn.*` message key; an issuer's
/// error description is never shown.
public enum SignInError: Error, Equatable, Sendable {
    /// The user closed the browser sheet: back to the workspace screen, no message.
    case cancelled
    /// No network, a timeout or a `5xx`.
    case unavailable
    /// R26: the discovery document names another issuer or a non-`https` endpoint.
    case issuerMismatch
    /// R26: the issuer does not take ES256 DPoP proofs.
    case noDpop
    /// R30: no Secure Enclave in a Release build.
    case noSecureHardware
    /// The issuer refused the authorization (`error=access_denied`).
    case denied
    /// The callback failed a check (`state`, `iss`, the redirect) or the issuer answered an error.
    case failed
    /// The ID token's claims failed R27's checks.
    case invalidIDToken
    /// The record could not be written; the new grant was revoked.
    case storeFailed
    /// The watch's device code passed `expires_in` before a decision (p8/03 R45, R40).
    case expired

    public var messageKey: String? {
        switch self {
        case .cancelled: nil
        case .unavailable: "shell.native.signIn.unavailable"
        case .issuerMismatch: "shell.native.signIn.issuerMismatch"
        case .noDpop: "shell.native.signIn.issuerMismatch"
        case .noSecureHardware: "shell.native.signIn.noSecureHardware"
        case .denied: "shell.native.signIn.denied"
        case .failed, .invalidIDToken, .storeFailed: "shell.native.signIn.failed"
        case .expired: "shell.native.watch.codeExpired"
        }
    }
}

public enum WebAuthenticatorError: Error, Equatable, Sendable {
    case cancelled
    case failed
}

/// The system browser session (`ASWebAuthenticationSession` through SwiftUI's
/// `WebAuthenticationSession`); a test passes a fake that answers the callback.
public protocol WebAuthenticator: Sendable {
    /// Opens `url` in the shared browser session (R28: not ephemeral) and returns the callback
    /// on `callbackScheme` (`.customScheme`, so only this session receives the redirect).
    func authenticate(url: URL, callbackScheme: String) async throws(WebAuthenticatorError) -> URL
}

/// The authorization request's `prompt` (OIDC Core §3.1.2.1).
public enum SignInPrompt: Sendable, Equatable {
    /// No `prompt`: an existing browser session signs in without a form.
    case standard
    /// "Sign in as someone else" (`prompt=login`, R28).
    case login
    /// `shell.switch-assignment` (kn-dev spec p9/02 R11, C16): kn-identity's assignment picker
    /// chooses where the user works (`prompt=select_account`).
    case selectAccount

    /// The parameter's value; `nil` sends none.
    var value: String? {
        switch self {
        case .standard: nil
        case .login: "login"
        case .selectAccount: "select_account"
        }
    }
}

/// One workspace's sign-in facts, after discovery.
public struct SignInContext: Sendable, Equatable {
    public let workspace: WorkspaceURL
    public let issuer: String
    public let clientId: String
    /// The app's private-use scheme: its bundle id, lower-cased (R3).
    public let appScheme: String
    public let metadata: IssuerMetadata

    public init(workspace: WorkspaceURL, issuer: String, clientId: String, appScheme: String, metadata: IssuerMetadata) {
        self.workspace = workspace
        self.issuer = issuer
        self.clientId = clientId
        self.appScheme = appScheme
        self.metadata = metadata
    }

    /// `<scheme>:/<slug>/auth/callback` (R3).
    public var redirectURI: String { "\(appScheme):/\(workspace.slug)/auth/callback" }

    /// The scheme of a bundle id (R3): lower-cased, `^[a-z][a-z0-9.+-]*$` with a `.`.
    public static func appScheme(bundleId: String) -> String? {
        let scheme = bundleId.lowercased()
        guard scheme.contains("."), scheme.wholeMatch(of: /[a-z][a-z0-9.+\-]*/) != nil else { return nil }
        return scheme
    }

    /// The client id: shell config's `nativeClientId`, else `kelta-native` (R1, R26).
    public static func clientId(_ config: ShellConfig) -> String {
        guard let id = config.nativeClientId, !id.isEmpty else { return "kelta-native" }
        return id
    }

    /// R26: discovery for the workspace's issuer, checked.
    public static func discover(
        workspace: WorkspaceURL,
        config: ShellConfig,
        appScheme: String,
        transport: any IssuerTransport,
        allowLoopbackHTTP: Bool = WorkspaceURL.allowsLoopbackHTTP
    ) async throws(SignInError) -> SignInContext {
        let issuer = Discovery.issuer(config, workspace)
        let metadata: IssuerMetadata
        do {
            metadata = try await Discovery.read(issuer: issuer, transport: transport, allowLoopbackHTTP: allowLoopbackHTTP)
        } catch .unavailable {
            throw .unavailable
        } catch .noDpop {
            throw .noDpop
        } catch {
            throw .issuerMismatch
        }
        return SignInContext(workspace: workspace, issuer: issuer, clientId: clientId(config), appScheme: appScheme, metadata: metadata)
    }
}

/// What a successful sign-in hands to `WorkspaceAuth`: the record to store and the first token.
public struct SignedIn: Sendable {
    public let record: SessionRecord
    public let key: any DPoPKey
    public let accessToken: String
    public let accessExpiresAt: Date
    public let issuedAt: Date
}

/// One sign-in attempt's secrets, in memory only and dropped with the attempt.
struct SignInAttempt: Sendable {
    let pkce: PKCE
    let state: String
    let nonce: String
    let signer: DPoPSigner

    init?(signer: DPoPSigner) {
        guard let pkce = PKCE(), let state = SecureRandom.token(16), let nonce = SecureRandom.token(16) else { return nil }
        self.pkce = pkce
        self.state = state
        self.nonce = nonce
        self.signer = signer
    }

    /// R27, R28: the authorization request.
    func authorizeURL(_ context: SignInContext, prompt: SignInPrompt) -> URL? {
        guard var components = URLComponents(url: context.metadata.authorizationEndpoint, resolvingAgainstBaseURL: false) else {
            return nil
        }
        var items = components.queryItems ?? []
        items += [
            URLQueryItem(name: "client_id", value: context.clientId),
            URLQueryItem(name: "response_type", value: "code"),
            URLQueryItem(name: "scope", value: "openid profile email"),
            URLQueryItem(name: "redirect_uri", value: context.redirectURI),
            URLQueryItem(name: "code_challenge", value: pkce.challenge),
            URLQueryItem(name: "code_challenge_method", value: "S256"),
            URLQueryItem(name: "state", value: state),
            URLQueryItem(name: "nonce", value: nonce),
            URLQueryItem(name: "dpop_jkt", value: signer.jkt),
        ]
        if let prompt = prompt.value { items.append(URLQueryItem(name: "prompt", value: prompt)) }
        components.queryItems = items
        // `+` is literal in a query value; servers read it as a space.
        components.percentEncodedQuery = components.percentEncodedQuery?.replacingOccurrences(of: "+", with: "%2B")
        return components.url
    }

    /// R27: the callback's redirect, `state` and `iss` (RFC 9207), then its code or error.
    func code(from callback: URL, _ context: SignInContext) throws(SignInError) -> String {
        guard let components = URLComponents(url: callback, resolvingAgainstBaseURL: false),
              components.scheme?.lowercased() == context.appScheme,
              components.host == nil || components.host == "",
              components.path == "/\(context.workspace.slug)/auth/callback"
        else { throw .failed }
        let items = components.queryItems ?? []
        func value(_ name: String) -> String? {
            let matches = items.filter { $0.name == name }
            return matches.count == 1 ? matches[0].value : nil
        }
        guard value("state") == state, value("iss") == context.issuer else { throw .failed }
        if let error = value("error") {
            throw error == "access_denied" ? .denied : .failed
        }
        guard let code = value("code"), !code.isEmpty else { throw .failed }
        return code
    }
}

/// Runs one sign-in (R27).
public struct SignIn: Sendable {
    public let context: SignInContext
    let transport: any IssuerTransport
    let keys: KeyMaker
    let now: @Sendable () -> Date

    public init(context: SignInContext, transport: any IssuerTransport, keys: KeyMaker = .system, now: @escaping @Sendable () -> Date = { Date() }) {
        self.context = context
        self.transport = transport
        self.keys = keys
        self.now = now
    }

    /// The browser part, the code redemption and the ID token checks. The caller stores the record.
    /// - Parameter prompt: `.login` for "Sign in as someone else" (R28), `.selectAccount` for
    ///   `shell.switch-assignment` (kn-dev spec p9/02 C16).
    public func run(with browser: any WebAuthenticator, prompt: SignInPrompt = .standard) async throws(SignInError) -> SignedIn {
        let key: any DPoPKey
        do {
            key = try keys.make()
        } catch .noSecureHardware {
            throw .noSecureHardware
        } catch {
            throw .failed
        }
        let signer = DPoPSigner(key: key, now: now)
        guard let attempt = SignInAttempt(signer: signer), let url = attempt.authorizeURL(context, prompt: prompt) else {
            throw .failed
        }
        let callback: URL
        do {
            callback = try await browser.authenticate(url: url, callbackScheme: context.appScheme)
        } catch .cancelled {
            throw .cancelled
        } catch {
            throw .failed
        }
        let code = try attempt.code(from: callback, context)
        return try await redeem(code: code, attempt: attempt, key: key)
    }

    func redeem(code: String, attempt: SignInAttempt, key: any DPoPKey) async throws(SignInError) -> SignedIn {
        let endpoint = context.metadata.tokenEndpoint
        let proof: String
        do {
            proof = try attempt.signer.proof(method: "POST", url: endpoint)
        } catch {
            throw .failed
        }
        let request = FormBody.request(endpoint, [
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", context.redirectURI),
            ("client_id", context.clientId),
            ("code_verifier", attempt.pkce.verifier),
        ], dpop: proof)
        let sent = now()
        let answer: IssuerAnswer
        do {
            answer = try await transport.send(request)
        } catch {
            throw .unavailable
        }
        switch TokenAnswer(answer) {
        case .unavailable:
            throw .unavailable
        case .refused:
            throw .failed
        case let .tokens(tokens):
            guard let refreshToken = tokens.refreshToken, let idToken = tokens.idToken else { throw .failed }
            guard let claims = IDTokenClaims.of(idToken),
                  claims.accepts(issuer: context.issuer, clientId: context.clientId, nonce: attempt.nonce, now: now())
            else { throw .invalidIDToken }
            let record = SessionRecord(
                issuer: context.issuer,
                clientId: context.clientId,
                refreshToken: refreshToken,
                dpopKey: key.stored,
                refreshExpiresAt: tokens.refreshExpiresIn.map { sent.addingTimeInterval(TimeInterval($0)) }
            )
            return SignedIn(
                record: record,
                key: key,
                accessToken: tokens.accessToken,
                accessExpiresAt: sent.addingTimeInterval(TimeInterval(tokens.expiresIn)),
                issuedAt: sent
            )
        }
    }
}
