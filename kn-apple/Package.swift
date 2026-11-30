// swift-tools-version: 6.2
// KeltaKit: the apple renderer's Swift package (kn-dev spec p8/02 R1, R3; the watch, W4).
//
// `KeltaCore` is the uniffi Swift bindings over the binary target `KnUiCore` (R4): both are
// written by `scripts/build-core.sh` from this checkout and never committed, so build them first.
// `KeltaKit` is the renderer and the host ports over it. `KeltaKitTesting` (kn-dev spec p8/03 R41)
// holds the test doubles, linked by the tests and the app's Debug build only.
import PackageDescription

let package = Package(
    name: "KeltaKit",
    defaultLocalization: "en",
    platforms: [.iOS("26.0"), .macOS("26.0"), .watchOS("26.0")],
    products: [
        .library(name: "KeltaKit", targets: ["KeltaKit"]),
        .library(name: "KeltaCore", targets: ["KeltaCore"]),
        .library(name: "KeltaKitTesting", targets: ["KeltaKitTesting"]),
        .executable(name: "kn-apple-manifest", targets: ["KnAppleManifest"]),
    ],
    targets: [
        .binaryTarget(name: "KnUiCore", path: "KnUiCore.xcframework"),
        // uniffi's generated Swift predates Swift 6's region checks (its async callbacks hand a closure
        // to a Task), so the generated target alone compiles in Swift 5 mode; KeltaKit, which wraps
        // every call, stays in Swift 6 with strict concurrency (R3).
        .target(
            name: "KeltaCore", dependencies: ["KnUiCore"], path: "Generated/KeltaCore",
            swiftSettings: [.swiftLanguageMode(.v5)]
        ),
        .target(name: "KeltaKit", dependencies: ["KeltaCore"], resources: [.process("Resources")]),
        .target(name: "KeltaKitTesting", dependencies: ["KeltaKit"]),
        .executableTarget(name: "KnAppleManifest", dependencies: ["KeltaKit"], path: "Sources/kn-apple-manifest"),
        .testTarget(name: "KeltaKitTests", dependencies: ["KeltaKit", "KeltaKitTesting"]),
    ],
    swiftLanguageModes: [.v6]
)
