import XCTest
@testable import MeerkatKit

/// What a paired computer is called on this phone: its own reported name, or an alias
/// given here that is never sent to it; and how the phone reached it.
@MainActor
final class HostAliasTests: XCTestCase {
    func testAliasAndRouteRoundTripWithCurrentPeerRecord() throws {
        let record = try signedPairingRecord("ALIAS-HOST", "Mac")
        for route in [HostRoute.direct(address: "10.0.0.5"), .relay(host: "relay.example.com")] {
            var named = record
            named.alias = "构建机"
            named.lastRoute = route
            XCTAssertEqual(try PairingRecord.decodeStored(JSONEncoder().encode([named])), [named])
            XCTAssertEqual(named.displayName, "构建机")
        }
    }

    func testAnUnknownDisplayRouteDoesNotLoseThePairing() throws {
        var record = try signedPairingRecord("ALIAS-HOST", "Mac")
        record.lastRoute = nil
        let encoded = try JSONEncoder().encode([record])
        var records = try XCTUnwrap(JSONSerialization.jsonObject(with: encoded) as? [[String: Any]])
        records[0]["lastRoute"] = ["unknownToThisVersion": [:]]
        XCTAssertEqual(try PairingRecord.decodeStored(JSONSerialization.data(withJSONObject: records)), [record])
    }

    func testAnAliasIsTrimmedBoundedAndBlankIsNone() {
        XCTAssertEqual(PairingRecord.alias("  构建机 \n"), "构建机")
        XCTAssertNil(PairingRecord.alias("   "))
        XCTAssertNil(PairingRecord.alias(nil))
        let long = String(repeating: "名", count: PairingRecord.maxAliasLength + 5)
        XCTAssertEqual(PairingRecord.alias(long)?.count, PairingRecord.maxAliasLength)
    }

    func testTheReportedNameAndTheAddressReachedAreKeptAndAnAliasShowsInstead() async throws {
        let (c, store, connector) = try ConnectionControllerReconnectTests().fixture()
        connector.hostName = "ip-172-31-8-14"; connector.path = .direct("172.31.8.14")
        c.activate(); await eventually { c.phase == .connected(hostName: "ip-172-31-8-14") }
        let id = try XCTUnwrap(c.activeHostID)
        try c.renameHost(id: id, alias: " 构建机 ")
        XCTAssertEqual(c.phase, .connected(hostName: "构建机"))
        XCTAssertEqual(store.records[0].hostName, "ip-172-31-8-14")
        XCTAssertEqual(store.records[0].lastRoute, .direct(address: "172.31.8.14"))
        XCTAssertEqual(connector.requests[0].device.name, "Phone", "alias never goes to the Host")
        connector.hostName = "build-02"; connector.path = .direct("192.168.1.5")
        c.updateDeviceInfo(DeviceInfo(name: "测试用 iPhone", model: "iPhone 13"))
        await eventually { connector.requests.count == 2 && store.records[0].hostName == "build-02" }
        XCTAssertEqual(c.phase, .connected(hostName: "构建机"))
        XCTAssertEqual(store.records[0].lastRoute, .direct(address: "192.168.1.5"))
        XCTAssertEqual(connector.requests.last?.device.name, "测试用 iPhone")
        try c.renameHost(id: id, alias: "")
        XCTAssertEqual(c.phase, .connected(hostName: "build-02")); XCTAssertNil(store.records[0].alias)
        c.deactivate()
    }

    func testPairingTheSameComputerAgainKeepsItsAlias() async throws {
        let (c, store, _) = try ConnectionControllerReconnectTests().fixture()
        let id = try XCTUnwrap(c.activeHostID)
        try c.renameHost(id: id, alias: "构建机")
        c.pair(with: try PeerControllerTests().link().code)
        await eventually { c.phase == .connected(hostName: "构建机") }
        XCTAssertEqual(store.records[0].alias, "构建机")
        XCTAssertEqual(store.records[0].deviceID, "device"); c.deactivate()
    }

    func testRenamingAComputerNotShownLeavesThePhaseAlone() async throws {
        let (c, store, _) = try ConnectionControllerReconnectTests().fixture()
        try c.renameHost(id: "other", alias: "构建机")
        XCTAssertEqual(c.phase, .connecting(hostName: "Mac"))
        XCTAssertNil(store.records.first?.alias)
    }
}
