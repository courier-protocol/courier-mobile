import Foundation

/// The file with the saved state of the core.
struct StateFile {
    let directory: URL
    var file: URL { directory.appendingPathComponent("state") }

    /// `nil` if no file exists. Throws if the file exists and is not readable, for example before
    /// the first unlock of the phone.
    func read() throws -> Data? {
        do {
            return try Data(contentsOf: file)
        } catch CocoaError.fileReadNoSuchFile {
            return nil
        }
    }

    /// Replaces the file in one step. An empty state deletes it.
    func write(_ state: Data) throws {
        guard !state.isEmpty else {
            do { try FileManager.default.removeItem(at: file) } catch CocoaError.fileNoSuchFile {}
            return
        }
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        // Each write creates a new file. The flag of the directory applies to all of them.
        var url = directory
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try url.setResourceValues(values)
        // A gateway in the background must read the file while the phone is locked.
        try state.write(
            to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
    }

    static var standard: StateFile {
        let support = FileManager.default.urls(
            for: .applicationSupportDirectory, in: .userDomainMask)[0]
        let app = Bundle.main.bundleIdentifier ?? ProcessInfo.processInfo.processName
        return StateFile(directory: support.appendingPathComponent("\(app)/courier"))
    }
}
