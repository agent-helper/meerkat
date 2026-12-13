import Foundation
import XCTest
@testable import MeerkatKit

@MainActor
final class CredentialRecordTests: XCTestCase {
    private final class Memory: @unchecked Sendable {
        var values: [String: Data] = [:]
        var failWrite: String?
        var storage: CredentialRecordStorage {
            CredentialRecordStorage(read: { self.values[$0] }, write: { data, key in
                if self.failWrite == key { throw FakeFailure() }
                self.values[key] = data
            })
        }

        var transaction: CredentialRecordTransaction { .init(storage: storage) }
    }

    func testSavingUpdatedPairingConfigurationWritesOnlyTheActiveItem() throws {
        let memory = Memory()
        let transaction = memory.transaction
        var first = try signedPairingRecord("build-host", "Build Mac")
        let second = try signedPairingRecord("other-host", "Other Mac")
        try transaction.commit(.init(records: [first, second], selectedHostID: first.id))

        first.alias = "Build"
        let updated = PairingConfiguration(records: [first, second], selectedHostID: second.id)
        try transaction.commit(updated)

        XCTAssertEqual(try transaction.load(), updated)
        XCTAssertEqual(Set(memory.values.keys), ["pairing-records"])
        let bytes = try XCTUnwrap(memory.values.values.first)
        let item = try XCTUnwrap(JSONSerialization.jsonObject(with: bytes) as? [String: Any])
        XCTAssertEqual(Set(item.keys), ["records", "activeHost"])
    }

    func testInvalidCurrentItemIsPreserved() throws {
        let memory = Memory()
        let transaction = CredentialRecordTransaction(storage: memory.storage)
        let original = PairingConfiguration(records: [], selectedHostID: nil)
        let unknown = Data(#"{"version":999,"records":"W10="}"#.utf8)
        memory.values[CredentialRecordTransaction.activeAccount] = unknown
        XCTAssertThrowsError(try transaction.load())
        XCTAssertThrowsError(try transaction.commit(original))
        XCTAssertEqual(memory.values[CredentialRecordTransaction.activeAccount], unknown)
    }

    func testMissingActiveItemIgnoresObsoletePairingItems() throws {
        let memory = Memory()
        memory.values["connectivity-v2-records"] = Data(#"{"version":2,"records":"W10="}"#.utf8)
        memory.values["pairing-records-backup"] = Data([0])
        let transaction = memory.transaction
        let empty = PairingConfiguration(records: [], selectedHostID: nil)
        XCTAssertEqual(try transaction.load(), empty)

        let host = try signedPairingRecord("host", "Mac")
        let configuration = PairingConfiguration(records: [host], selectedHostID: host.id)
        try transaction.commit(configuration)
        XCTAssertEqual(try transaction.load(), configuration)
    }

    func testFailedActiveWriteKeepsCurrentSettingsAndCanBeRetried() throws {
        let memory = Memory()
        let transaction = CredentialRecordTransaction(storage: memory.storage)
        var record = try signedPairingRecord("host", "Mac")
        let original = PairingConfiguration(records: [record], selectedHostID: "host")
        try transaction.commit(original)
        record.alias = "Saved"
        let updated = PairingConfiguration(records: [record], selectedHostID: "host")
        memory.failWrite = CredentialRecordTransaction.activeAccount
        XCTAssertThrowsError(try transaction.commit(updated))
        XCTAssertEqual(try transaction.load(), original)
        memory.failWrite = nil
        try transaction.commit(updated)
        XCTAssertEqual(try transaction.load(), updated)
    }
}
