// swift-tools-version: 6.0
// The apple sidecar: Apple's on-device models (Vision, NaturalLanguage and
// Foundation Models) behind a small HTTP server. No dependencies.
import PackageDescription

let package = Package(
    name: "apple-sidecar",
    platforms: [.macOS(.v14)],
    products: [
        .executable(name: "apple-sidecar", targets: ["apple-sidecar"]),
    ],
    targets: [
        // HTTP parsing, request options and routing, with no Apple model in
        // sight, so the tests can drive it with a fake engine.
        .target(name: "AppleSidecarCore"),
        // The real engine: Vision, NaturalLanguage, Foundation Models.
        .target(name: "AppleEngine", dependencies: ["AppleSidecarCore"]),
        .executableTarget(
            name: "apple-sidecar",
            dependencies: ["AppleSidecarCore", "AppleEngine"],
            resources: [.copy("page.html")]
        ),
        .testTarget(name: "AppleSidecarTests", dependencies: ["AppleSidecarCore", "AppleEngine"]),
    ],
    swiftLanguageModes: [.v5]
)
