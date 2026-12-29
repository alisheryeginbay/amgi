import AmgiFolder
import SwiftUI

@main
struct AmgiApp: App {
    @State private var folder = CollectionFolder()
    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup {
            RootView(folder: folder)
                .task { await folder.start() }
                .onChange(of: scenePhase) { _, phase in
                    if phase == .active { folder.refresh() }
                }
        }
    }
}
