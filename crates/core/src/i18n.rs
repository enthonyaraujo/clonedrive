use serde::{Deserialize, Serialize};
use std::fmt;

/// Supported user-interface languages (`en` and `pt-BR`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Language {
    /// English (default).
    #[default]
    #[serde(rename = "en")]
    En,
    /// Brazilian Portuguese.
    #[serde(rename = "pt-BR")]
    PtBr,
}

impl Language {
    /// Returns the BCP-47 language tag.
    pub const fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::PtBr => "pt-BR",
        }
    }

    /// Returns the human-readable native name of the language.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::PtBr => "Português (Brasil)",
        }
    }

    /// Parses a language tag (case-insensitive, accepts `pt`, `pt-BR`, `pt_BR`, `en`, `en-US`).
    pub fn parse_tag(tag: &str) -> Option<Self> {
        let normalized = tag.trim().to_ascii_lowercase();
        if normalized == "en" || normalized.starts_with("en-") || normalized.starts_with("en_") {
            Some(Self::En)
        } else if normalized == "pt"
            || normalized.starts_with("pt-")
            || normalized.starts_with("pt_")
        {
            Some(Self::PtBr)
        } else {
            None
        }
    }

    /// Detects the best matching language from `LC_ALL` / `LANG`, falling back to English.
    pub fn detect_from_env() -> Self {
        for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(val) = std::env::var(var)
                && let Some(lang) = Self::parse_tag(&val)
            {
                return lang;
            }
        }
        Self::En
    }
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

/// Strongly typed localization keys shared by GUI and CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextKey {
    AppTitle,
    AppSubtitle,
    // Navigation (10 views)
    NavOverview,
    NavMyFiles,
    NavShared,
    NavRecents,
    NavStarred,
    NavTrash,
    NavTransfers,
    NavSync,
    TransferCancelled,
    TransferComplete,
    TransferActive,
    TransferFailed,
    TransferPaused,
    FolderKind,
    FileShortcut,
    SortAscending,
    SortDescending,
    LocalStorage,
    FolderRules,
    FileSearch,
    SyncAttention,
    NavAccounts,
    NavAccountsSettings,
    NavSettings,
    // Daemon status & actions
    DaemonConnected,
    DaemonDisconnected,
    DaemonPaused,
    DaemonRunning,
    ActionRefresh,
    ActionPauseSync,
    ActionResumeSync,
    ActionRetryConnection,
    // Status badges
    BadgeSynced,
    BadgeSyncing,
    BadgeOfflinePinned,
    BadgeConflict,
    BadgeError,
    BadgePaused,
    // Settings & Theme
    SettingsAppearance,
    SettingsLanguage,
    SettingsDesignGallery,
    SettingsDiagnostics,
    ThemeAuto,
    ThemeLight,
    ThemeDark,
    // Honest stage placeholders
    StageScheduledTitle,
    Stage02Notice,
    Stage03Notice,
    Stage04Notice,
    Stage05Notice,
    // Overview & metrics
    OverviewDaemonCard,
    OverviewArchitectureCard,
    OverviewReactiveCard,
    MetricRepaintCount,
    MetricStartupMs,
    MetricAccountsLinked,
    MetricDaemonVersion,
    KeyboardShortcutsHint,
    // Accounts & User-Supplied OAuth (BYOC / Personal Mode)
    AccountsLinkedTitle,
    AccountsEmptyHint,
    FilesLoading,
    SyncAdvanced,
    SyncDriveId,
    SyncPathHint,
    SyncChooseFolders,
    SyncFoldersCount,
    SyncManageFolders,
    SyncTracked,
    WelcomeTitle,
    WelcomeIntro,
    CloudGuide,
    CloudProject,
    CloudAudience,
    CloudScopes,
    CloudOpen,
    CloudOpenFailed,
    ClientIdInvalid,
    SecretRequired,
    ServiceWaiting,
    ServiceHelp,
    CopyCommand,
    ServiceError,
    QuotaLoading,
    QuotaError,
    AuthDenied,
    AuthKeyring,
    AuthFailed,
    AuthTimeout,
    LimitInvalid,
    AccountsWizardTitle,
    AccountsConnectSubtitle,
    AccountsModePersonal,
    AccountsModeByoc,
    AccountsTestingCaveat,
    Paste,
    AccountsClientIdLabel,
    AccountsClientSecretLabel,
    AccountsSignInButton,
    AccountsSigningIn,
    AccountsRemoveButton,
    AccountsRemoveTitle,
    AccountsRemoveHint,
    AccountsRemoving,
    AccountsRemoved,
    AccountsRemoveFailed,
    AccountsPurgeWarning,
    AccountsConfirmRemove,
    AccountsCancelButton,
    AccountsRevokeRemote,
    AccountsPurgeLocal,
    AccountsStatusAuthenticated,
    AccountsStatusReauthRequired,
    AccountsStatusSignedOut,
    AccountsNoTokensNotice,
    // Cloud File Manager & Storage Quota (Stage 03)
    QuotaCardTitle,
    QuotaUnlimited,
    QuotaNoAccount,
    FilesAccountLabel,
    FilesSharedDriveLabel,
    FilesMyDriveRoot,
    FilesSearchPlaceholder,
    SearchLocalCompact,
    FilesDetails,
    ThemeTitle,
    LinuxTab,
    ShortcutMenu,
    FilesSearchLocal,
    FilesSearchRemote,
    FilesViewList,
    FilesViewGrid,
    FilesSortName,
    FilesSortModified,
    FilesSortSize,
    FilesSortType,
    FilesNewFolder,
    UploadComplete,
    ChooseUpload,
    UploadPickerUnavailable,
    UploadPickerInvalid,
    FilesUpload,
    FilesDownload,
    FilesRename,
    FilesMove,
    FilesCopy,
    FilesStar,
    FilesUnstar,
    FilesTrash,
    FilesRestore,
    FilesDeletePermanent,
    FilesConfirmPermanentDelete,
    FilesOpenBrowser,
    FilesExportWorkspace,
    FilesProperties,
    FilesRevisions,
    FilesTechnical,
    FilesRevision,
    FilesNoRevisions,
    FilesAllowEdit,
    FilesAllowShare,
    FilesAllowed,
    FilesAccessReadOnly,
    FilesSharedUser,
    FilesSharedPublic,
    FilesReader,
    FilesCommenter,
    FilesWriter,
    FilesGrantAccess,
    FilesRemoveAccess,
    FilesExpansive,
    FilesNoSharing,
    FilesTargetFolder,
    FilesDestination,
    FilesSourcePath,
    FilesFlagWarning,
    FilesDismiss,
    FilesSharing,
    FilesNoAccountHint,
    FilesEmptyFolder,
    FilesShortcutsHint,
    FilesAbuseConsentTitle,
    FilesAbuseConsentConfirm,
    FilesBrowserFallbackNotice,
    // Stage 04 Transfers view
    TransfersTabActive,
    TransfersTabQueued,
    TransfersTabCompleted,
    TransfersTabFailed,
    TransfersPauseAll,
    TransfersResumeAll,
    TransfersPause,
    TransfersResume,
    TransfersCancel,
    TransfersAggregateProgress,
    TransfersCurrentSpeed,
    TransfersBandwidthTitle,
    TransfersUploadLimit,
    TransfersDownloadLimit,
    TransfersApplyLimits,
    TransfersUnlimitedHint,
    TransfersEmpty,
    TransfersNetworkOffline,
    TransfersDirectionUpload,
    TransfersDirectionDownload,
    TransfersDirectionExport,
    // Stage 05 Sync & Conflicts view
    SyncRootsTitle,
    SyncAddRootTitle,
    SyncLocalPathLabel,
    SyncRemoteFolderLabel,
    SyncModeMirror,
    SyncModeSelective,
    SyncSelectiveSubtreesLabel,
    SyncExcludeRulesLabel,
    SyncAddRootButton,
    SyncSaveConfigButton,
    SyncRemoveRootButton,
    SyncOneFile,
    SyncManyFiles,
    SyncDescription,
    ActiveFolders,
    PausedFolders,
    NewItem,
    MoreOptions,
    FilesAndFolders,
    ClearSelection,
    OneSelected,
    AddFolder,
    LinkedFolders,
    TransferReview,
    TransferIssuesCompact,
    FoldersShort,
    OtherSortFields,
    FolderActive,
    SyncAutomatic,
    SyncOverlappingFolder,
    SyncPauseAllButton,
    SyncResumeAllButton,
    SyncEmptyRoots,
    SyncConflictsTitle,
    SyncNoConflicts,
    SyncConflictOriginal,
    SyncConflictCopy,
    SyncConflictKeepBoth,
    SyncConflictKeepLocal,
    SyncConflictKeepRemote,
    SyncMassDeleteTitle,
    SyncMassDeleteWarning,
    SyncMassDeleteCheckbox,
    SyncMassDeleteCancelSafe,
    SyncMassDeleteConfirmAction,
    // Stage 06 Bounded Cache & Offline Pinning
    FilesPinOffline,
    FilesUnpinOffline,
    CacheUsageTitle,
    CacheMaxCapLabel,
    CachePinnedUsageLabel,
    CacheFreeDiskLabel,
    CacheEvictNowButton,
    OfflinePinnedListTitle,
    OfflineEmptyHint,
    OfflineRefreshPinnedButton,
    // Stage 07 FUSE3 Virtual Drive
    FuseSectionTitle,
    FuseMountButton,
    FuseUnmountButton,
    FuseMountedBadge,
    FuseUnmountedBadge,
    // Stage 08 Linux Desktop Integration
    DesktopSectionTitle,
    DesktopAutostartToggle,
    DesktopNotificationsToggle,
    DesktopTrayToggle,
}

/// All localization keys (used to verify complete EN / PT-BR translation coverage).
pub const ALL_TEXT_KEYS: &[TextKey] = &[
    TextKey::AppTitle,
    TextKey::AppSubtitle,
    TextKey::NavOverview,
    TextKey::NavMyFiles,
    TextKey::NavShared,
    TextKey::NavRecents,
    TextKey::NavStarred,
    TextKey::NavTrash,
    TextKey::NavTransfers,
    TextKey::NavSync,
    TextKey::TransferCancelled,
    TextKey::TransferComplete,
    TextKey::TransferActive,
    TextKey::TransferFailed,
    TextKey::TransferPaused,
    TextKey::FolderKind,
    TextKey::FileShortcut,
    TextKey::SortAscending,
    TextKey::SortDescending,
    TextKey::LocalStorage,
    TextKey::FolderRules,
    TextKey::FileSearch,
    TextKey::SyncAttention,
    TextKey::NavAccounts,
    TextKey::NavAccountsSettings,
    TextKey::NavSettings,
    TextKey::DaemonConnected,
    TextKey::DaemonDisconnected,
    TextKey::DaemonPaused,
    TextKey::DaemonRunning,
    TextKey::ActionRefresh,
    TextKey::ActionPauseSync,
    TextKey::ActionResumeSync,
    TextKey::ActionRetryConnection,
    TextKey::BadgeSynced,
    TextKey::BadgeSyncing,
    TextKey::BadgeOfflinePinned,
    TextKey::BadgeConflict,
    TextKey::BadgeError,
    TextKey::BadgePaused,
    TextKey::SettingsAppearance,
    TextKey::SettingsLanguage,
    TextKey::SettingsDesignGallery,
    TextKey::SettingsDiagnostics,
    TextKey::ThemeAuto,
    TextKey::ThemeLight,
    TextKey::ThemeDark,
    TextKey::StageScheduledTitle,
    TextKey::Stage02Notice,
    TextKey::Stage03Notice,
    TextKey::Stage04Notice,
    TextKey::Stage05Notice,
    TextKey::OverviewDaemonCard,
    TextKey::OverviewArchitectureCard,
    TextKey::OverviewReactiveCard,
    TextKey::MetricRepaintCount,
    TextKey::MetricStartupMs,
    TextKey::MetricAccountsLinked,
    TextKey::MetricDaemonVersion,
    TextKey::KeyboardShortcutsHint,
    TextKey::AccountsLinkedTitle,
    TextKey::AccountsEmptyHint,
    TextKey::FilesLoading,
    TextKey::SyncAdvanced,
    TextKey::SyncDriveId,
    TextKey::SyncPathHint,
    TextKey::SyncChooseFolders,
    TextKey::SyncFoldersCount,
    TextKey::SyncManageFolders,
    TextKey::SyncTracked,
    TextKey::WelcomeTitle,
    TextKey::WelcomeIntro,
    TextKey::CloudGuide,
    TextKey::CloudProject,
    TextKey::CloudAudience,
    TextKey::CloudScopes,
    TextKey::CloudOpen,
    TextKey::CloudOpenFailed,
    TextKey::ClientIdInvalid,
    TextKey::SecretRequired,
    TextKey::ServiceWaiting,
    TextKey::ServiceHelp,
    TextKey::CopyCommand,
    TextKey::ServiceError,
    TextKey::QuotaLoading,
    TextKey::QuotaError,
    TextKey::AuthDenied,
    TextKey::AuthKeyring,
    TextKey::AuthFailed,
    TextKey::AuthTimeout,
    TextKey::LimitInvalid,
    TextKey::AccountsWizardTitle,
    TextKey::AccountsConnectSubtitle,
    TextKey::AccountsModePersonal,
    TextKey::AccountsModeByoc,
    TextKey::AccountsTestingCaveat,
    TextKey::Paste,
    TextKey::AccountsClientIdLabel,
    TextKey::AccountsClientSecretLabel,
    TextKey::AccountsSignInButton,
    TextKey::AccountsSigningIn,
    TextKey::AccountsRemoveButton,
    TextKey::AccountsRemoveTitle,
    TextKey::AccountsRemoveHint,
    TextKey::AccountsRemoving,
    TextKey::AccountsRemoved,
    TextKey::AccountsRemoveFailed,
    TextKey::AccountsPurgeWarning,
    TextKey::AccountsConfirmRemove,
    TextKey::AccountsCancelButton,
    TextKey::AccountsRevokeRemote,
    TextKey::AccountsPurgeLocal,
    TextKey::AccountsStatusAuthenticated,
    TextKey::AccountsStatusReauthRequired,
    TextKey::AccountsStatusSignedOut,
    TextKey::AccountsNoTokensNotice,
    TextKey::QuotaCardTitle,
    TextKey::QuotaUnlimited,
    TextKey::QuotaNoAccount,
    TextKey::FilesAccountLabel,
    TextKey::FilesSharedDriveLabel,
    TextKey::FilesMyDriveRoot,
    TextKey::FilesSearchPlaceholder,
    TextKey::SearchLocalCompact,
    TextKey::FilesDetails,
    TextKey::ThemeTitle,
    TextKey::LinuxTab,
    TextKey::ShortcutMenu,
    TextKey::FilesSearchLocal,
    TextKey::FilesSearchRemote,
    TextKey::FilesViewList,
    TextKey::FilesViewGrid,
    TextKey::FilesSortName,
    TextKey::FilesSortModified,
    TextKey::FilesSortSize,
    TextKey::FilesSortType,
    TextKey::FilesNewFolder,
    TextKey::UploadComplete,
    TextKey::ChooseUpload,
    TextKey::UploadPickerUnavailable,
    TextKey::UploadPickerInvalid,
    TextKey::FilesUpload,
    TextKey::FilesDownload,
    TextKey::FilesRename,
    TextKey::FilesMove,
    TextKey::FilesCopy,
    TextKey::FilesStar,
    TextKey::FilesUnstar,
    TextKey::FilesTrash,
    TextKey::FilesRestore,
    TextKey::FilesDeletePermanent,
    TextKey::FilesConfirmPermanentDelete,
    TextKey::FilesOpenBrowser,
    TextKey::FilesExportWorkspace,
    TextKey::FilesProperties,
    TextKey::FilesRevisions,
    TextKey::FilesTechnical,
    TextKey::FilesRevision,
    TextKey::FilesNoRevisions,
    TextKey::FilesAllowEdit,
    TextKey::FilesAllowShare,
    TextKey::FilesAllowed,
    TextKey::FilesAccessReadOnly,
    TextKey::FilesSharedUser,
    TextKey::FilesSharedPublic,
    TextKey::FilesReader,
    TextKey::FilesCommenter,
    TextKey::FilesWriter,
    TextKey::FilesGrantAccess,
    TextKey::FilesRemoveAccess,
    TextKey::FilesExpansive,
    TextKey::FilesNoSharing,
    TextKey::FilesTargetFolder,
    TextKey::FilesDestination,
    TextKey::FilesSourcePath,
    TextKey::FilesFlagWarning,
    TextKey::FilesDismiss,
    TextKey::FilesSharing,
    TextKey::FilesNoAccountHint,
    TextKey::FilesEmptyFolder,
    TextKey::FilesShortcutsHint,
    TextKey::FilesAbuseConsentTitle,
    TextKey::FilesAbuseConsentConfirm,
    TextKey::FilesBrowserFallbackNotice,
    TextKey::TransfersTabActive,
    TextKey::TransfersTabQueued,
    TextKey::TransfersTabCompleted,
    TextKey::TransfersTabFailed,
    TextKey::TransfersPauseAll,
    TextKey::TransfersResumeAll,
    TextKey::TransfersPause,
    TextKey::TransfersResume,
    TextKey::TransfersCancel,
    TextKey::TransfersAggregateProgress,
    TextKey::TransfersCurrentSpeed,
    TextKey::TransfersBandwidthTitle,
    TextKey::TransfersUploadLimit,
    TextKey::TransfersDownloadLimit,
    TextKey::TransfersApplyLimits,
    TextKey::TransfersUnlimitedHint,
    TextKey::TransfersEmpty,
    TextKey::TransfersNetworkOffline,
    TextKey::TransfersDirectionUpload,
    TextKey::TransfersDirectionDownload,
    TextKey::TransfersDirectionExport,
    TextKey::SyncRootsTitle,
    TextKey::SyncAddRootTitle,
    TextKey::SyncLocalPathLabel,
    TextKey::SyncRemoteFolderLabel,
    TextKey::SyncModeMirror,
    TextKey::SyncModeSelective,
    TextKey::SyncSelectiveSubtreesLabel,
    TextKey::SyncExcludeRulesLabel,
    TextKey::SyncAddRootButton,
    TextKey::SyncSaveConfigButton,
    TextKey::SyncRemoveRootButton,
    TextKey::SyncOneFile,
    TextKey::SyncManyFiles,
    TextKey::SyncDescription,
    TextKey::ActiveFolders,
    TextKey::PausedFolders,
    TextKey::NewItem,
    TextKey::MoreOptions,
    TextKey::FilesAndFolders,
    TextKey::ClearSelection,
    TextKey::OneSelected,
    TextKey::AddFolder,
    TextKey::LinkedFolders,
    TextKey::TransferReview,
    TextKey::TransferIssuesCompact,
    TextKey::FoldersShort,
    TextKey::OtherSortFields,
    TextKey::FolderActive,
    TextKey::SyncAutomatic,
    TextKey::SyncOverlappingFolder,
    TextKey::SyncPauseAllButton,
    TextKey::SyncResumeAllButton,
    TextKey::SyncEmptyRoots,
    TextKey::SyncConflictsTitle,
    TextKey::SyncNoConflicts,
    TextKey::SyncConflictOriginal,
    TextKey::SyncConflictCopy,
    TextKey::SyncConflictKeepBoth,
    TextKey::SyncConflictKeepLocal,
    TextKey::SyncConflictKeepRemote,
    TextKey::SyncMassDeleteTitle,
    TextKey::SyncMassDeleteWarning,
    TextKey::SyncMassDeleteCheckbox,
    TextKey::SyncMassDeleteCancelSafe,
    TextKey::SyncMassDeleteConfirmAction,
    TextKey::FilesPinOffline,
    TextKey::FilesUnpinOffline,
    TextKey::CacheUsageTitle,
    TextKey::CacheMaxCapLabel,
    TextKey::CachePinnedUsageLabel,
    TextKey::CacheFreeDiskLabel,
    TextKey::CacheEvictNowButton,
    TextKey::OfflinePinnedListTitle,
    TextKey::OfflineEmptyHint,
    TextKey::OfflineRefreshPinnedButton,
    TextKey::FuseSectionTitle,
    TextKey::FuseMountButton,
    TextKey::FuseUnmountButton,
    TextKey::FuseMountedBadge,
    TextKey::FuseUnmountedBadge,
    TextKey::DesktopSectionTitle,
    TextKey::DesktopAutostartToggle,
    TextKey::DesktopNotificationsToggle,
    TextKey::DesktopTrayToggle,
];

/// Translates `key` into the requested `Language`.
pub const fn t(lang: Language, key: TextKey) -> &'static str {
    match lang {
        Language::En => translate_en(key),
        Language::PtBr => translate_pt_br(key),
    }
}

#[allow(clippy::too_many_lines, clippy::match_same_arms)]
const fn translate_en(key: TextKey) -> &'static str {
    match key {
        TextKey::AppTitle => "CloneDrive",
        TextKey::AppSubtitle => "Native Linux Drive Client",
        TextKey::NavOverview => "Overview",
        TextKey::NavMyFiles => "My Drive",
        TextKey::NavShared => "Shared",
        TextKey::NavRecents => "Recents",
        TextKey::NavStarred => "Starred",
        TextKey::NavTrash => "Trash",
        TextKey::NavTransfers => "Transfers",
        TextKey::NavSync => "Sync",
        TextKey::TransferCancelled => "Cancelled",
        TextKey::TransferComplete => "Completed",
        TextKey::TransferActive => "In progress",
        TextKey::TransferFailed => "Failed",
        TextKey::TransferPaused => "Paused",
        TextKey::FolderKind => "Folder",
        TextKey::FileShortcut => "Shortcut",
        TextKey::SortAscending => "Ascending",
        TextKey::SortDescending => "Descending",
        TextKey::LocalStorage => "Storage",
        TextKey::FolderRules => "Folder settings",
        TextKey::FileSearch => "Search",
        TextKey::SyncAttention => "Review sync",
        TextKey::NavAccounts => "Accounts",
        TextKey::NavAccountsSettings => "Accounts & Settings",
        TextKey::NavSettings => "Settings",
        TextKey::DaemonConnected => "Connected",
        TextKey::DaemonDisconnected => "Disconnected",
        TextKey::DaemonPaused | TextKey::BadgePaused => "Paused",
        TextKey::DaemonRunning => "Active",
        TextKey::ActionRefresh => "Refresh",
        TextKey::ActionPauseSync => "Pause service",
        TextKey::ActionResumeSync => "Resume service",
        TextKey::ActionRetryConnection => "Reconnect",
        TextKey::BadgeSynced => "Synced",
        TextKey::BadgeSyncing => "Syncing",
        TextKey::BadgeOfflinePinned => "Offline Pinned",
        TextKey::BadgeConflict => "Conflict",
        TextKey::BadgeError => "Error",
        TextKey::SettingsAppearance => "Appearance",
        TextKey::SettingsLanguage => "Language",
        TextKey::SettingsDesignGallery => "Design System Gallery",
        TextKey::SettingsDiagnostics => "Runtime Diagnostics",
        TextKey::ThemeAuto => "System (Auto)",
        TextKey::ThemeLight => "Light",
        TextKey::ThemeDark => "Dark",
        TextKey::StageScheduledTitle => "Scheduled Capability",
        TextKey::Stage02Notice => {
            "OAuth 2.0 + PKCE login, BYOC/Personal mode setup, and Secret Service (oo7) isolation are scheduled for Stage 02."
        }
        TextKey::Stage03Notice => {
            "Cloud file browsing, search, permissions, Workspace export, and Drive API v3 operations are scheduled for Stage 03."
        }
        TextKey::Stage04Notice => {
            "Persistent resumable uploads/downloads, chunk recovery, and bandwidth throttling are scheduled for Stage 04."
        }
        TextKey::Stage05Notice => {
            "ID-anchored 3-way bidirectional sync, conflict resolution, and FUSE3 virtual mounts are scheduled for Stages 05–07."
        }
        TextKey::OverviewDaemonCard => "Background service",
        TextKey::OverviewArchitectureCard => "System Boundaries",
        TextKey::OverviewReactiveCard => "Reactive Render Telemetry",
        TextKey::MetricRepaintCount => "Frames Painted",
        TextKey::MetricStartupMs => "Cold Startup",
        TextKey::MetricAccountsLinked => "Linked Accounts",
        TextKey::MetricDaemonVersion => "Daemon Version",
        TextKey::KeyboardShortcutsHint => {
            "Shortcuts: Ctrl+1..0 views · F5 refresh · Ctrl+, settings"
        }
        TextKey::AccountsLinkedTitle => "Linked Google Accounts",
        TextKey::AccountsEmptyHint => {
            "No Google accounts are linked yet. Enter your own Google Cloud Desktop Client ID and Client Secret below to sign in via your default browser."
        }
        TextKey::FilesLoading => "Loading files…",
        TextKey::SyncAdvanced => "Advanced options",
        TextKey::SyncDriveId => "Drive ID",
        TextKey::SyncPathHint => "Enter an absolute path to a local folder.",
        TextKey::SyncChooseFolders => "Choose folders",
        TextKey::SyncFoldersCount => "Sync folders",
        TextKey::SyncManageFolders => "Manage folders",
        TextKey::SyncTracked => "Tracked files",
        TextKey::WelcomeTitle => "Your Drive on Linux",
        TextKey::WelcomeIntro => {
            "Browse your files and choose which folders to sync on this computer."
        }
        TextKey::CloudGuide => "Where do I get these credentials?",
        TextKey::CloudProject => "Create a Google Cloud project and enable the Google Drive API.",
        TextKey::CloudAudience => {
            "Configure the consent screen. For an external app in testing, add your email as a test user."
        }
        TextKey::CloudScopes => {
            "In Data Access, allow Drive, openid, email and profile. Create an OAuth client of type Desktop app and copy both values."
        }
        TextKey::CloudOpen => "Open Google Cloud",
        TextKey::CloudOpenFailed => "Open console.cloud.google.com in your browser.",
        TextKey::ClientIdInvalid => "Use the full client ID ending in .apps.googleusercontent.com.",
        TextKey::SecretRequired => "Paste the client secret from the same desktop app.",
        TextKey::ServiceWaiting => "Connecting to the local service…",
        TextKey::ServiceHelp => "Start the background service in a terminal, then reconnect.",
        TextKey::CopyCommand => "Copy command",
        TextKey::ServiceError => "Background service unavailable",
        TextKey::QuotaLoading => "Checking storage…",
        TextKey::QuotaError => "Could not load storage. Try refreshing.",
        TextKey::AuthDenied => {
            "Access denied. Check the test users and permissions in Google Cloud, then try again."
        }
        TextKey::AuthKeyring => "Unlock the Linux keyring and try again.",
        TextKey::AuthFailed => {
            "Check the client ID, secret and internet connection, then try again."
        }
        TextKey::AuthTimeout => {
            "Authorization expired. Try again and finish signing in through the browser."
        }
        TextKey::LimitInvalid => "Use whole numbers starting at zero.",
        TextKey::AccountsWizardTitle => "Connect your account",
        TextKey::AccountsConnectSubtitle => {
            "Paste the credentials from your Google Cloud desktop app. You’ll sign in to Google in your browser."
        }
        TextKey::AccountsModePersonal => "My project is in testing",
        TextKey::AccountsModeByoc => "Own credentials",
        TextKey::AccountsTestingCaveat => {
            "For external apps in testing, Google may ask you to reconnect after seven days."
        }
        TextKey::Paste => "Paste",
        TextKey::AccountsClientIdLabel => "Client ID",
        TextKey::AccountsClientSecretLabel => "Client secret",
        TextKey::AccountsSignInButton => "Continue in browser",
        TextKey::AccountsSigningIn => "Finish signing in through your browser…",
        TextKey::AccountsRemoveButton => "Sign out / Remove",
        TextKey::AccountsRemoveTitle => "Disconnect this account?",
        TextKey::AccountsRemoveHint => {
            "Sync will stop on this computer. Files in Google Drive and in your synced folders will stay where they are."
        }
        TextKey::AccountsRemoving => "Disconnecting… Waiting for the service to finish.",
        TextKey::AccountsRemoved => "Account disconnected from this computer.",
        TextKey::AccountsRemoveFailed => {
            "Could not confirm disconnection. Check the service and the Linux keyring, then try again."
        }
        TextKey::AccountsPurgeWarning => {
            "This permanently deletes the local database and cached data for this account."
        }
        TextKey::AccountsConfirmRemove => "Confirm Removal",
        TextKey::AccountsCancelButton => "Cancel",
        TextKey::AccountsRevokeRemote => "Revoke CloneDrive access at Google",
        TextKey::AccountsPurgeLocal => "Also delete the local cache and database",
        TextKey::AccountsStatusAuthenticated => "Authenticated",
        TextKey::AccountsStatusReauthRequired => "Re-auth Required",
        TextKey::AccountsStatusSignedOut => "Signed Out",
        TextKey::AccountsNoTokensNotice => {
            "Your Google password stays in the browser. Linux stores the credentials in your keyring."
        }
        TextKey::QuotaCardTitle => "Cloud storage",
        TextKey::QuotaUnlimited => "Unlimited storage plan",
        TextKey::QuotaNoAccount => "Link a Google account to view cloud storage quota.",
        TextKey::FilesAccountLabel => "Account",
        TextKey::FilesSharedDriveLabel => "Drive",
        TextKey::FilesMyDriveRoot => "My Drive",
        TextKey::FilesSearchPlaceholder => "Search files",
        TextKey::SearchLocalCompact => "Local only",
        TextKey::FilesDetails => "Details",
        TextKey::ThemeTitle => "Theme",
        TextKey::LinuxTab => "Linux",
        TextKey::ShortcutMenu => "Keyboard shortcuts",
        TextKey::FilesSearchLocal => "Local cache",
        TextKey::FilesSearchRemote => "Remote Drive",
        TextKey::FilesViewList => "List",
        TextKey::FilesViewGrid => "Grid",
        TextKey::FilesSortName => "Name",
        TextKey::FilesSortModified => "Modified",
        TextKey::FilesSortSize => "Size",
        TextKey::FilesSortType => "Type",
        TextKey::FilesNewFolder => "New Folder",
        TextKey::UploadComplete => "Uploaded “{name}”.",
        TextKey::ChooseUpload => "Choose a file to upload",
        TextKey::UploadPickerUnavailable => {
            "Could not open the file chooser. Enter the full file path below."
        }
        TextKey::UploadPickerInvalid => "Choose a local file that is available on this computer.",
        TextKey::FilesUpload => "Upload",
        TextKey::FilesDownload => "Download",
        TextKey::FilesRename => "Rename",
        TextKey::FilesMove => "Move",
        TextKey::FilesCopy => "Copy",
        TextKey::FilesStar => "Star",
        TextKey::FilesUnstar => "Unstar",
        TextKey::FilesTrash => "Move to Trash",
        TextKey::FilesRestore => "Restore",
        TextKey::FilesDeletePermanent => "Delete Permanently",
        TextKey::FilesConfirmPermanentDelete => {
            "Permanently delete this item from Trash? This action cannot be undone."
        }
        TextKey::FilesOpenBrowser => "Open in Browser",
        TextKey::FilesExportWorkspace => "Export",
        TextKey::FilesProperties => "Properties",
        TextKey::FilesRevisions => "Revisions",
        TextKey::FilesTechnical => "Technical details",
        TextKey::FilesRevision => "Current revision",
        TextKey::FilesNoRevisions => "No revisions available.",
        TextKey::FilesAllowEdit => "Edit",
        TextKey::FilesAllowShare => "Share",
        TextKey::FilesAllowed => "Allowed actions",
        TextKey::FilesAccessReadOnly => "Read-only access",
        TextKey::FilesSharedUser => "Person",
        TextKey::FilesSharedPublic => "Anyone",
        TextKey::FilesReader => "Reader",
        TextKey::FilesCommenter => "Commenter",
        TextKey::FilesWriter => "Editor",
        TextKey::FilesGrantAccess => "Grant access",
        TextKey::FilesRemoveAccess => "Remove access",
        TextKey::FilesExpansive => "Enforce expansive access",
        TextKey::FilesNoSharing => "You cannot change sharing for this item.",
        TextKey::FilesTargetFolder => "Destination folder ID",
        TextKey::FilesDestination => "Destination path",
        TextKey::FilesSourcePath => "Local file path",
        TextKey::FilesFlagWarning => {
            "Google flagged this file for malware or abuse. Confirm only if you accept the risk of downloading it."
        }
        TextKey::FilesDismiss => "Dismiss",
        TextKey::FilesSharing => "Sharing",
        TextKey::FilesNoAccountHint => {
            "No Google account is linked yet. Open the Accounts view (Ctrl+9) to sign in."
        }
        TextKey::FilesEmptyFolder => "No files found in this view.",
        TextKey::FilesShortcutsHint => {
            "Keys: Up/Down select · Enter open · Backspace up · Ctrl+F search · F2 rename · Del trash · Ctrl+Shift+N new folder"
        }
        TextKey::FilesAbuseConsentTitle => "Malware / Abuse Warning",
        TextKey::FilesAbuseConsentConfirm => "Download Anyway (Acknowledge Risk)",
        TextKey::FilesBrowserFallbackNotice => {
            "Google server export limits prevented API export. You can open this document in your browser to export natively."
        }
        TextKey::TransfersTabActive => "Active",
        TextKey::TransfersTabQueued => "Queued",
        TextKey::TransfersTabCompleted => "Completed",
        TextKey::TransfersTabFailed => "Failed and cancelled",
        TextKey::TransfersPauseAll => "Pause All",
        TextKey::TransfersResumeAll => "Resume All",
        TextKey::TransfersPause => "Pause",
        TextKey::TransfersResume => "Resume",
        TextKey::TransfersCancel => "Cancel",
        TextKey::TransfersAggregateProgress => "Aggregate Progress",
        TextKey::TransfersCurrentSpeed => "Current Speed",
        TextKey::TransfersBandwidthTitle => "Bandwidth Limits",
        TextKey::TransfersUploadLimit => "Upload limit (KiB/s)",
        TextKey::TransfersDownloadLimit => "Download limit (KiB/s)",
        TextKey::TransfersApplyLimits => "Apply Limits",
        TextKey::TransfersUnlimitedHint => "0 = unlimited (takes effect immediately)",
        TextKey::TransfersEmpty => "No transfers in this tab.",
        TextKey::TransfersNetworkOffline => "Network offline (NetworkManager) — transfers paused",
        TextKey::TransfersDirectionUpload => "Upload",
        TextKey::TransfersDirectionDownload => "Download",
        TextKey::TransfersDirectionExport => "Export",
        TextKey::SyncRootsTitle => "Synced folders",
        TextKey::SyncAddRootTitle => "Add Sync Folder",
        TextKey::SyncLocalPathLabel => "Local folder path",
        TextKey::SyncRemoteFolderLabel => "Remote folder ID",
        TextKey::SyncModeMirror => "Full Mirror",
        TextKey::SyncModeSelective => "Selected folders only",
        TextKey::SyncSelectiveSubtreesLabel => {
            "Selected subtrees (comma-separated, deselecting never deletes cloud)"
        }
        TextKey::SyncExcludeRulesLabel => "Exclude rules (.clonedriveignore, one pattern per line)",
        TextKey::SyncAddRootButton => "Start syncing",
        TextKey::SyncOverlappingFolder => {
            "Choose a separate folder outside the folders already linked."
        }
        TextKey::SyncSaveConfigButton => "Save Rules",
        TextKey::SyncRemoveRootButton => "Unlink Folder",
        TextKey::SyncOneFile => "Syncing 1 file",
        TextKey::SyncManyFiles => "Syncing {count} files",
        TextKey::SyncDescription => "Changes in linked folders appear in Drive and vice versa.",
        TextKey::ActiveFolders => "Active folders",
        TextKey::PausedFolders => "Paused folders",
        TextKey::NewItem => "New",
        TextKey::MoreOptions => "More options",
        TextKey::FilesAndFolders => "Files and folders",
        TextKey::ClearSelection => "Clear selection",
        TextKey::OneSelected => "1 selected",
        TextKey::AddFolder => "Add folder",
        TextKey::LinkedFolders => "Linked folders",
        TextKey::TransferReview => "Review failed transfers",
        TextKey::TransferIssuesCompact => "Failed/canc.",
        TextKey::FoldersShort => "Folders",
        TextKey::OtherSortFields => "Other sort options",
        TextKey::FolderActive => "Active",
        TextKey::SyncAutomatic => "Automatic sync",
        TextKey::SyncPauseAllButton => "Pause Sync",
        TextKey::SyncResumeAllButton => "Resume Sync",
        TextKey::SyncEmptyRoots => {
            "Choose where to keep your files. By default, this folder and My Drive sync automatically in both directions, even with the window closed."
        }
        TextKey::SyncConflictsTitle => "Conflict Resolver",
        TextKey::SyncNoConflicts => "No unresolved sync conflicts.",
        TextKey::SyncConflictOriginal => "Original path",
        TextKey::SyncConflictCopy => "Preserved conflict copy",
        TextKey::SyncConflictKeepBoth => "Keep Both",
        TextKey::SyncConflictKeepLocal => "Keep Original",
        TextKey::SyncConflictKeepRemote => "Keep Copy",
        TextKey::SyncMassDeleteTitle => "Mass-Deletion Safety Gate Triggered",
        TextKey::SyncMassDeleteWarning => {
            "Sync paused automatically because this batch exceeds the mass-deletion safety threshold (>50 files or >20% of tracked files). Remote deletions go to Google Drive Trash."
        }
        TextKey::SyncMassDeleteCheckbox => {
            "I reviewed the affected files and explicitly authorize propagating these deletions"
        }
        TextKey::SyncMassDeleteCancelSafe => "Cancel & Keep Files (Safe Default)",
        TextKey::SyncMassDeleteConfirmAction => "Confirm Deletions",
        TextKey::FilesPinOffline => "Make available offline",
        TextKey::FilesUnpinOffline => "Remove offline pin",
        TextKey::CacheUsageTitle => "Local Cache & Offline Availability",
        TextKey::CacheMaxCapLabel => "Cache ceiling (unpinned)",
        TextKey::CachePinnedUsageLabel => "Pinned offline",
        TextKey::CacheFreeDiskLabel => "Free disk space",
        TextKey::CacheEvictNowButton => "Clean unpinned cache",
        TextKey::OfflinePinnedListTitle => "Pinned Offline Items",
        TextKey::OfflineEmptyHint => {
            "No files pinned for offline access yet. Pin files or folders in My Files or via CLI."
        }
        TextKey::OfflineRefreshPinnedButton => "Check for updates",
        TextKey::FuseSectionTitle => "Virtual Drive (FUSE3)",
        TextKey::FuseMountButton => "Mount Virtual Drive",
        TextKey::FuseUnmountButton => "Unmount",
        TextKey::FuseMountedBadge => "Mounted",
        TextKey::FuseUnmountedBadge => "Unmounted",
        TextKey::DesktopSectionTitle => "Linux Desktop Integration",
        TextKey::DesktopAutostartToggle => "Start CloneDrive in the background when I sign in",
        TextKey::DesktopNotificationsToggle => {
            "Desktop notifications for conflicts & critical alerts"
        }
        TextKey::DesktopTrayToggle => "Optional system tray icon (StatusNotifierItem)",
    }
}

#[allow(clippy::too_many_lines, clippy::match_same_arms)]
const fn translate_pt_br(key: TextKey) -> &'static str {
    match key {
        TextKey::AppTitle => "CloneDrive",
        TextKey::AppSubtitle => "Cliente Nativo Linux para Google Drive",
        TextKey::NavOverview => "Visão geral",
        TextKey::NavMyFiles => "Meu Drive",
        TextKey::NavShared => "Compartilhados",
        TextKey::NavRecents => "Recentes",
        TextKey::NavStarred => "Favoritos",
        TextKey::NavTrash => "Lixeira",
        TextKey::NavTransfers => "Transferências",
        TextKey::NavSync => "Sincronização",
        TextKey::TransferCancelled => "Cancelada",
        TextKey::TransferComplete => "Concluída",
        TextKey::TransferActive => "Em andamento",
        TextKey::TransferFailed => "Falhou",
        TextKey::TransferPaused => "Pausada",
        TextKey::FolderKind => "Pasta",
        TextKey::FileShortcut => "Atalho",
        TextKey::SortAscending => "Crescente",
        TextKey::SortDescending => "Decrescente",
        TextKey::LocalStorage => "Armazenamento",
        TextKey::FolderRules => "Configurar pasta",
        TextKey::FileSearch => "Buscar",
        TextKey::SyncAttention => "Verificar sincronização",
        TextKey::NavAccounts => "Contas",
        TextKey::NavAccountsSettings => "Contas e ajustes",
        TextKey::NavSettings => "Configurações",
        TextKey::DaemonConnected => "Conectado",
        TextKey::DaemonDisconnected => "Desconectado",
        TextKey::DaemonPaused | TextKey::BadgePaused => "Pausado",
        TextKey::DaemonRunning => "Ativo",
        TextKey::ActionRefresh => "Atualizar",
        TextKey::ActionPauseSync => "Pausar serviço",
        TextKey::ActionResumeSync => "Retomar serviço",
        TextKey::ActionRetryConnection => "Reconectar",
        TextKey::BadgeSynced => "Sincronizado",
        TextKey::BadgeSyncing => "Sincronizando",
        TextKey::BadgeOfflinePinned => "Offline fixado",
        TextKey::BadgeConflict => "Conflito",
        TextKey::BadgeError => "Erro",
        TextKey::SettingsAppearance => "Aparência",
        TextKey::SettingsLanguage => "Idioma",
        TextKey::SettingsDesignGallery => "Galeria do Design System",
        TextKey::SettingsDiagnostics => "Diagnóstico de execução",
        TextKey::ThemeAuto => "Sistema (Automático)",
        TextKey::ThemeLight => "Claro",
        TextKey::ThemeDark => "Escuro",
        TextKey::StageScheduledTitle => "Funcionalidade planejada",
        TextKey::Stage02Notice => {
            "Login OAuth 2.0 + PKCE, assistente BYOC/Modo Pessoal e isolamento via Secret Service (oo7) estão previstos para a Etapa 02."
        }
        TextKey::Stage03Notice => {
            "Navegação em nuvem, busca, permissões, exportação Google Workspace e cliente Drive API v3 estão previstos para a Etapa 03."
        }
        TextKey::Stage04Notice => {
            "Fila persistente de uploads/downloads retomáveis, recuperação de chunks e limite de banda estão previstos para a Etapa 04."
        }
        TextKey::Stage05Notice => {
            "Sincronização bidirecional 3-way, resolução de conflitos e montagem virtual FUSE3 estão previstos para as Etapas 05–07."
        }
        TextKey::OverviewDaemonCard => "Serviço em segundo plano",
        TextKey::OverviewArchitectureCard => "Fronteiras da arquitetura",
        TextKey::OverviewReactiveCard => "Telemetria de renderização reativa",
        TextKey::MetricRepaintCount => "Quadros renderizados",
        TextKey::MetricStartupMs => "Arranque frio",
        TextKey::MetricAccountsLinked => "Contas vinculadas",
        TextKey::MetricDaemonVersion => "Versão do daemon",
        TextKey::KeyboardShortcutsHint => {
            "Atalhos: Ctrl+1..0 visões · F5 atualizar · Ctrl+, configurações"
        }
        TextKey::AccountsLinkedTitle => "Contas Google vinculadas",
        TextKey::AccountsEmptyHint => {
            "Nenhuma conta Google vinculada ainda. Informe abaixo o seu próprio Client ID e Client Secret Desktop do Google Cloud para entrar pelo navegador padrão."
        }
        TextKey::FilesLoading => "Carregando arquivos…",
        TextKey::SyncAdvanced => "Opções avançadas",
        TextKey::SyncDriveId => "ID do Drive",
        TextKey::SyncPathHint => "Informe o caminho completo de uma pasta local.",
        TextKey::SyncChooseFolders => "Escolher pastas",
        TextKey::SyncFoldersCount => "Pastas configuradas",
        TextKey::SyncManageFolders => "Gerenciar pastas",
        TextKey::SyncTracked => "Arquivos acompanhados",
        TextKey::WelcomeTitle => "Seu Drive no Linux",
        TextKey::WelcomeIntro => {
            "Acesse seus arquivos e escolha quais pastas sincronizar neste computador."
        }
        TextKey::CloudGuide => "Onde encontro essas credenciais?",
        TextKey::CloudProject => "Crie um projeto no Google Cloud e ative a API Google Drive.",
        TextKey::CloudAudience => {
            "Configure a tela de consentimento. Se o app externo estiver em teste, adicione seu e-mail como usuário de teste."
        }
        TextKey::CloudScopes => {
            "Em Acesso a dados, inclua Drive, openid, email e profile. Crie um cliente OAuth do tipo App para computador e copie os dois valores."
        }
        TextKey::CloudOpen => "Abrir Google Cloud",
        TextKey::CloudOpenFailed => "Abra console.cloud.google.com no navegador.",
        TextKey::ClientIdInvalid => "Use o ID completo, com o final .apps.googleusercontent.com.",
        TextKey::SecretRequired => "Cole a chave secreta do mesmo app para computador.",
        TextKey::ServiceWaiting => "Conectando ao serviço local…",
        TextKey::ServiceHelp => "Inicie o serviço em um terminal e clique em Reconectar.",
        TextKey::CopyCommand => "Copiar comando",
        TextKey::ServiceError => "Serviço em segundo plano indisponível",
        TextKey::QuotaLoading => "Consultando armazenamento…",
        TextKey::QuotaError => "Não foi possível consultar o armazenamento. Tente atualizar.",
        TextKey::AuthDenied => {
            "Acesso negado. Confira os usuários de teste e as permissões no Google Cloud e tente novamente."
        }
        TextKey::AuthKeyring => "Desbloqueie o chaveiro do Linux e tente novamente.",
        TextKey::AuthFailed => {
            "Confira o ID, a chave secreta e a conexão com a internet e tente novamente."
        }
        TextKey::AuthTimeout => {
            "A autorização expirou. Tente de novo e conclua o login no navegador."
        }
        TextKey::LimitInvalid => "Use números inteiros a partir de zero.",
        TextKey::AccountsWizardTitle => "Conecte sua conta",
        TextKey::AccountsConnectSubtitle => {
            "Cole as credenciais do seu app para computador do Google Cloud. O login na conta Google será feito pelo navegador."
        }
        TextKey::AccountsModePersonal => "Meu projeto está em teste",
        TextKey::AccountsModeByoc => "Credenciais próprias",
        TextKey::AccountsTestingCaveat => {
            "Em apps externos em teste, o Google pode pedir uma nova conexão após sete dias."
        }
        TextKey::Paste => "Colar",
        TextKey::AccountsClientIdLabel => "ID do cliente (Client ID)",
        TextKey::AccountsClientSecretLabel => "Chave secreta (Client Secret)",
        TextKey::AccountsSignInButton => "Continuar no navegador",
        TextKey::AccountsSigningIn => "Conclua o login no navegador…",
        TextKey::AccountsRemoveButton => "Desconectar / Remover",
        TextKey::AccountsRemoveTitle => "Desconectar esta conta?",
        TextKey::AccountsRemoveHint => {
            "A sincronização vai parar neste computador. Os arquivos no Google Drive e nas pastas sincronizadas serão mantidos."
        }
        TextKey::AccountsRemoving => "Desconectando… Aguardando o serviço concluir.",
        TextKey::AccountsRemoved => "Conta desconectada deste computador.",
        TextKey::AccountsRemoveFailed => {
            "Não foi possível confirmar a desconexão. Verifique o serviço e o chaveiro do Linux e tente novamente."
        }
        TextKey::AccountsPurgeWarning => {
            "O banco de dados e o cache desta conta serão apagados definitivamente."
        }
        TextKey::AccountsConfirmRemove => "Confirmar remoção",
        TextKey::AccountsCancelButton => "Cancelar",
        TextKey::AccountsRevokeRemote => "Revogar o acesso do CloneDrive no Google",
        TextKey::AccountsPurgeLocal => "Apagar também o cache e o banco de dados local",
        TextKey::AccountsStatusAuthenticated => "Autenticado",
        TextKey::AccountsStatusReauthRequired => "Reautenticação necessária",
        TextKey::AccountsStatusSignedOut => "Desconectado",
        TextKey::AccountsNoTokensNotice => {
            "Digite sua senha do Google apenas no navegador. O Linux guarda as credenciais no chaveiro."
        }
        TextKey::QuotaCardTitle => "Armazenamento na nuvem",
        TextKey::QuotaUnlimited => "Plano sem limite fixo",
        TextKey::QuotaNoAccount => {
            "Vincule uma conta Google para visualizar a cota de armazenamento."
        }
        TextKey::FilesAccountLabel => "Conta",
        TextKey::FilesSharedDriveLabel => "Drive",
        TextKey::FilesMyDriveRoot => "Meu Drive",
        TextKey::FilesSearchPlaceholder => "Buscar arquivos",
        TextKey::SearchLocalCompact => "Só local",
        TextKey::FilesDetails => "Detalhes",
        TextKey::ThemeTitle => "Tema",
        TextKey::LinuxTab => "Linux",
        TextKey::ShortcutMenu => "Atalhos de teclado",
        TextKey::FilesSearchLocal => "Só neste dispositivo",
        TextKey::FilesSearchRemote => "Drive remoto",
        TextKey::FilesViewList => "Lista",
        TextKey::FilesViewGrid => "Grade",
        TextKey::FilesSortName => "Nome",
        TextKey::FilesSortModified => "Modificado",
        TextKey::FilesSortSize => "Tamanho",
        TextKey::FilesSortType => "Tipo",
        TextKey::FilesNewFolder => "Nova pasta",
        TextKey::UploadComplete => "Arquivo “{name}” enviado.",
        TextKey::ChooseUpload => "Escolha um arquivo para enviar",
        TextKey::UploadPickerUnavailable => {
            "Não foi possível abrir o seletor de arquivos. Informe o caminho completo abaixo."
        }
        TextKey::UploadPickerInvalid => "Escolha um arquivo local disponível neste computador.",
        TextKey::FilesUpload => "Enviar",
        TextKey::FilesDownload => "Baixar",
        TextKey::FilesRename => "Renomear",
        TextKey::FilesMove => "Mover",
        TextKey::FilesCopy => "Copiar",
        TextKey::FilesStar => "Favoritar",
        TextKey::FilesUnstar => "Desfavoritar",
        TextKey::FilesTrash => "Mover para Lixeira",
        TextKey::FilesRestore => "Restaurar",
        TextKey::FilesDeletePermanent => "Excluir permanentemente",
        TextKey::FilesConfirmPermanentDelete => {
            "Excluir permanentemente este item da Lixeira? Esta ação não pode ser desfeita."
        }
        TextKey::FilesOpenBrowser => "Abrir no navegador",
        TextKey::FilesExportWorkspace => "Exportar",
        TextKey::FilesProperties => "Propriedades",
        TextKey::FilesRevisions => "Revisões",
        TextKey::FilesTechnical => "Detalhes técnicos",
        TextKey::FilesRevision => "Revisão atual",
        TextKey::FilesNoRevisions => "Nenhuma revisão disponível.",
        TextKey::FilesAllowEdit => "Editar",
        TextKey::FilesAllowShare => "Compartilhar",
        TextKey::FilesAllowed => "Ações permitidas",
        TextKey::FilesAccessReadOnly => "Somente leitura",
        TextKey::FilesSharedUser => "Pessoa",
        TextKey::FilesSharedPublic => "Qualquer pessoa",
        TextKey::FilesReader => "Leitor",
        TextKey::FilesCommenter => "Comentarista",
        TextKey::FilesWriter => "Editor",
        TextKey::FilesGrantAccess => "Conceder acesso",
        TextKey::FilesRemoveAccess => "Remover acesso",
        TextKey::FilesExpansive => "Exigir acesso expansivo",
        TextKey::FilesNoSharing => "Você não pode alterar o compartilhamento deste item.",
        TextKey::FilesTargetFolder => "ID da pasta de destino",
        TextKey::FilesDestination => "Caminho de destino",
        TextKey::FilesSourcePath => "Caminho do arquivo local",
        TextKey::FilesFlagWarning => {
            "O Google sinalizou este arquivo por malware ou abuso. Só confirme se aceitar o risco do download."
        }
        TextKey::FilesDismiss => "Fechar",
        TextKey::FilesSharing => "Compartilhamento",
        TextKey::FilesNoAccountHint => {
            "Nenhuma conta Google vinculada ainda. Abra a visão Contas (Ctrl+9) para entrar."
        }
        TextKey::FilesEmptyFolder => "Nenhum arquivo encontrado nesta visão.",
        TextKey::FilesShortcutsHint => {
            "Atalhos: Setas selecionar · Enter abrir · Backspace voltar · Ctrl+F buscar · F2 renomear · Del lixeira · Ctrl+Shift+N nova pasta"
        }
        TextKey::FilesAbuseConsentTitle => "Aviso de arquivo sinalizado (Malware/Abuso)",
        TextKey::FilesAbuseConsentConfirm => "Baixar mesmo assim (Reconhecer risco)",
        TextKey::FilesBrowserFallbackNotice => {
            "Os limites de exportação do servidor Google impediram a exportação via API. Abra o documento no navegador para exportar nativamente."
        }
        TextKey::TransfersTabActive => "Ativas",
        TextKey::TransfersTabQueued => "Na fila",
        TextKey::TransfersTabCompleted => "Concluídas",
        TextKey::TransfersTabFailed => "Erros e canceladas",
        TextKey::TransfersPauseAll => "Pausar todas",
        TextKey::TransfersResumeAll => "Retomar todas",
        TextKey::TransfersPause => "Pausar",
        TextKey::TransfersResume => "Retomar",
        TextKey::TransfersCancel => "Cancelar",
        TextKey::TransfersAggregateProgress => "Progresso agregado",
        TextKey::TransfersCurrentSpeed => "Velocidade atual",
        TextKey::TransfersBandwidthTitle => "Limites de banda",
        TextKey::TransfersUploadLimit => "Limite de upload (KiB/s)",
        TextKey::TransfersDownloadLimit => "Limite de download (KiB/s)",
        TextKey::TransfersApplyLimits => "Aplicar limites",
        TextKey::TransfersUnlimitedHint => "0 = ilimitado (efeito imediato)",
        TextKey::TransfersEmpty => "Nenhuma transferência nesta aba.",
        TextKey::TransfersNetworkOffline => {
            "Rede offline (NetworkManager) — transferências pausadas"
        }
        TextKey::TransfersDirectionUpload => "Envio",
        TextKey::TransfersDirectionDownload => "Download",
        TextKey::TransfersDirectionExport => "Exportação",
        TextKey::SyncRootsTitle => "Pastas sincronizadas",
        TextKey::SyncAddRootTitle => "Adicionar pasta de sincronização",
        TextKey::SyncLocalPathLabel => "Caminho local da pasta",
        TextKey::SyncRemoteFolderLabel => "ID da pasta remota",
        TextKey::SyncModeMirror => "Espelho completo",
        TextKey::SyncModeSelective => "Só as pastas escolhidas",
        TextKey::SyncSelectiveSubtreesLabel => {
            "Subárvores selecionadas (separadas por vírgula; desmarcar nunca apaga na nuvem)"
        }
        TextKey::SyncExcludeRulesLabel => {
            "Regras de exclusão (.clonedriveignore, um padrão por linha)"
        }
        TextKey::SyncAddRootButton => "Iniciar sincronização",
        TextKey::SyncOverlappingFolder => "Escolha uma pasta separada das que já estão vinculadas.",
        TextKey::SyncSaveConfigButton => "Salvar regras",
        TextKey::SyncRemoveRootButton => "Desvincular pasta",
        TextKey::SyncOneFile => "Sincronizando 1 arquivo",
        TextKey::SyncManyFiles => "Sincronizando {count} arquivos",
        TextKey::SyncDescription => {
            "As mudanças nas pastas vinculadas também aparecem no Drive e vice-versa."
        }
        TextKey::ActiveFolders => "Pastas ativas",
        TextKey::PausedFolders => "Pastas pausadas",
        TextKey::NewItem => "Novo",
        TextKey::MoreOptions => "Mais opções",
        TextKey::FilesAndFolders => "Arquivos e pastas",
        TextKey::ClearSelection => "Limpar seleção",
        TextKey::OneSelected => "1 selecionado",
        TextKey::AddFolder => "Adicionar pasta",
        TextKey::LinkedFolders => "Pastas vinculadas",
        TextKey::TransferReview => "Verificar transferências com erro",
        TextKey::TransferIssuesCompact => "Erros/canc.",
        TextKey::FoldersShort => "Pastas",
        TextKey::OtherSortFields => "Outras opções de ordenação",
        TextKey::FolderActive => "Ativa",
        TextKey::SyncAutomatic => "Sincronização automática",
        TextKey::SyncPauseAllButton => "Pausar todas",
        TextKey::SyncResumeAllButton => "Retomar todas",
        TextKey::SyncEmptyRoots => {
            "Escolha onde guardar seus arquivos. Por padrão, esta pasta e o Meu Drive são sincronizados automaticamente nos dois sentidos, mesmo com a janela fechada."
        }
        TextKey::SyncConflictsTitle => "Conflitos",
        TextKey::SyncNoConflicts => "Nenhum conflito de sincronização pendente.",
        TextKey::SyncConflictOriginal => "Arquivo original",
        TextKey::SyncConflictCopy => "Cópia de conflito preservada",
        TextKey::SyncConflictKeepBoth => "Manter ambos",
        TextKey::SyncConflictKeepLocal => "Manter original",
        TextKey::SyncConflictKeepRemote => "Manter cópia",
        TextKey::SyncMassDeleteTitle => "Revisar exclusões em massa",
        TextKey::SyncMassDeleteWarning => {
            "A sincronização foi pausada automaticamente porque este lote excede o limite de segurança (>50 arquivos ou >20% da raiz). Exclusões remotas vão para a Lixeira do Google Drive."
        }
        TextKey::SyncMassDeleteCheckbox => {
            "Revisei os arquivos afetados e autorizo explicitamente propagar estas exclusões"
        }
        TextKey::SyncMassDeleteCancelSafe => "Cancelar e manter arquivos",
        TextKey::SyncMassDeleteConfirmAction => "Confirmar exclusões",
        TextKey::FilesPinOffline => "Disponibilizar offline",
        TextKey::FilesUnpinOffline => "Remover fixação offline",
        TextKey::CacheUsageTitle => "Cache Local e Disponibilidade Offline",
        TextKey::CacheMaxCapLabel => "Teto do cache (não fixados)",
        TextKey::CachePinnedUsageLabel => "Fixados offline",
        TextKey::CacheFreeDiskLabel => "Espaço livre em disco",
        TextKey::CacheEvictNowButton => "Limpar cache não fixado",
        TextKey::OfflinePinnedListTitle => "Itens Fixados Offline",
        TextKey::OfflineEmptyHint => {
            "Nenhum arquivo fixado para acesso offline ainda. Fixe arquivos ou pastas em Meus arquivos ou via CLI."
        }
        TextKey::OfflineRefreshPinnedButton => "Verificar atualizações",
        TextKey::FuseSectionTitle => "Unidade Virtual (FUSE3)",
        TextKey::FuseMountButton => "Montar Unidade Virtual",
        TextKey::FuseUnmountButton => "Desmontar",
        TextKey::FuseMountedBadge => "Montado",
        TextKey::FuseUnmountedBadge => "Desmontado",
        TextKey::DesktopSectionTitle => "Integração com o Linux",
        TextKey::DesktopAutostartToggle => {
            "Iniciar o CloneDrive em segundo plano ao entrar no Linux"
        }
        TextKey::DesktopNotificationsToggle => {
            "Notificações nativas para conflitos e alertas críticos"
        }
        TextKey::DesktopTrayToggle => "Mostrar ícone na bandeja do sistema",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_keys_have_non_empty_en_and_pt_br_translations() {
        for &key in ALL_TEXT_KEYS {
            let en = t(Language::En, key);
            let pt = t(Language::PtBr, key);
            assert_ne!(en.trim(), "", "missing EN translation for {key:?}");
            assert_ne!(pt.trim(), "", "missing PT-BR translation for {key:?}");
        }
        assert_ne!(
            t(Language::En, TextKey::NavOverview),
            t(Language::PtBr, TextKey::NavOverview)
        );
    }

    #[test]
    fn parses_language_tags() {
        assert_eq!(Language::parse_tag("pt_BR.UTF-8"), Some(Language::PtBr));
        assert_eq!(Language::parse_tag("pt-br"), Some(Language::PtBr));
        assert_eq!(Language::parse_tag("en_US.UTF-8"), Some(Language::En));
        assert_eq!(Language::parse_tag("fr_FR"), None);
    }
}
