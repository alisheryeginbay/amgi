import AmgiCore
import AmgiKit
import AppKit
import Carbon.HIToolbox
import Observation
import SwiftUI
import UniformTypeIdentifiers

@Observable
@MainActor
final class AppModel {
    private static let quickAddShortcutKey = "quickAddShortcut"
    private static let ankiConnectKey = "ankiConnect"
    /// The port AnkiConnect listens on, which Yomitan and other tools try by default.
    static let ankiConnectPort: UInt16 = 8765

    /// The open folder and the card being studied, which an iPhone shares.
    let session: StudySession

    var folder: URL? { session.folder }
    /// Deck names and titles, for adding cards to them.
    var deckNames: [DeckName] { session.deckNames }
    /// The note types in the collection's `note-types` folder, by name.
    var noteTypes: [NoteTypeInfo] { session.noteTypes }
    var warnings: [CollectionWarning] { session.warnings }
    var today: TodayStats { session.today }
    /// Whether the card showing is a preview, from `amgi preview` or Yomitan's "View
    /// note": it can be flipped but not answered, and Done goes back to studying.
    var previewing: Bool { session.previewing }
    var current: StudyCard? { session.current }
    var revealed: Bool { session.revealed }
    /// Whether an answer given since the folder opened can be taken back with ⌘Z.
    var canUndoAnswer: Bool { session.canUndoAnswer }
    private(set) var importing = false
    /// The card the Card Info window shows, kept current as cards are studied or edited.
    private(set) var infoCard: CardInfo?
    @ObservationIgnored private var infoCardID: String?
    /// Opens the Card Info window. Set by the main window's view, which can open windows.
    @ObservationIgnored var openCardInfoWindow: () -> Void = {}
    /// Set by the main window, which can open SwiftUI's windows; the command palette uses them.
    @ObservationIgnored var openSettingsWindow: () -> Void = {}
    @ObservationIgnored var openShortcutsWindow: () -> Void = {}
    /// Set by the main window and the menu bar item, either of which may be all that's
    /// open; a preview brings the main window up.
    @ObservationIgnored var openMainWindow: () -> Void = {}
    var errorMessage: String? {
        get { session.errorMessage }
        set { session.errorMessage = newValue }
    }
    var importSummary: ImportSummary?
    /// The keys that rate a shown answer, from `~/.config/amgi/config.toml`.
    var answerKeys: AnswerKeys { session.answerKeys }

    /// Target probability of recalling a card when it comes due, from the open
    /// collection's `amgi.toml`.
    var desiredRetention: Double { session.desiredRetention }

    /// Whether ⌥⌘N opens Add Card from any app.
    var quickAddShortcut: Bool = UserDefaults.standard.object(forKey: AppModel.quickAddShortcutKey) as? Bool ?? true {
        didSet {
            guard oldValue != quickAddShortcut else { return }
            UserDefaults.standard.set(quickAddShortcut, forKey: Self.quickAddShortcutKey)
            registerQuickAddShortcut()
        }
    }

    /// Whether tools made for Anki, such as Yomitan, can add cards through AnkiConnect.
    var ankiConnect: Bool = UserDefaults.standard.bool(forKey: AppModel.ankiConnectKey) {
        didSet {
            guard oldValue != ankiConnect else { return }
            UserDefaults.standard.set(ankiConnect, forKey: Self.ankiConnectKey)
            restartAnkiConnect()
        }
    }
    /// Why AnkiConnect isn't answering although it's on, such as its port being taken.
    private(set) var ankiConnectError: String?

    private var collection: CardCollection? { session.collection }
    /// The web view the cards show in.
    var web: WebHost { session.web }
    /// CJK fonts for card text, downloaded when the collection first uses them.
    let fonts = FontPacks()
    /// The header's More button, which its menu opens under.
    @ObservationIgnored weak var moreMenuAnchor: NSView?
    /// Pauses the study timer while nobody can be studying.
    @ObservationIgnored private let timerPauses: StudyTimerPauses
    @ObservationIgnored private var keyMonitor: Any?
    @ObservationIgnored private let quickAdd = QuickAddPanel()
    @ObservationIgnored private let commandPalette = CommandPalette()
    @ObservationIgnored private var quickAddHotKey: GlobalHotKey?
    @ObservationIgnored private var ankiConnectServer: AnkiConnectServer?

    init() {
        session = StudySession(web: WebHost(fontsRoot: FontPacks.root))
        timerPauses = StudyTimerPauses(session.timer)
        timerPauses.view = session.web.webView
        session.collectionChanged = { [weak self] in self?.restartAnkiConnect() }
        session.refreshed = { [weak self] collection in
            guard let self else { return }
            fonts.fetch(for: collection.scripts(), han: EnvironmentPayload.preferredHan)
            loadCardInfo()
        }
        monitorReviewShortcuts()
        registerQuickAddShortcut()
        session.reopenLastFolder()
        AppDelegate.onOpenURL = { [weak self] in self?.openURL($0) }
    }

    /// `amgi://preview?card=…&folder=…`, from `amgi preview`: shows that card of that
    /// folder, opening the folder if none is.
    func openURL(_ url: URL) {
        guard url.scheme == "amgi", url.host() == "preview",
              let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems,
              let id = items.first(where: { $0.name == "card" })?.value
        else { return }
        if let path = items.first(where: { $0.name == "folder" })?.value {
            let wanted = URL(fileURLWithPath: path).standardizedFileURL
            if folder == nil { open(wanted) }
            if let folder, folder.standardizedFileURL.resolvingSymlinksInPath() != wanted.resolvingSymlinksInPath() {
                showMain()
                errorMessage = "That card is in \(wanted.lastPathComponent), but \(folder.lastPathComponent) is open. Close Folder and open \(wanted.lastPathComponent) to see it."
                return
            }
        }
        preview(cardId: id)
    }

    /// Show any card, its question first, without counting it as studied.
    func preview(cardId: String) {
        guard let collection else { return }
        var card: StudyCard?
        perform { card = try collection.previewCard(cardId: cardId) }
        showMain()
        guard let card else {
            errorMessage = "That card isn't in the deck files any more."
            return
        }
        session.showPreview(card)
    }

    /// Leave a preview for the next card to study.
    func endPreview() {
        session.endPreview()
    }

    private func showMain() {
        openMainWindow()
        NSApp.activate()
    }

    /// Due cards, with reviews capped by the daily limit, which decks share.
    var totalDue: UInt32 { session.totalDue }
    /// Due and learning cards, which the menu bar counts.
    var totalDueAndLearning: UInt32 { session.totalDueAndLearning }
    /// Cards answered Again and not yet passed, waiting to come back or back already.
    var totalLearning: UInt32 { session.totalLearning }
    /// Cards still to study today: due, learning and new.
    var totalLeft: UInt32 { session.totalLeft }
    /// "3 due · 2 learning · 5 new · about 8 min".
    var studyCounts: String { session.studyCounts }
    /// About how long the cards left today will take, such as "8 min".
    var timeLeft: String? { session.timeLeft }

    func chooseFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.prompt = "Open"
        panel.message = "Choose a folder of Markdown flash cards"
        if panel.runModal() == .OK, let url = panel.url {
            open(url)
        }
    }

    func open(_ url: URL) {
        session.open(url)
    }

    /// Close the collection and go back to the welcome screen, which stays on next launch.
    func closeFolder() {
        guard folder != nil, !importing else { return }
        session.closeFolder()
        infoCard = nil
        infoCardID = nil
    }

    /// Convert an Anki package into Markdown decks inside the open folder.
    func chooseAnkiPackage() {
        guard let collection else { return }
        let panel = NSOpenPanel()
        panel.allowedContentTypes = ["apkg", "colpkg"].compactMap { UTType(filenameExtension: $0) }
        panel.prompt = "Import"
        panel.message = "Choose an Anki deck (.apkg) or collection (.colpkg) to import"
        guard panel.runModal() == .OK, let url = panel.url else { return }

        importing = true
        Task {
            let result = await Task.detached {
                Result { try collection.importAnki(path: url.path) }
            }.value
            importing = false
            switch result {
            case .success(let summary): importSummary = summary
            case .failure(let error): errorMessage = error.localizedDescription
            }
            refresh()
        }
    }

    /// Re-read the Markdown files and update counts. Keeps the current card if it still exists.
    func reload() {
        session.reload()
    }

    func refresh() {
        session.refresh()
    }

    func showCardInfo(id: String) {
        infoCardID = id
        loadCardInfo()
        openCardInfoWindow()
    }

    /// Keeps showing a card that leaves the collection, as it was last seen.
    private func loadCardInfo() {
        guard let collection, let id = infoCardID else { return }
        perform {
            if let info = try collection.cardInfo(cardId: id) { update(\.infoCard, info) }
        }
    }

    // MARK: Web view

    /// What the page shows. Read while rendering the window, so any change here updates
    /// the page.
    func webState(autoplay: Bool, progress: Bool) -> WebState {
        session.webState(autoplay: autoplay, progress: progress, fonts: fonts.stylesheets)
    }

    /// ⌘S suspends the card being studied, ⌘Z takes back the last answer and ⌘I shows
    /// Card Info for the card. Caught before any view, so they work whether the web view,
    /// the header or nothing has focus.
    private func monitorReviewShortcuts() {
        keyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            let flags = event.modifierFlags.intersection([.command, .control, .option, .shift])
            let key = event.charactersIgnoringModifiers?.lowercased()
            let window = event.window
            let handled = MainActor.assumeIsolated { () -> Bool in
                guard let self, let window, window.attachedSheet == nil,
                      window === self.web.webView.window
                else { return false }
                // Esc leaves a preview.
                if flags.isEmpty, event.keyCode == UInt16(kVK_Escape), self.previewing {
                    self.endPreview()
                    return true
                }
                guard flags == .command else { return false }
                if key == "i", let id = self.current?.id {
                    self.showCardInfo(id: id)
                    return true
                }
                // A text field keeps ⌘Z for its own undo.
                if key == "z", !(window.firstResponder is NSText) {
                    self.undoAnswer()
                    return true
                }
                guard key == "s", self.current != nil else { return false }
                if !event.isARepeat { self.suspendCurrent() }
                return true
            }
            return handled ? nil : event
        }
    }

    /// Tags the card being studied `#suspended` in its file, and brings up the next one.
    func suspendCurrent() {
        session.suspendCurrent()
    }

    /// The review header's More menu, opened under its button.
    func showMoreMenu() {
        guard let card = current else { return }
        let menu = NSMenu()
        let suspend = ActionMenuItem("Suspend Card", keyEquivalent: "s") { [weak self] in
            self?.suspendCurrent()
        }
        suspend.image = NSImage(systemSymbolName: "pause.circle", accessibilityDescription: nil)
        suspend.toolTip = card.kind == .cloze
            ? "Suspend Card (⌘S): tags it #suspended, so none of this cloze's gaps come up"
            : "Suspend Card (⌘S): tags it #suspended, so it doesn't come up"
        menu.addItem(suspend)
        let info = ActionMenuItem("Card Info", keyEquivalent: "i") { [weak self] in
            self?.showCardInfo(id: card.id)
        }
        info.image = NSImage(systemSymbolName: "info.circle", accessibilityDescription: nil)
        menu.addItem(info)
        if canUndoAnswer {
            let undo = ActionMenuItem("Undo Answer", keyEquivalent: "z") { [weak self] in
                self?.undoAnswer()
            }
            undo.image = NSImage(systemSymbolName: "arrow.uturn.backward", accessibilityDescription: nil)
            menu.addItem(undo)
        }
        if let view = moreMenuAnchor, view.window != nil {
            let below = NSPoint(x: 0, y: view.isFlipped ? view.bounds.maxY + 6 : -6)
            menu.popUp(positioning: nil, at: below, in: view)
        } else {
            // The button isn't showing, so open at the pointer instead.
            menu.popUp(positioning: nil, at: NSEvent.mouseLocation, in: nil)
        }
    }

    func reveal(via input: StudyInput) {
        session.reveal(via: input)
    }

    func answer(_ rating: Rating, via input: StudyInput) {
        session.answer(rating, via: input)
    }

    /// Take back the last answer and show that card again with its answer, ready to
    /// be rated anew; a beep when there's none to take back.
    func undoAnswer() {
        if !session.undoAnswer() { NSSound.beep() }
    }

    // MARK: Adding cards

    /// Opens Add Card, or puts it away if it's showing.
    func toggleQuickAdd() {
        if quickAdd.isShown { quickAdd.close() } else { quickAdd.show(model: self) }
    }

    /// Opens the command palette over the front window, or puts it away if it's showing.
    func toggleCommandPalette() {
        if commandPalette.isShown { commandPalette.close() } else { commandPalette.show(paletteCommands()) }
    }

    /// Appends the card to its deck's file. Returns why it couldn't be added, if it couldn't.
    func addCard(_ card: NewCard) -> String? {
        guard let collection else { return "Open a folder first." }
        do {
            _ = try collection.addCard(card: card)
        } catch AmgiError.InvalidCard(let message) {
            return message
        } catch {
            return error.localizedDescription
        }
        refresh()
        return nil
    }

    /// Appends the note to its deck's file. Returns why it couldn't be added, if it couldn't.
    func addNote(_ note: NewNote) -> String? {
        guard let collection else { return "Open a folder first." }
        do {
            _ = try collection.addNote(note: note)
        } catch AmgiError.InvalidCard(let message) {
            return message
        } catch {
            return error.localizedDescription
        }
        refresh()
        return nil
    }

    /// How many cards a note of `noteType` would make; 0 if it can't be added as it is.
    func noteCardCount(noteType: String, values: [String]) -> Int {
        Int(collection?.noteCardCount(noteType: noteType, values: values) ?? 0)
    }

    /// Copies a dropped image or sound into the collection's media folder, returning
    /// the Markdown that shows it in a card of `deck`, or why it couldn't.
    func addMedia(deck: String, file: URL) -> Result<String, Error> {
        guard let collection else { return .failure(CocoaError(.fileNoSuchFile)) }
        return Result { try collection.addMedia(deck: deck, path: file.path) }
    }

    // MARK: AnkiConnect

    /// Answer AnkiConnect requests for the open folder while the setting is on.
    private func restartAnkiConnect() {
        ankiConnectServer?.stop()
        ankiConnectServer = nil
        ankiConnectError = nil
        guard ankiConnect, let collection else { return }
        do {
            ankiConnectServer = try AnkiConnectServer.start(
                collection: collection, port: Self.ankiConnectPort, delegate: AnkiConnectEvents(model: self))
        } catch AmgiError.AnkiConnect(let message) {
            ankiConnectError = message
        } catch {
            ankiConnectError = error.localizedDescription
        }
    }

    private func registerQuickAddShortcut() {
        quickAddHotKey?.unregister()
        quickAddHotKey = nil
        guard quickAddShortcut else { return }
        quickAddHotKey = GlobalHotKey(keyCode: kVK_ANSI_N, modifiers: optionKey | cmdKey) { [weak self] in
            self?.toggleQuickAdd()
        }
    }

    /// Open a deck file, given relative to the collection root.
    func revealInEditor(path: String) {
        guard let folder else { return }
        NSWorkspace.shared.open(folder.appendingPathComponent(path))
    }

    /// Assign only if the value changed; every assignment re-renders the views that read it.
    private func update<Value: Equatable>(_ property: ReferenceWritableKeyPath<AppModel, Value>, _ value: Value) {
        if self[keyPath: property] != value {
            self[keyPath: property] = value
        }
    }

    private func perform(_ body: () throws -> Void) {
        session.perform(body)
    }
}

extension ImportSummary {
    var message: String {
        let decks = files.count == 1 ? "1 deck" : "\(files.count) decks"
        var first = "\(cards) cards from \(notes) notes were written to \(decks)."
        if reviewedCards > 0 { first += " \(reviewedCards) kept their review history." }
        if existingHistory > 0 { first += " \(existingHistory) already had review history here, which was kept." }
        if newCards > 0 { first += newCards == 1 ? " 1 is new." : " \(newCards) are new." }
        var lines = [first]
        if suspendedCards > 0 {
            lines.append(suspendedCards == 1
                ? "1 suspended card was imported with the #suspended tag."
                : "\(suspendedCards) suspended cards were imported with the #suspended tag.")
        }
        if skippedNotes > 0 { lines.append("\(skippedNotes) notes could not be converted, such as image occlusions.") }
        if images > 0 { lines.append("\(images) images were copied to the media folder.") }
        if missingImages > 0 { lines.append("\(missingImages) images were missing from the package.") }
        if sounds > 0 { lines.append("\(sounds) sounds were copied to the media folder.") }
        if missingSounds > 0 { lines.append("\(missingSounds) sounds were missing from the package.") }
        return lines.joined(separator: "\n\n")
    }
}


/// Passes on what the AnkiConnect server did, from its threads to the app.
private final class AnkiConnectEvents: AnkiConnectDelegate, @unchecked Sendable {
    // Only set in `init`, and only read on the main actor.
    private weak var model: AppModel?

    init(model: AppModel) {
        self.model = model
    }

    func cardsChanged() {
        Task { @MainActor in self.model?.refresh() }
    }

    func show(path: String) {
        Task { @MainActor in self.model?.revealInEditor(path: path) }
    }

    func preview(cardId: String) {
        Task { @MainActor in self.model?.preview(cardId: cardId) }
    }
}
