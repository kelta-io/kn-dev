// The system browser session for sign-in (kn-dev spec p8/03 R27, R28): SwiftUI's
// `WebAuthenticationSession` (`ASWebAuthenticationSession`), its callback `.customScheme`, so only
// this session receives the redirect, and the shared browser session (§5 Q2: an existing issuer
// or IdP session signs in with one tap). It has no timeout of its own (R40): the issuer's pending
// request expires.
import AuthenticationServices
import KeltaKit
import SwiftUI

struct SystemBrowser: WebAuthenticator, @unchecked Sendable {
    let session: WebAuthenticationSession

    func authenticate(url: URL, callbackScheme: String) async throws(WebAuthenticatorError) -> URL {
        do {
            return try await session.authenticate(
                using: url,
                callback: .customScheme(callbackScheme),
                preferredBrowserSession: .shared,
                additionalHeaderFields: [:]
            )
        } catch let error as ASWebAuthenticationSessionError where error.code == .canceledLogin {
            throw .cancelled
        } catch {
            throw .failed
        }
    }
}

#if os(iOS)
import UIKit

/// iOS's background time, so a refresh's answer is not lost when the app backgrounds (R36).
struct UIKitBackgroundTasks: BackgroundTasks {
    func begin() async -> Int {
        await MainActor.run { UIApplication.shared.beginBackgroundTask(withName: "kn.refresh", expirationHandler: nil).rawValue }
    }

    func end(_ id: Int) async {
        await MainActor.run { UIApplication.shared.endBackgroundTask(UIBackgroundTaskIdentifier(rawValue: id)) }
    }
}
#endif
