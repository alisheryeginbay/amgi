// swift-tools-version: 6.2
import PackageDescription

// The iPhone app's collection folder: finding it in iCloud Drive or a picked folder, keeping
// every file downloaded, noticing other devices' changes and coordinating writes. It builds
// for macOS too, so `swift test --package-path ios/AmgiFolder` runs without a simulator.
let package = Package(
    name: "AmgiFolder",
    platforms: [.iOS(.v26), .macOS(.v26)],
    products: [.library(name: "AmgiFolder", targets: ["AmgiFolder"])],
    targets: [
        .target(name: "AmgiFolder"),
        .testTarget(name: "AmgiFolderTests", dependencies: ["AmgiFolder"]),
    ]
)
