import XCTest
@testable import MeerkatKit

final class DeviceModelTests: XCTestCase {
    func testKnownIdentifiersBecomeMarketingNames() {
        XCTAssertEqual(DeviceModel.name(forIdentifier: "iPhone14,5"), "iPhone 13")
        XCTAssertEqual(DeviceModel.name(forIdentifier: "iPhone11,8"), "iPhone XR")
        XCTAssertEqual(DeviceModel.name(forIdentifier: "iPhone12,8"), "iPhone SE (2nd generation)")
        XCTAssertEqual(DeviceModel.name(forIdentifier: "iPhone17,2"), "iPhone 16 Pro Max")
        XCTAssertEqual(DeviceModel.name(forIdentifier: "iPhone18,4"), "iPhone Air")
        XCTAssertEqual(DeviceModel.name(forIdentifier: "iPhone18,5"), "iPhone 17e")
    }

    func testUnknownIdentifierIsKeptAsIs() {
        XCTAssertEqual(DeviceModel.name(forIdentifier: "iPhone99,1"), "iPhone99,1")
        XCTAssertEqual(DeviceModel.name(forIdentifier: "arm64"), "arm64")
    }
}
