// swift-tools-version:5.9
import PackageDescription

// The native macOS frontend for the 0xchat engine. The engine itself is the
// Rust `oxchat-ffi` static library; tools/build-swift.sh builds it first and
// passes its directory in with `-Xlinker -L…`.
let package = Package(
    name: "OxChat",
    platforms: [.macOS(.v13)],
    products: [.executable(name: "0xchat", targets: ["OxChat"])],
    targets: [
        .target(
            name: "COxChat",
            path: "Sources/COxChat",
            linkerSettings: [
                .linkedLibrary("oxchat_ffi"),
                .linkedFramework("Security"),
                .linkedFramework("CoreFoundation"),
                .linkedFramework("SystemConfiguration"),
                .linkedLibrary("resolv"),
            ]
        ),
        .executableTarget(
            name: "OxChat",
            dependencies: ["COxChat"],
            path: "Sources/OxChat",
            resources: [.copy("Resources")]
        ),
    ]
)
