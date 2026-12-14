import SwiftUI

struct TrashAccessView: View {
    @StateObject private var viewModel: TrashAccessViewModel

    init(viewModel: TrashAccessViewModel? = nil) {
        _viewModel = StateObject(wrappedValue: viewModel ?? .makeDefault())
    }

    var body: some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(spacing: Theme.Spacing.lg) {
                    Image(systemName: "trash.circle.fill")
                        .font(.system(size: 46, weight: .medium))
                        .foregroundStyle(Theme.cleanup)
                        .accessibilityHidden(true)

                    VStack(spacing: Theme.Spacing.xs) {
                        Text(String(localized: "trashAccess.title"))
                            .font(Theme.Font.screenTitle)
                            .foregroundStyle(Theme.textPrimary)
                        Text(String(localized: "trashAccess.intro"))
                            .font(Theme.Font.body)
                            .foregroundStyle(Theme.textSecondary)
                            .multilineTextAlignment(.center)
                            .fixedSize(horizontal: false, vertical: true)
                        Text(String(localized: "trashAccess.permissionScope"))
                            .font(Theme.Font.caption)
                            .foregroundStyle(Theme.textSecondary)
                            .multilineTextAlignment(.center)
                            .fixedSize(horizontal: false, vertical: true)
                    }

                    statusCard

                    Text(String(localized: "trashAccess.notAvailable"))
                        .font(Theme.Font.body.weight(.medium))
                        .foregroundStyle(Theme.textSecondary)
                        .multilineTextAlignment(.center)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(Theme.Spacing.md)
                        .frame(maxWidth: .infinity)
                        .background(
                            RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous)
                                .fill(Theme.surfaceSecondary)
                        )
                        .accessibilityIdentifier("trashAccess.detail")
                }
                .frame(maxWidth: 560)
                .padding(.horizontal, Theme.Spacing.xxl)
                .padding(.vertical, Theme.Spacing.xl)
                .frame(maxWidth: .infinity)
            }

            Divider()
            actionStack
                .padding(.horizontal, Theme.Spacing.xxl)
                .padding(.vertical, Theme.Spacing.md)
                .frame(maxWidth: .infinity)
                .background(Theme.surfacePrimary)
        }
        .background(Theme.surfacePrimary)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("trashAccess.workspace")
    }

    private var statusCard: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            HStack(spacing: Theme.Spacing.sm) {
                statusIcon
                Text(statusTitle)
                    .font(Theme.Font.cardTitle)
                    .foregroundStyle(Theme.textPrimary)
            }

            Text(statusDetail)
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)

            if let snapshot = viewModel.snapshot {
                Divider()
                Text(snapshot.displayPath)
                    .font(.system(size: 12, design: .monospaced))
                    .foregroundStyle(Theme.textPrimary)
                    .textSelection(.enabled)
                    .lineLimit(2)
                Text(String(
                    format: String(localized: "trashAccess.status.itemCount"),
                    snapshot.itemCount
                ))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
            }
        }
        .padding(Theme.Spacing.lg)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.lg, style: .continuous)
                .fill(Theme.surfaceSecondary)
        )
        .overlay(
            RoundedRectangle(cornerRadius: Theme.Radius.lg, style: .continuous)
                .strokeBorder(Theme.divider, lineWidth: 1)
        )
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("trashAccess.status")
    }

    @ViewBuilder
    private var statusIcon: some View {
        if viewModel.isBusy {
            ProgressView()
                .controlSize(.small)
        } else {
            Image(systemName: statusSymbol)
                .foregroundStyle(statusColor)
        }
    }

    private var actionStack: some View {
        VStack(spacing: Theme.Spacing.sm) {
            Button {
                Task { await viewModel.chooseAndCheck() }
            } label: {
                Label(String(localized: "trashAccess.action.choose"), systemImage: "folder.badge.plus")
                    .frame(maxWidth: .infinity, minHeight: 28)
            }
            .buttonStyle(.borderedProminent)
            .tint(Theme.accent)
            .disabled(viewModel.isBusy)
            .accessibilityIdentifier("trashAccess.choose")

            Button {
                Task { await viewModel.checkAccess() }
            } label: {
                Label(String(localized: "trashAccess.action.check"), systemImage: "arrow.clockwise")
                    .frame(maxWidth: .infinity, minHeight: 28)
            }
            .buttonStyle(.bordered)
            .disabled(viewModel.isBusy)
            .accessibilityIdentifier("trashAccess.check")

            Button {
                viewModel.openSettings()
            } label: {
                Label(String(localized: "trashAccess.action.settings"), systemImage: "gearshape")
                    .frame(maxWidth: .infinity, minHeight: 28)
            }
            .buttonStyle(.bordered)
            .disabled(viewModel.isBusy)
            .accessibilityIdentifier("trashAccess.settings")

            if viewModel.hasSavedAccess {
                Button(String(localized: "trashAccess.action.forget")) {
                    viewModel.forgetAccess()
                }
                .buttonStyle(.plain)
                .foregroundStyle(Theme.textSecondary)
                .disabled(viewModel.isBusy)
                .accessibilityIdentifier("trashAccess.forget")
            }
        }
        .frame(maxWidth: 360)
    }

    private var statusTitle: String {
        switch viewModel.state {
        case .idle: String(localized: "trashAccess.status.idle.title")
        case .checking: String(localized: "trashAccess.status.checking.title")
        case .selecting: String(localized: "trashAccess.status.selecting.title")
        case .readable: String(localized: "trashAccess.status.readable.title")
        case .needsSelection: String(localized: "trashAccess.status.needsSelection.title")
        case .accessFailed: String(localized: "trashAccess.status.failed.title")
        case .cancelled: String(localized: "trashAccess.status.cancelled.title")
        case .settingsOpenFailed: String(localized: "trashAccess.status.settingsFailed.title")
        }
    }

    private var statusDetail: String {
        switch viewModel.state {
        case .idle: String(localized: "trashAccess.status.idle.detail")
        case .checking: String(localized: "trashAccess.status.checking.detail")
        case .selecting: String(localized: "trashAccess.status.selecting.detail")
        case .readable: String(localized: "trashAccess.status.readable.detail")
        case .needsSelection: String(localized: "trashAccess.status.needsSelection.detail")
        case .accessFailed: String(localized: "trashAccess.status.failed.detail")
        case .cancelled: String(localized: "trashAccess.status.cancelled.detail")
        case .settingsOpenFailed: String(localized: "trashAccess.status.settingsFailed.detail")
        }
    }

    private var statusSymbol: String {
        switch viewModel.state {
        case .readable: "checkmark.circle.fill"
        case .accessFailed, .settingsOpenFailed: "exclamationmark.triangle.fill"
        case .needsSelection: "folder.badge.questionmark"
        case .cancelled: "xmark.circle"
        case .idle, .checking, .selecting: "lock.shield"
        }
    }

    private var statusColor: Color {
        switch viewModel.state {
        case .readable: Theme.success
        case .accessFailed, .settingsOpenFailed: Theme.warning
        default: Theme.cleanup
        }
    }
}
