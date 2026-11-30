import Foundation
import Testing
@testable import KeltaKit
import KeltaKitTesting

/// The sleeps a device poll asked for; each one moves the test clock by `step` (its own length
/// when nil), so a test decides whether the poll waited its interval.
final class Sleeps: @unchecked Sendable {
    private let lock = NSLock()
    private var seen: [Duration] = []
    let clock: TestClock
    let step: TimeInterval?

    init(clock: TestClock, step: TimeInterval? = nil) {
        self.clock = clock
        self.step = step
    }

    var all: [Duration] { lock.withLock { seen } }

    func sleep(_ duration: Duration) async throws {
        lock.withLock { seen.append(duration) }
        clock.advance(step ?? TimeInterval(duration.components.seconds))
        try await Task.sleep(for: .milliseconds(5))
        try Task.checkCancellation()
    }
}

/// Spec p8/03 R45–R47 on the watch and the phone, against `FixtureIssuer`'s device grant.
struct WatchAuthTests {
    private func flow(_ stand: Stand, _ sleeps: Sleeps) async throws -> DeviceSignIn {
        let clock = sleeps.clock
        return DeviceSignIn(
            context: try await stand.context(), transport: stand.transport, keys: softwareKeys,
            now: { clock.now }, sleep: { try await sleeps.sleep($0) }
        )
    }

    // MARK: The device grant's polling (R18, R40, R45)

    @Test func theWatchMakesItsOwnKeyAndSendsItsThumbprint() async throws {
        let clock = TestClock()
        let stand = Stand(clock: clock)
        let attempt = try await flow(stand, Sleeps(clock: clock)).start()
        #expect(WatchHandOverMessage.isUserCode(attempt.authorization.userCode))
        #expect(stand.fixture.requests.contains("POST /acme/oauth2/device_authorization"))
        #expect(attempt.key.stored.kind == .software)
    }

    @Test func pendingPollsUntilApprovedAndRedeemsOnce() async throws {
        let clock = TestClock()
        let stand = Stand(clock: clock)
        stand.fixture.setDeviceTiming(interval: 5, expiresIn: 600)
        let flow = try await flow(stand, Sleeps(clock: clock))
        let attempt = try await flow.start()
        let polls = Task { try await flow.poll(attempt) }
        while stand.fixture.requests.filter({ $0 == "POST /acme/oauth2/token" }).count < 2 {
            try await Task.sleep(for: .milliseconds(5))
        }
        #expect(stand.fixture.decide(userCode: attempt.authorization.userCode, approve: true))
        let signedIn = try await polls.value
        #expect(signedIn.record.issuer == stand.fixture.issuer)
        #expect(signedIn.record.dpopKey == attempt.key.stored)
        #expect(!signedIn.accessToken.isEmpty)
        // The code is spent: approving it again matches nothing.
        #expect(!stand.fixture.decide(userCode: attempt.authorization.userCode, approve: true))
    }

    @Test func slowDownAddsFiveSecondsToTheInterval() async throws {
        let clock = TestClock()
        let stand = Stand(clock: clock)
        stand.fixture.setDeviceTiming(interval: 5, expiresIn: 600)
        // The clock moves 1 s per sleep: every poll after the first comes too soon.
        let sleeps = Sleeps(clock: clock, step: 1)
        let flow = try await flow(stand, sleeps)
        let attempt = try await flow.start()
        let polls = Task { try await flow.poll(attempt) }
        while sleeps.all.count < 4 { try await Task.sleep(for: .milliseconds(5)) }
        polls.cancel()
        await #expect(throws: SignInError.cancelled) { try await polls.value }
        #expect(Array(sleeps.all.prefix(4)) == [.seconds(5), .seconds(5), .seconds(10), .seconds(15)])
    }

    @Test func aDeniedCodeStopsWithTheDeniedKey() async throws {
        let clock = TestClock()
        let stand = Stand(clock: clock)
        let flow = try await flow(stand, Sleeps(clock: clock))
        let attempt = try await flow.start()
        #expect(stand.fixture.decide(userCode: attempt.authorization.userCode, approve: false))
        await #expect(throws: SignInError.denied) { try await flow.poll(attempt) }
        #expect(SignInError.denied.messageKey == "shell.native.signIn.denied")
    }

    @Test func anUndecidedCodeStopsAtItsExpiry() async throws {
        let clock = TestClock()
        let stand = Stand(clock: clock)
        stand.fixture.setDeviceTiming(interval: 5, expiresIn: 12)
        let flow = try await flow(stand, Sleeps(clock: clock))
        let attempt = try await flow.start()
        await #expect(throws: SignInError.expired) { try await flow.poll(attempt) }
        #expect(SignInError.expired.messageKey == "shell.native.watch.codeExpired")
        // Two polls inside the 12 s, none after.
        #expect(stand.fixture.requests.filter { $0 == "POST /acme/oauth2/token" }.count == 2)
    }

    // MARK: The hand-over (R45, R46)

    /// "The watch makes its own key and never receives a refresh token over Watch Connectivity."
    @Test func noTokenCrossesTheLinkAndTheWatchKeyIsItsOwn() async throws {
        let clock = TestClock()
        let stand = Stand(clock: clock)
        let phoneAuth = try await stand.signedIn(now: { clock.now })
        let phoneRecord = try #require(try stand.store.record(for: stand.workspace.description))
        let (phone, watch) = RecordingWatchLink.pair()
        let context = try await stand.context()
        phone.publish(.workspaces([WatchWorkspace(workspace: context.workspace.description, issuer: context.issuer, displayName: "acme")]))

        let run = WatchSignIn(flow: try await flow(stand, Sleeps(clock: clock)), link: watch, clientName: "Kelta")
        let signingIn = Task { try await run.run { _ in } }
        // The phone hears the watch's request and approves it with its own token.
        var heard: WatchHandOverMessage?
        for await message in phone.received {
            heard = message
            break
        }
        guard case let .approvalRequest(workspace, userCode, clientName) = try #require(heard) else {
            Issue.record("the phone heard no approval request")
            return
        }
        #expect(workspace == context.workspace.description)
        #expect(clientName == "Kelta")
        let owner = ScriptedOwner(passes: true)
        let approvals = DeviceApprovals(issuer: context.issuer, auth: phoneAuth, transport: stand.transport, owner: owner)
        let name = try await approvals.decide(userCode: userCode, decision: .approve, reason: "test")
        #expect(name == FixtureIssuer.deviceClientName)
        #expect(owner.asked == 1)
        let signedIn = try await signingIn.value

        // The watch's key is not the phone's, and its grant is a family of its own.
        #expect(signedIn.record.dpopKey != phoneRecord.dpopKey)
        #expect(signedIn.record.refreshToken != phoneRecord.refreshToken)
        // Nothing either end put on the link holds a token or code the issuer minted.
        let carried = (phone.carried + watch.carried).joined(separator: "\n")
        #expect(phone.messageCount == 1 && watch.messageCount == 1)
        for secret in stand.fixture.issuedSecrets {
            #expect(!carried.contains(secret), "a secret crossed the watch link")
        }
        #expect(stand.fixture.deviceApprovals == ["\(userCode) approve"])
    }

    @Test func approveNeedsTheDeviceOwnerAndDenyDoesNot() async throws {
        let clock = TestClock()
        let stand = Stand(clock: clock)
        let phoneAuth = try await stand.signedIn(now: { clock.now })
        let attempt = try await flow(stand, Sleeps(clock: clock)).start()
        let refusing = ScriptedOwner(passes: false)
        let approvals = DeviceApprovals(issuer: stand.fixture.issuer, auth: phoneAuth, transport: stand.transport, owner: refusing)
        await #expect(throws: DeviceApprovalError.ownerNotAuthenticated) {
            try await approvals.decide(userCode: attempt.authorization.userCode, decision: .approve, reason: "test")
        }
        #expect(refusing.asked == 1)
        #expect(!stand.fixture.requests.contains("POST /acme/device-approvals"), "no approval without the owner")
        // Deny asks no owner check.
        try await approvals.decide(userCode: attempt.authorization.userCode, decision: .deny, reason: "test")
        #expect(refusing.asked == 1)
        #expect(stand.fixture.deviceApprovals == ["\(attempt.authorization.userCode) deny"])
    }

    @Test func anUnknownCodeIsNotFound() async throws {
        let clock = TestClock()
        let stand = Stand(clock: clock)
        let phoneAuth = try await stand.signedIn(now: { clock.now })
        let approvals = DeviceApprovals(issuer: stand.fixture.issuer, auth: phoneAuth, transport: stand.transport, owner: ScriptedOwner(passes: true))
        await #expect(throws: DeviceApprovalError.notFound) {
            try await approvals.decide(userCode: "BCDF-GHJK", decision: .approve, reason: "test")
        }
    }

    @Test func theWatchRefusesAListedIssuerItDidNotDiscover() async throws {
        let stand = Stand()
        let context = try await stand.context()
        #expect(WatchSignIn.matches(WatchWorkspace(workspace: context.workspace.description, issuer: context.issuer, displayName: "acme"), context))
        #expect(!WatchSignIn.matches(WatchWorkspace(workspace: context.workspace.description, issuer: "https://evil.example/acme", displayName: "acme"), context))
    }

    // MARK: The wire (closed, versioned)

    @Test func theLinkCarriesOneVersionedKeyAndRejectsOthers() throws {
        let message = WatchHandOverMessage.approvalRequest(workspace: "https://kelta.example/acme", userCode: "BCDF-GHJK", clientName: "Kelta")
        let dictionary = message.dictionary
        #expect(Array(dictionary.keys) == [WatchHandOverMessage.key])
        #expect(WatchHandOverMessage(dictionary) == message)
        #expect(WatchHandOverMessage(["kn.watch.v2": dictionary[WatchHandOverMessage.key]!]) == nil)
        #expect(WatchHandOverMessage(["accessToken": "x"]) == nil)
        // A request whose code is not a user code is dropped.
        let forged = WatchHandOverMessage.approvalRequest(workspace: "https://kelta.example/acme", userCode: "not a code", clientName: "Kelta")
        #expect(WatchHandOverMessage(forged.dictionary) == nil)
    }

    @MainActor
    @Test func thePhonePublishesEachListOnce() {
        let (phone, watch) = RecordingWatchLink.pair()
        let bridge = PhoneWatchBridge(link: phone)
        let a = WatchWorkspace(workspace: "https://kelta.example/a", issuer: "https://kelta.example/a", displayName: "a")
        let b = WatchWorkspace(workspace: "https://kelta.example/b", issuer: "https://kelta.example/b", displayName: "b")
        bridge.publish([b, a])
        bridge.publish([a, b])
        #expect(phone.messageCount == 1)
        bridge.heard(.approvalRequest(workspace: a.workspace, userCode: "BCDF-GHJK", clientName: "Kelta"))
        #expect(bridge.request?.userCode == "BCDF-GHJK")
        bridge.finish()
        #expect(bridge.request == nil)
        _ = watch
    }
}
