import Testing
@testable import KeltaKit

/// Spec p8/02 R29: severity decides the announcement's priority and how long the banner stays.
@MainActor
struct ToastTests {
    final class Recorder: @unchecked Sendable {
        var announced: [(String, AnnouncementPriority)] = []
        var slept: [Duration] = []
    }

    @Test func anErrorToastIsAnnouncedAtHighPriorityAndStaysEightSeconds() async {
        let recorder = Recorder()
        let center = ToastCenter(announce: { recorder.announced.append(($0, $1)) }, sleep: { recorder.slept.append($0) })
        await center.show(Toast(message: "Save failed", severity: .error))
        #expect(recorder.announced.map(\.0) == ["Save failed"])
        #expect(recorder.announced.first?.1 == .high)
        #expect(recorder.slept == [.seconds(8)])
        #expect(center.shown.isEmpty)
    }

    @Test func otherToastsStayFourSecondsAtDefaultPriority() async {
        for severity in [ToastSeverity.info, .success, .warning] {
            let recorder = Recorder()
            let center = ToastCenter(announce: { recorder.announced.append(($0, $1)) }, sleep: { recorder.slept.append($0) })
            await center.show(Toast(message: "Saved", severity: severity))
            #expect(recorder.announced.first?.1 == .default)
            #expect(recorder.slept == [.seconds(4)])
        }
    }
}
