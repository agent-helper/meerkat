import Foundation
import Testing
import MeerkatIroh

struct MultiRelayTests {
    @Test func packagedStaticABIPreservesExplicitRelaySetAndLegacyConstructor() throws {
        let id = try SecretKey.fromBytes(bytes: Data(repeating: 63, count: 32)).public()
        let relays = ["https://relay-one.example:443/", "https://relay-two.example:8443/",
                      "https://relay-three.example:9443/"]
        let addresses = ["127.0.0.1:4321", "[::1]:4322"]
        let address = try EndpointAddr.fromParts(id: id, relayUrls: relays, addresses: addresses)
        #expect(address.id() == id)
        #expect(address.relayUrls() == relays)
        #expect(address.relayUrl() == relays.first)
        #expect(address.directAddresses() == addresses)
        let legacy = EndpointAddr(id: id, relayUrl: relays[0], addresses: addresses)
        #expect(legacy.relayUrl() == relays[0])
        #expect(legacy.relayUrls() == [relays[0]])
        let direct = try EndpointAddr.fromParts(id: id, relayUrls: [], addresses: addresses)
        #expect(direct.relayUrl() == nil)
        #expect(direct.relayUrls().isEmpty)
    }

    @Test func packagedStaticABIRejectsMalformedRelayAnywhereInList() throws {
        let id = try SecretKey.fromBytes(bytes: Data(repeating: 63, count: 32)).public()
        for relays in [["not a URL", "https://relay-two.example/"],
                       ["https://relay-one.example/", "not a URL"]] {
            #expect(throws: IrohError.self) {
                try EndpointAddr.fromParts(id: id, relayUrls: relays, addresses: [])
            }
        }
    }
}
