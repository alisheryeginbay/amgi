import Foundation

/// A file in the collection, as iCloud (or the file system) reports it.
public struct CollectionItem: Hashable, Sendable {
    /// Relative to the collection root, with `/` between folders, such as `cards/spanish.md`.
    public var path: String
    /// Whether the local copy is the latest one. Always true outside iCloud.
    public var isCurrent: Bool
    public var isDownloading: Bool
    /// From 0 to 1 while downloading, if known.
    public var downloaded: Double?
    public var size: Int64?
    public var modified: Date?
    /// iCloud has other versions of it that nobody has chosen between.
    public var hasConflicts: Bool

    public init(
        path: String,
        isCurrent: Bool = true,
        isDownloading: Bool = false,
        downloaded: Double? = nil,
        size: Int64? = nil,
        modified: Date? = nil,
        hasConflicts: Bool = false
    ) {
        self.path = path
        self.isCurrent = isCurrent
        self.isDownloading = isDownloading
        self.downloaded = downloaded
        self.size = size
        self.modified = modified
        self.hasConflicts = hasConflicts
    }

    /// Media can arrive after the collection opens; decks, note types, settings and above
    /// all review logs can't, as studied cards would look new with a log missing.
    public var isNeededToOpen: Bool {
        !path.hasPrefix("media/")
    }
}

/// Everything in the collection folder at one moment, and what follows from it.
public struct FolderSnapshot: Equatable, Sendable {
    public let items: [CollectionItem]

    public init(items: [CollectionItem]) {
        self.items = items
            .filter { !Self.isIgnored($0.path) }
            .sorted { $0.path < $1.path }
    }

    public static let empty = FolderSnapshot(items: [])

    /// Files still to download.
    public var pending: [CollectionItem] { items.filter { !$0.isCurrent } }

    /// The collection can be opened, or reloaded: everything but media is here.
    public var isReadyToOpen: Bool {
        !items.contains { !$0.isCurrent && $0.isNeededToOpen }
    }

    public var isFullyDownloaded: Bool { pending.isEmpty }

    /// Files with unresolved iCloud conflicts.
    public var conflicts: [String] { items.filter(\.hasConflicts).map(\.path) }

    /// From 0 to 1, by size where sizes are known, else by count.
    public var fractionDownloaded: Double {
        guard !items.isEmpty else { return 1 }
        let sized = items.allSatisfy { $0.size != nil }
        func weight(_ item: CollectionItem) -> Double { sized ? Double(max(item.size ?? 0, 1)) : 1 }
        func done(_ item: CollectionItem) -> Double { item.isCurrent ? 1 : min(max(item.downloaded ?? 0, 0), 1) }
        let total = items.reduce(0) { $0 + weight($1) }
        return items.reduce(0) { $0 + weight($1) * done($1) } / total
    }

    /// Paths added, removed or changed since `old`, counting only files that are here.
    /// A file still downloading counts once it arrives.
    public func changes(since old: FolderSnapshot) -> Set<String> {
        let before = old.stamps
        let after = stamps
        var changed = Set<String>()
        for (path, stamp) in after where before[path] != stamp { changed.insert(path) }
        for path in before.keys where after[path] == nil { changed.insert(path) }
        return changed
    }

    private struct Stamp: Equatable {
        var size: Int64?
        var modified: Date?
    }

    private var stamps: [String: Stamp] {
        Dictionary(
            items.filter(\.isCurrent).map { ($0.path, Stamp(size: $0.size, modified: $0.modified)) },
            uniquingKeysWith: { first, _ in first }
        )
    }

    /// Finder's litter, and git data, which doesn't belong in iCloud (see docs/sync.md).
    static func isIgnored(_ path: String) -> Bool {
        let parts = path.split(separator: "/")
        return parts.last == ".DS_Store" || parts.contains(".git") || parts.contains(".Trash")
    }
}

extension FolderSnapshot {
    /// `url`'s path relative to `root`, or nil if it isn't inside it. Symbolic links are
    /// resolved on both sides first, and `/private/var` is taken to be `/var`, as iCloud
    /// may give either.
    public static func relativePath(of url: URL, in root: URL) -> String? {
        func components(_ url: URL) -> [String] {
            let parts = url.standardizedFileURL.resolvingSymlinksInPath().pathComponents
            return parts.count > 2 && parts[1] == "private" ? [parts[0]] + parts.dropFirst(2) : parts
        }
        let base = components(root)
        let full = components(url)
        guard full.count > base.count, Array(full.prefix(base.count)) == base else { return nil }
        return full.dropFirst(base.count).joined(separator: "/")
    }

    /// iOS used to stand in `.name.icloud` for a file not yet downloaded. Returns the real
    /// name for one of those, or nil.
    static func placeholderTarget(_ name: String) -> String? {
        guard name.hasPrefix("."), name.hasSuffix(".icloud"), name.count > ".icloud".count + 1 else { return nil }
        return String(name.dropFirst().dropLast(".icloud".count))
    }
}
