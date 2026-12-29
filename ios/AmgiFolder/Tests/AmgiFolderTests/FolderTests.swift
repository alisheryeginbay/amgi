import Foundation
import Testing
@testable import AmgiFolder

/// A temporary collection folder, deleted when the test ends.
final class TemporaryFolder {
    let url: URL

    init() throws {
        url = FileManager.default.temporaryDirectory
            .appending(path: "amgi-folder-tests-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    }

    deinit { try? FileManager.default.removeItem(at: url) }

    func write(_ path: String, _ text: String) throws {
        let file = url.appending(path: path)
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: file)
    }
}

@MainActor
struct DirectoryWatcherTests {
    @Test func scanFindsEveryFile() throws {
        let folder = try TemporaryFolder()
        try folder.write("amgi.toml", "")
        try folder.write("cards/colours.md", "Q: Red and blue make?\nA: Purple\n")
        try folder.write("cards/.DS_Store", "")
        try folder.write("reviews/iphone-b2e410/2027-01.jsonl", "{\"amgi-log\":1}\n")
        try folder.write("media/.red.png.icloud", "")

        let snapshot = DirectoryWatcher.scan(folder.url)
        #expect(snapshot.items.map(\.path) == [
            "amgi.toml", "cards/colours.md", "media/red.png", "reviews/iphone-b2e410/2027-01.jsonl",
        ])
        #expect(snapshot.pending.map(\.path) == ["media/red.png"])
        #expect(snapshot.isReadyToOpen)
        #expect(snapshot.items.first { $0.path == "cards/colours.md" }?.size == 32)
    }

    @Test func watcherReportsAndRequestsDownloads() async throws {
        let folder = try TemporaryFolder()
        try folder.write("cards/colours.md", "Q: Sky?\nA: Blue\n")
        try folder.write("cards/.shapes.md.icloud", "")

        var requested: [String] = []
        let watcher = DirectoryWatcher(root: folder.url, pollInterval: .milliseconds(50)) { requested.append($0.lastPathComponent) }
        var snapshots: [FolderSnapshot] = []
        watcher.onUpdate = { snapshots.append($0) }
        watcher.start()
        defer { watcher.stop() }

        try await waitUntil { snapshots.count >= 2 }
        #expect(snapshots[0].pending.map(\.path) == ["cards/shapes.md"])
        // Asked for once, though it's still pending on the next look.
        #expect(requested == ["shapes.md"])
    }

    @Test func watcherNoticesNewFiles() async throws {
        let folder = try TemporaryFolder()
        try folder.write("cards/colours.md", "Q: Sky?\nA: Blue\n")
        let watcher = DirectoryWatcher(root: folder.url, pollInterval: .seconds(60)) { _ in }
        var latest = FolderSnapshot.empty
        watcher.onUpdate = { latest = $0 }
        watcher.start()
        defer { watcher.stop() }
        try await waitUntil { !latest.items.isEmpty }

        try FileCoordination.write([folder.url.appending(path: "cards/shapes.md")]) {
            try folder.write("cards/shapes.md", "Q: Sides of a square?\nA: Four\n")
        }
        // The file presenter hears of writes coordinated by other processes; in one
        // process it may not, so look as the app does on coming to the front.
        watcher.refresh()
        try await waitUntil { latest.items.count == 2 }
    }
}

@MainActor
struct CollectionFolderTests {
    final class FakeWatcher: FolderWatcher {
        var onUpdate: (@MainActor (FolderSnapshot) -> Void)?
        var started = false
        func start() { started = true }
        func stop() { started = false }
        func refresh() {}
        func send(_ items: [CollectionItem]) { onUpdate?(FolderSnapshot(items: items)) }
    }

    func folder(iCloud: URL?, bookmarks: BookmarkStore = BookmarkStore(defaults: UserDefaults(suiteName: UUID().uuidString)!)) -> (CollectionFolder, FakeWatcher) {
        let watcher = FakeWatcher()
        let folder = CollectionFolder(
            locator: CollectionLocator(iCloudDocuments: { iCloud }, bookmarks: bookmarks),
            makeWatcher: { _ in watcher }
        )
        return (folder, watcher)
    }

    @Test func withoutICloudOrBookmarkTheUserChooses() async {
        let (folder, _) = folder(iCloud: nil)
        await folder.start()
        #expect(folder.phase == .choosing)
        #expect(folder.location == nil)
    }

    @Test func iCloudIsUsedWhenThere() async {
        let documents = URL(filePath: "/tmp/Documents", directoryHint: .isDirectory)
        let (folder, watcher) = folder(iCloud: documents)
        await folder.start()
        #expect(folder.location == .iCloud(documents))
        #expect(watcher.started)
        #expect(folder.phase == .locating)
    }

    @Test func aPickedFolderIsRemembered() async throws {
        let picked = try TemporaryFolder()
        let bookmarks = BookmarkStore(defaults: UserDefaults(suiteName: UUID().uuidString)!)
        let (first, _) = folder(iCloud: nil, bookmarks: bookmarks)
        try first.choose(picked.url)
        #expect(first.location == .folder(picked.url))

        let (again, _) = folder(iCloud: nil, bookmarks: bookmarks)
        await again.start()
        #expect(again.root?.standardizedFileURL.resolvingSymlinksInPath() == picked.url.resolvingSymlinksInPath())
    }

    @Test func phasesFollowTheDownloads() async {
        let (folder, watcher) = folder(iCloud: URL(filePath: "/tmp/Documents"))
        await folder.start()

        watcher.send([])
        #expect(folder.phase == .empty)

        watcher.send([CollectionItem(path: "cards/a.md", isCurrent: false), CollectionItem(path: "amgi.toml")])
        #expect(folder.phase == .downloading)
        #expect(folder.snapshot.pending.count == 1)

        watcher.send([CollectionItem(path: "cards/a.md", size: 5), CollectionItem(path: "amgi.toml")])
        #expect(folder.phase == .ready)
        #expect(folder.revision == 0)
    }

    @Test func revisionGoesUpWhenFilesChangeOnceReady() async {
        let (folder, watcher) = folder(iCloud: URL(filePath: "/tmp/Documents"))
        await folder.start()
        let log = CollectionItem(path: "reviews/mac-7f3a9c/2027-01.jsonl", size: 100)
        watcher.send([log])
        watcher.send([log])
        #expect(folder.revision == 0)

        // Another device's review is on its way: no reload with half a log.
        watcher.send([CollectionItem(path: log.path, isCurrent: false, size: 100)])
        #expect(folder.revision == 0)
        #expect(folder.phase == .downloading)

        watcher.send([CollectionItem(path: log.path, size: 300)])
        #expect(folder.revision == 1)
        #expect(folder.phase == .ready)
    }
}

struct FileCoordinationTests {
    @Test func writesAndReadsThroughACoordinator() throws {
        let folder = try TemporaryFolder()
        let deck = folder.url.appending(path: "cards/colours.md")
        let reviews = folder.url.appending(path: "reviews", directoryHint: .isDirectory)
        try folder.write("cards/colours.md", "Q: Sky?\nA: Blue\n")

        let lines = try FileCoordination.write([deck, reviews]) {
            try folder.write("cards/colours.md", "Q: Sky?\nA: Blue\n#suspended\n")
            return 3
        }
        #expect(lines == 3)
        let text = try FileCoordination.read(deck) { try String(contentsOf: $0, encoding: .utf8) }
        #expect(text.hasSuffix("#suspended\n"))
    }

    @Test func errorsFromTheWriteAreThrown() throws {
        let folder = try TemporaryFolder()
        #expect(throws: CocoaError.self) {
            try FileCoordination.write([folder.url.appending(path: "amgi.toml")]) { throw CocoaError(.fileWriteNoPermission) }
        }
    }

    @Test func aLocalFileHasNoConflicts() throws {
        let folder = try TemporaryFolder()
        try folder.write("cards/colours.md", "Q: Sky?\nA: Blue\n")
        let deck = folder.url.appending(path: "cards/colours.md")
        #expect(FileCoordination.conflictVersions(of: deck).isEmpty)
        try FileCoordination.keepLatestVersion(of: deck)
    }
}

@MainActor
func waitUntil(timeout: Duration = .seconds(5), _ condition: () -> Bool) async throws {
    let clock = ContinuousClock()
    let deadline = clock.now + timeout
    while !condition() {
        if clock.now > deadline { Issue.record("Timed out"); return }
        try await Task.sleep(for: .milliseconds(20))
    }
}
