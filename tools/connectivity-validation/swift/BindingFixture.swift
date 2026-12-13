import Foundation
import CryptoKit
func decodeHex(_ text: String) -> Data {
    var bytes=[UInt8](); var i=text.startIndex
    while i<text.endIndex { let j=text.index(i,offsetBy:2);bytes.append(UInt8(text[i..<j],radix:16)!);i=j }
    return Data(bytes)
}
func verifyBindingFixture(_ raw: Data) throws -> String {
        let fixture=try JSONSerialization.jsonObject(with:raw) as! [String:String]
        let key=try P256.Signing.PublicKey(x963Representation:decodeHex(fixture["public_sec1_hex"]!))
        let signature=try P256.Signing.ECDSASignature(rawRepresentation:decodeHex(fixture["signature_p1363_hex"]!))
        guard key.isValidSignature(signature,for:decodeHex(fixture["message_hex"]!)),
              !key.isValidSignature(signature,for:decodeHex(fixture["wrong_message_hex"]!)) else { fatalError("binding signature fixture failed") }
        return "PASS P256/SHA256 Rust signature verified by CryptoKit; modified exporter rejected"
}
#if !os(iOS)
@main struct BindingFixture {
    static func main() throws {
        print(try verifyBindingFixture(Data(contentsOf:URL(fileURLWithPath:CommandLine.arguments[1]))))
    }
}
#endif
