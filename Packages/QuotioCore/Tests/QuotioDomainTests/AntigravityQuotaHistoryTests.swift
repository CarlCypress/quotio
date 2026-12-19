import Foundation
import XCTest
@testable import QuotioDomain

final class AntigravityQuotaHistoryTests: XCTestCase {
    private let day = Date(timeIntervalSince1970: 1_728_000_000)
    private let gemini = "antigravity-gemini-session"
    private let claude = "antigravity-claude-gpt-weekly"

    func testRecordsSeparateDailyPeaksWithoutCountingResetsAsConsumption() {
        let first = quota([metric(gemini, 20), metric(claude, 100)], at: day)
        let reset = quota([metric(gemini, 100)], at: day.addingTimeInterval(60))
        let next = quota([metric(gemini, 75)], at: day.addingTimeInterval(86_400))

        let history = AntigravityQuotaHistory()
            .recording(first, now: first.lastUpdated)
            .recording(reset, now: reset.lastUpdated)
            .recording(next, now: next.lastUpdated)

        XCTAssertEqual(history.peakUsedPercentage(for: gemini, on: day), 80)
        XCTAssertEqual(history.peakUsedPercentage(for: claude, on: day), 0)
        XCTAssertEqual(history.peakUsedPercentage(for: gemini, on: next.lastUpdated), 25)
        XCTAssertNil(history.peakUsedPercentage(for: claude, on: next.lastUpdated))
    }

    func testIgnoresInvalidMissingLegacyAndForbiddenObservations() {
        let metrics = [
            metric(gemini, -1), metric(claude, .nan),
            metric("antigravity-gemini-weekly", 101), metric("gemini-3-pro", 0)
        ]
        let history = AntigravityQuotaHistory().recording(quota(metrics, at: day), now: day)
        XCTAssertTrue(history.days.isEmpty)

        var forbidden = quota([metric(gemini, 20)], at: day)
        forbidden.isForbidden = true
        XCTAssertTrue(history.recording(forbidden, now: day).days.isEmpty)
        XCTAssertTrue(history.recording(quota([metric(gemini, 20)], at: day), now: day.addingTimeInterval(-1)).days.isEmpty)
    }

    func testKeepsOnlyThirtyUTCDateBuckets() {
        var history = AntigravityQuotaHistory()
        for offset in 0...30 {
            let date = day.addingTimeInterval(Double(offset) * 86_400)
            history = history.recording(quota([metric(gemini, 50)], at: date), now: date)
        }
        XCTAssertEqual(history.days.count, 30)
        XCTAssertNil(history.peakUsedPercentage(for: gemini, on: day))
        XCTAssertEqual(history.days.first?.date, day.addingTimeInterval(86_400))
    }

    func testHistoryRoundTripsAndOldSnapshotsDecodeWithoutHistory() throws {
        var current = quota([metric(gemini, 50)], at: day)
        current.antigravityHistory = AntigravityQuotaHistory().recording(current, now: day)
        let encoded = try JSONEncoder().encode(current)
        XCTAssertEqual(try JSONDecoder().decode(ProviderQuota.self, from: encoded), current)

        let legacy = try JSONEncoder().encode(quota([metric(gemini, 50)], at: day))
        XCTAssertNil(try JSONDecoder().decode(ProviderQuota.self, from: legacy).antigravityHistory)
    }

    private func metric(_ name: String, _ remaining: Double) -> QuotaMetric {
        QuotaMetric(name: name, percentage: remaining, resetTime: "")
    }

    private func quota(_ models: [QuotaMetric], at date: Date) -> ProviderQuota {
        ProviderQuota(models: models, lastUpdated: date)
    }
}
