// swift-tools-version: 6.0
// The sound-mixer sidecar: a menu bar mixer with one volume per app, and a
// small HTTP API over it. No dependencies.
import PackageDescription

var products: [Product] = []
var targets: [Target] = [
    // What runs on the audio thread, in C so that it cannot allocate, lock
    // or touch the Swift runtime.
    .target(name: "MixerRender", linkerSettings: [.linkedFramework("CoreAudio", .when(platforms: [.macOS]))]),
    // Everything that decides something, with no Core Audio or AppKit in
    // sight, so the tests can drive it with a fake engine on any system.
    .target(name: "MixerCore"),
    .testTarget(name: "MixerTests", dependencies: ["MixerCore", "MixerRender"]),
]

#if os(macOS)
products.append(.executable(name: "sound-mixer", targets: ["sound-mixer"]))
targets += [
    // The real engine: Core Audio process taps.
    .target(name: "TapEngine", dependencies: ["MixerCore", "MixerRender"]),
    // The menu bar item, its popover and the HTTP listener.
    .executableTarget(name: "sound-mixer", dependencies: ["MixerCore", "TapEngine"]),
]
#endif

let package = Package(
    name: "sound-mixer",
    platforms: [.macOS("14.2")],
    products: products,
    targets: targets,
    swiftLanguageModes: [.v5]
)
