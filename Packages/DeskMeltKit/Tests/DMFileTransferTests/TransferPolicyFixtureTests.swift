import DMFileTransfer
import Foundation
import Testing

/// Verifies `P-transfer-resume` against `Tests/Fixtures/transfer/transfer-policy.json`, shared with
/// `Apps/DeskMeltRust/crates/dm-core/src/transfer_policy.rs`.
@Suite struct TransferPolicyFixtureTests {
    private struct Fixture: Decodable {
        let conflictCases: [ConflictCase]
        let checkpointCases: [CheckpointCase]
    }

    private struct ConflictCase: Decodable {
        let name: String
        let filename: String
        let existing: [String]
        let policy: FileConflictPolicy
        let expected: String?
    }

    private struct CheckpointCase: Decodable {
        let name: String
        let transferId: UInt32
        let relativePath: String
        let totalBytes: UInt64
        let receivedBytes: UInt64
        let expectedTotalBytes: UInt64
        let expectedPartFilename: String
        let expectedCanResume: Bool
    }

    private func loadFixture() throws -> Fixture {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "Fixtures/transfer/transfer-policy.json")
        return try JSONDecoder().decode(Fixture.self, from: Data(contentsOf: url))
    }

    @Test func conflictResolutionMatchesSharedFixture() throws {
        let fixture = try loadFixture()
        #expect(fixture.conflictCases.count >= 10)
        for item in fixture.conflictCases {
            let actual = TransferPolicy.resolveConflictFilename(
                filename: item.filename,
                existing: Set(item.existing),
                policy: item.policy
            )
            #expect(actual == item.expected, "\(item.name)")
        }
    }

    @Test func checkpointResumabilityMatchesSharedFixture() throws {
        let fixture = try loadFixture()
        #expect(fixture.checkpointCases.count >= 5)
        for item in fixture.checkpointCases {
            let checkpoint = TransferCheckpoint(
                transferId: item.transferId,
                relativePath: item.relativePath,
                totalBytes: item.totalBytes,
                receivedBytes: item.receivedBytes
            )
            #expect(checkpoint.partFilename == item.expectedPartFilename, "\(item.name)")
            #expect(checkpoint.canResume(totalBytes: item.expectedTotalBytes) == item.expectedCanResume, "\(item.name)")
        }
    }
}
