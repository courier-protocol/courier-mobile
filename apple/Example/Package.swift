// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "CourierExample",
    platforms: [.iOS(.v16)],
    dependencies: [.package(name: "courier-mobile", path: "../..")],
    targets: [
        .executableTarget(
            name: "CourierExample",
            dependencies: [.product(name: "CourierMobile", package: "courier-mobile")])
    ])
