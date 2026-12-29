import AmgiFolder
import SwiftUI

/// Finding the collection and waiting for it to download, then studying it.
struct RootView: View {
    let folder: CollectionFolder

    var body: some View {
        Group {
            switch folder.phase {
            case .locating:
                ProgressView()
            case .choosing:
                ChooseFolderView(folder: folder)
            case .downloading:
                DownloadingView(snapshot: folder.snapshot)
            case .empty:
                EmptyFolderView(folder: folder)
            case .ready:
                StudyView(folder: folder)
            }
        }
        .animation(.default, value: folder.phase)
    }
}

/// No iCloud Drive: the collection comes from a folder the user picks.
struct ChooseFolderView: View {
    let folder: CollectionFolder

    var body: some View {
        ContentUnavailableView {
            Label("iCloud Drive Is Off", systemImage: "icloud.slash")
        } description: {
            Text("Turn on iCloud Drive in Settings to study the collection from your Mac, or choose a folder with your cards.")
        } actions: {
            ChooseFolderButton(folder: folder, title: "Choose Folder")
                .buttonStyle(.borderedProminent)
        }
    }
}

struct DownloadingView: View {
    let snapshot: FolderSnapshot

    var body: some View {
        ContentUnavailableView {
            Label("Downloading", systemImage: "icloud.and.arrow.down")
        } description: {
            Text(snapshot.pending.count == 1 ? "1 file from iCloud Drive" : "\(snapshot.pending.count) files from iCloud Drive")
                .monospacedDigit()
        } actions: {
            ProgressView(value: snapshot.fractionDownloaded)
                .frame(width: 200)
        }
    }
}

struct EmptyFolderView: View {
    let folder: CollectionFolder

    var body: some View {
        ContentUnavailableView {
            Label("No Cards Yet", systemImage: "rectangle.stack")
        } description: {
            if case .iCloud = folder.location {
                Text("On your Mac, move your collection into iCloud Drive › Amgi.")
            } else {
                Text("This folder is empty.")
            }
        } actions: {
            if case .folder = folder.location {
                ChooseFolderButton(folder: folder, title: "Choose Another Folder")
            }
        }
    }
}

/// Opens the document picker for a folder, and uses the one picked.
struct ChooseFolderButton: View {
    let folder: CollectionFolder
    let title: LocalizedStringKey
    @State private var picking = false
    @State private var error: String?

    var body: some View {
        Button(title) { picking = true }
            .fileImporter(isPresented: $picking, allowedContentTypes: [.folder]) { result in
                do {
                    try folder.choose(result.get())
                } catch {
                    self.error = error.localizedDescription
                }
            }
            .alert("Couldn’t Open the Folder", isPresented: .constant(error != nil)) {
                Button("OK") { error = nil }
            } message: {
                Text(error ?? "")
            }
    }
}
