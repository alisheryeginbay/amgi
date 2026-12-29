import Foundation

/// Reading and writing the collection's files through `NSFileCoordinator`, so that iCloud
/// doesn't upload or replace a file halfway through a write.
///
/// The core reads and writes files itself, so these wrap its calls: suspending a card is
/// `write([deck]) { try collection.setSuspended(…) }`, answering one is
/// `write([reviews]) { try collection.answer(…) }`.
public enum FileCoordination {
    /// Runs `body` while no one else writes `url`.
    public static func read<T>(_ url: URL, _ body: (URL) throws -> T) throws -> T {
        var result: Result<T, Error>?
        var error: NSError?
        NSFileCoordinator().coordinate(readingItemAt: url, options: [], error: &error) { url in
            result = Result { try body(url) }
        }
        if let error { throw error }
        return try result!.get()
    }

    /// Runs `body` while no one else reads or writes `urls`, which may be files or folders.
    public static func write<T>(_ urls: [URL], _ body: () throws -> T) throws -> T {
        var result: Result<T, Error>?
        var error: NSError?
        let coordinator = NSFileCoordinator()
        coordinator.prepare(forReadingItemsAt: [], options: [], writingItemsAt: urls, options: [], error: &error) { done in
            defer { done() }
            // Writing each in turn, nested; `prepare` makes taking them all at once cheap.
            func coordinate(_ rest: ArraySlice<URL>) {
                guard let url = rest.first else {
                    result = Result { try body() }
                    return
                }
                var inner: NSError?
                coordinator.coordinate(writingItemAt: url, options: [], error: &inner) { _ in
                    coordinate(rest.dropFirst())
                }
                if let inner { result = .failure(inner) }
            }
            coordinate(urls[...])
        }
        if let error { throw error }
        guard let result else { throw CocoaError(.fileWriteUnknown) }
        return try result.get()
    }

    // MARK: Conflicts

    /// Versions iCloud kept of `url` when two devices changed it before syncing.
    public static func conflictVersions(of url: URL) -> [NSFileVersion] {
        NSFileVersion.unresolvedConflictVersionsOfItem(at: url) ?? []
    }

    /// Settles a conflict by keeping whichever version was changed last, on any device.
    public static func keepLatestVersion(of url: URL) throws {
        try write([url]) {
            let others = conflictVersions(of: url)
            guard !others.isEmpty else { return }
            let current = NSFileVersion.currentVersionOfItem(at: url)
            let latest = others.max { ($0.modificationDate ?? .distantPast) < ($1.modificationDate ?? .distantPast) }
            if let latest, (latest.modificationDate ?? .distantPast) > (current?.modificationDate ?? .distantPast) {
                try latest.replaceItem(at: url, options: [])
            }
            for version in others { version.isResolved = true }
            try NSFileVersion.removeOtherVersionsOfItem(at: url)
        }
    }
}
