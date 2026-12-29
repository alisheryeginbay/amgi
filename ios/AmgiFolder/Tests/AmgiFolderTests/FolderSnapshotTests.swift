import Foundation
import Testing
@testable import AmgiFolder

struct FolderSnapshotTests {
    let day = Date(timeIntervalSince1970: 1_798_448_400)

    @Test func opensOnceEverythingButMediaHasArrived() {
        let waitingForMedia = FolderSnapshot(items: [
            CollectionItem(path: "cards/colours.md"),
            CollectionItem(path: "reviews/iphone-b2e410/2027-01.jsonl"),
            CollectionItem(path: "media/red.png", isCurrent: false),
        ])
        #expect(waitingForMedia.isReadyToOpen)
        #expect(!waitingForMedia.isFullyDownloaded)

        let waitingForLog = FolderSnapshot(items: [
            CollectionItem(path: "cards/colours.md"),
            CollectionItem(path: "reviews/mac-7f3a9c/2027-01.jsonl", isCurrent: false),
        ])
        #expect(!waitingForLog.isReadyToOpen)
        #expect(waitingForLog.pending.map(\.path) == ["reviews/mac-7f3a9c/2027-01.jsonl"])
    }

    @Test func progressIsWeighedBySize() {
        let snapshot = FolderSnapshot(items: [
            CollectionItem(path: "cards/a.md", size: 100),
            CollectionItem(path: "media/b.png", isCurrent: false, downloaded: 0.5, size: 300),
        ])
        #expect(snapshot.fractionDownloaded == 250.0 / 400)
    }

    @Test func progressCountsFilesWithoutSizes() {
        let snapshot = FolderSnapshot(items: [
            CollectionItem(path: "cards/a.md"),
            CollectionItem(path: "cards/b.md", isCurrent: false),
        ])
        #expect(snapshot.fractionDownloaded == 0.5)
        #expect(FolderSnapshot.empty.fractionDownloaded == 1)
    }

    @Test func changesNameWhatWasAddedEditedOrRemoved() {
        let old = FolderSnapshot(items: [
            CollectionItem(path: "cards/a.md", size: 10, modified: day),
            CollectionItem(path: "cards/b.md", size: 10, modified: day),
            CollectionItem(path: "cards/c.md", size: 10, modified: day),
        ])
        let new = FolderSnapshot(items: [
            CollectionItem(path: "cards/a.md", size: 10, modified: day),
            CollectionItem(path: "cards/b.md", size: 12, modified: day.addingTimeInterval(60)),
            CollectionItem(path: "cards/d.md", size: 10, modified: day),
        ])
        #expect(new.changes(since: old) == ["cards/b.md", "cards/c.md", "cards/d.md"])
        #expect(new.changes(since: new).isEmpty)
    }

    @Test func aFileStillDownloadingIsNotAChangeYet() {
        let old = FolderSnapshot(items: [CollectionItem(path: "cards/a.md", size: 10, modified: day)])
        let downloading = FolderSnapshot(items: [
            CollectionItem(path: "cards/a.md", size: 10, modified: day),
            CollectionItem(path: "cards/b.md", isCurrent: false),
        ])
        #expect(downloading.changes(since: old).isEmpty)
    }

    @Test func conflictsAreListed() {
        let snapshot = FolderSnapshot(items: [
            CollectionItem(path: "cards/b.md", hasConflicts: true),
            CollectionItem(path: "cards/a.md"),
        ])
        #expect(snapshot.conflicts == ["cards/b.md"])
    }

    @Test func finderAndGitFilesAreIgnored() {
        let snapshot = FolderSnapshot(items: [
            CollectionItem(path: ".DS_Store"),
            CollectionItem(path: "cards/.DS_Store"),
            CollectionItem(path: ".git/HEAD", isCurrent: false),
            CollectionItem(path: "amgi.toml"),
        ])
        #expect(snapshot.items.map(\.path) == ["amgi.toml"])
        #expect(snapshot.isFullyDownloaded)
    }

    @Test func relativePaths() {
        let root = URL(filePath: "/var/mobile/Collection", directoryHint: .isDirectory)
        #expect(FolderSnapshot.relativePath(of: root.appending(path: "cards/a.md"), in: root) == "cards/a.md")
        #expect(FolderSnapshot.relativePath(of: URL(filePath: "/private/var/mobile/Collection/amgi.toml"), in: root) == "amgi.toml")
        #expect(FolderSnapshot.relativePath(of: URL(filePath: "/var/mobile/Other/a.md"), in: root) == nil)
        #expect(FolderSnapshot.relativePath(of: root, in: root) == nil)
    }

    @Test func oldPlaceholderNames() {
        #expect(FolderSnapshot.placeholderTarget(".colours.md.icloud") == "colours.md")
        #expect(FolderSnapshot.placeholderTarget("colours.md") == nil)
        #expect(FolderSnapshot.placeholderTarget(".icloud") == nil)
    }
}
