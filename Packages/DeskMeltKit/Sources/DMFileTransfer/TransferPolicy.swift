import Foundation

/// Policy applied when saving a received file whose name already exists in the destination folder.
public enum FileConflictPolicy: String, Codable, Sendable, Equatable, Hashable, CaseIterable {
    /// Keep both files by appending ` (1)`, ` (2)`, … before the file extension.
    case rename
    /// Replace the existing file at the destination path.
    case overwrite
    /// Skip saving the incoming file when the destination name already exists.
    case skip
}

// parity: P-transfer-resume
/// Shared cross-platform file transfer conflict resolution and resumable `.easyapp.part` checkpoint policy.
public enum TransferPolicy {
    /// Recognized compound archive suffixes whose full multi-dot extension is preserved during rename.
    private static let compoundExtensions: [String] = [
        ".tar.gz",
        ".tar.bz2",
        ".tar.xz",
        ".tar.zst",
        ".tar.lz4",
    ]

    /// Resolves a destination filename against the set of `existing` names in the target folder.
    ///
    /// - Preserves Unicode / Chinese filenames (`设计图.dwg` -> `设计图 (1).dwg`), compound archive
    ///   extensions (`archive.tar.gz` -> `archive (1).tar.gz`), and dotfiles (`.env` -> `.env (1)`).
    /// - Returns `nil` when `policy == .skip` and `filename` already exists.
    /// - Returns `filename` unchanged when there is no conflict or when `policy == .overwrite`.
    public static func resolveConflictFilename(
        filename: String,
        existing: Set<String>,
        policy: FileConflictPolicy
    ) -> String? {
        guard existing.contains(filename) else { return filename }
        switch policy {
        case .overwrite:
            return filename
        case .skip:
            return nil
        case .rename:
            let (stem, ext) = splitStemAndExtension(filename)
            var counter = 1
            while true {
                let candidate = ext.isEmpty ? "\(stem) (\(counter))" : "\(stem) (\(counter))\(ext)"
                if !existing.contains(candidate) {
                    return candidate
                }
                counter += 1
            }
        }
    }

    /// Splits a filename into `(stem, extensionIncludingDot)` preserving dotfiles and compound archive extensions.
    public static func splitStemAndExtension(_ filename: String) -> (stem: String, ext: String) {
        let lower = filename.lowercased()
        for compound in compoundExtensions {
            if lower.hasSuffix(compound), filename.count > compound.count {
                let prefix = String(filename.dropLast(compound.count))
                if !prefix.isEmpty && prefix != "." {
                    let ext = String(filename.suffix(compound.count))
                    return (prefix, ext)
                }
            }
        }

        if let dotIndex = filename.lastIndex(of: "."),
           dotIndex > filename.startIndex,
           dotIndex < filename.index(before: filename.endIndex)
        {
            return (String(filename[..<dotIndex]), String(filename[dotIndex...]))
        }
        return (filename, "")
    }
}

/// Resumable file-transfer checkpoint tracking an in-progress atomic `.easyapp.part` file.
public struct TransferCheckpoint: Codable, Sendable, Equatable, Hashable {
    public static let partSuffix = ".easyapp.part"

    public var transferId: UInt32
    public var relativePath: String
    public var totalBytes: UInt64
    public var receivedBytes: UInt64

    public init(transferId: UInt32, relativePath: String, totalBytes: UInt64, receivedBytes: UInt64) {
        self.transferId = transferId
        self.relativePath = relativePath
        self.totalBytes = totalBytes
        self.receivedBytes = receivedBytes
    }

    /// Atomic staging path with `.easyapp.part` suffix (`<name>.easyapp.part`).
    public var partFilename: String {
        Self.partFilename(for: relativePath)
    }

    public static func partFilename(for filename: String) -> String {
        filename.hasSuffix(partSuffix) ? filename : "\(filename)\(partSuffix)"
    }

    /// Whether an existing partial transfer on disk can safely resume for `expectedTotalBytes`.
    public func canResume(totalBytes expectedTotalBytes: UInt64) -> Bool {
        expectedTotalBytes > 0
            && totalBytes == expectedTotalBytes
            && receivedBytes > 0
            && receivedBytes < expectedTotalBytes
    }
}
