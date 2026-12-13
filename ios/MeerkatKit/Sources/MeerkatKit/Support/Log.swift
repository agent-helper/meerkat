import Foundation
import os

public enum Log {
    public static let subsystem = Bundle.main.bundleIdentifier ?? "com.agent-meerkat.meerkat"

    public static let app = Logger(subsystem: subsystem, category: "app")
    public static let connection = Logger(subsystem: subsystem, category: "connection")
    public static let pairing = Logger(subsystem: subsystem, category: "pairing")
}
