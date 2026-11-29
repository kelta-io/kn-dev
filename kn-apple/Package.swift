// swift-tools-version: 6.2
// KeltaKit: the apple renderer's Swift package (kn-dev spec p8/02 R1, R3).
//
// The library `KeltaCore` (the uniffi bindings over the binary target `KnUiCore`, R4) joins this
// file when kn-ui-core exists (spec p8/02 §9, W3). Until then the package holds only what stands
// without the core: the host ports, the theme, the size class, the workspace URL, the component
// registry and the accessibility snapshot.
import PackageDescription

let package = Package(
    name: "KeltaKit",
    platforms: [.iOS("26.0"), .macOS("26.0")],
    products: [
        .library(name: "KeltaKit", targets: ["KeltaKit"]),
        .executable(name: "kn-apple-manifest", targets: ["KnAppleManifest"]),
    ],
    targets: [
        .target(name: "KeltaKit"),
        .executableTarget(name: "KnAppleManifest", dependencies: ["KeltaKit"], path: "Sources/kn-apple-manifest"),
        .testTarget(name: "KeltaKitTests", dependencies: ["KeltaKit"]),
    ],
    swiftLanguageModes: [.v6]
)
