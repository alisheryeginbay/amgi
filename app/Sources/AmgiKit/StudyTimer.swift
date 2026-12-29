import Foundation

/// Times the card on screen, for the review log.
///
/// The timer reads `SuspendingClock`, a monotonic clock: it counts up steadily
/// whatever happens to the date and time, so setting the clock, travelling across
/// time zones or a network time sync can't make a review negative or hours long, and
/// it stops while the device sleeps. On top of that the timer pauses while nobody can
/// be studying, which the app tells it through `canStudy` and `update()`: on the Mac,
/// while Amgi isn't the active app, its window is minimized, closed or covered, or the
/// screen is asleep or locked. The core caps what's left at a minute, for someone who
/// walks away with the card up.
@MainActor
public final class StudyTimer {
    private let clock = SuspendingClock()
    /// The card being timed.
    private var cardID: String?
    /// Time counted before `since`.
    private var counted: Duration = .zero
    /// When the timer last started running; `nil` while paused.
    private var since: SuspendingClock.Instant?
    /// Times of the answers given, latest last, so that one taken back with ⌘Z picks
    /// up where it left off.
    private var answered: [(cardID: String, time: Duration)] = []

    /// Whether someone can be studying now. Call `update()` when its answer changes.
    public var canStudy: @MainActor () -> Bool = { true }

    init() {}

    /// Time `cardID` from now, unless it is the card already timed; `nil` times nothing.
    /// Showing a card's answer keeps its timer going.
    func show(_ cardID: String?) {
        guard cardID != self.cardID else { return }
        self.cardID = cardID
        counted = .zero
        since = nil
        update()
    }

    /// Time spent on `cardID` in milliseconds, for answering it; `nil` if another card
    /// is timed. The timer then stops until the next card shows.
    func answer(_ cardID: String) -> UInt32? {
        guard cardID == self.cardID else { return nil }
        let time = elapsed
        answered.append((cardID, time))
        if answered.count > 100 { answered.removeFirst() }
        show(nil)
        return UInt32(clamping: Int64((time / .milliseconds(1)).rounded()))
    }

    /// Show `cardID` again after its answer was taken back, carrying on from the time
    /// that answer had; `nil` when the card can't be shown, having left its file.
    func undo(_ cardID: String?) {
        let last = answered.popLast()
        show(nil)
        show(cardID)
        if let last, last.cardID == cardID { counted = last.time }
    }

    /// Forget everything timed, as when the folder closes.
    func reset() {
        answered = []
        show(nil)
    }

    private var elapsed: Duration {
        counted + (since.map { $0.duration(to: clock.now) } ?? .zero)
    }

    /// Bank the time run so far, then run again only if someone can be studying.
    public func update() {
        let now = clock.now
        if let since { counted += since.duration(to: now) }
        let running = cardID != nil && canStudy()
        since = running ? now : nil
    }
}
