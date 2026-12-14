import XCTest
import SwiftUI
import EmeraldRustFFI
@testable import EmeraldCore

// MARK: - §9.2 Round C-10 — AppShell tests relocated
//
// 3 classes (AppIconAssetTests, AppStateTests, SidebarTests)
// moved to Tests/Unit/AppShell/AppShellTests.swift. Tenth slice
// of the monolith split — coherent topic (app-shell trio: macOS
// icon catalog, @MainActor AppState defaults, Sidebar navigation
// taxonomy), no shared fixtures.


// MARK: - §9.2 Round C-7 — CleanupResult tests relocated
//
// 6 classes (SizeFormattingTests, FileRowItemTests,
// CategoryBadgeTests, CleanSummaryTests, CleanupResultViewTests,
// CleanupResultIntegrationTests) moved to
// Tests/Unit/CleanupResult/CleanupResultTests.swift. Seventh slice
// of the monolith split — coherent topic (cleanup-result rendering
// pipeline: byte-formatting, file-row identity, category-badge FFI
// mapping, CleanSummary success semantics, CleanupResultView
// rendering + accessibility, ScanCleanFlow/TrashBins integration),
// no shared fixtures.

// MARK: - §9.2 Round C-1 — Theme/Appearance tests relocated
//
// 7 classes (ThemeScoreColorTests, ThemeSpacingTests,
// EmeraldButtonStyleTests, AppearanceModeTests, AppStateAppearanceTests,
// ThemeSurfaceColorTests, NSAppearanceDarkModeTests) moved to
// Tests/Unit/Theme/ThemeAppearanceTests.swift. First slice of the
// 17,886-line monolith split — coherent topic, no shared fixtures.


// MARK: - §9.2 Round C-3 — SystemJunk tests relocated
//
// 7 classes (CategoryGroupTests, SystemJunkCategoryGroupingTests,
// SystemJunkSelectionTests, SystemJunkCleanupOptionsTests,
// SystemJunkScanResultTests, SystemJunkIconMappingTests,
// SystemJunkRoutingTests) moved to
// Tests/Unit/SystemJunk/SystemJunkTests.swift. Third slice of the
// monolith split — coherent topic, no shared fixtures.
// MARK: - §9.2 Round C-4 — Mail Attachments tests relocated
//
// 8 classes (MailAttachmentDataTests, MailScanResultTests,
// MailAttachmentSortingTests, MailAttachmentSelectionTests,
// MailAttachmentIconMappingTests, MailAttachmentFilenameTests,
// MailAttachmentCleanupOptionsTests, MailAttachmentsRoutingTests)
// moved to Tests/Unit/Mail/MailAttachmentsTests.swift. Fourth slice
// of the monolith split — coherent topic, no shared fixtures.
// MARK: - §9.2 Round C-5 — Trash Bins tests relocated
//
// 9 classes (TrashBinDataTests, TrashBinVolumeNameTests,
// TrashBinIconTests, TrashBinSortingTests, TrashBinSummaryTests,
// TrashBinCleanupResultTests, TrashBinsStateTests,
// TrashBinsRoutingTests, TrashBinFormattingTests) moved to
// Tests/Unit/TrashBins/TrashBinsTests.swift. Fifth slice of the
// monolith split — coherent topic, no shared fixtures.

// MARK: - §9.2 Round C-6 — Progress + Cancellation tests relocated
//
// 5 classes (ProgressTrackerTests, CancellationTokenIntegrationTests,
// FfiProgressInfoPropertyTests, CleanSummaryProgressTests,
// FlowStateProgressTests) moved to
// Tests/Unit/Progress/ProgressTests.swift. Sixth slice of the
// monolith split — coherent topic, no shared fixtures.

// (CleanupResultViewTests and CleanupResultIntegrationTests
// continued under Round C-7 above — relocated to
// Tests/Unit/CleanupResult/CleanupResultTests.swift.)



// MARK: - §9.2 Round C-8 — Malware Removal tests relocated
//
// 17 classes (MalwareRemovalFlowStateTests, FfiScanDepthTests,
// FfiThreatInfoTests, FfiProtectionResultTests,
// FfiQuarantineActionTests, FfiQuarantineResultTests,
// ThreatSelectionTests, MalwareSeverityColorTests,
// MalwareDurationFormattingTests, MalwareRemovalRoutingTests,
// MalwareRemovalViewConstructionTests,
// QuarantineResultsProcessingTests, ScanDepthDescriptionTests,
// ThreatCategoryColorTests, ThreatPathFilteringTests,
// ProtectionThemeColorTests, MalwareRemovalIntegrationTests)
// moved to Tests/Unit/Malware/MalwareRemovalTests.swift. Eighth
// slice of the monolith split — coherent topic (B3-09 Malware
// Removal feature surface), no shared fixtures.

// MARK: - §9.2 Round C-9 — ThreatRow tests relocated
//
// 9 classes (ThreatRowSeverityColorTests, ThreatRowConstructionTests,
// ThreatRowActionCallbackTests, SeverityBadgeTests,
// ThreatRowDataVariationTests, ThreatRowSelectionStateTests,
// SingleThreatActionTests, CategoryBadgeFFIMappingTests,
// ThreatRowIntegrationTests) moved to
// Tests/Unit/Malware/ThreatRowTests.swift. Ninth slice of the
// monolith split — coherent topic (B3-10 ThreatRow per-row UI
// component used inside MalwareRemovalView), no shared fixtures.

// MARK: - §9.2 Round C-11 — Privacy Screen tests relocated
//
// 15 classes (FfiBrowserDataTests, FfiBrowserEnumTests,
// FfiPrivacyCleanResultTests, PrivacyFlowStateTests,
// PrivacyMapNameToBrowserTests, BrowserIconMappingTests,
// BrowserRowPathTests, PrivacyBrowserSelectionTests,
// PrivacyConfirmationTests, PrivacyCleanResultsProcessingTests,
// PrivacySortingTests, PrivacyCleanProgressTests,
// PrivacyAccessibilitySummaryTests, PrivacyStatusDescriptionTests,
// PrivacyViewRoutingTests) moved to
// Tests/Unit/Privacy/PrivacyTests.swift. Eleventh slice of the
// monolith split — coherent topic (B3-11 Privacy/Browser cleaner
// feature surface), no shared fixtures.


// MARK: - §9.2 Round C-12 — Speed View tests relocated
//
// 18 classes (SpeedView{FlowState,ScoreColor,ScoreTierLabel,
// PriorityColor,PriorityIcon,ActionMapping,StatusDescription,
// ScoreBoundary,Routing,SelectionLogic,OptimizationResults,
// ConfirmationDialog,ThemeIntegration}Tests +
// RecommendationRowRenderingTests + Ffi{SpeedDiagnosis,
// SpeedRecommendation,OptimizationResult,SpeedAction}Tests)
// moved to Tests/Unit/Speed/SpeedViewTests.swift. Twelfth slice
// of the monolith split — coherent topic (Speed/system-tune
// feature surface), no shared fixtures.


// MARK: - §9.2 Round C-13 — Maintenance tests relocated
//
// 13 classes (MaintenanceViewFlowStateTests, MaintenanceTaskModelTests,
// MaintenanceTaskCategoryTests, MaintenanceTaskActionMappingTests,
// MaintenanceTaskAdminTests, MaintenanceTaskCategoryDistributionTests,
// MaintenanceTaskLookupTests, MaintenanceTaskSelectionTests,
// MaintenanceExecutionResultsTests, MaintenanceViewRoutingTests,
// MaintenanceConfirmationDialogTests,
// MaintenanceThemeIntegrationTests, MaintenanceTaskOrderingTests)
// moved to Tests/Unit/Maintenance/MaintenanceTests.swift.
// Thirteenth slice of the monolith split — coherent topic
// (B3-14 Maintenance feature surface), no shared fixtures.


// MARK: - §9.2 Round C-14 — Startup Items tests relocated
//
// 12 classes (StartupItemsFlowStateTests, StartupItemModelTests,
// StartupItemTypeFilterTests, StartupTypeSortPriorityTests,
// StartupItemsSidebarTests, StartupItemRowTests,
// StartupItemSortingTests, StartupItemFilterLogicTests,
// StartupItemsRoutingTests, StartupItemsThemeTests,
// StartupItemsAccessibilityTests, StartupItemsEdgeCaseTests)
// moved to Tests/Unit/Startup/StartupItemsTests.swift.
// Fourteenth slice of the monolith split — coherent topic
// (B3-15 Startup Items feature surface), no shared fixtures.


// MARK: - §9.2 Round C-15 — Uninstaller tests relocated
//
// 14 classes (UninstallerFlowStateTests, UninstallerSortOrderTests,
// FfiInstalledAppModelTests, FfiUninstallResultModelTests,
// UninstallerSortingLogicTests, UninstallerFilterLogicTests,
// UninstallerSizeClassificationTests,
// UninstallerNavigationRoutingTests, UninstallerThemeTests,
// UninstallerAccessibilityTests, UninstallerEdgeCaseTests,
// UninstallerViewRenderingTests, UninstallerConfirmDialogTests,
// UninstallerContextMenuTests) moved to
// Tests/Unit/Uninstaller/UninstallerTests.swift. Fifteenth slice
// of the monolith split — coherent topic (B3-16 Uninstaller
// feature surface), no shared fixtures.


// MARK: - §9.2 Round C-16 — AppRow / Leftovers tests relocated
//
// 11 classes (AppStoreBadgeTests, FfiAppLeftoversModelTests,
// AppRowComponentTests, AppRowIconTests, AppRowSizeColorTests,
// AppRowAccessibilityTests, AppRowPathAbbreviationTests,
// AppRowLeftoverDisplayTests, AppRowDetailSectionTests,
// AppRowEdgeCaseTests, AppRowBackgroundTests) moved to
// Tests/Unit/AppRow/AppRowTests.swift. Sixteenth slice of the
// monolith split — coherent topic (B3-17 AppRow per-row UI
// component used inside UninstallerView, plus its supporting
// AppStoreBadge + FfiAppLeftovers model), no shared fixtures.


// ═══════════════════════════════════════════════════════════════════
// MARK: - §9.2 Round C-17 — Updater tests relocated
//
// 20 classes (Updater{SourceFilter,SourceBadge,VersionComparison,
// FlowState,DurationFormat,RowState,SearchFilter,SourceCount,
// PluralSuffix,NavigationRouting,Theme,Accessibility,ContextMenu,
// EdgeCase,AppIcon,InfoCard}Tests + Ffi{UpdatableApp,
// UpdateCheckResult,BatchUpdateResult}ModelTests +
// UpdateOutcomeParsingTests) moved to
// Tests/Unit/Updater/UpdaterTests.swift. Seventeenth slice of
// the monolith split — coherent topic (B3-18 Updater feature
// surface: Homebrew / Mac App Store / Sparkle update management),
// no shared fixtures.

// MARK: - §9.2 Round C-18 — Extensions tests relocated
//
// 21 classes (Extensions{CategoryTab,CategoryTabLabel,
// CategoryFromFfi,CategoryColor,FlowState,RemoveState,
// SearchFilter,CategoryFilter,SystemUser,NavigationRouting,
// Theme,Accessibility,ContextMenu,EdgeCase,InfoCard,
// ByteFormatting,RemoveStateTracking}Tests +
// Ffi{ExtensionInfo,ExtensionsScanResult}ModelTests +
// ExtensionRowDisplayTests) moved to
// Tests/Unit/Extensions/ExtensionsTests.swift. Eighteenth slice
// of the monolith split — coherent topic (B3-19 Extensions
// feature surface: browser / system extension discovery +
// removal), no shared fixtures.

// MARK: - §9.2 Round C-19 — Space Lens tests relocated
//
// 22 classes (SpaceLens{FlowState,ViewMode,PathComponent,
// FolderName,BytesFormatter,CountFormatter,Percentage,
// TreemapLayout,WorstAspect,TreemapColors,CellVisibility,
// Model,NavigationRouting,Theme,Accessibility,EdgeCase,
// SearchFilter,BreadcrumbLogic,FolderRowDisplay,Sorting,
// DrillDownLogic,ViewInstantiation}Tests) moved to
// Tests/Unit/SpaceLens/SpaceLensTests.swift. Nineteenth slice of
// the monolith split — coherent topic (B3-20 Space Lens
// disk-usage treemap visualization feature surface), no shared
// fixtures.


// MARK: - §9.2 Round C-20 — LargeOldFiles tests relocated
//
// 10 classes (LargeOldFiles{FlowState,FilterMode,SortMode,
// Formatting,FileIcon,ViewInstantiation,FfiModel,Navigation,
// Bridge,EdgeCase}Tests) moved to
// Tests/Unit/LargeOldFiles/LargeOldFilesTests.swift. Twentieth
// slice of the monolith split — coherent topic
// (LargeOldFilesView feature surface, B3-21 implicit), no shared
// fixtures.

// ════════════════════════════════════════════════════════════════════════════════
// MARK: - §9.2 Round C-21 — Shredder tests relocated
//
// 13 classes (Shredder{FlowState,SecurityLevel,QueuedFile,
// FormatBytes,FileName,FileIcon,ViewInstantiation,Navigation,
// Bridge,FfiModel,Theme,EdgeCase}Tests) moved to
// Tests/Unit/Shredder/ShredderTests.swift. Twenty-first slice of
// the monolith split — coherent topic (B3-22 Shredder
// secure-deletion feature surface), no shared fixtures.

// ===================================================================
// MARK: - §9.2 Round C-22 — Cloud Cleanup tests relocated
//
// 13 classes (CloudCleanup{FlowState,ProviderMeta,FileTab,
// FormatBytes,FileName,FileIcon,ViewInstantiation,Navigation,
// Bridge,FfiModel,Theme,EdgeCase,FormattedBytesExtension}Tests)
// moved to Tests/Unit/CloudCleanup/CloudCleanupTests.swift.
// Twenty-second slice of the monolith split — coherent topic
// (B3-23 Cloud Cleanup feature surface: Dropbox / Google Drive /
// OneDrive / iCloud Drive cleanup), no shared fixtures.


// MARK: - §9.2 Round C-23 — Duplicates tests relocated
//
// 15 classes (Duplicates{FlowState,FormatBytes,FileName,FileIcon,
// SortOrder,ViewInstantiation,Navigation,FfiModel,BridgeMethod,
// ThemeIntegration,EdgeCase,CleanupOptions,CleanupResult,
// GroupCard,FileRow}Tests) moved to
// Tests/Unit/Duplicates/DuplicatesTests.swift. Twenty-third slice
// of the monolith split — coherent topic (B3-24 Duplicates
// feature surface: per-group duplicate display + best-file
// auto-recommendation + cleanup), no shared fixtures.


// MARK: - §9.2 Round C-24 — MenuBar / Hotkey / Popover tests relocated
//
// 28 classes covering B4-01 MenuBar core (View instantiation, VM,
// FormatBytes, Scene, QuickActionButton, Theme, EdgeCase,
// Accessibility, ShowHide), B4-13 Global Hotkey
// (GlobalHotkeyManager, KeyCode, AppDelegatePopover,
// GlobalShortcutSettings), and B4-02 Popover Layout
// (MenuBarViewModel{BatteryDetail,CpuColor,Percent,WiFiSubtitle,
// SpeedTestResult,FreeStorage}Tests, ActionablePanelTests,
// PanelActionButtonTests, OverviewRowSubtitleTests,
// PopoverLayoutB402{Theme,EdgeCase,Accessibility}Tests).
// Moved to Tests/Unit/MenuBar/MenuBarTests.swift. Twenty-fourth
// slice of the monolith split — coherent topic (menu-bar app
// surface: extension that lives outside the main window),
// no shared fixtures.

// MARK: - §9.2 Round C-25 — Enterprise Audit tests relocated
//
// 9 classes (EnterpriseAudit{Security,Formatter,ProtectionStatus,
// ErrorFeedback,TimerConfig,Version}Tests + FileIconMapperTests +
// SummaryPillTests + InfoRowTests) moved to
// Tests/Unit/EnterpriseAudit/EnterpriseAuditTests.swift.
// Twenty-fifth (final) slice of the monolith split — coherent
// topic (cross-cutting enterprise audit concerns + shared UI
// components: SettingsView URL safe-unwrap, formatter helpers,
// protection status, error feedback, timer config, version,
// FileIconMapper, SummaryPill, InfoRow), no shared fixtures.
//
// With this round the original 17,886-line monolith is fully
// drained: only the relocation marker index + imports remain.


