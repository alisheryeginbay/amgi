import SwiftUI
import UniformTypeIdentifiers
import WebKit
#if os(macOS)
import AppKit
#else
import UIKit
#endif

/// The one web view the cards show in, kept for the life of the app so the page never
/// reloads. Swift owns the state and sends it to the
/// page; the page sends back what the user did.
@MainActor
public final class WebHost: NSObject {
    public let webView: AmgiWebView
    /// Called for everything the page sends except `ready`.
    public var onMessage: (WebMessage) -> Void = { _ in }

    /// The open collection, served at `amgi://collection/`.
    public var collectionRoot: URL? {
        get { schemeHandler.collectionRoot }
        set { schemeHandler.collectionRoot = newValue }
    }

    private let schemeHandler = SchemeHandler()
    private var ready = false
    private var state: WebState?
    // What the page has, to send only what changed.
    private var sentEnvironment: EnvironmentPayload?
    private var sentFonts: [String]?
    private var sentStudy: StudyPayload?

    /// `fontsRoot` is the folder of downloaded font packs, served at `amgi://fonts/`.
    public init(fontsRoot: URL? = nil) {
        schemeHandler.fontsRoot = fontsRoot
        let configuration = WKWebViewConfiguration()
        configuration.setURLSchemeHandler(schemeHandler, forURLScheme: SchemeHandler.scheme)
        // Card sounds play when a card appears, without a click first.
        configuration.mediaTypesRequiringUserActionForPlayback = []
        webView = AmgiWebView(frame: .zero, configuration: configuration)
        super.init()

        configuration.userContentController.add(WeakMessageHandler(self), name: "amgi")
        webView.navigationDelegate = self
        webView.uiDelegate = self
        webView.allowsBackForwardNavigationGestures = false
        // Transparent, so the window's background shows through as behind native views.
        #if os(macOS)
        webView.allowsMagnification = false
        webView.setValue(false, forKey: "drawsBackground")
        #else
        webView.isOpaque = false
        webView.backgroundColor = .clear
        webView.scrollView.backgroundColor = .clear
        // The phone layout fills the screen and keeps clear of the notch and home
        // indicator itself, and scrolls the card itself.
        webView.scrollView.contentInsetAdjustmentBehavior = .never
        webView.scrollView.isScrollEnabled = false
        webView.scrollView.bounces = false
        #endif
        webView.underPageBackgroundColor = .clear
        #if DEBUG
        webView.isInspectable = true
        #endif
        #if os(macOS)
        monitorStudyKeys()
        #endif
        load()
    }

    /// The bundled page, or a development server given in `AMGI_WEB_URL`
    /// (`make dev`, or `cd web && bun run dev`, then `AMGI_WEB_URL=http://localhost:5173 swift run`).
    private func load() {
        ready = false
        if let dev = ProcessInfo.processInfo.environment["AMGI_WEB_URL"], let url = URL(string: dev) {
            webView.load(URLRequest(url: url))
        } else {
            webView.load(URLRequest(url: SchemeHandler.pageURL))
        }
    }

    /// Send the parts of `state` the page doesn't have yet.
    public func apply(_ state: WebState) {
        self.state = state
        guard ready else { return }
        send("environment", state.environment, &sentEnvironment)
        send("fonts", state.fonts, &sentFonts)
        send("study", state.study, &sentStudy)
        #if os(macOS)
        // A card that asks for its answer takes the keyboard, for its typing box.
        if state.study.card?.typed != nil, !state.study.revealed,
           let window = webView.window, window.firstResponder !== webView {
            window.makeFirstResponder(webView)
        }
        #endif
    }

    #if os(macOS)
    /// Study keys reach the card wherever focus is, such as a header button clicked last.
    /// Text being typed and the page's own key handling are left alone.
    /// The answer keys come from the config file.
    private var studyKeys: Set<String> { Set([" ", "r"] + (state?.environment.answerKeys ?? [])) }
    private var keyMonitor: Any?

    private func monitorStudyKeys() {
        keyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            // Monitors run on the main thread.
            let window = event.window
            let key = event.charactersIgnoringModifiers?.lowercased() ?? ""
            // Shift is allowed, for answer keys such as `:` that need it.
            let plain = event.modifierFlags.intersection([.command, .control, .option]).isEmpty
            let repeated = event.isARepeat
            let forwarded = MainActor.assumeIsolated { () -> Bool in
                guard let self, plain, self.studyKeys.contains(key),
                      self.ready,
                      let window, window === self.webView.window,
                      window.firstResponder !== self.webView,
                      !(window.firstResponder is NSText)
                else { return false }
                // Swallowed but not acted on, as the page ignores held keys.
                if !repeated {
                    self.webView.callAsyncJavaScript("window.amgi.key(key)", arguments: ["key": key], in: nil, in: .page)
                }
                return true
            }
            return forwarded ? nil : event
        }
    }
    #endif

    /// A command for the page, such as `replay`.
    public func command(_ name: String) {
        guard ready else { return }
        webView.callAsyncJavaScript("window.amgi.command(name)", arguments: ["name": name], in: nil, in: .page)
    }

    private func send<Value: Encodable & Equatable>(_ part: String, _ value: Value, _ sent: inout Value?) {
        guard value != sent else { return }
        sent = value
        post(part, value)
    }

    private func post(_ part: String, _ value: some Encodable) {
        guard let data = try? JSONEncoder().encode(value), let json = String(data: data, encoding: .utf8) else { return }
        webView.callAsyncJavaScript(
            "window.amgi.receive(part, json)",
            arguments: ["part": part, "json": json],
            in: nil,
            in: .page
        )
    }

    fileprivate func receive(_ body: Any) {
        guard let message = WebMessage(body) else { return }
        switch message {
        case .ready:
            // A fresh page has nothing; send it everything.
            ready = true
            sentEnvironment = nil
            sentFonts = nil
            sentStudy = nil
            if let state {
                self.state = nil
                apply(state)
            }
        default:
            onMessage(message)
        }
    }
}

extension WebHost: WKNavigationDelegate, WKUIDelegate {
    public func webView(
        _ webView: WKWebView,
        decidePolicyFor action: WKNavigationAction,
        decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
    ) {
        // Links in cards open in the browser; the page itself never navigates away.
        if action.navigationType == .linkActivated, let url = action.request.url {
            openExternally(url)
            decisionHandler(.cancel)
        } else {
            decisionHandler(.allow)
        }
    }

    public func webView(
        _ webView: WKWebView,
        createWebViewWith configuration: WKWebViewConfiguration,
        for action: WKNavigationAction,
        windowFeatures: WKWindowFeatures
    ) -> WKWebView? {
        if let url = action.request.url { openExternally(url) }
        return nil
    }

    public func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        load()
    }

    public func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        #if DEBUG
        print("Web page failed to load:", error)
        #endif
    }

    public func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        #if DEBUG
        print("Web page failed:", error)
        #endif
    }

    /// In the browser.
    private func openExternally(_ url: URL) {
        #if os(macOS)
        NSWorkspace.shared.open(url)
        #else
        UIApplication.shared.open(url)
        #endif
    }
}

/// The page's message handler, held weakly: the content controller keeps its handlers alive.
private final class WeakMessageHandler: NSObject, WKScriptMessageHandler {
    weak var host: WebHost?

    init(_ host: WebHost) {
        self.host = host
    }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        host?.receive(message.body)
    }
}

/// The web view, with a context menu that keeps only text actions on the Mac.
public final class AmgiWebView: WKWebView {
    #if os(macOS)
    private static let kept: Set<String> = {
        var kept: Set<String> = [
            "WKMenuItemIdentifierCopy", "WKMenuItemIdentifierCopyImage", "WKMenuItemIdentifierCopyLink",
            "WKMenuItemIdentifierLookUp", "WKMenuItemIdentifierTranslate", "WKMenuItemIdentifierSearchWeb",
            "WKMenuItemIdentifierShareMenu", "WKMenuItemIdentifierSpeechMenu",
        ]
        #if DEBUG
        kept.insert("WKMenuItemIdentifierInspectElement")
        #endif
        return kept
    }()

    override public func willOpenMenu(_ menu: NSMenu, with event: NSEvent) {
        for item in menu.items.reversed() where !item.isSeparatorItem && !Self.kept.contains(item.identifier?.rawValue ?? "") {
            menu.removeItem(item)
        }
        // Separators left at either end or next to each other.
        var previousWasSeparator = true
        for item in menu.items {
            if item.isSeparatorItem && previousWasSeparator { menu.removeItem(item) }
            previousWasSeparator = item.isSeparatorItem
        }
        if menu.items.last?.isSeparatorItem == true { menu.removeItem(at: menu.items.count - 1) }
        super.willOpenMenu(menu, with: event)
    }
    #endif
}

/// Serves `amgi://app/…` from the bundled page, `amgi://collection/…` from the open
/// collection folder and `amgi://fonts/…` from the downloaded font packs, never anything
/// outside them. Byte ranges are honoured, which media
/// elements ask for.
private final class SchemeHandler: NSObject, WKURLSchemeHandler {
    static let scheme = "amgi"
    static let pageURL = URL(string: "amgi://app/index.html")!

    var collectionRoot: URL?
    var fontsRoot: URL?
    private let pageRoot = Bundle.kitResources.url(forResource: "Web", withExtension: nil)
    /// Tasks still running; WebKit forbids answering one it has stopped.
    private var running: Set<ObjectIdentifier> = []

    func webView(_ webView: WKWebView, start task: any WKURLSchemeTask) {
        let id = ObjectIdentifier(task)
        running.insert(id)
        let request = task.request
        let root = switch request.url?.host() {
        case "collection": collectionRoot
        case "fonts": fontsRoot
        default: pageRoot
        }
        Task {
            let response = await Task.detached { Self.respond(to: request, root: root) }.value
            guard running.remove(id) != nil else { return }
            switch response {
            case .success(let response, let data):
                task.didReceive(response)
                task.didReceive(data)
                task.didFinish()
            case .failure(let response):
                task.didReceive(response)
                task.didFinish()
            }
        }
    }

    func webView(_ webView: WKWebView, stop task: any WKURLSchemeTask) {
        running.remove(ObjectIdentifier(task))
    }

    private enum Response: Sendable {
        case success(HTTPURLResponse, Data)
        case failure(HTTPURLResponse)
    }

    private nonisolated static func respond(to request: URLRequest, root: URL?) -> Response {
        guard let url = request.url else { return .failure(status(400, for: URL(string: "amgi://app/")!)) }
        let path = url.path(percentEncoded: false).trimmingPrefix("/")
        guard let root, !path.isEmpty else { return .failure(status(404, for: url)) }

        let base = root.standardizedFileURL.resolvingSymlinksInPath()
        let file = base.appending(path: String(path)).standardizedFileURL
        // A folder's path may or may not end in `/`.
        let folder = base.path(percentEncoded: false).trimmingSuffix("/") + "/"
        guard file.path(percentEncoded: false).hasPrefix(folder),
              let handle = try? FileHandle(forReadingFrom: file),
              let size = try? handle.seekToEnd()
        else { return .failure(status(404, for: url)) }
        defer { try? handle.close() }

        // Files can change on disk while the app runs, so each use is checked against the
        // file's size and modification time, and an unchanged one isn't read again.
        let modified = (try? file.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate
        let tag = "\"\(size)-\(Int64((modified?.timeIntervalSince1970 ?? 0) * 1000))\""
        var headers = [
            "Content-Type": mimeType(file.pathExtension),
            "Accept-Ranges": "bytes",
            "Access-Control-Allow-Origin": "*",
            "Cache-Control": "no-cache",
            "ETag": tag,
        ]
        if request.value(forHTTPHeaderField: "If-None-Match") == tag {
            return .success(HTTPURLResponse(url: url, statusCode: 304, httpVersion: "HTTP/1.1", headerFields: headers)!, Data())
        }
        if request.httpMethod == "HEAD" {
            headers["Content-Length"] = "\(size)"
            return .success(HTTPURLResponse(url: url, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: headers)!, Data())
        }

        var range: ClosedRange<UInt64> = 0...max(size, 1) - 1
        var code = 200
        if let header = request.value(forHTTPHeaderField: "Range"), let requested = byteRange(header, size: size) {
            range = requested
            code = 206
            headers["Content-Range"] = "bytes \(range.lowerBound)-\(range.upperBound)/\(size)"
        }
        guard size > 0 else {
            headers["Content-Length"] = "0"
            return .success(HTTPURLResponse(url: url, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: headers)!, Data())
        }
        do {
            try handle.seek(toOffset: range.lowerBound)
            let data = try handle.read(upToCount: Int(range.upperBound - range.lowerBound + 1)) ?? Data()
            headers["Content-Length"] = "\(data.count)"
            return .success(HTTPURLResponse(url: url, statusCode: code, httpVersion: "HTTP/1.1", headerFields: headers)!, data)
        } catch {
            return .failure(status(500, for: url))
        }
    }

    /// Web types UTType doesn't know, such as `.woff2` fonts, then the system's.
    private nonisolated static func mimeType(_ ext: String) -> String {
        let web = ["woff2": "font/woff2", "woff": "font/woff", "js": "text/javascript", "mjs": "text/javascript"]
        return web[ext.lowercased()] ?? UTType(filenameExtension: ext)?.preferredMIMEType ?? "application/octet-stream"
    }

    /// `bytes=a-b`, `bytes=a-` or `bytes=-n`, clamped to the file.
    private nonisolated static func byteRange(_ header: String, size: UInt64) -> ClosedRange<UInt64>? {
        guard size > 0, header.hasPrefix("bytes="), !header.contains(",") else { return nil }
        let parts = header.dropFirst(6).split(separator: "-", omittingEmptySubsequences: false)
        guard parts.count == 2 else { return nil }
        let last = size - 1
        if parts[0].isEmpty, let suffix = UInt64(parts[1]), suffix > 0 {
            return (size - min(suffix, size))...last
        }
        guard let start = UInt64(parts[0]), start <= last else { return nil }
        let end = parts[1].isEmpty ? last : min(UInt64(parts[1]) ?? last, last)
        return start <= end ? start...end : nil
    }

    private nonisolated static func status(_ code: Int, for url: URL) -> HTTPURLResponse {
        HTTPURLResponse(url: url, statusCode: code, httpVersion: "HTTP/1.1", headerFields: ["Access-Control-Allow-Origin": "*"])!
    }
}

/// Shows the shared web view, sending it `state` whenever the view updates.
public struct WebContent {
    let host: WebHost
    let state: WebState

    public init(host: WebHost, state: WebState) {
        self.host = host
        self.state = state
    }
}

#if os(macOS)
extension WebContent: NSViewRepresentable {
    public func makeNSView(context: Context) -> AmgiWebView {
        host.apply(state)
        return host.webView
    }

    public func updateNSView(_ view: AmgiWebView, context: Context) {
        host.apply(state)
    }
}
#else
extension WebContent: UIViewRepresentable {
    public func makeUIView(context: Context) -> AmgiWebView {
        host.apply(state)
        return host.webView
    }

    public func updateUIView(_ view: AmgiWebView, context: Context) {
        host.apply(state)
    }
}
#endif

extension Bundle {
    /// AmgiKit's resources: the web page. Amgi.app keeps them in Contents/Resources, where
    /// SwiftPM's `Bundle.module` doesn't look: it checks the app's top folder and the
    /// folder it was built in, so it only finds them on the Mac that built the app.
    /// Elsewhere, as in an iPhone app, `Bundle.module` finds them.
    static let kitResources: Bundle = {
        if let url = Bundle.main.resourceURL?.appending(path: "Amgi_AmgiKit.bundle"),
           let bundle = Bundle(url: url) {
            return bundle
        }
        return .module
    }()
}

private extension String {
    func trimmingSuffix(_ suffix: String) -> String {
        hasSuffix(suffix) ? String(dropLast(suffix.count)) : self
    }
}
