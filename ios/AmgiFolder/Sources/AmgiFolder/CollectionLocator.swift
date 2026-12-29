import Foundation

/// Where the collection is.
public enum CollectionLocation: Equatable, Sendable {
    /// The `Documents` folder of the app's iCloud container, shown in iCloud Drive as Amgi.
    case iCloud(URL)
    /// A folder the user picked, opened from a bookmark.
    case folder(URL)

    public var url: URL {
        switch self {
        case .iCloud(let url), .folder(let url): url
        }
    }
}

/// Finds the collection: the iCloud container if iCloud Drive is on, else the folder the
/// user last picked.
public struct CollectionLocator: Sendable {
    public static let containerIdentifier = "iCloud.io.github.alisheryeginbay.amgi"

    /// The container's `Documents` folder, or nil without iCloud Drive. Can be slow, as
    /// the first call may set up the container, so it's never called on the main thread.
    public var iCloudDocuments: @Sendable () -> URL?
    public var bookmarks: BookmarkStore

    public init(
        iCloudDocuments: @escaping @Sendable () -> URL? = { CollectionLocator.containerDocuments() },
        bookmarks: BookmarkStore = BookmarkStore()
    ) {
        self.iCloudDocuments = iCloudDocuments
        self.bookmarks = bookmarks
    }

    public func locate() async -> CollectionLocation? {
        let find = iCloudDocuments
        if let url = await Task.detached(priority: .userInitiated, operation: { find() }).value {
            return .iCloud(url)
        }
        return bookmarks.resolve().map(CollectionLocation.folder)
    }

    public static func containerDocuments(fileManager: FileManager = .default) -> URL? {
        guard let container = fileManager.url(forUbiquityContainerIdentifier: containerIdentifier) else { return nil }
        let documents = container.appending(path: "Documents", directoryHint: .isDirectory)
        try? fileManager.createDirectory(at: documents, withIntermediateDirectories: true)
        return documents
    }
}

/// Keeps a bookmark to the folder the user picked, so it opens again after a relaunch.
/// On iOS a bookmark made while the folder's security scope is open carries that access.
public struct BookmarkStore: @unchecked Sendable {
    // UserDefaults is thread-safe; it just isn't marked Sendable.
    private let defaults: UserDefaults
    private let key: String

    public init(defaults: UserDefaults = .standard, key: String = "collectionBookmark") {
        self.defaults = defaults
        self.key = key
    }

    /// Remembers `url`, a folder from the document picker.
    public func save(_ url: URL) throws {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        defaults.set(try url.bookmarkData(), forKey: key)
    }

    /// The remembered folder, or nil if there is none or it's gone. A stale bookmark is
    /// made again.
    public func resolve() -> URL? {
        guard let data = defaults.data(forKey: key) else { return nil }
        var stale = false
        guard let url = try? URL(resolvingBookmarkData: data, bookmarkDataIsStale: &stale) else {
            clear()
            return nil
        }
        if stale { try? save(url) }
        return url
    }

    public func clear() {
        defaults.removeObject(forKey: key)
    }
}
