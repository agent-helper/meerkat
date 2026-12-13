import Foundation

/// When a session was last updated, worded as the desktop's conversation header words it.
public enum UpdatedTime {
    /// Unix milliseconds on the Host's clock, on this one's. `hostOffset` is how far the Host's clock
    /// is ahead of this one; nil while unknown.
    public static func date(hostMs: UInt64, hostOffset: TimeInterval?) -> Date {
        Date(timeIntervalSince1970: TimeInterval(hostMs) / 1000).addingTimeInterval(-(hostOffset ?? 0))
    }

    /// 刚刚, then minutes or hours ago within the day; 昨天; days ago up to 30; then the date.
    public static func text(_ updated: Date, now: Date, calendar: Calendar = .current) -> String {
        let elapsed = Int(max(0, now.timeIntervalSince(updated)))
        let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: updated),
                                           to: calendar.startOfDay(for: now)).day ?? 0
        switch days {
        case ...0 where elapsed < 60: return "刚刚"
        case ...0 where elapsed < 3600: return "\(elapsed / 60) 分钟前"
        case ...0: return "\(elapsed / 3600) 小时前"
        case 1: return "昨天"
        case 2...30: return "\(days) 天前"
        default:
            let date = calendar.dateComponents([.year, .month, .day], from: updated)
            let (year, month, day) = (date.year ?? 0, date.month ?? 0, date.day ?? 0)
            return calendar.component(.year, from: now) == year ? "\(month)月\(day)日" : "\(year)年\(month)月\(day)日"
        }
    }
}

extension CatalogSession {
    /// When the session was last updated, on this device's clock; nil when the Host gave no time.
    public func updatedDate(hostOffset: TimeInterval?) -> Date? {
        updated.map { UpdatedTime.date(hostMs: $0, hostOffset: hostOffset) }
    }
}
