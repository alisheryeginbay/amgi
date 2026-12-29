import AmgiFolder
import SwiftUI

/// The study screen: AmgiKit's page, with a warning above it if iCloud has two versions
/// of a file.
struct StudyView: View {
    let folder: CollectionFolder

    var body: some View {
        StudyHost(folder: folder)
            .safeAreaInset(edge: .top) {
                if let path = folder.conflicts.first {
                    ConflictBanner(folder: folder, path: path, others: folder.conflicts.count - 1)
                        .padding(.horizontal)
                        .transition(.move(edge: .top).combined(with: .opacity))
                }
            }
            .animation(.default, value: folder.conflicts)
    }
}

/// Suspending a card edits its deck, so it can clash with an edit of the same deck on the
/// Mac before they sync. iCloud then keeps both; this says so and offers to keep the latest.
struct ConflictBanner: View {
    let folder: CollectionFolder
    let path: String
    let others: Int
    @State private var confirming = false

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(.orange)
            VStack(alignment: .leading, spacing: 2) {
                Text("\(name) was changed on two devices")
                    .font(.subheadline.weight(.medium))
                if others > 0 {
                    Text(others == 1 ? "and 1 other file" : "and \(others) other files")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            }
            Spacer(minLength: 0)
            Button("Keep Latest") { confirming = true }
                .font(.subheadline)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .glassEffect(in: .rect(cornerRadius: 20))
        .confirmationDialog("Keep the latest version of \(name)?", isPresented: $confirming, titleVisibility: .visible) {
            Button("Keep Latest", role: .destructive) { try? folder.keepLatestVersion(of: path) }
        } message: {
            Text("The other version’s changes will be lost.")
        }
    }

    private var name: String { (path as NSString).lastPathComponent }
}
