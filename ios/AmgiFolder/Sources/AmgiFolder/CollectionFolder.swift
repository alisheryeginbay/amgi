import Foundation
import Observation

/// The collection's folder as the app sees it: where it is, whether it has all arrived,
/// and when it has changed on another device.
@MainActor
@Observable
public final class CollectionFolder {
    public enum Phase: Equatable, Sendable {
        /// Looking for iCloud Drive or the picked folder.
        case locating
        /// Neither is there: the user has to pick a folder.
        case choosing
        /// Files still to download before the collection can open.
        case downloading
        /// The folder has nothing in it yet.
        case empty
        /// Everything needed is here; the collection can open.
        case ready
    }

    public private(set) var phase = Phase.locating
    public private(set) var location: CollectionLocation?
    public private(set) var snapshot = FolderSnapshot.empty
    /// Goes up each time files changed, from another device or the Files app, once the
    /// collection is ready again. The study model reloads when it does.
    public private(set) var revision = 0

    public var root: URL? { location?.url }
    /// Files iCloud has two versions of; suspending can conflict with editing on the Mac.
    public var conflicts: [String] { snapshot.conflicts }

    private let locator: CollectionLocator
    private let makeWatcher: @MainActor (CollectionLocation) -> FolderWatcher
    private var watcher: FolderWatcher?
    private var scoped: URL?
    private var lastReady: FolderSnapshot?
    @ObservationIgnored private var identityObserver: NSObjectProtocol?

    public init(
        locator: CollectionLocator = CollectionLocator(),
        makeWatcher: @escaping @MainActor (CollectionLocation) -> FolderWatcher = CollectionFolder.watcher(for:)
    ) {
        self.locator = locator
        self.makeWatcher = makeWatcher
    }

    public static func watcher(for location: CollectionLocation) -> FolderWatcher {
        switch location {
        case .iCloud(let url): UbiquitousWatcher(root: url)
        case .folder(let url): DirectoryWatcher(root: url)
        }
    }

    /// Finds the collection and starts watching it. Called again when the iCloud account
    /// changes.
    public func start() async {
        if identityObserver == nil {
            identityObserver = NotificationCenter.default.addObserver(
                forName: .NSUbiquityIdentityDidChange, object: nil, queue: .main
            ) { [weak self] _ in
                Task { @MainActor in await self?.start() }
            }
        }
        phase = .locating
        let found = await locator.locate()
        if let found { open(found) } else { close(); phase = .choosing }
    }

    /// Uses a folder from the document picker, and remembers it.
    public func choose(_ url: URL) throws {
        try locator.bookmarks.save(url)
        open(.folder(url))
    }

    /// Looks for changes now, as when the app comes to the front.
    public func refresh() {
        watcher?.refresh()
    }

    /// Runs `body`, which writes the files at `paths` (relative to the root, files or
    /// folders), coordinated with iCloud and other apps.
    public func write<T>(_ paths: [String], _ body: () throws -> T) throws -> T {
        guard let root else { throw CocoaError(.fileNoSuchFile) }
        return try FileCoordination.write(paths.map { root.appending(path: $0) }, body)
    }

    /// Settles the conflict on `path` by keeping its latest version.
    public func keepLatestVersion(of path: String) throws {
        guard let root else { return }
        try FileCoordination.keepLatestVersion(of: root.appending(path: path))
        refresh()
    }

    private func open(_ found: CollectionLocation) {
        guard found != location || watcher == nil else { return refresh() }
        close()
        if case .folder(let url) = found, url.startAccessingSecurityScopedResource() { scoped = url }
        location = found
        let watcher = makeWatcher(found)
        watcher.onUpdate = { [weak self] in self?.update($0) }
        self.watcher = watcher
        watcher.start()
    }

    private func close() {
        watcher?.stop()
        watcher = nil
        scoped?.stopAccessingSecurityScopedResource()
        scoped = nil
        location = nil
        snapshot = .empty
        lastReady = nil
    }

    func update(_ new: FolderSnapshot) {
        snapshot = new
        if !new.isReadyToOpen {
            phase = .downloading
        } else if new.items.isEmpty {
            phase = .empty
        } else {
            if let lastReady, !new.changes(since: lastReady).isEmpty { revision += 1 }
            lastReady = new
            phase = .ready
        }
    }
}
