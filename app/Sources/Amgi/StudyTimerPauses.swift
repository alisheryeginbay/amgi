import AmgiKit
import AppKit

/// Pauses the study timer while nobody can be studying: Amgi isn't the active app, its
/// window is minimized, closed or covered, or the screen is asleep or locked.
@MainActor
final class StudyTimerPauses {
    private let timer: StudyTimer
    /// The view the card shows in, whose window must be on screen.
    weak var view: NSView? {
        didSet { timer.update() }
    }
    private var appActive = NSApplication.shared.isActive
    private var screenAsleep = false
    private var screenLocked = false
    private var sessionInactive = false

    init(_ timer: StudyTimer) {
        self.timer = timer
        timer.canStudy = { [weak self] in
            guard let self else { return false }
            return self.appActive && self.windowVisible
                && !self.screenAsleep && !self.screenLocked && !self.sessionInactive
        }
        let center = NotificationCenter.default
        observe(center, NSApplication.didBecomeActiveNotification) { $0.appActive = true }
        observe(center, NSApplication.didResignActiveNotification) { $0.appActive = false }
        // Minimized, closed, or covered by another window.
        observe(center, NSWindow.didChangeOcclusionStateNotification) { _ in }
        let workspace = NSWorkspace.shared.notificationCenter
        observe(workspace, NSWorkspace.screensDidSleepNotification) { $0.screenAsleep = true }
        observe(workspace, NSWorkspace.screensDidWakeNotification) { $0.screenAsleep = false }
        // Another user switched in with fast user switching.
        observe(workspace, NSWorkspace.sessionDidResignActiveNotification) { $0.sessionInactive = true }
        observe(workspace, NSWorkspace.sessionDidBecomeActiveNotification) { $0.sessionInactive = false }
        let distributed = DistributedNotificationCenter.default()
        observe(distributed, Notification.Name("com.apple.screenIsLocked")) { $0.screenLocked = true }
        observe(distributed, Notification.Name("com.apple.screenIsUnlocked")) { $0.screenLocked = false }
    }

    private var windowVisible: Bool {
        guard let window = view?.window else { return false }
        return window.isVisible && window.occlusionState.contains(.visible)
    }

    private func observe(_ center: NotificationCenter, _ name: Notification.Name, _ change: @escaping @MainActor (StudyTimerPauses) -> Void) {
        // Observers live as long as the app's one timer, so they are never removed.
        _ = center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                change(self)
                self.timer.update()
            }
        }
    }
}
