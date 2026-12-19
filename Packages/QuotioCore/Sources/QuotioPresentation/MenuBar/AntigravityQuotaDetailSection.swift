import QuotioDomain
import SwiftUI

struct AntigravityQuotaDetailSection: View {
    let quota: ProviderQuota
    let email: String

    private let historyLabelWidth: CGFloat = 142
    private let cellSize: CGFloat = 13
    private let cellSpacing: CGFloat = 2
    private let days = AntigravityQuotaHistory.recentDays(endingAt: Date())

    private var models: [QuotaMetric] {
        quota.models.filter(AntigravityQuotaHistory.isSummaryMetric)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline) {
                Text("antigravity.detail.title".localized())
                    .font(.system(size: 12, weight: .semibold, design: .rounded))
                Spacer()
                Text(email)
                    .font(.system(size: 10))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }

            LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 8), count: 2), spacing: 8) {
                ForEach(models) { model in
                    quotaTile(model)
                }
            }

            Divider()

            historySection

            HStack {
                Text("antigravity.detail.observed".localized())
                    .foregroundStyle(.secondary)
                Text(quota.lastUpdated, format: .dateTime.month().day().hour().minute())
                    .foregroundStyle(.secondary)
            }
            .font(.system(size: 10))
        }
        .padding(12)
    }

    private func quotaTile(_ model: QuotaMetric) -> some View {
        let valid = AntigravityQuotaHistory.validPercentage(model.percentage)
        let remaining = valid ? model.percentage : 0
        let used = 100 - remaining
        let tint: Color = used >= 90 ? .red : used >= 70 ? .orange : .green

        return VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(model.displayName)
                    .font(.system(size: 11, weight: .medium))
                    .lineLimit(1)
                Spacer()
                Text(valid ? String(format: "%.0f%%", remaining) : "—")
                    .font(.system(size: 15, weight: .semibold, design: .monospaced))
                    .foregroundStyle(valid ? tint : .secondary)
            }
            HStack {
                Text("antigravity.detail.remaining".localized())
                Spacer()
                Text("antigravity.detail.used".localized())
                Text(valid ? String(format: "%.0f%%", used) : "—")
            }
            .font(.system(size: 10))
            .foregroundStyle(.secondary)

            GeometryReader { geometry in
                ZStack(alignment: .leading) {
                    Capsule().fill(Color.secondary.opacity(0.14))
                    if valid {
                        Capsule().fill(tint)
                            .frame(width: geometry.size.width * remaining / 100)
                    }
                }
            }
            .frame(height: 5)

            HStack(spacing: 4) {
                Image(systemName: "clock.arrow.circlepath")
                Text("antigravity.detail.reset".localized())
                if let reset = resetDate(model.resetTime) {
                    Text(reset, format: .dateTime.month().day().hour().minute())
                } else {
                    Text("—")
                }
                Spacer(minLength: 0)
            }
            .font(.system(size: 10))
            .foregroundStyle(.secondary)
        }
        .padding(9)
        .background(Color.secondary.opacity(0.07), in: RoundedRectangle(cornerRadius: 7))
        .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Color.secondary.opacity(0.14)))
    }

    private var historySection: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("antigravity.history.title".localized())
                .font(.system(size: 11, weight: .semibold, design: .rounded))

            Text("antigravity.history.explanation".localized())
                .font(.system(size: 10))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)

            HStack(spacing: 8) {
                Color.clear.frame(width: historyLabelWidth, height: 1)
                HStack {
                    if let first = days.first { Text(dayLabel(first)) }
                    Spacer()
                    if let last = days.last { Text(dayLabel(last)) }
                }
                .frame(width: CGFloat(days.count) * cellSize + CGFloat(days.count - 1) * cellSpacing)
            }
            .font(.system(size: 9))
            .foregroundStyle(.secondary)

            ForEach(models) { model in
                HStack(spacing: 8) {
                    Text(model.displayName)
                        .font(.system(size: 10))
                        .lineLimit(1)
                        .frame(width: historyLabelWidth, alignment: .leading)

                    HStack(spacing: cellSpacing) {
                        ForEach(days, id: \.self) { day in
                            historyCell(for: model, day: day)
                        }
                    }
                }
            }

            HStack(spacing: 5) {
                RoundedRectangle(cornerRadius: 2)
                    .strokeBorder(Color.secondary.opacity(0.35))
                    .frame(width: cellSize, height: cellSize)
                Text("antigravity.history.unobserved".localized())
                Spacer()
                Text("0%")
                ForEach([0.0, 25, 50, 75, 100], id: \.self) { value in
                    RoundedRectangle(cornerRadius: 2).fill(historyColor(value))
                        .frame(width: cellSize, height: cellSize)
                }
                Text("100%")
            }
            .font(.system(size: 9))
            .foregroundStyle(.secondary)
        }
    }

    private func historyCell(for model: QuotaMetric, day: Date) -> some View {
        let peak = quota.antigravityHistory?.peakUsedPercentage(for: model.name, on: day)
        let label = dayLabel(day) + " · "
            + (peak.map { String(format: "%.0f%%", $0) } ?? "antigravity.history.unobserved".localized())

        return RoundedRectangle(cornerRadius: 2)
            .fill(peak.map(historyColor) ?? Color.clear)
            .overlay {
                if peak == nil {
                    RoundedRectangle(cornerRadius: 2).strokeBorder(Color.secondary.opacity(0.35))
                }
            }
            .frame(width: cellSize, height: cellSize)
            .help(label)
            .accessibilityLabel(label)
    }

    private func historyColor(_ percent: Double) -> Color {
        .blue.opacity(0.12 + 0.88 * percent / 100)
    }

    private func dayLabel(_ date: Date) -> String {
        let formatter = DateFormatter()
        formatter.timeZone = TimeZone(secondsFromGMT: 0)
        formatter.setLocalizedDateFormatFromTemplate("MMM d")
        return formatter.string(from: date)
    }

    private func resetDate(_ value: String) -> Date? {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let date = formatter.date(from: value) { return date }
        formatter.formatOptions = [.withInternetDateTime]
        return formatter.date(from: value)
    }
}
