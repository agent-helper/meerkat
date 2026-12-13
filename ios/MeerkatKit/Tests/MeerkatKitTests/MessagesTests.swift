import Foundation
import XCTest
@testable import MeerkatKit

final class MessagesTests: XCTestCase {
    // Catalog and control requests go out typed under their id.
    func testRequestsAreTyped() throws {
        var control = Meerkat_V1_ControlRequest(); control.kind = .options(Meerkat_V1_Options())
        let request = try clientMessage(ClientMessage.request(id: "7", kind: TypedRequest(kind: .control(control))).frame()).request
        XCTAssertEqual(request.id, "7")
        XCTAssertEqual(request.kind, .control(control))
    }

    // The Host stamps each reply with its clock, so the phone can show how long a turn has run.
    func testDecodesTypedReplies() throws {
        let hostNow = Date(timeIntervalSince1970: 1_761_350_400.123)
        XCTAssertEqual(try HostMessage(frame: Frames.reply("1", .error("busy"))), .reply(id: "1", result: .error("busy"), hostNow: hostNow))
        XCTAssertEqual(try HostMessage(frame: Frames.subscribed("2")),
                       .reply(id: "2", result: .subscribed(updatesVersion: 1), hostNow: hostNow))
        // A result this app doesn't know fails only its request.
        XCTAssertEqual(try HostMessage(frame: Frames.reply("3", nil)), .reply(id: "3", result: .error("unsupported"), hostNow: hostNow))
    }

    func testHostMessagesDecodeDesktopWireFormat() throws {
        XCTAssertEqual(try HostMessage(frame: Frames.bye("remote_disabled")), .bye(reason: "remote_disabled"))
        XCTAssertEqual(try HostMessage(frame: Frames.updates("watch")), .updates(id: "watch"))
        let codes: [(String, HostErrorCode)] = [
            ("pairing_rejected", .pairingRejected), ("device_revoked", .deviceRevoked), ("auth_failed", .authFailed),
            ("unsupported", .unsupported), ("internal", .internal), ("future_code", .other("future_code")),
        ]
        for (wire, code) in codes {
            XCTAssertEqual(try HostMessage(frame: Frames.error(wire)), .error(code))
        }
    }

    func testUndecodableHostFramesThrow() throws {
        var compressed = try Meerkat_V1_Frame(serializedBytes: Frames.bye("remote_disabled"))
        compressed.compression = .deflate
        let frames: [Data] = [Frames.frame(nil), Data("not a frame".utf8), Data(#"{"type":"updates","id":"h"}"#.utf8),
                              try compressed.serializedBytes()]
        for data in frames {
            XCTAssertThrowsError(try HostMessage(frame: data))
        }
    }

    func testRetiredReadyTagIsRejectedAfterPeerAuthentication() throws {
        var frame = Meerkat_V1_Frame()
        // HostMessage tag 3 (Ready), containing host_name "h" and CONTROLLER role.
        frame.body = Data([0x1a, 0x05, 0x0a, 0x01, 0x68, 0x10, 0x01])
        XCTAssertThrowsError(try HostMessage(frame: frame.serializedBytes(), peerMobile: true))
    }

    func testMobileDecoderDoesNotMisinterpretServiceMessages() throws {
        let kinds: [Meerkat_V1_HostMessage.OneOf_Kind] = [
            .serviceWelcome(Meerkat_V1_ServiceWelcome()), .desktopReply(Meerkat_V1_DesktopReply()),
            .resourceChanges(Meerkat_V1_DesktopResourceChanges()),
            .subscriptionInvalidated(Meerkat_V1_DesktopSubscriptionInvalidated()),
        ]
        for kind in kinds {
            var message = Meerkat_V1_HostMessage(); message.kind = kind
            var frame = Meerkat_V1_Frame(); frame.body = try message.serializedData()
            XCTAssertThrowsError(try HostMessage(frame: frame.serializedData()))
        }
    }

    func testBase64URLHasNoPadding() {
        XCTAssertEqual(Data([0xfb, 0xff]).base64URLEncodedString(), "-_8")
        XCTAssertEqual(Data([0]).base64URLEncodedString(), "AA")
        XCTAssertEqual(Data(base64URLEncoded: "-_8"), Data([0xfb, 0xff]))
        XCTAssertNil(Data(base64URLEncoded: "AA=="))
        XCTAssertNil(Data(base64URLEncoded: "!!"))
    }

}
