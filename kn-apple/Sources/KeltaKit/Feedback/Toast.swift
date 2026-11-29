// Toast (kn-dev spec p8/02 R29): a non-modal banner at the top of the window, announced to
// VoiceOver at the severity's priority, dismissed after 4 s, or 8 s for an error.
import Foundation
import Observation
import SwiftUI
import Accessibility

public typealias AnnouncementPriority = AttributeScopes.AccessibilityAttributes.AnnouncementPriorityAttribute.AnnouncementPriority

public enum ToastSeverity: String, Sendable, CaseIterable {
    case info, success, warning, error

    /// How long the banner stays.
    public var duration: Duration { self == .error ? .seconds(8) : .seconds(4) }

    /// The announcement's priority: an error interrupts.
    public var announcementPriority: AnnouncementPriority { self == .error ? .high : .default }
}

public struct Toast: Identifiable, Sendable, Equatable {
    public let id: UUID
    public var message: String
    public var severity: ToastSeverity

    public init(id: UUID = UUID(), message: String, severity: ToastSeverity) {
        self.id = id
        self.message = message
        self.severity = severity
    }
}

/// The window's toasts. The announcer and the sleep are injected, so a test sees both.
@MainActor
@Observable
public final class ToastCenter {
    public private(set) var shown: [Toast] = []
    @ObservationIgnored private let announce: @MainActor (String, AnnouncementPriority) -> Void
    @ObservationIgnored private let sleep: @Sendable (Duration) async -> Void

    public init(
        announce: @escaping @MainActor (String, AnnouncementPriority) -> Void = { message, priority in
            var text = AttributedString(message)
            text.accessibilitySpeechAnnouncementPriority = priority
            AccessibilityNotification.Announcement(text).post()
        },
        sleep: @escaping @Sendable (Duration) async -> Void = { try? await Task.sleep(for: $0) }
    ) {
        self.announce = announce
        self.sleep = sleep
    }

    /// Shows `toast`, announces it, and removes it after its severity's duration.
    public func show(_ toast: Toast) async {
        shown.append(toast)
        announce(toast.message, toast.severity.announcementPriority)
        await sleep(toast.severity.duration)
        shown.removeAll { $0.id == toast.id }
    }

    public func dismiss(_ id: Toast.ID) {
        shown.removeAll { $0.id == id }
    }
}
