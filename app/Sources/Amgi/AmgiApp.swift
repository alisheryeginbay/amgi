import AppKit
import SwiftUI

@main
struct AmgiApp: App {
    @NSApplicationDelegateAdaptor private var delegate: AppDelegate
    @State private var model = AppModel()
    @AppStorage(showMenuBarKey) private var showMenuBar = true

    var body: some Scene {
        // One main window: a collection is studied in a single place, so no tabs.
        Window(appName, id: "main") {
            ContentView()
                .environment(model)
                .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
                    // Pick up edits made in a text editor while the app was in the background.
                    model.reload()
                }
        }
        // The welcome screen is a fixed size; the collection's window resizes freely.
        .windowResizability(.contentSize)
        // Content fills the window under a clear title bar. Set here rather than on the
        // window, which SwiftUI resets when the content changes, bringing back the title
        // bar's background: a blur over the header with a line under it.
        .windowStyle(.hiddenTitleBar)
        .commands {
            HelpCommands()
            CommandGroup(replacing: .newItem) {
                Button("Open Folder…") { model.chooseFolder() }
                    .keyboardShortcut("o")
                Button("Close Folder") { model.closeFolder() }
                    .disabled(model.folder == nil || model.importing)
                Button("Reload Cards") { model.reload() }
                    .keyboardShortcut("r")
                    .disabled(model.folder == nil)
                Divider()
                Button("Add Card…") { model.toggleQuickAdd() }
                    .keyboardShortcut("n")
                Divider()
                Button("Import Anki Deck…") { model.chooseAnkiPackage() }
                    .keyboardShortcut("i", modifiers: [.command, .shift])
                    .disabled(model.folder == nil || model.importing)
            }
            CommandGroup(before: .sidebar) {
                Button("Command Palette…") { model.toggleCommandPalette() }
                    .keyboardShortcut("k")
                Divider()
            }
        }

        // A card's history beside the main window, opened with ⌘I.
        Window("Card Info", id: "card-info") {
            CardInfoView()
                .environment(model)
                .dialogWindow()
        }
        .defaultSize(width: 420, height: 600)

        // Every shortcut in one list, opened from the Help menu with ⌘/.
        Window("Keyboard Shortcuts", id: "keyboard-shortcuts") {
            KeyboardShortcutsView()
                .environment(model)
                .dialogWindow()
        }
        .defaultSize(width: 380, height: 560)

        Settings {
            SettingsView()
                .environment(model)
                .dialogWindow()
        }

        // Cards due at a glance, while the window is closed or behind others.
        MenuBarExtra(isInserted: $showMenuBar) {
            MenuBarMenu()
                .environment(model)
        } label: {
            MenuBarLabel()
                .environment(model)
        }
    }
}

/// Whether this is a development build (`make`, `swift run`) rather than Amgi.app, which
/// has a bundle identifier. It's called Amgi Dev and its flower is violet, so it isn't
/// mistaken for the installed app.
let isDevBuild = Bundle.main.bundleIdentifier == nil
let appName = isDevBuild ? "Amgi Dev" : "Amgi"

extension Bundle {
    /// The Mac app's own resources, its artwork; the web page is AmgiKit's. Amgi.app keeps them in
    /// Contents/Resources, where SwiftPM's `Bundle.module` doesn't look: it checks the
    /// app's top folder and the folder it was built in, so it only finds them on the
    /// Mac that built the app. The dev build falls back to `Bundle.module`.
    static let resources: Bundle = {
        if let url = Bundle.main.resourceURL?.appending(path: "Amgi_Amgi.bundle"),
           let bundle = Bundle(url: url) {
            return bundle
        }
        return .module
    }()
}

/// Replaces the Help menu's search-only "Amgi Help" item, as there is no help book.
private struct HelpCommands: Commands {
    @Environment(\.openWindow) private var openWindow

    var body: some Commands {
        CommandGroup(replacing: .help) {
            Button("Keyboard Shortcuts") { openWindow(id: "keyboard-shortcuts") }
                .keyboardShortcut("/")
        }
    }
}

/// Lets the app take focus and show in the Dock when launched as a bare executable (`swift run`).
@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    /// Handles `amgi://` links, set by the model. Links that arrive first, as one that
    /// launched the app, wait for it.
    static var onOpenURL: ((URL) -> Void)? {
        didSet {
            guard let onOpenURL else { return }
            pending.forEach(onOpenURL)
            pending = []
        }
    }
    private static var pending: [URL] = []

    func application(_ application: NSApplication, open urls: [URL]) {
        for url in urls {
            if let handle = Self.onOpenURL { handle(url) } else { Self.pending.append(url) }
        }
    }

    func applicationWillFinishLaunching(_ notification: Notification) {
        // Removes the tab bar and its menu items (Show Tab Bar, Merge All Windows).
        NSWindow.allowsAutomaticWindowTabbing = false
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.regular)
        // A bare executable has no icon of its own.
        if isDevBuild, let url = Bundle.resources.url(forResource: "AmgiDev", withExtension: "icns") {
            NSApp.applicationIconImage = NSImage(contentsOf: url)
        }
        NSApp.activate()
    }

    /// The menu bar item keeps the app running, so it can show what comes due.
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        UserDefaults.standard.object(forKey: showMenuBarKey) as? Bool == false
    }
}
