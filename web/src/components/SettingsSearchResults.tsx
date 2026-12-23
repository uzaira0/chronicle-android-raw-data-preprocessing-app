import type { ReactElement } from "react";
import {
  BROWSER_OPTION_TOOLTIPS,
  BROWSER_PROCESSING_OPTION_KEYS,
} from "@/lib/generatedContract";

type SectionKey =
  | "overview"
  | "files"
  | "timezone"
  | "session"
  | "screen"
  | "interaction"
  | "performance"
  | "cleaning"
  | "study"
  | "studyInputs"
  | "management";

type Section = { label: string; selector: string };

// `selector` is the element scrolled to within the Settings tab. SectionCards
// expose `data-section-id`; the two plain containers expose `data-settings-anchor`.
const SECTIONS: Record<SectionKey, Section> = {
  overview: { label: "Output & plots", selector: '[data-settings-anchor="overview"]' },
  files: { label: "Extra input files", selector: '[data-section-id="files"]' },
  timezone: { label: "Timezone", selector: '[data-section-id="timezone"]' },
  session: { label: "Session detection", selector: '[data-section-id="session-detection"]' },
  screen: { label: "Screen detection", selector: '[data-section-id="screen-detection"]' },
  interaction: { label: "Event types", selector: '[data-section-id="interaction-semantics"]' },
  performance: { label: "Performance", selector: '[data-section-id="performance"]' },
  cleaning: { label: "Optional cleaning", selector: '[data-section-id="optional-cleaning"]' },
  study: { label: "Study analysis", selector: '[data-section-id="study-analysis"]' },
  studyInputs: { label: "Study inputs", selector: '[data-section-id="study-inputs"]' },
  management: { label: "Settings management", selector: '[data-settings-anchor="management"]' },
};

// Which card hosts each option. Derived once from the contract key list below so
// the search index can never drift out of sync with the real set of options;
// only the section routing is maintained here (a key with no entry still shows,
// routed to the overview card).
export const SECTION_BY_KEY: Record<string, SectionKey> = {
  studyName: "overview",
  processAppUsage: "overview",
  processScreenUsage: "overview",
  enablePlotting: "overview",
  includeFilteredAppUsageInPlots: "overview",
  enableActivityHeatmap: "overview",
  exportPlotsAsSvg: "overview",
  enableAggregates: "overview",
  aggregateShape: "overview",
  aggregateTopAppsLimit: "overview",
  enableParticipantAmountSummary: "overview",
  enableParquetExport: "overview",
  enableSpssExport: "overview",
  neutralizeSpreadsheetFormulas: "overview",
  enableInteractiveTimeline: "overview",
  useFilterFile: "cleaning",
  packageExclusionPreset: "cleaning",
  filterMatchField: "cleaning",
  applicationLabelExclusions: "cleaning",
  useAppsForcingScreenOpenFile: "files",
  useBackgroundAppsFile: "files",
  useAppCodebook: "files",
  includeCategoryColumn: "files",
  selectedTimezone: "timezone",
  timezoneHandling: "timezone",
  dayBoundaryAttribution: "timezone",
  eventRetentionSet: "session",
  openerSet: "session",
  episodeReconstructionStrategy: "session",
  microUseClassificationPolicy: "session",
  minimumDurationComparator: "cleaning",
  minimumDurationDisposition: "cleaning",
  includeAppUsageEndReason: "session",
  intervalQualityPolicy: "cleaning",
  sessionGroupingPolicy: "session",
  sessionGapBasis: "session",
  sessionBoundaryScope: "session",
  emitSessionBreakLineage: "session",
  allowStopEventReuse: "session",
  useActivityStoppedAsFallback: "session",
  applyThresholdToFallback: "session",
  longDurationThresholdHours: "session",
  longDurationThresholdHoursExplicit: "session",
  maximumDurationPolicy: "cleaning",
  maximumDurationDisposition: "cleaning",
  maximumDurationThresholdSource: "cleaning",
  maximumDurationThresholdNs: "cleaning",
  correctDuplicateEventTimestamps: "session",
  dropOutOfSourceOrderEvents: "cleaning",
  deduplicateExactRows: "session",
  minimumUsageDuration: "cleaning",
  filterZeroDurationSessions: "cleaning",
  customAppEngagementDuration: "session",
  longUsageDurationThresholds: "session",
  longDataTimeGapThresholds: "session",
  modelConcurrentUsage: "session",
  applyMinimumUsageDurationToConcurrentSubintervals: "session",
  proximityIntervalSeconds: "session",
  addNoActivityPlaceholderDays: "session",
  screenUsageAutoLockTimeoutSeconds: "screen",
  screenUsageAutoLockToleranceSeconds: "screen",
  screenUsageManualLockMaxTailGapSeconds: "screen",
  screenUsageKeyguardNearStopSeconds: "screen",
  screenSessionConstructionStrategy: "screen",
  screenSessionClassificationPolicy: "screen",
  screenSessionMaximumDurationMinutes: "cleaning",
  screenSessionMaximumDurationDisposition: "cleaning",
  lockedScreenAudioDisposition: "screen",
  sameAppInteractionTypesToStopUsageAt: "interaction",
  otherInteractionTypesToStopUsageAt: "interaction",
  interactionTypesToRemove: "cleaning",
  interactionTypeRemovalMode: "cleaning",
  interactionTypeRemap: "interaction",
  parallelProcessing: "performance",
  parallelMaxWorkers: "performance",
  enableScreenGatedCrediting: "cleaning",
  creditedSessionCapMinutes: "cleaning",
  deviceLivenessGapToleranceMinutes: "cleaning",
  autoLockBridgeSeconds: "cleaning",
  bridgeScreenOffToSessionEnd: "cleaning",
  noWitnessMinDayApps: "cleaning",
  notificationProxyRule: "study",
  polledEmulationMethod: "study",
  polledEmulationIntervalSeconds: "study",
  polledEmulationGapSeconds: "study",
  intervalExpansionMethod: "study",
  screenGatingRule: "cleaning",
  enableStudyWindowFilter: "cleaning",
  enablePersonAttribution: "study",
  enableComplianceScoring: "study",
  complianceThresholdPercent: "study",
  enableDayCoverage: "study",
};

type SearchItem = {
  key: string;
  label: string;
  sectionKey: SectionKey;
  keywords: string;
};

const TOOLTIPS = BROWSER_OPTION_TOOLTIPS as Record<
  string,
  { title?: string; body?: string; example?: string } | undefined
>;

function humanize(key: string): string {
  return key
    .replace(/([A-Z])/g, " $1")
    .replace(/^./, (char) => char.toUpperCase())
    .trim();
}

// Index built FROM the contract key list, so every processing option is always
// searchable — the old hand-maintained list silently dropped ~5 options.
const ITEMS: SearchItem[] = [
  ...BROWSER_PROCESSING_OPTION_KEYS.map((key): SearchItem => {
    const tip = TOOLTIPS[key];
    const sectionKey = SECTION_BY_KEY[key] ?? "overview";
    const label = tip?.title ?? humanize(key);
    const keywords =
      `${label} ${SECTIONS[sectionKey].label} ${tip?.body ?? ""} ${key}`.toLowerCase();
    return { key, label, sectionKey, keywords };
  }),
  // UI-only controls that aren't processing options but live in the Settings tab.
  {
    key: "__studyDatesFile",
    label: "Study dates table",
    sectionKey: "studyInputs",
    keywords: "study dates window start end date table upload participant study inputs",
  },
  {
    key: "__deviceSharingFile",
    label: "Device sharing table",
    sectionKey: "studyInputs",
    keywords: "device sharing shared non-shared table upload attribution study inputs",
  },
  {
    key: "__surveyAttributionFile",
    label: "App Usage Survey answers",
    sectionKey: "studyInputs",
    keywords: "app usage survey answers daily hourly users mixed attribution relabel table upload study inputs",
  },
  {
    key: "__enrolledDevicesFile",
    label: "Enrolled devices table",
    sectionKey: "studyInputs",
    keywords: "enrolled devices expected device count compliance table upload study inputs",
  },
  {
    key: "__inputCapabilityEvidenceFile",
    label: "Device capability file",
    sectionKey: "studyInputs",
    keywords:
      "input capability evidence sidecar csv screen keyguard source order parry toth zhu schoedel study inputs",
  },
  {
    key: "__demoMode",
    label: "Demo mode (hide labels)",
    sectionKey: "management",
    keywords: "demo mode hide file participant date labels pseudonymize privacy public screen",
  },
  {
    key: "__resetDefaults",
    label: "Reset all to defaults",
    sectionKey: "management",
    keywords: "reset defaults restore clear settings management",
  },
];

type Props = {
  query: string;
  /** Called with the CSS selector of the target section to scroll to + flash. */
  onNavigate?: (selector: string) => void;
};

export function SettingsSearchResults({ query, onNavigate }: Props): ReactElement | null {
  const normalized = query.trim().toLowerCase();
  if (!normalized) return null;

  const matches = ITEMS.filter((item) => item.keywords.includes(normalized));

  return (
    <div
      className="settings-search-results"
      aria-live="polite"
      data-testid="settings-search-results"
    >
      <strong>
        {matches.length
          ? `${matches.length} setting${matches.length === 1 ? "" : "s"} found`
          : "No settings found"}
      </strong>
      {matches.length ? (
        <div className="settings-search-results__grid">
          {matches.map((item) => (
            <button
              type="button"
              key={item.key}
              className="settings-search-result"
              data-testid="settings-search-result"
              onClick={() => onNavigate?.(SECTIONS[item.sectionKey].selector)}
            >
              <span>{item.label}</span>
              <small>{SECTIONS[item.sectionKey].label}</small>
            </button>
          ))}
        </div>
      ) : null}
    </div>
  );
}
