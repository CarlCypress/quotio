import Foundation

/// Local observations of quota occupancy, not token counts or cumulative usage.
public struct AntigravityQuotaHistory: Codable, Equatable, Sendable {
    public struct Day: Codable, Equatable, Sendable {
        public let date: Date
        public var peakUsedPercentages: [String: Double]
    }

    public static let retentionDays = 30
    public private(set) var days: [Day] = []

    public init() {}

    public static func isSummaryMetric(_ metric: QuotaMetric) -> Bool {
        metric.name.hasPrefix("antigravity-")
    }

    public static func validPercentage(_ value: Double) -> Bool {
        value.isFinite && (0...100).contains(value)
    }

    /// Use UTC day boundaries so a device time-zone change cannot relabel old observations.
    public static func utcDay(_ date: Date) -> Date {
        Date(timeIntervalSince1970: floor(date.timeIntervalSince1970 / 86_400) * 86_400)
    }

    public static func recentDays(endingAt date: Date) -> [Date] {
        let end = utcDay(date)
        return (0..<retentionDays).reversed().map {
            end.addingTimeInterval(-Double($0) * 86_400)
        }
    }

    /// Keep the highest observed occupancy per group per day, even if the
    /// provider resets a quota window later that day. Unobserved groups stay absent.
    public func recording(_ quota: ProviderQuota, now: Date) -> Self {
        let window = Self.recentDays(endingAt: now)
        let retained = Set(window)
        var history = Self()
        history.days = days.filter { retained.contains($0.date) }

        let day = Self.utcDay(quota.lastUpdated)
        guard !quota.isForbidden, quota.lastUpdated <= now, retained.contains(day) else {
            return history
        }

        var observed: [String: Double] = [:]
        for metric in quota.models where Self.isSummaryMetric(metric)
            && Self.validPercentage(metric.percentage) {
            observed[metric.name] = max(observed[metric.name] ?? 0, metric.usedPercentage)
        }
        guard !observed.isEmpty else { return history }

        if let index = history.days.firstIndex(where: { $0.date == day }) {
            history.days[index].peakUsedPercentages.merge(observed, uniquingKeysWith: max)
        } else {
            history.days.append(Day(date: day, peakUsedPercentages: observed))
        }
        history.days.sort { $0.date < $1.date }
        return history
    }

    public func peakUsedPercentage(for group: String, on day: Date) -> Double? {
        guard let value = days.first(where: { $0.date == Self.utcDay(day) })?
            .peakUsedPercentages[group], Self.validPercentage(value) else { return nil }
        return value
    }
}
