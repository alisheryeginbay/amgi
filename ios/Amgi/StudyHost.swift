import AmgiFolder
import SwiftUI

// The one place the app meets AmgiKit, the study model and web page shared with the Mac
// app. It's built with AmgiKit when the project is generated with `AMGI_KIT=YES` (see
// README.md), which sets the `AMGI_KIT` condition below.

#if AMGI_KIT
import AmgiKit

struct StudyHost: View {
    let folder: CollectionFolder
    @State private var session = StudyHost.makeSession()
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        WebContent(host: session.web, state: session.webState(autoplay: true, progress: true))
            .ignoresSafeArea()
            .background(Self.pageBackground.ignoresSafeArea())
            .task(id: folder.root) { open() }
            .onChange(of: folder.revision) { session.reload() }
            .onChange(of: scenePhase, initial: true) { _, phase in
                session.timer.canStudy = { phase == .active }
                session.timer.update()
                if phase == .active { session.refresh() }
            }
            .alert("Amgi", isPresented: errorShown) {
                Button("OK") { session.errorMessage = nil }
            } message: {
                Text(session.errorMessage ?? "")
            }
    }

    private func open() {
        guard let root = folder.root, session.folder != root else { return }
        session.coordinate = { [folder] paths, write in try folder.write(paths, write) }
        session.open(root)
    }

    private var errorShown: Binding<Bool> {
        Binding(get: { session.errorMessage != nil }, set: { if !$0 { session.errorMessage = nil } })
    }

    private static func makeSession() -> StudySession {
        let session = StudySession(web: WebHost())
        session.dataFolder = cacheFolder()
        return session
    }

    /// Application Support, out of backups: a backup restored on a second iPhone would
    /// otherwise write reviews under this one's name.
    private static func cacheFolder() -> URL? {
        guard var url = try? FileManager.default.url(
            for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true
        ) else { return nil }
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? url.setResourceValues(values)
        return url
    }
}

#else

struct StudyHost: View {
    let folder: CollectionFolder

    var body: some View {
        ContentUnavailableView {
            Label("Ready to Study", systemImage: "checkmark.circle")
        } description: {
            Text(folder.snapshot.items.count == 1 ? "1 file" : "\(folder.snapshot.items.count) files")
                .monospacedDigit()
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Self.pageBackground.ignoresSafeArea())
    }
}

#endif

extension StudyHost {
    /// The study page's background, #FCFCFC or #212121 in dark mode, behind the web view
    /// so that nothing flashes as it loads.
    static let pageBackground = Color(UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0x21 / 255, green: 0x21 / 255, blue: 0x21 / 255, alpha: 1)
            : UIColor(red: 0xFC / 255, green: 0xFC / 255, blue: 0xFC / 255, alpha: 1)
    })
}
