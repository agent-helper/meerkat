import Darwin
import Foundation
import MeerkatKit

extension DeviceInfo {
    /// Peer pairing sends the model's readable name without requiring access
    /// to the user-assigned name in iOS Settings.
    @MainActor static var current: DeviceInfo {
        let model = DeviceModel.name(forIdentifier: modelIdentifier)
        return DeviceInfo(name: model, model: model)
    }

    /// `iPhone14,5` and the like; on the simulator, the simulated device's.
    private static var modelIdentifier: String {
        if let simulated = ProcessInfo.processInfo.environment["SIMULATOR_MODEL_IDENTIFIER"] { return simulated }
        var system = utsname()
        uname(&system)
        return withUnsafeBytes(of: system.machine) { bytes in
            String(decoding: bytes.prefix { $0 != 0 }, as: UTF8.self)
        }
    }
}
