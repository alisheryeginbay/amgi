import AmgiCore
import Foundation
import Observation
import SwiftUI

public struct DeckName: Equatable {
    public let name: String
    public let title: String
    /// The note type most of its notes have, offered first for adding to it.
    public let noteType: String?
}

/// Studying one collection folder: the card on screen, answering, undoing and suspending
/// it, and today's counts, shown in `web`. The Mac app and the iPhone app each own one.
@Observable
@MainActor
public final class StudySession {
    private static let folderKey = "collectionPath"

    public private(set) var folder: URL?
    /// The open collection, for what an app does beyond studying.
    public private(set) var collection: CardCollection?
    /// Deck names and titles, for adding cards to them.
    public private(set) var deckNames: [DeckName] = []
    /// The note types in the collection's `note-types` folder, by name.
    public private(set) var noteTypes: [NoteTypeInfo] = []
    public private(set) var warnings: [CollectionWarning] = []
    public private(set) var today = TodayStats(reviewed: 0, newStudied: 0, newAvailable: 0, dueAvailable: 0, learning: 0, studySecs: 0, secsLeft: nil)
    /// The card being studied, and whether its answer shows.
    public private(set) var study: StudyState = .none {
        didSet { timer.show(previewing ? nil : study.card?.id) }
    }
    /// Whether the card showing is a preview, from `amgi preview` or Yomitan's "View
    /// note": it can be flipped but not answered, and Done goes back to studying.
    public private(set) var previewing = false
    /// What last showed an answer or rated a card, for whether the change animates.
    public private(set) var studyInput: StudyInput = .pointer
    public var current: StudyCard? { study.card }
    public var revealed: Bool { study.revealed }
    /// Whether an answer given since the folder opened can be taken back.
    public private(set) var canUndoAnswer = false
    /// The last answer made its card a leech; shown beside the next card.
    public private(set) var leechNotice: LeechNotice?
    /// Leeches noted since launch, so each notice gets an id the page hasn't seen.
    private var leechCount = 0
    /// The last thing that went wrong, for the app to show.
    public var errorMessage: String?
    /// The keys that rate a shown answer, from `~/.config/amgi/config.toml`.
    public private(set) var answerKeys = AnswerKeys(again: "1", hard: "2", good: "3", easy: "4")
    /// The last error in that file, so it's shown once rather than on every reload.
    @ObservationIgnored private var configError: String?
    /// Target probability of recalling a card when it comes due, from the open
    /// collection's `amgi.toml`.
    public private(set) var desiredRetention: Double = 0.9

    /// The web view the cards show in.
    public let web: WebHost
    /// Times the card being studied. The app pauses it while nobody can be studying.
    @ObservationIgnored public let timer = StudyTimer()
    @ObservationIgnored private var countsTimer: Timer?

    /// Called once a collection is opened or closed, before anything is read from it.
    @ObservationIgnored public var collectionChanged: () -> Void = {}
    /// Called on every refresh, after the counts are read and before the card on screen
    /// is updated.
    @ObservationIgnored public var refreshed: (CardCollection) -> Void = { _ in }
    /// Where the collection's cache goes; `nil` for the core's own choice, as on the Mac.
    @ObservationIgnored public var dataFolder: URL?
    /// Runs a write to the files at these paths, relative to the collection: the iPhone
    /// coordinates it with iCloud. `reviews` for answers and undos, a deck for suspending.
    @ObservationIgnored public var coordinate: (_ paths: [String], _ write: () throws -> Void) throws -> Void = { _, write in try write() }

    /// `web` shows the cards; `WebHost()` makes one without font packs.
    public init(web: WebHost) {
        self.web = web
        web.onMessage = { [weak self] in self?.handle($0) }
        loadConfig()
        refreshCountsPeriodically()
    }

    /// Opens the folder open when the app last quit, if one was.
    public func reopenLastFolder() {
        if let path = UserDefaults.standard.string(forKey: Self.folderKey) {
            open(URL(fileURLWithPath: path))
        }
    }

    // MARK: Counts

    /// Due cards, with reviews capped by the daily limit, which decks share.
    public var totalDue: UInt32 { today.dueAvailable }
    /// Cards answered Again and not yet passed, waiting to come back or back already.
    public var totalLearning: UInt32 { today.learning }
    /// Due and learning cards, which the menu bar counts.
    public var totalDueAndLearning: UInt32 { totalDue + totalLearning }
    /// Cards still to study today: due, learning and new.
    public var totalLeft: UInt32 { totalDue + totalLearning + today.newAvailable }

    /// "3 due · 2 learning · 5 new · about 8 min", leaving out learning when there is
    /// none, and the time left until there are timed reviews to estimate it from.
    public var studyCounts: String {
        [
            "\(totalDue) due",
            totalLearning > 0 ? "\(totalLearning) learning" : nil,
            "\(today.newAvailable) new",
            timeLeft.map { "about \($0)" },
        ].compactMap { $0 }.joined(separator: " · ")
    }

    /// About how long the cards left today will take, such as "8 min"; `nil` when none
    /// are left or there's nothing to estimate it from.
    public var timeLeft: String? {
        guard totalLeft > 0, let secs = today.secsLeft else { return nil }
        return formatStudyTime(seconds: max(secs, 60))
    }

    // MARK: Folder

    public func open(_ url: URL) {
        perform {
            let collection = try dataFolder.map { try CardCollection.openIn(root: url.path, dataFolder: $0.path) }
                ?? CardCollection.open(root: url.path)
            collection.setUtcOffset(seconds: Int32(TimeZone.current.secondsFromGMT()))
            self.collection = collection
            self.canUndoAnswer = false
            self.leechNotice = nil
            self.folder = url
            web.collectionRoot = url
            UserDefaults.standard.set(url.path, forKey: Self.folderKey)
        }
        collectionChanged()
        refresh()
    }

    /// Close the collection, which stays closed on next launch.
    public func closeFolder() {
        guard folder != nil else { return }
        collection = nil
        collectionChanged()
        folder = nil
        web.collectionRoot = nil
        UserDefaults.standard.removeObject(forKey: Self.folderKey)
        deckNames = []
        noteTypes = []
        warnings = []
        today = TodayStats(reviewed: 0, newStudied: 0, newAvailable: 0, dueAvailable: 0, learning: 0, studySecs: 0, secsLeft: nil)
        study = .none
        timer.reset()
        canUndoAnswer = false
    }

    /// Re-read the config and the Markdown files, and update counts. Keeps the current
    /// card if it still exists.
    public func reload() {
        loadConfig()
        perform { _ = try collection?.reload() }
        refresh()
    }

    /// Read the config file again. A broken file keeps the keys already in use.
    private func loadConfig() {
        do {
            let config = try AmgiCore.loadConfig()
            update(\.answerKeys, config.keys)
            configError = nil
        } catch {
            let message = error.localizedDescription
            if message != configError { errorMessage = message }
            configError = message
        }
    }

    /// Read the counts again, and bring up the next card unless one is being answered.
    public func refresh() {
        guard let collection else { return }
        // Only changed values are assigned, so views that read the rest are left alone:
        // a reload when the app comes to the front usually changes nothing.
        perform {
            update(\.deckNames, try collection.decks().map { DeckName(name: $0.name, title: $0.title, noteType: $0.noteType) })
            update(\.noteTypes, collection.noteTypes())
            update(\.today, try collection.today(scope: .all))
            update(\.warnings, collection.warnings())
            update(\.desiredRetention, Double(collection.desiredRetention()))
        }
        refreshed(collection)
        if previewing {
            refreshPreview()
            return
        }
        // `amgi.toml` may have changed the schedule, so a revealed card's intervals too.
        if current == nil || !revealed { loadNext() } else { refreshIntervals() }
    }

    /// Cards come due, and the study day rolls over, while the app is in the background:
    /// keep the counts current without touching the card being studied.
    private func refreshCountsPeriodically() {
        countsTimer = Timer.scheduledTimer(withTimeInterval: 5 * 60, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.refreshCounts() }
        }
        countsTimer?.tolerance = 60
    }

    private func refreshCounts() {
        guard let collection else { return }
        perform { update(\.today, try collection.today(scope: .all)) }
    }

    // MARK: Web view

    /// What the page shows. Read while rendering, so any change here updates the page.
    /// `fonts` are the stylesheets of the CJK font packs installed.
    public func webState(autoplay: Bool, progress: Bool, fonts: [String] = []) -> WebState {
        WebState(
            environment: .current(answerKeys: answerKeys),
            fonts: fonts,
            study: StudyPayload(
                card: current,
                revealed: revealed,
                autoplay: autoplay,
                instant: studyInput == .key,
                progress: progress,
                preview: previewing,
                reviewed: today.reviewed,
                remaining: totalLeft,
                leech: leechNotice,
                phone: WebPlatform.current == .ios
                    ? PhoneExtras(
                        canUndo: canUndoAnswer,
                        counts: StudyCounts(due: totalDue, learning: totalLearning, new: today.newAvailable)
                    )
                    : nil
            )
        )
    }

    private func handle(_ message: WebMessage) {
        switch message {
        case .reveal(let input): reveal(via: input)
        case .answer(let rating, let input): answer(rating, via: input)
        case .done: endPreview()
        case .undo: undoAnswer()
        case .suspend(let id): if current?.id == id { suspendCurrent() }
        case .ready: break
        }
    }

    // MARK: Studying

    public func reveal(via input: StudyInput) {
        guard case .question(let card) = study else { return }
        studyInput = input
        withAnimation(input.animation) { study = .answer(card) }
    }

    public func answer(_ rating: Rating, via input: StudyInput) {
        guard let collection, !previewing, case .answer(let card) = study else { return }
        studyInput = input
        let taken = timer.answer(card.id)
        withAnimation(input.animation) {
            var leech: Leech?
            perform {
                try coordinate(["reviews"]) {
                    leech = try collection.answer(cardId: card.id, rating: rating, takenMs: taken)
                }
            }
            leechNotice = leech.map {
                leechCount += 1
                return LeechNotice(id: leechCount, lapses: $0.lapses, suspended: $0.suspended)
            }
            canUndoAnswer = collection.canUndoAnswer()
            study = .none
            refresh()
        }
    }

    /// Take back the last answer and show that card again with its answer, ready to
    /// be rated anew. Answers can be undone one after another, latest first. Returns
    /// false, changing nothing, when there's no answer to take back.
    @discardableResult
    public func undoAnswer() -> Bool {
        guard let collection, canUndoAnswer else { return false }
        var card: StudyCard?
        perform { try coordinate(["reviews"]) { card = try collection.undoAnswer() } }
        canUndoAnswer = collection.canUndoAnswer()
        leechNotice = nil
        timer.undo(card?.id)
        previewing = false
        // A card no longer in its file can't be shown, so the next one comes up instead.
        study = card.map(StudyState.answer) ?? .none
        refresh()
        return true
    }

    /// Tags the card being studied `#suspended` in its file, and brings up the next one.
    public func suspendCurrent() {
        guard let collection, let card = current else { return }
        perform { try coordinate([card.path]) { _ = try collection.setSuspended(cardIds: [card.id], suspended: true) } }
        previewing = false
        study = .none
        refresh()
    }

    public func loadNext() {
        guard let collection else { return }
        perform {
            update(\.study, try collection.nextCard(scope: .all).map(StudyState.question) ?? .none)
        }
    }

    /// Recompute the answer button intervals of the card on screen, keeping it revealed.
    private func refreshIntervals() {
        guard let collection, let card = current else { return }
        perform {
            if let next = try collection.nextCard(scope: .all), next.id == card.id {
                update(\.study, revealed ? .answer(next) : .question(next))
            }
        }
    }

    // MARK: Previews

    /// Show `card`, its question first, without counting it as studied.
    public func showPreview(_ card: StudyCard) {
        previewing = true
        studyInput = .key
        study = .question(card)
    }

    /// Leave a preview for the next card to study.
    public func endPreview() {
        guard previewing else { return }
        previewing = false
        studyInput = .key
        study = .none
        loadNext()
    }

    /// The previewed card as its file now has it, keeping its side; a card edited out
    /// of its file ends the preview.
    private func refreshPreview() {
        guard let collection, let card = current else { return }
        var now: StudyCard?
        perform { now = try collection.previewCard(cardId: card.id) }
        guard let now else { return endPreview() }
        update(\.study, revealed ? .answer(now) : .question(now))
    }

    // MARK: Helpers

    /// Assign only if the value changed; every assignment re-renders the views that read it.
    private func update<Value: Equatable>(_ property: ReferenceWritableKeyPath<StudySession, Value>, _ value: Value) {
        if self[keyPath: property] != value {
            self[keyPath: property] = value
        }
    }

    /// Runs `body`, keeping what went wrong in `errorMessage`.
    public func perform(_ body: () throws -> Void) {
        do {
            try body()
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}

extension Rating: CaseIterable, Identifiable {
    public static var allCases: [Rating] { [.again, .hard, .good, .easy] }
    public var id: Self { self }

    public var label: String {
        switch self {
        case .again: "Again"
        case .hard: "Hard"
        case .good: "Good"
        case .easy: "Easy"
        }
    }

    public var index: Int { Self.allCases.firstIndex(of: self)! }
}

public extension AnswerKeys {
    /// Again, Hard, Good and Easy's keys, in that order.
    var ordered: [String] { [again, hard, good, easy] }
}

/// The card being studied: its question, or its answer too.
public enum StudyState: Equatable {
    case none
    case question(StudyCard)
    case answer(StudyCard)

    public var card: StudyCard? {
        switch self {
        case .none: nil
        case .question(let card), .answer(let card): card
        }
    }

    public var revealed: Bool {
        if case .answer = self { true } else { false }
    }
}

/// What showed an answer or rated a card. Study keys are pressed hundreds of times a
/// session, so what they change shows at once; a click or tap animates.
public enum StudyInput: String {
    case key
    case pointer

    public var animation: Animation? {
        self == .pointer ? .smooth(duration: 0.25) : nil
    }
}
