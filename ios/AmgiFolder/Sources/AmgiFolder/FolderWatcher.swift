import Foundation

/// Reports the collection's files as they change, and asks for any not yet downloaded.
@MainActor
public protocol FolderWatcher: AnyObject {
    /// Called on the main actor with every file, each time anything changes.
    var onUpdate: (@MainActor (FolderSnapshot) -> Void)? { get set }
    func start()
    func stop()
    /// Look again now, as when the app comes to the front.
    func refresh()
}

/// Asks iCloud to download a file once, until it has arrived.
@MainActor
final class DownloadRequests {
    private let download: (URL) throws -> Void
    private var requested = Set<String>()

    init(download: @escaping (URL) throws -> Void = { try FileManager.default.startDownloadingUbiquitousItem(at: $0) }) {
        self.download = download
    }

    func request(_ snapshot: FolderSnapshot, in root: URL) {
        let pending = Set(snapshot.pending.map(\.path))
        requested.formIntersection(pending)
        for path in pending.subtracting(requested) {
            // Failing here (offline, say) is retried on the next update.
            if (try? download(root.appending(path: path))) != nil { requested.insert(path) }
        }
    }
}

// MARK: - iCloud container

/// Watches the app's iCloud container with an `NSMetadataQuery`, which also reports
/// download progress and files not downloaded yet.
@MainActor
public final class UbiquitousWatcher: FolderWatcher {
    public var onUpdate: (@MainActor (FolderSnapshot) -> Void)?
    private let root: URL
    private let query = NSMetadataQuery()
    private let downloads = DownloadRequests()
    private var observers: [NSObjectProtocol] = []

    public init(root: URL) {
        self.root = root
        query.searchScopes = [NSMetadataQueryUbiquitousDocumentsScope]
        query.predicate = NSPredicate(format: "%K LIKE '*'", NSMetadataItemFSNameKey)
        query.operationQueue = .main
    }

    public func start() {
        guard observers.isEmpty else { return }
        for name in [Notification.Name.NSMetadataQueryDidFinishGathering, .NSMetadataQueryDidUpdate] {
            observers.append(NotificationCenter.default.addObserver(forName: name, object: query, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.deliver() }
            })
        }
        query.start()
    }

    public func stop() {
        query.stop()
        observers.forEach(NotificationCenter.default.removeObserver)
        observers.removeAll()
    }

    public func refresh() {
        guard query.isStarted else { return start() }
        deliver()
    }

    private func deliver() {
        query.disableUpdates()
        defer { query.enableUpdates() }
        let items = (0..<query.resultCount).compactMap { index -> CollectionItem? in
            guard let item = query.result(at: index) as? NSMetadataItem else { return nil }
            return Self.item(item, in: root)
        }
        let snapshot = FolderSnapshot(items: items)
        downloads.request(snapshot, in: root)
        onUpdate?(snapshot)
    }

    private static func item(_ item: NSMetadataItem, in root: URL) -> CollectionItem? {
        guard let url = item.value(forAttribute: NSMetadataItemURLKey) as? URL,
              let path = FolderSnapshot.relativePath(of: url, in: root)
        else { return nil }
        if let type = item.value(forAttribute: NSMetadataItemContentTypeKey) as? String, type == "public.folder" {
            return nil
        }
        let status = item.value(forAttribute: NSMetadataUbiquitousItemDownloadingStatusKey) as? String
        let percent = item.value(forAttribute: NSMetadataUbiquitousItemPercentDownloadedKey) as? Double
        return CollectionItem(
            path: path,
            isCurrent: status == nil || status == NSMetadataUbiquitousItemDownloadingStatusCurrent,
            isDownloading: item.value(forAttribute: NSMetadataUbiquitousItemIsDownloadingKey) as? Bool ?? false,
            downloaded: percent.map { $0 / 100 },
            size: (item.value(forAttribute: NSMetadataItemFSSizeKey) as? NSNumber)?.int64Value,
            modified: item.value(forAttribute: NSMetadataItemFSContentChangeDateKey) as? Date,
            hasConflicts: item.value(forAttribute: NSMetadataUbiquitousItemHasUnresolvedConflictsKey) as? Bool ?? false
        )
    }
}

// MARK: - A folder of the user's choosing

/// Watches a folder the user picked, which may be anywhere Files reaches. A file
/// presenter hears of changes; while files are still downloading it also looks every
/// couple of seconds, as nothing reports their progress.
@MainActor
public final class DirectoryWatcher: FolderWatcher {
    public var onUpdate: (@MainActor (FolderSnapshot) -> Void)?
    private let root: URL
    private let downloads: DownloadRequests
    private let pollInterval: Duration
    private var presenter: FolderPresenter?
    private var scan: Task<Void, Never>?
    private var poll: Task<Void, Never>?
    private var again = false

    public convenience init(root: URL) {
        self.init(root: root, pollInterval: .seconds(2), download: { try FileManager.default.startDownloadingUbiquitousItem(at: $0) })
    }

    init(root: URL, pollInterval: Duration, download: @escaping (URL) throws -> Void) {
        self.root = root
        self.pollInterval = pollInterval
        downloads = DownloadRequests(download: download)
    }

    public func start() {
        guard presenter == nil else { return }
        let presenter = FolderPresenter(url: root) { [weak self] in
            Task { @MainActor in self?.refresh() }
        }
        NSFileCoordinator.addFilePresenter(presenter)
        self.presenter = presenter
        refresh()
    }

    public func stop() {
        if let presenter { NSFileCoordinator.removeFilePresenter(presenter) }
        presenter = nil
        scan?.cancel()
        poll?.cancel()
        scan = nil
        poll = nil
    }

    public func refresh() {
        guard scan == nil else { again = true; return }
        let root = root
        scan = Task { [weak self] in
            let snapshot = await Task.detached(priority: .utility) { Self.scan(root) }.value
            guard let self, !Task.isCancelled else { return }
            scan = nil
            downloads.request(snapshot, in: root)
            onUpdate?(snapshot)
            if again {
                again = false
                refresh()
            } else if !snapshot.isFullyDownloaded {
                schedulePoll()
            }
        }
    }

    private func schedulePoll() {
        poll?.cancel()
        let interval = pollInterval
        poll = Task { [weak self] in
            try? await Task.sleep(for: interval)
            guard !Task.isCancelled else { return }
            self?.refresh()
        }
    }

    /// Every file under `root`, read through a file coordinator so that a file another
    /// process is writing is read once it's done.
    nonisolated static func scan(_ root: URL) -> FolderSnapshot {
        var snapshot = FolderSnapshot.empty
        var error: NSError?
        NSFileCoordinator().coordinate(readingItemAt: root, options: [.immediatelyAvailableMetadataOnly], error: &error) { root in
            snapshot = FolderSnapshot(items: items(in: root))
        }
        return snapshot
    }

    private nonisolated static let keys: [URLResourceKey] = [
        .isDirectoryKey, .fileSizeKey, .contentModificationDateKey, .isUbiquitousItemKey,
        .ubiquitousItemDownloadingStatusKey, .ubiquitousItemIsDownloadingKey, .ubiquitousItemHasUnresolvedConflictsKey,
    ]

    nonisolated static func items(in root: URL) -> [CollectionItem] {
        guard let files = FileManager.default.enumerator(at: root, includingPropertiesForKeys: keys) else { return [] }
        var items: [CollectionItem] = []
        for case let url as URL in files {
            guard let values = try? url.resourceValues(forKeys: Set(keys)), values.isDirectory != true,
                  var path = FolderSnapshot.relativePath(of: url, in: root)
            else { continue }
            if let name = FolderSnapshot.placeholderTarget(url.lastPathComponent) {
                path = (path.split(separator: "/").dropLast().map(String.init) + [name]).joined(separator: "/")
                items.append(CollectionItem(path: path, isCurrent: false))
                continue
            }
            let status = values.isUbiquitousItem == true ? values.ubiquitousItemDownloadingStatus : nil
            items.append(CollectionItem(
                path: path,
                isCurrent: status == nil || status == .current,
                isDownloading: values.ubiquitousItemIsDownloading ?? false,
                size: values.fileSize.map(Int64.init),
                modified: values.contentModificationDate,
                hasConflicts: values.ubiquitousItemHasUnresolvedConflicts ?? false
            ))
        }
        return items
    }
}

/// Hears of changes to a folder or anything in it, from this process or another.
final class FolderPresenter: NSObject, NSFilePresenter, @unchecked Sendable {
    let presentedItemURL: URL?
    let presentedItemOperationQueue: OperationQueue = {
        let queue = OperationQueue()
        queue.maxConcurrentOperationCount = 1
        return queue
    }()
    private let changed: @Sendable () -> Void

    init(url: URL, changed: @escaping @Sendable () -> Void) {
        presentedItemURL = url
        self.changed = changed
    }

    func presentedItemDidChange() { changed() }
    func presentedSubitemDidChange(at url: URL) { changed() }
    func presentedSubitemDidAppear(at url: URL) { changed() }
    func accommodatePresentedSubitemDeletion(at url: URL, completionHandler: @escaping @Sendable (Error?) -> Void) {
        changed()
        completionHandler(nil)
    }
    func presentedSubitem(at oldURL: URL, didMoveTo newURL: URL) { changed() }
}
