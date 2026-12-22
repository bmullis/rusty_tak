import { Command, Component, UiSchema } from "@effect/ui"
import type { View } from "@effect/ui"
import type { Html } from "@effect/ui/html"
import { Effect, Schema } from "effect"
import { formatRetentionSummary } from "./video_preview.ts"

export const AdminSection = Schema.Literals([
  "overview", "health", "sessions", "devices", "channels", "enrollments",
  "missions", "packages", "profiles", "plugins", "videos", "history", "audit"
])
export type AdminSection = typeof AdminSection.Type

export const ExpiryStatus = Schema.Literals(["expired", "within_24h", "within_7d", "ok", "unknown"])
export type ExpiryStatus = typeof ExpiryStatus.Type

export const ChannelMode = Schema.Literals(["send", "receive", "both"])
export type ChannelMode = typeof ChannelMode.Type

export const GrantMode = Schema.Literals(["send", "receive", "both", "none"])
export type GrantMode = typeof GrantMode.Type

export const DeviceGrant = Schema.Struct({
  channel: Schema.String,
  mode: ChannelMode
})
export type DeviceGrant = typeof DeviceGrant.Type

export const AdminDevice = Schema.Struct({
  id: Schema.String,
  name: Schema.NullOr(Schema.String),
  enabled: Schema.Boolean,
  admin: Schema.Boolean,
  source: Schema.Literals(["local", "directory"]),
  expiresAt: Schema.NullOr(Schema.Number),
  expiryStatus: ExpiryStatus,
  grants: Schema.Array(DeviceGrant)
})
export type AdminDevice = typeof AdminDevice.Type

export const AdminSession = Schema.Struct({
  sessionId: Schema.String,
  deviceId: Schema.String,
  deviceName: Schema.NullOr(Schema.String),
  callsign: Schema.NullOr(Schema.String),
  encoding: Schema.Literals(["xml", "tak-v1"]),
  connectedAt: Schema.String,
  lastActivityAt: Schema.NullOr(Schema.String),
  channels: Schema.Array(Schema.String),
  grants: Schema.Array(DeviceGrant),
  isSelf: Schema.Boolean
})
export type AdminSession = typeof AdminSession.Type

export const TemplateChannelSpec = Schema.Struct({
  channel: Schema.String,
  access: ChannelMode
})
export type TemplateChannelSpec = typeof TemplateChannelSpec.Type

export const AdminEnrollmentTemplate = Schema.Struct({
  name: Schema.String,
  createdAt: Schema.Number,
  channels: Schema.Array(TemplateChannelSpec)
})
export type AdminEnrollmentTemplate = typeof AdminEnrollmentTemplate.Type

export const ChannelMember = Schema.Struct({
  id: Schema.String,
  name: Schema.NullOr(Schema.String),
  enabled: Schema.Boolean,
  mode: ChannelMode
})
export type ChannelMember = typeof ChannelMember.Type

export const AdminChannel = Schema.Struct({
  name: Schema.String,
  memberCount: Schema.Number,
  senderCount: Schema.Number,
  receiverCount: Schema.Number,
  members: Schema.Array(ChannelMember)
})
export type AdminChannel = typeof AdminChannel.Type

export const AdminEnrollment = Schema.Struct({
  name: Schema.String,
  uid: Schema.String,
  expiresAt: Schema.Number,
  expiryStatus: ExpiryStatus,
  enabled: Schema.Boolean,
  expired: Schema.Boolean,
  directory: Schema.Boolean,
  issuedCount: Schema.Number,
  channels: Schema.Array(Schema.String)
})
export type AdminEnrollment = typeof AdminEnrollment.Type

export const BatchEnrollmentGrant = Schema.Struct({
  name: Schema.String,
  uid: Schema.String,
  expiresAt: Schema.Number,
  expiryStatus: ExpiryStatus,
  enabled: Schema.Boolean,
  expired: Schema.Boolean,
  directory: Schema.Boolean,
  issuedCount: Schema.Number,
  channels: Schema.Array(Schema.String),
  secret: Schema.String
})
export type BatchEnrollmentGrant = typeof BatchEnrollmentGrant.Type

export const BatchEnrollmentResult = Schema.Struct({
  templateName: Schema.NullOr(Schema.String),
  channels: Schema.Array(TemplateChannelSpec),
  grants: Schema.Array(BatchEnrollmentGrant)
})
export type BatchEnrollmentResult = typeof BatchEnrollmentResult.Type

export const DeviceExpiryCounts = Schema.Struct({
  expired: Schema.Number,
  within24h: Schema.Number,
  within7d: Schema.Number,
  ok: Schema.Number,
  unknown: Schema.Number
})
export const EnrollmentExpiryCounts = Schema.Struct({
  expired: Schema.Number,
  within24h: Schema.Number,
  within7d: Schema.Number,
  ok: Schema.Number
})
export const ExpiryRadar = Schema.Struct({
  devices: DeviceExpiryCounts,
  enrollments: EnrollmentExpiryCounts
})
export type ExpiryRadar = typeof ExpiryRadar.Type

export const OptionalCount = Schema.Struct({
  configured: Schema.Boolean,
  total: Schema.Number
})
export type OptionalCount = typeof OptionalCount.Type

export const VideoCount = Schema.Struct({
  configured: Schema.Boolean,
  total: Schema.Number,
  active: Schema.Number
})
export type VideoCount = typeof VideoCount.Type

export const AdminVideoFeed = Schema.Struct({
  uid: Schema.String,
  alias: Schema.String,
  protocol: Schema.String,
  url: Schema.String,
  host: Schema.String,
  port: Schema.NullOr(Schema.Number),
  path: Schema.String,
  active: Schema.Boolean,
  channel: Schema.String,
  createdAt: Schema.String,
  updatedAt: Schema.String
})
export type AdminVideoFeed = typeof AdminVideoFeed.Type

export const HistoryCount = Schema.Struct({
  configured: Schema.Boolean,
  total: Schema.Number,
  tracks: Schema.Number,
  retentionHours: Schema.NullOr(Schema.Number)
})
export type HistoryCount = typeof HistoryCount.Type

export const AdminHistory = Schema.Struct({
  configured: Schema.Boolean,
  recordCount: Schema.Number,
  trackCount: Schema.Number,
  retentionHours: Schema.NullOr(Schema.Number),
  maxRows: Schema.Number,
  oldestAt: Schema.NullOr(Schema.String),
  newestAt: Schema.NullOr(Schema.String)
})
export type AdminHistory = typeof AdminHistory.Type

export const HistoryPruneResult = Schema.Struct({
  prunedCount: Schema.Number,
  remainingCount: Schema.Number,
  retentionHours: Schema.Number
})
export type HistoryPruneResult = typeof HistoryPruneResult.Type

export const MissionSubscription = Schema.Struct({
  identity: Schema.String,
  name: Schema.NullOr(Schema.String),
  uid: Schema.NullOr(Schema.String),
  username: Schema.NullOr(Schema.String),
  createdAt: Schema.String,
  role: Schema.Literals(["owner", "subscriber"])
})
export type MissionSubscription = typeof MissionSubscription.Type

export const MissionContent = Schema.Struct({
  kind: Schema.Literals(["hash", "uid"]),
  key: Schema.String,
  label: Schema.String,
  creatorUid: Schema.NullOr(Schema.String),
  timestamp: Schema.NullOr(Schema.String),
  mimeType: Schema.NullOr(Schema.String),
  sizeBytes: Schema.NullOr(Schema.Number)
})
export type MissionContent = typeof MissionContent.Type

export const AdminMission = Schema.Struct({
  name: Schema.String,
  guid: Schema.String,
  description: Schema.String,
  channel: Schema.String,
  channels: Schema.Array(Schema.String),
  tool: Schema.String,
  owner: Schema.String,
  ownerName: Schema.NullOr(Schema.String),
  creator: Schema.String,
  createdAt: Schema.String,
  subscriptionCount: Schema.Number,
  contentCount: Schema.Number,
  changeCount: Schema.Number,
  subscriptions: Schema.Array(MissionSubscription),
  contents: Schema.Array(MissionContent)
})
export type AdminMission = typeof AdminMission.Type

export const AdminPackage = Schema.Struct({
  hash: Schema.String,
  name: Schema.String,
  filename: Schema.String,
  mimeType: Schema.String,
  sizeBytes: Schema.Number,
  owner: Schema.String,
  ownerName: Schema.NullOr(Schema.String),
  creator: Schema.NullOr(Schema.String),
  channel: Schema.String,
  createdAt: Schema.String,
  keywords: Schema.Array(Schema.String)
})
export type AdminPackage = typeof AdminPackage.Type

export const AdminProfile = Schema.Struct({
  identity: Schema.String,
  name: Schema.String,
  deviceName: Schema.NullOr(Schema.String),
  deviceEnabled: Schema.Boolean,
  channel: Schema.NullOr(Schema.String),
  channels: Schema.Array(Schema.String),
  sha256: Schema.String,
  sizeBytes: Schema.Number,
  fileCount: Schema.Number,
  files: Schema.Array(Schema.String)
})
export type AdminProfile = typeof AdminProfile.Type

export const AdminPlugin = Schema.Struct({
  filename: Schema.String,
  package: Schema.String,
  name: Schema.String,
  version: Schema.String,
  revision: Schema.Number,
  channel: Schema.String,
  repository: Schema.String,
  description: Schema.String,
  takPrerequisite: Schema.String,
  minSdk: Schema.Number,
  hash: Schema.String,
  sizeBytes: Schema.Number,
  iconBytes: Schema.Number,
  enabled: Schema.Boolean
})
export type AdminPlugin = typeof AdminPlugin.Type

export const AdminAuditEntry = Schema.Struct({
  seq: Schema.Number,
  timestampMs: Schema.Number,
  event: Schema.String,
  outcome: Schema.String,
  actor: Schema.String,
  identity: Schema.String,
  session: Schema.String
})
export type AdminAuditEntry = typeof AdminAuditEntry.Type

export const AdminAuditPayload = Schema.Struct({
  entries: Schema.Array(AdminAuditEntry),
  totalBuffered: Schema.Number,
  capacity: Schema.Number
})
export type AdminAuditPayload = typeof AdminAuditPayload.Type

export const AuditFilter = Schema.Struct({
  event: Schema.String,
  outcome: Schema.String,
  actor: Schema.String,
  limit: Schema.Number
})
export type AuditFilter = typeof AuditFilter.Type

export const AdminStatus = Schema.Struct({
  ready: Schema.Boolean,
  connectionLimit: Schema.Number,
  connections: Schema.Number,
  sessions: Schema.Number,
  accepted: Schema.Number,
  closed: Schema.Number,
  capacityRejected: Schema.Number,
  authenticationRejected: Schema.Number,
  authorizationRejected: Schema.Number,
  deliveries: Schema.Number,
  delivered: Schema.Number,
  dropped: Schema.Number,
  pending: Schema.Number,
  actor: Schema.String,
  onboardingPackageConfigured: Schema.Boolean,
  expiryRadar: ExpiryRadar,
  counts: Schema.Struct({
    devices: Schema.Struct({
      total: Schema.Number,
      enabled: Schema.Number,
      disabled: Schema.Number,
      admins: Schema.Number
    }),
    channels: Schema.Struct({
      total: Schema.Number,
      memberships: Schema.Number
    }),
    enrollments: Schema.Struct({
      total: Schema.Number,
      active: Schema.Number,
      disabled: Schema.Number,
      expired: Schema.Number
    }),
    missions: OptionalCount,
    packages: OptionalCount,
    profiles: OptionalCount,
    plugins: OptionalCount,
    videos: VideoCount,
    history: HistoryCount
  })
})
export type AdminStatus = typeof AdminStatus.Type

export const AdminFederationHealth = Schema.Struct({
  configured: Schema.Boolean,
  transport: Schema.NullOr(Schema.String),
  bindAddr: Schema.NullOr(Schema.String),
  connectAddr: Schema.NullOr(Schema.String),
  peerIdentity: Schema.NullOr(Schema.String),
  channel: Schema.NullOr(Schema.String),
  hostname: Schema.NullOr(Schema.String),
  connected: Schema.Boolean,
  linkState: Schema.String,
  lastActivityAt: Schema.NullOr(Schema.String)
})
export type AdminFederationHealth = typeof AdminFederationHealth.Type

export const AdminUdpIngestHealth = Schema.Struct({
  configured: Schema.Boolean,
  bindAddr: Schema.NullOr(Schema.String),
  identity: Schema.NullOr(Schema.String),
  acceptedCount: Schema.Number,
  deniedCount: Schema.Number,
  malformedCount: Schema.Number,
  lastAcceptedAt: Schema.NullOr(Schema.String)
})
export type AdminUdpIngestHealth = typeof AdminUdpIngestHealth.Type

export const AdminStoreHealth = Schema.Struct({
  configured: Schema.Boolean,
  sizeBytes: Schema.NullOr(Schema.Number),
  itemCount: Schema.NullOr(Schema.Number),
  activeCount: Schema.NullOr(Schema.Number),
  retentionHours: Schema.NullOr(Schema.Number),
  maxAgeSecs: Schema.NullOr(Schema.Number),
  sharedStore: Schema.NullOr(Schema.String)
})
export type AdminStoreHealth = typeof AdminStoreHealth.Type

export const AdminHealth = Schema.Struct({
  ready: Schema.Boolean,
  federation: AdminFederationHealth,
  udpIngest: AdminUdpIngestHealth,
  stores: Schema.Struct({
    devices: AdminStoreHealth,
    history: AdminStoreHealth,
    videos: AdminStoreHealth,
    emergencies: AdminStoreHealth,
    geofences: AdminStoreHealth,
    missions: AdminStoreHealth,
    packages: AdminStoreHealth,
    profiles: AdminStoreHealth,
    plugins: AdminStoreHealth
  })
})
export type AdminHealth = typeof AdminHealth.Type

export const AdminSnapshot = Schema.Struct({
  status: AdminStatus,
  health: AdminHealth,
  sessions: Schema.Array(AdminSession),
  devices: Schema.Array(AdminDevice),
  channels: Schema.Array(AdminChannel),
  enrollments: Schema.Array(AdminEnrollment),
  templates: Schema.Array(AdminEnrollmentTemplate),
  missionsConfigured: Schema.Boolean,
  missions: Schema.Array(AdminMission),
  packagesConfigured: Schema.Boolean,
  packages: Schema.Array(AdminPackage),
  profilesConfigured: Schema.Boolean,
  profiles: Schema.Array(AdminProfile),
  pluginsConfigured: Schema.Boolean,
  plugins: Schema.Array(AdminPlugin),
  videosConfigured: Schema.Boolean,
  videos: Schema.Array(AdminVideoFeed),
  history: AdminHistory,
  audit: AdminAuditPayload,
  actor: Schema.String
})
export type AdminSnapshot = typeof AdminSnapshot.Type

export const AdminDraft = Schema.Union([
  Schema.Struct({
    kind: Schema.Literal("register-device"),
    name: Schema.String,
    certificate: Schema.String
  }),
  Schema.Struct({
    kind: Schema.Literal("create-channel"),
    name: Schema.String
  }),
  Schema.Struct({
    kind: Schema.Literal("create-enrollment"),
    name: Schema.String,
    uid: Schema.String,
    ttlSeconds: Schema.Number
  }),
  Schema.Struct({
    kind: Schema.Literal("create-template"),
    name: Schema.String,
    channels: Schema.Array(TemplateChannelSpec)
  }),
  Schema.Struct({
    kind: Schema.Literal("batch-enrollment"),
    lines: Schema.String,
    ttlSeconds: Schema.Number,
    templateName: Schema.String
  }),
  Schema.Struct({
    kind: Schema.Literal("onboarding-package"),
    name: Schema.String,
    host: Schema.String,
    port: Schema.String,
    enrollmentPort: Schema.String
  }),
  Schema.Struct({
    kind: Schema.Literal("add-video"),
    uid: Schema.String,
    alias: Schema.String,
    url: Schema.String,
    channel: Schema.String,
    active: Schema.Boolean
  })
])
export type AdminDraft = typeof AdminDraft.Type

export const AdminConfirm = Schema.Union([
  Schema.Struct({
    kind: Schema.Literal("disconnect-session"),
    sessionId: Schema.String,
    label: Schema.String,
    isSelf: Schema.Boolean
  }),
  Schema.Struct({
    kind: Schema.Literal("disable-device"),
    id: Schema.String,
    label: Schema.String
  }),
  Schema.Struct({
    kind: Schema.Literal("bulk-disable-devices"),
    deviceIds: Schema.Array(Schema.String)
  }),
  Schema.Struct({
    kind: Schema.Literal("remove-grant"),
    channel: Schema.String,
    deviceId: Schema.String,
    deviceLabel: Schema.String
  }),
  Schema.Struct({
    kind: Schema.Literal("disable-enrollment"),
    name: Schema.String
  }),
  Schema.Struct({
    kind: Schema.Literal("delete-template"),
    name: Schema.String
  }),
  Schema.Struct({
    kind: Schema.Literal("delete-video"),
    uid: Schema.String,
    alias: Schema.String
  }),
  Schema.Struct({
    kind: Schema.Literal("prune-history")
  })
])
export type AdminConfirm = typeof AdminConfirm.Type

export const CreatedEnrollmentSecret = Schema.Struct({
  name: Schema.String,
  uid: Schema.String,
  secret: Schema.String,
  expiresAt: Schema.Number
})
export type CreatedEnrollmentSecret = typeof CreatedEnrollmentSecret.Type

export const AdminState = Schema.Struct({
  section: AdminSection,
  loading: Schema.Boolean,
  loadedAt: Schema.NullOr(Schema.Number),
  error: Schema.String,
  errorSticky: Schema.Boolean,
  status: Schema.NullOr(AdminStatus),
  health: AdminHealth,
  actor: Schema.String,
  sessions: Schema.Array(AdminSession),
  devices: Schema.Array(AdminDevice),
  channels: Schema.Array(AdminChannel),
  enrollments: Schema.Array(AdminEnrollment),
  templates: Schema.Array(AdminEnrollmentTemplate),
  missionsConfigured: Schema.Boolean,
  missions: Schema.Array(AdminMission),
  packagesConfigured: Schema.Boolean,
  packages: Schema.Array(AdminPackage),
  profilesConfigured: Schema.Boolean,
  profiles: Schema.Array(AdminProfile),
  pluginsConfigured: Schema.Boolean,
  plugins: Schema.Array(AdminPlugin),
  videosConfigured: Schema.Boolean,
  videos: Schema.Array(AdminVideoFeed),
  history: AdminHistory,
  auditEntries: Schema.Array(AdminAuditEntry),
  auditTotalBuffered: Schema.Number,
  auditCapacity: Schema.Number,
  auditFilter: AuditFilter,
  query: Schema.String,
  selectedId: Schema.NullOr(Schema.String),
  bulkDeviceIds: Schema.Array(Schema.String),
  bulkChannel: Schema.String,
  bulkAccess: GrantMode,
  draft: Schema.NullOr(AdminDraft),
  confirm: Schema.NullOr(AdminConfirm),
  busy: Schema.NullOr(Schema.String),
  addMemberDeviceId: Schema.String,
  addMemberMode: ChannelMode,
  missionChannelDraft: Schema.String,
  createdSecret: Schema.NullOr(CreatedEnrollmentSecret),
  batchResult: Schema.NullOr(BatchEnrollmentResult),
  copiedSecret: Schema.Boolean,
  copiedHash: Schema.NullOr(Schema.String)
})
export type AdminState = typeof AdminState.Type

export const defaultAuditFilter: AuditFilter = {
  event: "",
  outcome: "",
  actor: "",
  limit: 100
}

export const emptyAdminHistory: AdminHistory = {
  configured: false,
  recordCount: 0,
  trackCount: 0,
  retentionHours: null,
  maxRows: 100000,
  oldestAt: null,
  newestAt: null
}

const emptyStoreHealth: AdminStoreHealth = {
  configured: false,
  sizeBytes: null,
  itemCount: null,
  activeCount: null,
  retentionHours: null,
  maxAgeSecs: null,
  sharedStore: null
}

export const emptyAdminHealth: AdminHealth = {
  ready: false,
  federation: {
    configured: false,
    transport: null,
    bindAddr: null,
    connectAddr: null,
    peerIdentity: null,
    channel: null,
    hostname: null,
    connected: false,
    linkState: "unconfigured",
    lastActivityAt: null
  },
  udpIngest: {
    configured: false,
    bindAddr: null,
    identity: null,
    acceptedCount: 0,
    deniedCount: 0,
    malformedCount: 0,
    lastAcceptedAt: null
  },
  stores: {
    devices: emptyStoreHealth,
    history: emptyStoreHealth,
    videos: emptyStoreHealth,
    emergencies: emptyStoreHealth,
    geofences: emptyStoreHealth,
    missions: emptyStoreHealth,
    packages: emptyStoreHealth,
    profiles: emptyStoreHealth,
    plugins: emptyStoreHealth
  }
}

export const initialAdminState: AdminState = {
  section: "overview",
  loading: false,
  loadedAt: null,
  error: "",
  errorSticky: false,
  status: null,
  health: emptyAdminHealth,
  actor: "",
  sessions: [],
  devices: [],
  channels: [],
  enrollments: [],
  templates: [],
  missionsConfigured: false,
  missions: [],
  packagesConfigured: false,
  packages: [],
  profilesConfigured: false,
  profiles: [],
  pluginsConfigured: false,
  plugins: [],
  videosConfigured: false,
  videos: [],
  history: emptyAdminHistory,
  auditEntries: [],
  auditTotalBuffered: 0,
  auditCapacity: 500,
  auditFilter: defaultAuditFilter,
  query: "",
  selectedId: null,
  bulkDeviceIds: [],
  bulkChannel: "",
  bulkAccess: "both",
  draft: null,
  confirm: null,
  busy: null,
  addMemberDeviceId: "",
  addMemberMode: "both",
  missionChannelDraft: "",
  createdSecret: null,
  batchResult: null,
  copiedSecret: false,
  copiedHash: null
}

export const ENROLLMENT_TTLS = [
  [3600, "1 hour"],
  [24 * 3600, "24 hours"],
  [7 * 86400, "7 days"],
  [30 * 86400, "30 days"],
  [90 * 86400, "90 days"]
] as const

const SessionsPayload = Schema.Struct({
  actor: Schema.String,
  sessions: Schema.Array(AdminSession)
})
const DevicesPayload = Schema.Struct({
  actor: Schema.String,
  devices: Schema.Array(AdminDevice)
})
const ChannelsPayload = Schema.Struct({
  channels: Schema.Array(AdminChannel)
})
const EnrollmentsPayload = Schema.Struct({
  enrollments: Schema.Array(AdminEnrollment)
})
const TemplatesPayload = Schema.Struct({
  templates: Schema.Array(AdminEnrollmentTemplate)
})
const BulkResultPayload = Schema.Struct({
  updatedCount: Schema.Number
})
const MissionsPayload = Schema.Struct({
  configured: Schema.Boolean,
  missions: Schema.Array(AdminMission)
})
const PackagesPayload = Schema.Struct({
  configured: Schema.Boolean,
  packages: Schema.Array(AdminPackage)
})
const ProfilesPayload = Schema.Struct({
  configured: Schema.Boolean,
  profiles: Schema.Array(AdminProfile)
})
const PluginsPayload = Schema.Struct({
  configured: Schema.Boolean,
  plugins: Schema.Array(AdminPlugin)
})
const VideosPayload = Schema.Struct({
  configured: Schema.Boolean,
  feeds: Schema.Array(AdminVideoFeed)
})
const CreatedEnrollmentPayload = Schema.Struct({
  name: Schema.String,
  uid: Schema.String,
  expiresAt: Schema.Number,
  secret: Schema.String
})
const CreatedDevicePayload = Schema.Struct({
  id: Schema.String,
  name: Schema.String
})

const decodeStatus = Schema.decodeUnknownSync(AdminStatus)
const decodeHealth = Schema.decodeUnknownSync(AdminHealth)
const decodeSessions = Schema.decodeUnknownSync(SessionsPayload)
const decodeDevices = Schema.decodeUnknownSync(DevicesPayload)
const decodeChannels = Schema.decodeUnknownSync(ChannelsPayload)
const decodeEnrollments = Schema.decodeUnknownSync(EnrollmentsPayload)
const decodeTemplates = Schema.decodeUnknownSync(TemplatesPayload)
const decodeBulkResult = Schema.decodeUnknownSync(BulkResultPayload)
const decodeBatchResult = Schema.decodeUnknownSync(BatchEnrollmentResult)
const decodeMissions = Schema.decodeUnknownSync(MissionsPayload)
const decodePackages = Schema.decodeUnknownSync(PackagesPayload)
const decodeProfiles = Schema.decodeUnknownSync(ProfilesPayload)
const decodePlugins = Schema.decodeUnknownSync(PluginsPayload)
const decodeVideos = Schema.decodeUnknownSync(VideosPayload)
const decodeVideoFeed = Schema.decodeUnknownSync(AdminVideoFeed)
const decodeHistory = Schema.decodeUnknownSync(AdminHistory)
const decodeHistoryPrune = Schema.decodeUnknownSync(HistoryPruneResult)
const decodeAudit = Schema.decodeUnknownSync(AdminAuditPayload)
const decodeCreatedEnrollment = Schema.decodeUnknownSync(CreatedEnrollmentPayload)
const decodeCreatedDevice = Schema.decodeUnknownSync(CreatedDevicePayload)

export type ApiResult<T> =
  | { readonly ok: true; readonly data: T }
  | { readonly ok: false; readonly error: string; readonly status?: number }

async function readError(response: Response): Promise<string> {
  const reply = await response.json().catch(() => null) as { error?: string } | null
  return reply?.error ?? `Request failed (${response.status}).`
}

async function fetchJson(path: string, init?: RequestInit): Promise<ApiResult<unknown>> {
  try {
    const response = await fetch(path, {
      ...init,
      signal: AbortSignal.timeout(5000)
    })
    if (response.ok) {
      return { ok: true, data: await response.json() }
    }
    return { ok: false, error: await readError(response), status: response.status }
  } catch {
    return { ok: false, error: "Rusty TAK did not answer. Try again." }
  }
}

function auditQueryPath(filter: AuditFilter): string {
  const params = new URLSearchParams()
  if (filter.event) params.set("event", filter.event)
  if (filter.outcome) params.set("outcome", filter.outcome)
  if (filter.actor) params.set("actor", filter.actor)
  params.set("limit", String(filter.limit))
  return `/map/api/admin/audit?${params.toString()}`
}

export async function fetchAuditLog(filter: AuditFilter): Promise<ApiResult<AdminAuditPayload>> {
  const res = await fetchJson(auditQueryPath(filter))
  if (!res.ok) return res
  try {
    return { ok: true, data: decodeAudit(res.data) }
  } catch {
    return { ok: false, error: "Received unexpected audit log payload from Rusty TAK." }
  }
}

export async function fetchAdminSnapshot(
  auditFilter: AuditFilter = defaultAuditFilter
): Promise<ApiResult<AdminSnapshot>> {
  const [
    statusRes,
    healthRes,
    sessionsRes,
    devicesRes,
    channelsRes,
    enrollmentsRes,
    templatesRes,
    missionsRes,
    packagesRes,
    profilesRes,
    pluginsRes,
    videosRes,
    historyRes,
    auditRes
  ] = await Promise.all([
    fetchJson("/map/api/admin/status"),
    fetchJson("/map/api/admin/health"),
    fetchJson("/map/api/admin/sessions"),
    fetchJson("/map/api/admin/devices"),
    fetchJson("/map/api/admin/channels"),
    fetchJson("/map/api/admin/enrollments"),
    fetchJson("/map/api/admin/enrollment-templates"),
    fetchJson("/map/api/admin/missions"),
    fetchJson("/map/api/admin/packages"),
    fetchJson("/map/api/admin/profiles"),
    fetchJson("/map/api/admin/plugins"),
    fetchJson("/map/api/admin/videos"),
    fetchJson("/map/api/admin/history"),
    fetchJson(auditQueryPath(auditFilter))
  ])
  if (!statusRes.ok) return statusRes
  if (!healthRes.ok) return healthRes
  if (!sessionsRes.ok) return sessionsRes
  if (!devicesRes.ok) return devicesRes
  if (!channelsRes.ok) return channelsRes
  if (!enrollmentsRes.ok) return enrollmentsRes
  if (!templatesRes.ok) return templatesRes
  if (!missionsRes.ok) return missionsRes
  if (!packagesRes.ok) return packagesRes
  if (!profilesRes.ok) return profilesRes
  if (!pluginsRes.ok) return pluginsRes
  if (!videosRes.ok) return videosRes
  if (!historyRes.ok) return historyRes
  if (!auditRes.ok) return auditRes
  try {
    const status = decodeStatus(statusRes.data)
    const health = decodeHealth(healthRes.data)
    const sessionsPayload = decodeSessions(sessionsRes.data)
    const devicesPayload = decodeDevices(devicesRes.data)
    const channelsPayload = decodeChannels(channelsRes.data)
    const enrollmentsPayload = decodeEnrollments(enrollmentsRes.data)
    const templatesPayload = decodeTemplates(templatesRes.data)
    const missionsPayload = decodeMissions(missionsRes.data)
    const packagesPayload = decodePackages(packagesRes.data)
    const profilesPayload = decodeProfiles(profilesRes.data)
    const pluginsPayload = decodePlugins(pluginsRes.data)
    const videosPayload = decodeVideos(videosRes.data)
    const history = decodeHistory(historyRes.data)
    const audit = decodeAudit(auditRes.data)
    return {
      ok: true,
      data: {
        status,
        health,
        sessions: sessionsPayload.sessions,
        devices: devicesPayload.devices,
        channels: channelsPayload.channels,
        enrollments: enrollmentsPayload.enrollments,
        templates: templatesPayload.templates,
        missionsConfigured: missionsPayload.configured,
        missions: missionsPayload.missions,
        packagesConfigured: packagesPayload.configured,
        packages: packagesPayload.packages,
        profilesConfigured: profilesPayload.configured,
        profiles: profilesPayload.profiles,
        pluginsConfigured: pluginsPayload.configured,
        plugins: pluginsPayload.plugins,
        videosConfigured: videosPayload.configured,
        videos: videosPayload.feeds,
        history,
        audit,
        actor: devicesPayload.actor || status.actor
      }
    }
  } catch {
    return { ok: false, error: "Received unexpected admin payload from Rusty TAK." }
  }
}

function triggerBlobDownload(blob: Blob, filename: string) {
  const url = URL.createObjectURL(blob)
  const anchor = document.createElement("a")
  anchor.href = url
  anchor.download = filename
  anchor.style.display = "none"
  document.body.appendChild(anchor)
  anchor.click()
  anchor.remove()
  setTimeout(() => URL.revokeObjectURL(url), 1000)
}

export async function postDisconnectSession(sessionId: string): Promise<ApiResult<null>> {
  const res = await fetchJson(`/map/api/admin/sessions/${encodeURIComponent(sessionId)}/disconnect`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({})
  })
  return res.ok ? { ok: true, data: null } : res
}

export async function postBulkDeviceGrants(
  deviceIds: readonly string[],
  channel: string,
  access: GrantMode
): Promise<ApiResult<number>> {
  const res = await fetchJson("/map/api/admin/devices/bulk-grants", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ deviceIds, channel, access })
  })
  if (!res.ok) return res
  try {
    return { ok: true, data: decodeBulkResult(res.data).updatedCount }
  } catch {
    return { ok: false, error: "Received unexpected response updating bulk grants." }
  }
}

export async function postBulkDeviceStatus(
  deviceIds: readonly string[],
  enabled: boolean
): Promise<ApiResult<number>> {
  const res = await fetchJson("/map/api/admin/devices/bulk-status", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ deviceIds, enabled })
  })
  if (!res.ok) return res
  try {
    return { ok: true, data: decodeBulkResult(res.data).updatedCount }
  } catch {
    return { ok: false, error: "Received unexpected response updating bulk device status." }
  }
}

export async function postCreateTemplate(
  name: string,
  channels: readonly TemplateChannelSpec[]
): Promise<ApiResult<null>> {
  const res = await fetchJson("/map/api/admin/enrollment-templates", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name, channels })
  })
  return res.ok ? { ok: true, data: null } : res
}

export async function deleteTemplate(name: string): Promise<ApiResult<null>> {
  const res = await fetchJson(`/map/api/admin/enrollment-templates/${encodeURIComponent(name)}`, {
    method: "DELETE",
    headers: { "Content-Type": "application/json" }
  })
  return res.ok ? { ok: true, data: null } : res
}

export function parseBatchEnrollmentLines(
  raw: string,
  ttlSeconds: number
): { ok: true; grants: Array<{ name: string; uid?: string; ttlSeconds: number }> } | { ok: false; error: string } {
  const lines = raw
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l.length > 0 && !l.startsWith("#"))
  if (lines.length === 0) {
    return { ok: false, error: "Enter at least one grant name (one per line)." }
  }
  if (lines.length > 50) {
    return { ok: false, error: "At most 50 grants can be created in one batch." }
  }
  const grants: Array<{ name: string; uid?: string; ttlSeconds: number }> = []
  for (const line of lines) {
    const parts = line.split(",").map((p) => p.trim())
    if (parts.length > 2 || !parts[0]) {
      return { ok: false, error: `Invalid line "${line}". Use "name" or "name,uid".` }
    }
    const entry: { name: string; uid?: string; ttlSeconds: number } = {
      name: parts[0],
      ttlSeconds
    }
    if (parts[1]) entry.uid = parts[1]
    grants.push(entry)
  }
  return { ok: true, grants }
}

export async function postBatchEnrollments(
  grants: ReadonlyArray<{ readonly name: string; readonly uid?: string | undefined; readonly ttlSeconds: number }>,
  templateName: string
): Promise<ApiResult<BatchEnrollmentResult>> {
  const payload: {
    grants: ReadonlyArray<{ readonly name: string; readonly uid?: string; readonly ttlSeconds: number }>
    templateName?: string
  } = {
    grants: grants.map((g) => (g.uid !== undefined ? { name: g.name, uid: g.uid, ttlSeconds: g.ttlSeconds } : { name: g.name, ttlSeconds: g.ttlSeconds }))
  }
  if (templateName.trim()) payload.templateName = templateName.trim()
  const res = await fetchJson("/map/api/admin/enrollments/batch", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload)
  })
  if (!res.ok) return res
  try {
    return { ok: true, data: decodeBatchResult(res.data) }
  } catch {
    return { ok: false, error: "Received unexpected response creating batch enrollments." }
  }
}

export async function downloadOnboardingPackage(
  name: string,
  host: string,
  port?: number,
  enrollmentPort?: number
): Promise<ApiResult<null>> {
  try {
    const payload: { name: string; host: string; port?: number; enrollmentPort?: number } = {
      name: name.trim(),
      host: host.trim()
    }
    if (port !== undefined) payload.port = port
    if (enrollmentPort !== undefined) payload.enrollmentPort = enrollmentPort
    const response = await fetch("/map/api/admin/enrollments/package", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
      signal: AbortSignal.timeout(10000)
    })
    if (!response.ok) {
      return { ok: false, error: await readError(response), status: response.status }
    }
    const blob = await response.blob()
    triggerBlobDownload(blob, `rusty-tak-${payload.name}-onboarding.zip`)
    return { ok: true, data: null }
  } catch {
    return { ok: false, error: "Rusty TAK did not answer. Try again." }
  }
}

export async function downloadAuditExport(
  format: "jsonl" | "csv",
  filter: AuditFilter
): Promise<ApiResult<null>> {
  try {
    const params = new URLSearchParams({ format })
    if (filter.event) params.set("event", filter.event)
    if (filter.outcome) params.set("outcome", filter.outcome)
    if (filter.actor) params.set("actor", filter.actor)
    const response = await fetch(`/map/api/admin/audit/export?${params.toString()}`, {
      signal: AbortSignal.timeout(10000)
    })
    if (!response.ok) {
      return { ok: false, error: await readError(response), status: response.status }
    }
    const blob = await response.blob()
    triggerBlobDownload(blob, format === "jsonl" ? "rusty-tak-audit.jsonl" : "rusty-tak-audit.csv")
    return { ok: true, data: null }
  } catch {
    return { ok: false, error: "Rusty TAK did not answer. Try again." }
  }
}

function csvSafeCell(raw: string): string {
  const needsGuard = /^[=+\-@\t\r]/.test(raw) || /^\s+[=+\-@\t\r]/.test(raw)
  const safe = needsGuard ? `'${raw}` : raw
  if (needsGuard || /[",\r\n]/.test(safe)) {
    return `"${safe.replaceAll("\"", "\"\"")}"`
  }
  return safe
}

export function downloadBatchManifest(result: BatchEnrollmentResult, format: "json" | "csv") {
  if (format === "json") {
    const payload = {
      generatedAt: new Date().toISOString(),
      templateName: result.templateName,
      channels: result.channels,
      grants: result.grants.map((g) => ({
        name: g.name,
        uid: g.uid,
        expiresAt: new Date(g.expiresAt * 1000).toISOString(),
        channels: g.channels,
        secret: g.secret
      }))
    }
    const blob = new Blob([`${JSON.stringify(payload, null, 2)}\n`], { type: "application/json;charset=utf-8" })
    triggerBlobDownload(blob, "rusty-tak-enrollment-manifest.json")
    return
  }
  const rows = [
    "name,uid,expires_at,channels,secret",
    ...result.grants.map((g) => [
      csvSafeCell(g.name),
      csvSafeCell(g.uid),
      csvSafeCell(new Date(g.expiresAt * 1000).toISOString()),
      csvSafeCell(g.channels.join(";")),
      csvSafeCell(g.secret)
    ].join(","))
  ]
  const blob = new Blob([`${rows.join("\r\n")}\r\n`], { type: "text/csv;charset=utf-8" })
  triggerBlobDownload(blob, "rusty-tak-enrollment-manifest.csv")
}

export async function postVideoFeed(
  uid: string,
  alias: string,
  url: string,
  channel: string,
  active: boolean
): Promise<ApiResult<AdminVideoFeed>> {
  const res = await fetchJson("/map/api/admin/videos", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ uid, alias, url, channel, active })
  })
  if (!res.ok) return res
  try {
    return { ok: true, data: decodeVideoFeed(res.data) }
  } catch {
    return { ok: false, error: "Received unexpected response saving video feed." }
  }
}

export async function postVideoActive(uid: string, active: boolean): Promise<ApiResult<AdminVideoFeed>> {
  const res = await fetchJson(`/map/api/admin/videos/${encodeURIComponent(uid)}/active`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ active })
  })
  if (!res.ok) return res
  try {
    return { ok: true, data: decodeVideoFeed(res.data) }
  } catch {
    return { ok: false, error: "Received unexpected response updating video feed." }
  }
}

export async function deleteVideoFeed(uid: string): Promise<ApiResult<null>> {
  const res = await fetchJson(`/map/api/admin/videos/${encodeURIComponent(uid)}`, {
    method: "DELETE",
    headers: { "Content-Type": "application/json" }
  })
  return res.ok ? { ok: true, data: null } : res
}

export async function postPruneHistory(retentionHours?: number): Promise<ApiResult<HistoryPruneResult>> {
  const payload = retentionHours !== undefined ? { retentionHours } : {}
  const res = await fetchJson("/map/api/admin/history/prune", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload)
  })
  if (!res.ok) return res
  try {
    return { ok: true, data: decodeHistoryPrune(res.data) }
  } catch {
    return { ok: false, error: "Received unexpected response pruning track history." }
  }
}

export async function downloadHistoryExport(
  format: "kml" | "geojson",
  uid?: string
): Promise<ApiResult<null>> {
  try {
    const params = new URLSearchParams({ format })
    if (uid) params.set("uid", uid)
    const response = await fetch(`/map/api/history?${params.toString()}`, {
      signal: AbortSignal.timeout(10000)
    })
    if (!response.ok) {
      return { ok: false, error: await readError(response), status: response.status }
    }
    const blob = await response.blob()
    const url = URL.createObjectURL(blob)
    const anchor = document.createElement("a")
    anchor.href = url
    anchor.download = format === "kml" ? "rusty-tak-history.kml" : "rusty-tak-history.geojson"
    anchor.style.display = "none"
    document.body.appendChild(anchor)
    anchor.click()
    anchor.remove()
    setTimeout(() => URL.revokeObjectURL(url), 1000)
    return { ok: true, data: null }
  } catch {
    return { ok: false, error: "Rusty TAK did not answer. Try again." }
  }
}

export async function putMissionChannel(name: string, channel: string): Promise<ApiResult<null>> {
  const res = await fetchJson(`/map/api/admin/missions/${encodeURIComponent(name)}/channel`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ channel })
  })
  return res.ok ? { ok: true, data: null } : res
}

export async function postRegisterDevice(
  name: string,
  certificate: string
): Promise<ApiResult<{ readonly id: string; readonly name: string }>> {
  const res = await fetchJson("/map/api/admin/devices", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name, certificate })
  })
  if (!res.ok) return res
  try {
    return { ok: true, data: decodeCreatedDevice(res.data) }
  } catch {
    return { ok: false, error: "Received unexpected response registering local user." }
  }
}

export async function postDeviceStatus(id: string, enabled: boolean): Promise<ApiResult<null>> {
  const res = await fetchJson(`/map/api/admin/devices/${encodeURIComponent(id)}/status`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ enabled })
  })
  return res.ok ? { ok: true, data: null } : res
}

export async function postCreateChannel(name: string): Promise<ApiResult<null>> {
  const res = await fetchJson("/map/api/admin/channels", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name })
  })
  return res.ok ? { ok: true, data: null } : res
}

export async function putChannelGrant(
  channel: string,
  id: string,
  mode: GrantMode
): Promise<ApiResult<null>> {
  const res = await fetchJson(`/map/api/admin/channels/${encodeURIComponent(channel)}/grants`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ id, mode })
  })
  return res.ok ? { ok: true, data: null } : res
}

export async function postCreateEnrollment(
  name: string,
  uid: string,
  ttlSeconds: number
): Promise<ApiResult<CreatedEnrollmentSecret>> {
  const payload: { name: string; ttlSeconds: number; uid?: string } = { name, ttlSeconds }
  if (uid.trim()) payload.uid = uid.trim()
  const res = await fetchJson("/map/api/admin/enrollments", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload)
  })
  if (!res.ok) return res
  try {
    return { ok: true, data: decodeCreatedEnrollment(res.data) }
  } catch {
    return { ok: false, error: "Received unexpected response creating enrollment grant." }
  }
}

export async function postDisableEnrollment(name: string): Promise<ApiResult<null>> {
  const res = await fetchJson(`/map/api/admin/enrollments/${encodeURIComponent(name)}/disable`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({})
  })
  return res.ok ? { ok: true, data: null } : res
}

export function shortFingerprint(id: string): string {
  return id.length > 16 ? `${id.slice(0, 8)}…${id.slice(-6)}` : id
}

export function deviceDisplayName(device: { readonly id: string; readonly name: string | null }): string {
  return device.name ?? shortFingerprint(device.id)
}

export function modeBadge(mode: ChannelMode): string {
  switch (mode) {
    case "both": return "IN+OUT"
    case "send": return "OUT"
    case "receive": return "IN"
  }
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`
  return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`
}

export function auditOutcomeTone(outcome: string): "live" | "warn" | "danger" | "neutral" {
  switch (outcome) {
    case "forbidden":
    case "unauthenticated":
    case "rejected":
    case "csrf_rejected":
    case "self_disable_refused":
    case "denied_or_failed":
    case "create_denied":
    case "withdraw_denied":
    case "revoked_or_store_unavailable":
    case "failed":
      return "danger"
    case "expired":
    case "duplicate":
    case "removed":
    case "withdrawn":
    case "disabled":
    case "not_admitted":
    case "unavailable":
      return "warn"
    case "allowed":
    case "success":
    case "opened":
    case "committed":
    case "enabled":
    case "granted":
    case "issued":
    case "created":
    case "applied":
    case "initialized":
    case "published":
    case "replaced":
    case "both":
    case "send":
    case "receive":
    case "accepted":
    case "closed":
      return "live"
    default:
      return "neutral"
  }
}

function isoTimestamp<M>(
  h: Html.H<M>,
  iso: string | null | undefined,
  fmt: AdminFormatters<M>,
  zone: "local" | "utc" = "local"
): View.Input<M> {
  if (!iso) return "—"
  const ms = Date.parse(iso)
  return Number.isFinite(ms) ? fmt.timestamp(h, ms / 1000, zone) : iso
}

export interface AdminFormatters<M> {
  readonly timestamp: (h: Html.H<M>, seconds: number, zone?: "local" | "utc") => View.Input<M>
  readonly pendingLabel: (h: Html.H<M>, label: string) => ReadonlyArray<View.Input<M>>
  readonly now: number
}

export const AdminMessage = UiSchema.TaggedEnum({
  EnteredWorkspace: {},
  LeftWorkspace: {},
  Tick: {},
  SelectedSection: { section: AdminSection },
  RefreshRequested: {},
  Loaded: { snapshot: AdminSnapshot },
  AuditLoaded: { audit: AdminAuditPayload },
  LoadFailed: { reason: Schema.String, forbidden: Schema.Boolean },
  Searched: { query: Schema.String },
  SelectedItem: { id: Schema.NullOr(Schema.String) },
  OpenedDraft: { draft: AdminDraft },
  CancelledDraft: {},
  UpdatedRegisterName: { value: Schema.String },
  UpdatedRegisterCert: { value: Schema.String },
  SubmittedRegisterDevice: {},
  SucceededRegisterDevice: { id: Schema.String, name: Schema.String },
  RequestedDisableDevice: { id: Schema.String, label: Schema.String },
  EnabledDevice: { id: Schema.String, label: Schema.String },
  RequestedDisconnectSession: { sessionId: Schema.String, label: Schema.String, isSelf: Schema.Boolean },
  ToggledBulkDevice: { id: Schema.String },
  ToggledBulkSelectAll: { ids: Schema.Array(Schema.String) },
  ClearedBulkSelection: {},
  ChangedBulkChannel: { channel: Schema.String },
  ChangedBulkAccess: { access: GrantMode },
  SubmittedBulkGrants: {},
  RequestedBulkDisableDevices: {},
  UpdatedChannelName: { value: Schema.String },
  SubmittedCreateChannel: {},
  SucceededCreateChannel: { name: Schema.String },
  ChangedGrant: { channel: Schema.String, deviceId: Schema.String, deviceLabel: Schema.String, mode: GrantMode },
  ChangedAddMemberDevice: { id: Schema.String },
  ChangedAddMemberMode: { mode: ChannelMode },
  SubmittedAddMember: { channel: Schema.String },
  UpdatedEnrollmentName: { value: Schema.String },
  UpdatedEnrollmentUid: { value: Schema.String },
  UpdatedEnrollmentTtl: { seconds: Schema.Number },
  SubmittedCreateEnrollment: {},
  SucceededCreateEnrollment: { created: CreatedEnrollmentSecret },
  UpdatedTemplateName: { value: Schema.String },
  ChangedTemplateChannel: { channel: Schema.String, mode: GrantMode },
  SubmittedCreateTemplate: {},
  RequestedDeleteTemplate: { name: Schema.String },
  UpdatedBatchLines: { value: Schema.String },
  UpdatedBatchTtl: { seconds: Schema.Number },
  UpdatedBatchTemplate: { name: Schema.String },
  SubmittedBatchEnrollment: {},
  SucceededBatchEnrollment: { result: BatchEnrollmentResult },
  DownloadedBatchManifest: { format: Schema.Literals(["json", "csv"]) },
  DismissedBatchResult: {},
  UpdatedPackageDraft: { field: Schema.Literals(["name", "host", "port", "enrollmentPort"]), value: Schema.String },
  SubmittedOnboardingPackage: {},
  OnboardingPackageDone: { ok: Schema.Boolean, name: Schema.String, error: Schema.optional(Schema.String) },
  CopiedSecret: { secret: Schema.String },
  CopySecretDone: { ok: Schema.Boolean },
  DismissedSecret: {},
  RequestedDisableEnrollment: { name: Schema.String },
  ChangedMissionChannel: { channel: Schema.String },
  SubmittedMissionChannel: { name: Schema.String, channel: Schema.String },
  CopiedHash: { hash: Schema.String, label: Schema.String },
  CopyHashDone: { hash: Schema.String, label: Schema.String, ok: Schema.Boolean },
  UpdatedVideoDraft: { field: Schema.Literals(["uid", "alias", "url", "channel"]), value: Schema.String },
  ToggledVideoDraftActive: { active: Schema.Boolean },
  SubmittedAddVideo: {},
  SucceededAddVideo: { uid: Schema.String, alias: Schema.String },
  ToggledVideoActive: { uid: Schema.String, alias: Schema.String, active: Schema.Boolean },
  RequestedDeleteVideo: { uid: Schema.String, alias: Schema.String },
  ExportedHistory: { format: Schema.Literals(["kml", "geojson"]) },
  ExportHistoryDone: { format: Schema.Literals(["kml", "geojson"]), ok: Schema.Boolean, error: Schema.optional(Schema.String) },
  RequestedPruneHistory: {},
  ExportedAudit: { format: Schema.Literals(["jsonl", "csv"]) },
  ExportAuditDone: { format: Schema.Literals(["jsonl", "csv"]), ok: Schema.Boolean, error: Schema.optional(Schema.String) },
  ChangedAuditFilter: { field: Schema.Literals(["event", "outcome", "actor"]), value: Schema.String },
  ClearedAuditFilters: {},
  ConfirmedAction: {},
  CancelledConfirm: {},
  MutationSucceeded: { toast: Schema.String },
  MutationFailed: { reason: Schema.String }
})
export type AdminMessage = typeof AdminMessage.Type

export type AdminDispatch<M> = (message: AdminMessage) => M

export type AdminEffect =
  | { readonly kind: "load-snapshot"; readonly auditFilter: AuditFilter }
  | { readonly kind: "load-audit"; readonly auditFilter: AuditFilter }
  | { readonly kind: "register-device"; readonly name: string; readonly certificate: string }
  | { readonly kind: "device-status"; readonly id: string; readonly enabled: boolean; readonly label: string }
  | { readonly kind: "disconnect-session"; readonly sessionId: string; readonly label: string }
  | { readonly kind: "bulk-grants"; readonly deviceIds: ReadonlyArray<string>; readonly channel: string; readonly access: GrantMode }
  | { readonly kind: "bulk-status"; readonly deviceIds: ReadonlyArray<string>; readonly enabled: boolean }
  | { readonly kind: "create-channel"; readonly name: string }
  | { readonly kind: "set-grant"; readonly channel: string; readonly deviceId: string; readonly deviceLabel: string; readonly mode: GrantMode }
  | { readonly kind: "create-enrollment"; readonly name: string; readonly uid: string; readonly ttlSeconds: number }
  | { readonly kind: "disable-enrollment"; readonly name: string }
  | { readonly kind: "create-template"; readonly name: string; readonly channels: ReadonlyArray<TemplateChannelSpec> }
  | { readonly kind: "delete-template"; readonly name: string }
  | {
    readonly kind: "batch-enrollment"
    readonly grants: ReadonlyArray<{ readonly name: string; readonly uid?: string; readonly ttlSeconds: number }>
    readonly templateName: string
  }
  | { readonly kind: "download-batch-manifest"; readonly result: BatchEnrollmentResult; readonly format: "json" | "csv" }
  | { readonly kind: "download-onboarding-zip"; readonly name: string; readonly host: string; readonly port?: number; readonly enrollmentPort?: number }
  | { readonly kind: "copy-secret"; readonly secret: string }
  | { readonly kind: "set-mission-channel"; readonly name: string; readonly channel: string }
  | { readonly kind: "copy-hash"; readonly hash: string; readonly label: string }
  | { readonly kind: "save-video"; readonly uid: string; readonly alias: string; readonly url: string; readonly channel: string; readonly active: boolean }
  | { readonly kind: "toggle-video-active"; readonly uid: string; readonly alias: string; readonly active: boolean }
  | { readonly kind: "delete-video"; readonly uid: string; readonly alias: string }
  | { readonly kind: "export-history"; readonly format: "kml" | "geojson" }
  | { readonly kind: "prune-history" }
  | { readonly kind: "export-audit"; readonly format: "jsonl" | "csv"; readonly auditFilter: AuditFilter }

export interface AdminUpdateOptions {
  readonly now?: number
}

export interface AdminUpdateResult {
  readonly state: AdminState
  readonly effects: ReadonlyArray<AdminEffect>
  readonly toast?: string
  readonly dismissToast?: boolean
  readonly revokedAdmin?: boolean
}

export function adminUpdate(
  state: AdminState,
  message: AdminMessage,
  options?: AdminUpdateOptions
): AdminUpdateResult {
  const now = options?.now ?? Date.now()
  switch (message._tag) {
    case "EnteredWorkspace":
      return {
        state: { ...state, loading: true, error: "", errorSticky: false },
        effects: [{ kind: "load-snapshot", auditFilter: state.auditFilter }]
      }
    case "LeftWorkspace":
      return {
        state: {
          ...state,
          createdSecret: null,
          batchResult: null,
          copiedSecret: false,
          copiedHash: null,
          confirm: null
        },
        effects: []
      }
    case "Tick":
      if (state.busy !== null) return { state, effects: [] }
      if (state.section === "audit") {
        return {
          state: { ...state, loading: true },
          effects: [{ kind: "load-audit", auditFilter: state.auditFilter }]
        }
      }
      return {
        state: { ...state, loading: true },
        effects: [{ kind: "load-snapshot", auditFilter: state.auditFilter }]
      }
    case "SelectedSection": {
      const next: AdminState = {
        ...state,
        section: message.section,
        query: "",
        selectedId: null,
        bulkDeviceIds: [],
        draft: null,
        confirm: null,
        error: "",
        errorSticky: false,
        addMemberDeviceId: "",
        addMemberMode: "both",
        missionChannelDraft: "",
        createdSecret: null,
        batchResult: null,
        copiedSecret: false,
        copiedHash: null,
        loading: true
      }
      if (message.section === "audit" && state.loadedAt !== null) {
        return { state: next, effects: [{ kind: "load-audit", auditFilter: next.auditFilter }] }
      }
      return { state: next, effects: [{ kind: "load-snapshot", auditFilter: next.auditFilter }] }
    }
    case "RefreshRequested": {
      const next: AdminState = { ...state, loading: true, busy: "refreshing", error: "", errorSticky: false }
      if (state.section === "audit") {
        return { state: next, effects: [{ kind: "load-audit", auditFilter: state.auditFilter }] }
      }
      return { state: next, effects: [{ kind: "load-snapshot", auditFilter: state.auditFilter }] }
    }
    case "Loaded": {
      const snapshot = message.snapshot
      const selectedStillExists = state.selectedId !== null && (
        (state.section === "sessions" && snapshot.sessions.some((s) => s.sessionId === state.selectedId)) ||
        (state.section === "devices" && snapshot.devices.some((d) => d.id === state.selectedId)) ||
        (state.section === "channels" && snapshot.channels.some((c) => c.name === state.selectedId)) ||
        (state.section === "enrollments" && snapshot.enrollments.some((e) => e.name === state.selectedId)) ||
        (state.section === "missions" && snapshot.missions.some((m) => m.name === state.selectedId)) ||
        (state.section === "packages" && snapshot.packages.some((p) => p.hash === state.selectedId)) ||
        (state.section === "profiles" && snapshot.profiles.some((p) => p.identity === state.selectedId)) ||
        (state.section === "plugins" && snapshot.plugins.some((p) => p.filename === state.selectedId)) ||
        (state.section === "videos" && snapshot.videos.some((v) => v.uid === state.selectedId)) ||
        (state.section === "audit" && snapshot.audit.entries.some((e) => String(e.seq) === state.selectedId))
      )
      const validDeviceIds = new Set(snapshot.devices.map((d) => d.id))
      const bulkDeviceIds = state.bulkDeviceIds.filter((id) => validDeviceIds.has(id))
      return {
        state: {
          ...state,
          loading: false,
          loadedAt: now,
          busy: state.busy === "refreshing" ? null : state.busy,
          error: state.errorSticky ? state.error : "",
          status: snapshot.status,
          health: snapshot.health,
          actor: snapshot.actor,
          sessions: snapshot.sessions,
          devices: snapshot.devices,
          channels: snapshot.channels,
          enrollments: snapshot.enrollments,
          templates: snapshot.templates,
          bulkDeviceIds,
          missionsConfigured: snapshot.missionsConfigured,
          missions: snapshot.missions,
          packagesConfigured: snapshot.packagesConfigured,
          packages: snapshot.packages,
          profilesConfigured: snapshot.profilesConfigured,
          profiles: snapshot.profiles,
          pluginsConfigured: snapshot.pluginsConfigured,
          plugins: snapshot.plugins,
          videosConfigured: snapshot.videosConfigured,
          videos: snapshot.videos,
          history: snapshot.history,
          auditEntries: snapshot.audit.entries,
          auditTotalBuffered: snapshot.audit.totalBuffered,
          auditCapacity: snapshot.audit.capacity,
          selectedId: selectedStillExists ? state.selectedId : null
        },
        effects: []
      }
    }
    case "AuditLoaded": {
      const audit = message.audit
      const selectedStillExists = state.selectedId !== null
        && state.section === "audit"
        && audit.entries.some((e) => String(e.seq) === state.selectedId)
      return {
        state: {
          ...state,
          loading: false,
          busy: state.busy === "refreshing" ? null : state.busy,
          error: state.errorSticky ? state.error : "",
          auditEntries: audit.entries,
          auditTotalBuffered: audit.totalBuffered,
          auditCapacity: audit.capacity,
          selectedId: state.section === "audit" ? (selectedStillExists ? state.selectedId : null) : state.selectedId
        },
        effects: []
      }
    }
    case "LoadFailed":
      if (message.forbidden) {
        return {
          state: initialAdminState,
          effects: [],
          revokedAdmin: true
        }
      }
      return {
        state: {
          ...state,
          loading: false,
          busy: state.busy === "refreshing" ? null : state.busy,
          error: message.reason,
          errorSticky: false
        },
        effects: []
      }
    case "Searched":
      return { state: { ...state, query: message.query }, effects: [] }
    case "SelectedItem":
      return {
        state: {
          ...state,
          selectedId: message.id,
          draft: null,
          confirm: null,
          error: "",
          errorSticky: false,
          addMemberDeviceId: "",
          addMemberMode: "both",
          missionChannelDraft: "",
          createdSecret: null,
          batchResult: null,
          copiedSecret: false,
          copiedHash: null
        },
        effects: []
      }
    case "OpenedDraft":
      return {
        state: {
          ...state,
          draft: message.draft,
          confirm: null,
          error: "",
          errorSticky: false,
          createdSecret: null,
          batchResult: null,
          copiedSecret: false
        },
        effects: []
      }
    case "CancelledDraft":
      return { state: { ...state, draft: null, error: "", errorSticky: false }, effects: [] }
    case "UpdatedRegisterName":
      if (state.draft?.kind !== "register-device") return { state, effects: [] }
      return { state: { ...state, draft: { ...state.draft, name: message.value } }, effects: [] }
    case "UpdatedRegisterCert":
      if (state.draft?.kind !== "register-device") return { state, effects: [] }
      return { state: { ...state, draft: { ...state.draft, certificate: message.value } }, effects: [] }
    case "SubmittedRegisterDevice": {
      const draft = state.draft
      if (draft?.kind !== "register-device" || state.busy !== null) return { state, effects: [] }
      const name = draft.name.trim()
      if (!name || !draft.certificate.trim()) return { state, effects: [] }
      return {
        state: { ...state, busy: "register-device", error: "", errorSticky: false },
        toast: "",
        effects: [{ kind: "register-device", name, certificate: draft.certificate }]
      }
    }
    case "SucceededRegisterDevice":
      return {
        state: { ...state, busy: null, draft: null, selectedId: message.id, error: "", errorSticky: false },
        toast: `Registered local user ${message.name}.`,
        dismissToast: true,
        effects: [{ kind: "load-snapshot", auditFilter: state.auditFilter }]
      }
    case "RequestedDisableDevice":
      return {
        state: { ...state, confirm: { kind: "disable-device", id: message.id, label: message.label }, error: "", errorSticky: false },
        effects: []
      }
    case "EnabledDevice":
      if (state.busy !== null) return { state, effects: [] }
      return {
        state: { ...state, busy: `device-status:${message.id}`, confirm: null, error: "", errorSticky: false },
        toast: "",
        effects: [{ kind: "device-status", id: message.id, enabled: true, label: message.label }]
      }
    case "RequestedDisconnectSession":
      return {
        state: {
          ...state,
          confirm: { kind: "disconnect-session", sessionId: message.sessionId, label: message.label, isSelf: message.isSelf },
          error: "",
          errorSticky: false
        },
        effects: []
      }
    case "ToggledBulkDevice": {
      const current = state.bulkDeviceIds
      const next = current.includes(message.id)
        ? current.filter((x) => x !== message.id)
        : [...current, message.id]
      return {
        state: { ...state, bulkDeviceIds: next, confirm: null, error: "", errorSticky: false },
        effects: []
      }
    }
    case "ToggledBulkSelectAll": {
      const currentSet = new Set(state.bulkDeviceIds)
      const allSelected = message.ids.length > 0 && message.ids.every((id) => currentSet.has(id))
      const next = allSelected
        ? state.bulkDeviceIds.filter((id) => !message.ids.includes(id))
        : Array.from(new Set([...state.bulkDeviceIds, ...message.ids]))
      return {
        state: { ...state, bulkDeviceIds: next, confirm: null, error: "", errorSticky: false },
        effects: []
      }
    }
    case "ClearedBulkSelection":
      return {
        state: { ...state, bulkDeviceIds: [], confirm: null, error: "", errorSticky: false },
        effects: []
      }
    case "ChangedBulkChannel":
      return { state: { ...state, bulkChannel: message.channel }, effects: [] }
    case "ChangedBulkAccess":
      return { state: { ...state, bulkAccess: message.access }, effects: [] }
    case "SubmittedBulkGrants": {
      const targetChannel = state.bulkChannel || (state.channels[0]?.name ?? "")
      if (state.busy !== null || state.bulkDeviceIds.length === 0 || !targetChannel) return { state, effects: [] }
      return {
        state: { ...state, busy: "bulk-grants", confirm: null, error: "", errorSticky: false },
        toast: "",
        effects: [{
          kind: "bulk-grants",
          deviceIds: state.bulkDeviceIds,
          channel: targetChannel,
          access: state.bulkAccess
        }]
      }
    }
    case "RequestedBulkDisableDevices":
      if (state.busy !== null || state.bulkDeviceIds.length === 0) return { state, effects: [] }
      return {
        state: {
          ...state,
          confirm: { kind: "bulk-disable-devices", deviceIds: state.bulkDeviceIds },
          error: "",
          errorSticky: false
        },
        effects: []
      }
    case "UpdatedChannelName":
      if (state.draft?.kind !== "create-channel") return { state, effects: [] }
      return { state: { ...state, draft: { ...state.draft, name: message.value } }, effects: [] }
    case "SubmittedCreateChannel": {
      const draft = state.draft
      if (draft?.kind !== "create-channel" || state.busy !== null) return { state, effects: [] }
      const name = draft.name.trim()
      if (!name) return { state, effects: [] }
      return {
        state: { ...state, busy: "create-channel", error: "", errorSticky: false },
        toast: "",
        effects: [{ kind: "create-channel", name }]
      }
    }
    case "SucceededCreateChannel":
      return {
        state: { ...state, busy: null, draft: null, selectedId: message.name, error: "", errorSticky: false },
        toast: `Created channel ${message.name}.`,
        dismissToast: true,
        effects: [{ kind: "load-snapshot", auditFilter: state.auditFilter }]
      }
    case "ChangedGrant":
      if (state.busy !== null) return { state, effects: [] }
      if (message.mode === "none") {
        return {
          state: {
            ...state,
            confirm: {
              kind: "remove-grant",
              channel: message.channel,
              deviceId: message.deviceId,
              deviceLabel: message.deviceLabel
            },
            error: "",
            errorSticky: false
          },
          effects: []
        }
      }
      return {
        state: { ...state, busy: `grant:${message.channel}:${message.deviceId}`, confirm: null, error: "", errorSticky: false },
        toast: "",
        effects: [{
          kind: "set-grant",
          channel: message.channel,
          deviceId: message.deviceId,
          deviceLabel: message.deviceLabel,
          mode: message.mode
        }]
      }
    case "ChangedAddMemberDevice":
      return { state: { ...state, addMemberDeviceId: message.id }, effects: [] }
    case "ChangedAddMemberMode":
      return { state: { ...state, addMemberMode: message.mode }, effects: [] }
    case "SubmittedAddMember": {
      if (state.busy !== null || !state.addMemberDeviceId) return { state, effects: [] }
      const device = state.devices.find((d) => d.id === state.addMemberDeviceId)
      const deviceLabel = device?.name ?? state.addMemberDeviceId.slice(0, 8)
      return {
        state: { ...state, busy: `grant:${message.channel}:${state.addMemberDeviceId}`, error: "", errorSticky: false },
        toast: "",
        effects: [{
          kind: "set-grant",
          channel: message.channel,
          deviceId: state.addMemberDeviceId,
          deviceLabel,
          mode: state.addMemberMode
        }]
      }
    }
    case "UpdatedEnrollmentName":
      if (state.draft?.kind !== "create-enrollment") return { state, effects: [] }
      return { state: { ...state, draft: { ...state.draft, name: message.value } }, effects: [] }
    case "UpdatedEnrollmentUid":
      if (state.draft?.kind !== "create-enrollment") return { state, effects: [] }
      return { state: { ...state, draft: { ...state.draft, uid: message.value } }, effects: [] }
    case "UpdatedEnrollmentTtl":
      if (state.draft?.kind !== "create-enrollment") return { state, effects: [] }
      return { state: { ...state, draft: { ...state.draft, ttlSeconds: message.seconds } }, effects: [] }
    case "SubmittedCreateEnrollment": {
      const draft = state.draft
      if (draft?.kind !== "create-enrollment" || state.busy !== null) return { state, effects: [] }
      const name = draft.name.trim()
      if (!name) return { state, effects: [] }
      return {
        state: { ...state, busy: "create-enrollment", error: "", errorSticky: false },
        toast: "",
        effects: [{ kind: "create-enrollment", name, uid: draft.uid.trim(), ttlSeconds: draft.ttlSeconds }]
      }
    }
    case "SucceededCreateEnrollment":
      return {
        state: {
          ...state,
          busy: null,
          draft: null,
          selectedId: message.created.name,
          createdSecret: message.created,
          copiedSecret: false,
          error: "",
          errorSticky: false
        },
        toast: `Created enrollment grant ${message.created.name}.`,
        dismissToast: true,
        effects: [{ kind: "load-snapshot", auditFilter: state.auditFilter }]
      }
    case "UpdatedTemplateName":
      if (state.draft?.kind !== "create-template") return { state, effects: [] }
      return { state: { ...state, draft: { ...state.draft, name: message.value } }, effects: [] }
    case "ChangedTemplateChannel": {
      if (state.draft?.kind !== "create-template") return { state, effects: [] }
      const filtered = state.draft.channels.filter((c) => c.channel !== message.channel)
      const nextChannels = message.mode === "none" ? filtered : [...filtered, { channel: message.channel, access: message.mode }]
      return { state: { ...state, draft: { ...state.draft, channels: nextChannels } }, effects: [] }
    }
    case "SubmittedCreateTemplate": {
      const draft = state.draft
      if (draft?.kind !== "create-template" || state.busy !== null) return { state, effects: [] }
      const name = draft.name.trim()
      if (!name || draft.channels.length === 0) return { state, effects: [] }
      return {
        state: { ...state, busy: "create-template", error: "", errorSticky: false },
        toast: "",
        effects: [{ kind: "create-template", name, channels: draft.channels }]
      }
    }
    case "RequestedDeleteTemplate":
      return {
        state: { ...state, confirm: { kind: "delete-template", name: message.name }, error: "", errorSticky: false },
        effects: []
      }
    case "UpdatedBatchLines":
      if (state.draft?.kind !== "batch-enrollment") return { state, effects: [] }
      return { state: { ...state, draft: { ...state.draft, lines: message.value } }, effects: [] }
    case "UpdatedBatchTtl":
      if (state.draft?.kind !== "batch-enrollment") return { state, effects: [] }
      return { state: { ...state, draft: { ...state.draft, ttlSeconds: message.seconds } }, effects: [] }
    case "UpdatedBatchTemplate":
      if (state.draft?.kind !== "batch-enrollment") return { state, effects: [] }
      return { state: { ...state, draft: { ...state.draft, templateName: message.name } }, effects: [] }
    case "SubmittedBatchEnrollment": {
      const draft = state.draft
      if (draft?.kind !== "batch-enrollment" || state.busy !== null) return { state, effects: [] }
      const parsed = parseBatchEnrollmentLines(draft.lines, draft.ttlSeconds)
      if (!parsed.ok) {
        return {
          state: { ...state, error: parsed.error, errorSticky: true },
          effects: []
        }
      }
      return {
        state: { ...state, busy: "batch-enrollment", error: "", errorSticky: false },
        toast: "",
        effects: [{ kind: "batch-enrollment", grants: parsed.grants, templateName: draft.templateName }]
      }
    }
    case "SucceededBatchEnrollment":
      return {
        state: {
          ...state,
          busy: null,
          draft: null,
          selectedId: null,
          createdSecret: null,
          batchResult: message.result,
          copiedSecret: false,
          error: "",
          errorSticky: false
        },
        toast: `Created ${message.result.grants.length} enrollment ${message.result.grants.length === 1 ? "grant" : "grants"}.`,
        dismissToast: true,
        effects: [{ kind: "load-snapshot", auditFilter: state.auditFilter }]
      }
    case "DownloadedBatchManifest":
      if (!state.batchResult) return { state, effects: [] }
      return {
        state,
        toast: `Downloaded ${message.format.toUpperCase()} enrollment manifest.`,
        dismissToast: true,
        effects: [{ kind: "download-batch-manifest", result: state.batchResult, format: message.format }]
      }
    case "DismissedBatchResult":
      return { state: { ...state, batchResult: null, copiedSecret: false }, effects: [] }
    case "UpdatedPackageDraft":
      if (state.draft?.kind !== "onboarding-package") return { state, effects: [] }
      return { state: { ...state, draft: { ...state.draft, [message.field]: message.value } }, effects: [] }
    case "SubmittedOnboardingPackage": {
      const draft = state.draft
      if (draft?.kind !== "onboarding-package" || state.busy !== null) return { state, effects: [] }
      const name = draft.name.trim()
      const host = draft.host.trim()
      const port = draft.port.trim() ? Number(draft.port.trim()) : undefined
      const enrollmentPort = draft.enrollmentPort.trim() ? Number(draft.enrollmentPort.trim()) : undefined
      if (!name || !host) return { state, effects: [] }
      if (port !== undefined && (!Number.isInteger(port) || port < 1 || port > 65535)) {
        return { state: { ...state, error: "CoT port must be 1–65535.", errorSticky: true }, effects: [] }
      }
      if (enrollmentPort !== undefined && (!Number.isInteger(enrollmentPort) || enrollmentPort < 1 || enrollmentPort > 65535)) {
        return { state: { ...state, error: "Enrollment port must be 1–65535.", errorSticky: true }, effects: [] }
      }
      return {
        state: { ...state, busy: "onboarding-package", error: "", errorSticky: false },
        toast: "",
        effects: [{
          kind: "download-onboarding-zip",
          name,
          host,
          ...(port !== undefined ? { port } : {}),
          ...(enrollmentPort !== undefined ? { enrollmentPort } : {})
        }]
      }
    }
    case "OnboardingPackageDone":
      if (message.ok) {
        return {
          state: { ...state, busy: null, draft: null, error: "", errorSticky: false },
          toast: `Downloaded ATAK onboarding package (${message.name}).`,
          dismissToast: true,
          effects: []
        }
      }
      return {
        state: { ...state, busy: null, error: message.error ?? "Onboarding package generation failed.", errorSticky: true },
        effects: []
      }
    case "CopiedSecret":
      return { state, effects: [{ kind: "copy-secret", secret: message.secret }] }
    case "CopySecretDone":
      return {
        state: { ...state, copiedSecret: message.ok },
        toast: message.ok ? "Copied enrollment secret to clipboard." : "Clipboard unavailable. Copy the secret manually.",
        dismissToast: true,
        effects: []
      }
    case "DismissedSecret":
      return { state: { ...state, createdSecret: null, copiedSecret: false }, effects: [] }
    case "RequestedDisableEnrollment":
      return {
        state: { ...state, confirm: { kind: "disable-enrollment", name: message.name }, error: "", errorSticky: false },
        effects: []
      }
    case "ChangedMissionChannel":
      return { state: { ...state, missionChannelDraft: message.channel, error: "", errorSticky: false }, effects: [] }
    case "SubmittedMissionChannel":
      if (state.busy !== null || !message.channel) return { state, effects: [] }
      return {
        state: { ...state, busy: `mission-channel:${message.name}`, error: "", errorSticky: false },
        toast: "",
        effects: [{ kind: "set-mission-channel", name: message.name, channel: message.channel }]
      }
    case "CopiedHash":
      return { state, effects: [{ kind: "copy-hash", hash: message.hash, label: message.label }] }
    case "CopyHashDone":
      return {
        state: { ...state, copiedHash: message.ok ? message.hash : null },
        toast: message.ok ? `Copied ${message.label} to clipboard.` : `Clipboard unavailable. Copy the ${message.label} manually.`,
        dismissToast: true,
        effects: []
      }
    case "UpdatedVideoDraft":
      if (state.draft?.kind !== "add-video") return { state, effects: [] }
      return { state: { ...state, draft: { ...state.draft, [message.field]: message.value } }, effects: [] }
    case "ToggledVideoDraftActive":
      if (state.draft?.kind !== "add-video") return { state, effects: [] }
      return { state: { ...state, draft: { ...state.draft, active: message.active } }, effects: [] }
    case "SubmittedAddVideo": {
      const draft = state.draft
      if (draft?.kind !== "add-video" || state.busy !== null) return { state, effects: [] }
      const uid = draft.uid.trim()
      const alias = draft.alias.trim()
      const url = draft.url.trim()
      const channel = draft.channel.trim()
      if (!uid || !alias || !url || !channel) return { state, effects: [] }
      return {
        state: { ...state, busy: "add-video", error: "", errorSticky: false },
        toast: "",
        effects: [{ kind: "save-video", uid, alias, url, channel, active: draft.active }]
      }
    }
    case "SucceededAddVideo":
      return {
        state: { ...state, busy: null, draft: null, selectedId: message.uid, error: "", errorSticky: false },
        toast: `Saved video feed ${message.alias}.`,
        dismissToast: true,
        effects: [{ kind: "load-snapshot", auditFilter: state.auditFilter }]
      }
    case "ToggledVideoActive":
      if (state.busy !== null) return { state, effects: [] }
      return {
        state: { ...state, busy: `video-active:${message.uid}`, confirm: null, error: "", errorSticky: false },
        toast: "",
        effects: [{ kind: "toggle-video-active", uid: message.uid, alias: message.alias, active: message.active }]
      }
    case "RequestedDeleteVideo":
      return {
        state: { ...state, confirm: { kind: "delete-video", uid: message.uid, alias: message.alias }, error: "", errorSticky: false },
        effects: []
      }
    case "ExportedHistory":
      if (state.busy !== null) return { state, effects: [] }
      return {
        state: { ...state, busy: `export-${message.format}`, error: "", errorSticky: false },
        toast: "",
        effects: [{ kind: "export-history", format: message.format }]
      }
    case "ExportHistoryDone":
      if (message.ok) {
        return {
          state: { ...state, busy: null, error: "", errorSticky: false },
          toast: `Exported track history (${message.format === "kml" ? "KML" : "GeoJSON"}).`,
          dismissToast: true,
          effects: []
        }
      }
      return {
        state: { ...state, busy: null, error: message.error ?? "Track history export failed.", errorSticky: true },
        effects: []
      }
    case "RequestedPruneHistory":
      return {
        state: { ...state, confirm: { kind: "prune-history" }, error: "", errorSticky: false },
        effects: []
      }
    case "ExportedAudit":
      if (state.busy !== null) return { state, effects: [] }
      return {
        state: { ...state, busy: `export-audit-${message.format}`, error: "", errorSticky: false },
        toast: "",
        effects: [{ kind: "export-audit", format: message.format, auditFilter: state.auditFilter }]
      }
    case "ExportAuditDone":
      if (message.ok) {
        return {
          state: { ...state, busy: null, error: "", errorSticky: false },
          toast: `Exported audit log (${message.format.toUpperCase()}).`,
          dismissToast: true,
          effects: []
        }
      }
      return {
        state: { ...state, busy: null, error: message.error ?? "Audit log export failed.", errorSticky: true },
        effects: []
      }
    case "ChangedAuditFilter": {
      const auditFilter: AuditFilter = { ...state.auditFilter, [message.field]: message.value }
      return {
        state: { ...state, auditFilter, selectedId: null, loading: true, error: "", errorSticky: false },
        effects: [{ kind: "load-audit", auditFilter }]
      }
    }
    case "ClearedAuditFilters": {
      const auditFilter = defaultAuditFilter
      return {
        state: { ...state, auditFilter, query: "", selectedId: null, loading: true, error: "", errorSticky: false },
        effects: [{ kind: "load-audit", auditFilter }]
      }
    }
    case "ConfirmedAction": {
      const confirm = state.confirm
      if (!confirm || state.busy !== null) return { state, effects: [] }
      if (confirm.kind === "disconnect-session") {
        return {
          state: { ...state, busy: `disconnect-session:${confirm.sessionId}`, error: "", errorSticky: false },
          toast: "",
          effects: [{ kind: "disconnect-session", sessionId: confirm.sessionId, label: confirm.label }]
        }
      }
      if (confirm.kind === "disable-device") {
        return {
          state: { ...state, busy: `device-status:${confirm.id}`, error: "", errorSticky: false },
          toast: "",
          effects: [{ kind: "device-status", id: confirm.id, enabled: false, label: confirm.label }]
        }
      }
      if (confirm.kind === "bulk-disable-devices") {
        return {
          state: { ...state, busy: "bulk-status", error: "", errorSticky: false },
          toast: "",
          effects: [{ kind: "bulk-status", deviceIds: confirm.deviceIds, enabled: false }]
        }
      }
      if (confirm.kind === "remove-grant") {
        return {
          state: { ...state, busy: `grant:${confirm.channel}:${confirm.deviceId}`, error: "", errorSticky: false },
          toast: "",
          effects: [{
            kind: "set-grant",
            channel: confirm.channel,
            deviceId: confirm.deviceId,
            deviceLabel: confirm.deviceLabel,
            mode: "none"
          }]
        }
      }
      if (confirm.kind === "delete-template") {
        return {
          state: { ...state, busy: `delete-template:${confirm.name}`, error: "", errorSticky: false },
          toast: "",
          effects: [{ kind: "delete-template", name: confirm.name }]
        }
      }
      if (confirm.kind === "prune-history") {
        return {
          state: { ...state, busy: "prune-history", error: "", errorSticky: false },
          toast: "",
          effects: [{ kind: "prune-history" }]
        }
      }
      if (confirm.kind === "delete-video") {
        return {
          state: { ...state, busy: `video-delete:${confirm.uid}`, error: "", errorSticky: false },
          toast: "",
          effects: [{ kind: "delete-video", uid: confirm.uid, alias: confirm.alias }]
        }
      }
      return {
        state: { ...state, busy: `disable-enrollment:${confirm.name}`, error: "", errorSticky: false },
        toast: "",
        effects: [{ kind: "disable-enrollment", name: confirm.name }]
      }
    }
    case "CancelledConfirm":
      return { state: { ...state, confirm: null }, effects: [] }
    case "MutationSucceeded":
      return {
        state: {
          ...state,
          busy: null,
          draft: state.draft?.kind === "create-template" ? null : state.draft,
          confirm: null,
          bulkDeviceIds: [],
          addMemberDeviceId: "",
          missionChannelDraft: "",
          error: "",
          errorSticky: false
        },
        toast: message.toast,
        dismissToast: true,
        effects: [{ kind: "load-snapshot", auditFilter: state.auditFilter }]
      }
    case "MutationFailed":
      return {
        state: { ...state, busy: null, confirm: null, error: message.reason, errorSticky: true },
        effects: []
      }
  }
}

const LoadAdminDataCmd = Command.make("admin/Load", { args: { auditFilter: AuditFilter }, mode: "switch" }, ({ auditFilter }) =>
  Effect.promise(() => fetchAdminSnapshot(auditFilter)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.Loaded({ snapshot: result.data })
      : AdminMessage.LoadFailed({ reason: result.error, forbidden: result.status === 401 || result.status === 403 }))))

const LoadAdminAuditCmd = Command.make("admin/LoadAudit", { args: { auditFilter: AuditFilter }, mode: "switch" }, ({ auditFilter }) =>
  Effect.promise(() => fetchAuditLog(auditFilter)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.AuditLoaded({ audit: result.data })
      : AdminMessage.LoadFailed({ reason: result.error, forbidden: result.status === 401 || result.status === 403 }))))

const UpdateMissionChannelCmd = Command.make("admin/SetMissionChannel", {
  args: { name: Schema.String, channel: Schema.String }
}, ({ name, channel }) =>
  Effect.promise(() => putMissionChannel(name, channel)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.MutationSucceeded({ toast: `Bound mission ${name} to ${channel}.` })
      : AdminMessage.MutationFailed({ reason: result.error }))))

const CopyAdminHashCmd = Command.make("admin/CopyHash", {
  args: { hash: Schema.String, label: Schema.String }
}, ({ hash, label }) =>
  Effect.promise(async () => {
    try {
      await navigator.clipboard.writeText(hash)
      return AdminMessage.CopyHashDone({ hash, label, ok: true })
    } catch {
      return AdminMessage.CopyHashDone({ hash, label, ok: false })
    }
  }))

const RegisterAdminDeviceCmd = Command.make("admin/RegisterDevice", {
  args: { name: Schema.String, certificate: Schema.String }
}, ({ name, certificate }) =>
  Effect.promise(() => postRegisterDevice(name, certificate)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.SucceededRegisterDevice({ id: result.data.id, name: result.data.name })
      : AdminMessage.MutationFailed({ reason: result.error }))))

const UpdateDeviceStatusCmd = Command.make("admin/DeviceStatus", {
  args: { id: Schema.String, enabled: Schema.Boolean, label: Schema.String }
}, ({ id, enabled, label }) =>
  Effect.promise(() => postDeviceStatus(id, enabled)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.MutationSucceeded({ toast: enabled ? `Enabled ${label}.` : `Disabled ${label}.` })
      : AdminMessage.MutationFailed({ reason: result.error }))))

const CreateAdminChannelCmd = Command.make("admin/CreateChannel", {
  args: { name: Schema.String }
}, ({ name }) =>
  Effect.promise(() => postCreateChannel(name)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.SucceededCreateChannel({ name })
      : AdminMessage.MutationFailed({ reason: result.error }))))

const UpdateChannelGrantCmd = Command.make("admin/SetGrant", {
  args: { channel: Schema.String, deviceId: Schema.String, deviceLabel: Schema.String, mode: GrantMode }
}, ({ channel, deviceId, deviceLabel, mode }) =>
  Effect.promise(() => putChannelGrant(channel, deviceId, mode)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.MutationSucceeded({
        toast: mode === "none"
          ? `Removed ${deviceLabel} from ${channel}.`
          : `Updated ${deviceLabel} on ${channel} (${mode}).`
      })
      : AdminMessage.MutationFailed({ reason: result.error }))))

const CreateAdminEnrollmentCmd = Command.make("admin/CreateEnrollment", {
  args: { name: Schema.String, uid: Schema.String, ttlSeconds: Schema.Number }
}, ({ name, uid, ttlSeconds }) =>
  Effect.promise(() => postCreateEnrollment(name, uid, ttlSeconds)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.SucceededCreateEnrollment({ created: result.data })
      : AdminMessage.MutationFailed({ reason: result.error }))))

const DisableAdminEnrollmentCmd = Command.make("admin/DisableEnrollment", {
  args: { name: Schema.String }
}, ({ name }) =>
  Effect.promise(() => postDisableEnrollment(name)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.MutationSucceeded({ toast: `Disabled enrollment grant ${name}.` })
      : AdminMessage.MutationFailed({ reason: result.error }))))

const DisconnectAdminSessionCmd = Command.make("admin/DisconnectSession", {
  args: { sessionId: Schema.String, label: Schema.String }
}, ({ sessionId, label }) =>
  Effect.promise(() => postDisconnectSession(sessionId)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.MutationSucceeded({ toast: `Disconnected live session for ${label}.` })
      : AdminMessage.MutationFailed({ reason: result.error }))))

const BulkGrantAdminDevicesCmd = Command.make("admin/BulkGrants", {
  args: { deviceIds: Schema.Array(Schema.String), channel: Schema.String, access: GrantMode }
}, ({ deviceIds, channel, access }) =>
  Effect.promise(() => postBulkDeviceGrants(deviceIds, channel, access)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.MutationSucceeded({
        toast: access === "none"
          ? `Removed ${channel} grant from ${result.data} ${result.data === 1 ? "device" : "devices"}.`
          : `Granted ${channel} (${access}) to ${result.data} ${result.data === 1 ? "device" : "devices"}.`
      })
      : AdminMessage.MutationFailed({ reason: result.error }))))

const BulkStatusAdminDevicesCmd = Command.make("admin/BulkStatus", {
  args: { deviceIds: Schema.Array(Schema.String), enabled: Schema.Boolean }
}, ({ deviceIds, enabled }) =>
  Effect.promise(() => postBulkDeviceStatus(deviceIds, enabled)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.MutationSucceeded({
        toast: `${enabled ? "Enabled" : "Disabled"} ${result.data} ${result.data === 1 ? "device" : "devices"}.`
      })
      : AdminMessage.MutationFailed({ reason: result.error }))))

const CreateAdminTemplateCmd = Command.make("admin/CreateTemplate", {
  args: { name: Schema.String, channels: Schema.Array(TemplateChannelSpec) }
}, ({ name, channels }) =>
  Effect.promise(() => postCreateTemplate(name, channels)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.MutationSucceeded({ toast: `Saved channel template ${name}.` })
      : AdminMessage.MutationFailed({ reason: result.error }))))

const DeleteAdminTemplateCmd = Command.make("admin/DeleteTemplate", {
  args: { name: Schema.String }
}, ({ name }) =>
  Effect.promise(() => deleteTemplate(name)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.MutationSucceeded({ toast: `Deleted channel template ${name}.` })
      : AdminMessage.MutationFailed({ reason: result.error }))))

const CreateBatchEnrollmentsCmd = Command.make("admin/BatchEnrollment", {
  args: {
    grants: Schema.Array(Schema.Struct({
      name: Schema.String,
      uid: Schema.optional(Schema.String),
      ttlSeconds: Schema.Number
    })),
    templateName: Schema.String
  }
}, ({ grants, templateName }) =>
  Effect.promise(() => postBatchEnrollments(grants, templateName)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.SucceededBatchEnrollment({ result: result.data })
      : AdminMessage.MutationFailed({ reason: result.error }))))

const DownloadBatchManifestCmd = Command.make("admin/DownloadBatchManifest", {
  args: { result: BatchEnrollmentResult, format: Schema.Literals(["json", "csv"]) }
}, ({ result, format }) => Effect.sync(() => {
  downloadBatchManifest(result, format)
  return Component.noop
}))

const DownloadOnboardingZipCmd = Command.make("admin/OnboardingZip", {
  args: {
    name: Schema.String,
    host: Schema.String,
    port: Schema.optional(Schema.Number),
    enrollmentPort: Schema.optional(Schema.Number)
  }
}, ({ name, host, port, enrollmentPort }) =>
  Effect.promise(() => downloadOnboardingPackage(name, host, port, enrollmentPort)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.OnboardingPackageDone({ ok: true, name })
      : AdminMessage.OnboardingPackageDone({ ok: false, name, error: result.error }))))

const ExportAdminAuditCmd = Command.make("admin/ExportAudit", {
  args: { format: Schema.Literals(["jsonl", "csv"]), auditFilter: AuditFilter }
}, ({ format, auditFilter }) =>
  Effect.promise(() => downloadAuditExport(format, auditFilter)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.ExportAuditDone({ format, ok: true })
      : AdminMessage.ExportAuditDone({ format, ok: false, error: result.error }))))

const PruneAdminHistoryCmd = Command.make("admin/PruneHistory", { args: {} }, () =>
  Effect.promise(() => postPruneHistory()).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.MutationSucceeded({
        toast: `Pruned ${result.data.prunedCount} expired ${result.data.prunedCount === 1 ? "record" : "records"} (${result.data.remainingCount} remaining).`
      })
      : AdminMessage.MutationFailed({ reason: result.error }))))

const SaveAdminVideoCmd = Command.make("admin/SaveVideo", {
  args: {
    uid: Schema.String,
    alias: Schema.String,
    url: Schema.String,
    channel: Schema.String,
    active: Schema.Boolean
  }
}, ({ uid, alias, url, channel, active }) =>
  Effect.promise(() => postVideoFeed(uid, alias, url, channel, active)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.SucceededAddVideo({ uid: result.data.uid, alias: result.data.alias })
      : AdminMessage.MutationFailed({ reason: result.error }))))

const ToggleAdminVideoActiveCmd = Command.make("admin/ToggleVideoActive", {
  args: { uid: Schema.String, alias: Schema.String, active: Schema.Boolean }
}, ({ uid, alias, active }) =>
  Effect.promise(() => postVideoActive(uid, active)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.MutationSucceeded({ toast: active ? `Activated ${alias}.` : `Deactivated ${alias}.` })
      : AdminMessage.MutationFailed({ reason: result.error }))))

const DeleteAdminVideoCmd = Command.make("admin/DeleteVideo", {
  args: { uid: Schema.String, alias: Schema.String }
}, ({ uid, alias }) =>
  Effect.promise(() => deleteVideoFeed(uid)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.MutationSucceeded({ toast: `Deleted video feed ${alias}.` })
      : AdminMessage.MutationFailed({ reason: result.error }))))

const ExportAdminHistoryCmd = Command.make("admin/ExportHistory", {
  args: { format: Schema.Literals(["kml", "geojson"]) }
}, ({ format }) =>
  Effect.promise(() => downloadHistoryExport(format)).pipe(Effect.map((result) =>
    result.ok
      ? AdminMessage.ExportHistoryDone({ format, ok: true })
      : AdminMessage.ExportHistoryDone({ format, ok: false, error: result.error }))))

const CopyAdminSecretCmd = Command.make("admin/CopySecret", {
  args: { secret: Schema.String }
}, ({ secret }) =>
  Effect.promise(async () => {
    try {
      await navigator.clipboard.writeText(secret)
      return AdminMessage.CopySecretDone({ ok: true })
    } catch {
      return AdminMessage.CopySecretDone({ ok: false })
    }
  }))

export function adminEffectCommands<M>(
  effects: ReadonlyArray<AdminEffect>,
  dispatch: AdminDispatch<M>
): Array<Command.Command<M | Component.Noop>> {
  const out: Array<Command.Command<M | Component.Noop>> = []
  for (const eff of effects) {
    switch (eff.kind) {
      case "load-snapshot":
        out.push(Command.map(LoadAdminDataCmd.make({ auditFilter: eff.auditFilter }), dispatch))
        break
      case "load-audit":
        out.push(Command.map(LoadAdminAuditCmd.make({ auditFilter: eff.auditFilter }), dispatch))
        break
      case "register-device":
        out.push(Command.map(RegisterAdminDeviceCmd.make({ name: eff.name, certificate: eff.certificate }), dispatch))
        break
      case "device-status":
        out.push(Command.map(UpdateDeviceStatusCmd.make({ id: eff.id, enabled: eff.enabled, label: eff.label }), dispatch))
        break
      case "disconnect-session":
        out.push(Command.map(DisconnectAdminSessionCmd.make({ sessionId: eff.sessionId, label: eff.label }), dispatch))
        break
      case "bulk-grants":
        out.push(Command.map(BulkGrantAdminDevicesCmd.make({ deviceIds: eff.deviceIds, channel: eff.channel, access: eff.access }), dispatch))
        break
      case "bulk-status":
        out.push(Command.map(BulkStatusAdminDevicesCmd.make({ deviceIds: eff.deviceIds, enabled: eff.enabled }), dispatch))
        break
      case "create-channel":
        out.push(Command.map(CreateAdminChannelCmd.make({ name: eff.name }), dispatch))
        break
      case "set-grant":
        out.push(Command.map(UpdateChannelGrantCmd.make({
          channel: eff.channel,
          deviceId: eff.deviceId,
          deviceLabel: eff.deviceLabel,
          mode: eff.mode
        }), dispatch))
        break
      case "create-enrollment":
        out.push(Command.map(CreateAdminEnrollmentCmd.make({
          name: eff.name,
          uid: eff.uid,
          ttlSeconds: eff.ttlSeconds
        }), dispatch))
        break
      case "disable-enrollment":
        out.push(Command.map(DisableAdminEnrollmentCmd.make({ name: eff.name }), dispatch))
        break
      case "create-template":
        out.push(Command.map(CreateAdminTemplateCmd.make({ name: eff.name, channels: eff.channels }), dispatch))
        break
      case "delete-template":
        out.push(Command.map(DeleteAdminTemplateCmd.make({ name: eff.name }), dispatch))
        break
      case "batch-enrollment":
        out.push(Command.map(CreateBatchEnrollmentsCmd.make({
          grants: eff.grants,
          templateName: eff.templateName
        }), dispatch))
        break
      case "download-batch-manifest":
        out.push(DownloadBatchManifestCmd.make({ result: eff.result, format: eff.format }))
        break
      case "download-onboarding-zip":
        out.push(Command.map(DownloadOnboardingZipCmd.make({
          name: eff.name,
          host: eff.host,
          ...(eff.port !== undefined ? { port: eff.port } : {}),
          ...(eff.enrollmentPort !== undefined ? { enrollmentPort: eff.enrollmentPort } : {})
        }), dispatch))
        break
      case "copy-secret":
        out.push(Command.map(CopyAdminSecretCmd.make({ secret: eff.secret }), dispatch))
        break
      case "set-mission-channel":
        out.push(Command.map(UpdateMissionChannelCmd.make({ name: eff.name, channel: eff.channel }), dispatch))
        break
      case "copy-hash":
        out.push(Command.map(CopyAdminHashCmd.make({ hash: eff.hash, label: eff.label }), dispatch))
        break
      case "save-video":
        out.push(Command.map(SaveAdminVideoCmd.make({
          uid: eff.uid,
          alias: eff.alias,
          url: eff.url,
          channel: eff.channel,
          active: eff.active
        }), dispatch))
        break
      case "toggle-video-active":
        out.push(Command.map(ToggleAdminVideoActiveCmd.make({
          uid: eff.uid,
          alias: eff.alias,
          active: eff.active
        }), dispatch))
        break
      case "delete-video":
        out.push(Command.map(DeleteAdminVideoCmd.make({ uid: eff.uid, alias: eff.alias }), dispatch))
        break
      case "export-history":
        out.push(Command.map(ExportAdminHistoryCmd.make({ format: eff.format }), dispatch))
        break
      case "prune-history":
        out.push(Command.map(PruneAdminHistoryCmd.make({}), dispatch))
        break
      case "export-audit":
        out.push(Command.map(ExportAdminAuditCmd.make({ format: eff.format, auditFilter: eff.auditFilter }), dispatch))
        break
    }
  }
  return out
}

function formatDurationMs(connectedIso: string, nowMs: number): string {
  const start = Date.parse(connectedIso)
  if (!Number.isFinite(start)) return "—"
  const totalSecs = Math.max(0, Math.floor((nowMs - start) / 1000))
  const days = Math.floor(totalSecs / 86400)
  const hours = Math.floor((totalSecs % 86400) / 3600)
  const mins = Math.floor((totalSecs % 3600) / 60)
  const secs = totalSecs % 60
  if (days > 0) return `${days}d ${String(hours).padStart(2, "0")}h`
  if (hours > 0) return `${hours}h ${String(mins).padStart(2, "0")}m`
  if (mins > 0) return `${mins}m ${String(secs).padStart(2, "0")}s`
  return `${secs}s`
}

function formatExpiryCountdown(expiresAtSec: number | null, nowMs: number): string {
  if (expiresAtSec === null) return "Unknown"
  const diffSec = Math.floor(expiresAtSec - nowMs / 1000)
  const abs = Math.abs(diffSec)
  const days = Math.floor(abs / 86400)
  const hours = Math.floor((abs % 86400) / 3600)
  const mins = Math.floor((abs % 3600) / 60)
  const span = days > 0
    ? `${days}d ${String(hours).padStart(2, "0")}h`
    : hours > 0
      ? `${hours}h ${String(mins).padStart(2, "0")}m`
      : `${Math.max(1, mins)}m`
  return diffSec <= 0 ? `Expired ${span} ago` : `${span} remaining`
}

function expiryBadge<M>(h: Html.H<M>, status: ExpiryStatus): View.Input<M> {
  switch (status) {
    case "expired": return statusPill(h, "danger", "Expired")
    case "within_24h": return statusPill(h, "danger", "< 24h")
    case "within_7d": return statusPill(h, "warn", "< 7d")
    case "ok": return null
    case "unknown": return null
  }
}

function expiryStatusLabel(status: ExpiryStatus): string {
  switch (status) {
    case "expired": return "Expired"
    case "within_24h": return "Expiring < 24h"
    case "within_7d": return "Expiring < 7d"
    case "ok": return "Valid (> 7d)"
    case "unknown": return "Unknown"
  }
}

function sessionDisplayLabel(session: AdminSession): string {
  if (session.callsign && session.deviceName) return `${session.callsign} (${session.deviceName})`
  return session.callsign ?? session.deviceName ?? shortFingerprint(session.deviceId)
}

function statusPill<M>(h: Html.H<M>, tone: "live" | "warn" | "danger" | "brand" | "neutral", label: string) {
  return h.span.class("status-pill", `pill-${tone}`).children(
    (tone === "live" || tone === "warn" || tone === "danger") && h.span.class("pill-dot").attr("aria-hidden", "true"),
    label
  )
}

function sectionHeader<M>(
  h: Html.H<M>,
  title: string,
  subtitle: string,
  primaryAction: View.Input<M>,
  refreshAction: View.Input<M>
) {
  return h.div.class("admin-section-header").children(
    h.div.class("admin-section-title").children(
      h.h1(title),
      h.p.class("admin-section-subtitle").children(subtitle)
    ),
    h.div.class("admin-header-actions").children(refreshAction, primaryAction)
  )
}

function renderOverview<M>(
  h: Html.H<M>,
  state: AdminState,
  fmt: AdminFormatters<M>,
  dispatch: AdminDispatch<M>
) {
  const status = state.status
  const refreshing = state.busy === "refreshing" || (state.loading && !status)
  const totalRejected = status
    ? status.capacityRejected + status.authenticationRejected + status.authorizationRejected
    : 0

  return h.section.class("admin-main").attr("aria-label", "Server overview").children(
    sectionHeader(
      h,
      "Overview",
      status ? (status.ready ? "CoT listener accepting verified clients" : "CoT listener initializing") : "Loading live server snapshot",
      null,
      h.button.class("control", refreshing && "is-pending").disabled(refreshing)
        .attr("aria-busy", `${refreshing}`)
        .on("click", dispatch(AdminMessage.RefreshRequested()))
        .children(...(refreshing ? fmt.pendingLabel(h, "Refreshing…") : ["Refresh"]))
    ),
    state.error && h.p.class("action-error").attr("role", "alert").children(state.error),
    !status
      ? h.p.class("empty").children(state.loading ? "Loading server telemetry…" : "Server status unavailable.")
      : h.div.class("admin-overview-grid").children(
        h.section.class("admin-card", "admin-readiness-card").attr("aria-label", "Readiness").children(
          h.div.class("admin-card-head").children(
            h.h2("Readiness"),
            statusPill(h, status.ready ? "live" : "warn", status.ready ? "Ready" : "Not ready")
          ),
          h.dl.class("admin-metric-row").children(
            h.div(h.dt("Active connections"), h.dd.class("metric-value").children(`${status.connections} / ${status.connectionLimit}`)),
            h.div(h.dt("Active CoT sessions"), h.dd.class("metric-value").children(String(status.sessions))),
            h.div(h.dt("Pending deliveries"), h.dd.class("metric-value").children(String(status.pending)))
          )
        ),
        h.section.class("admin-card").attr("aria-label", "Connections and relay traffic").children(
          h.h2("Traffic counters"),
          h.dl.class("admin-stat-grid").children(
            h.div(h.dt("Accepted"), h.dd.class("metric-value").children(String(status.accepted))),
            h.div(h.dt("Closed"), h.dd.class("metric-value").children(String(status.closed))),
            h.div(h.dt("Delivered"), h.dd.class("metric-value").children(String(status.delivered))),
            h.div(h.dt("Dropped"), h.dd.class("metric-value", status.dropped > 0 && "metric-warn").children(String(status.dropped))),
            h.div(h.dt("Rejected (total)"), h.dd.class("metric-value", totalRejected > 0 && "metric-warn").children(String(totalRejected))),
            h.div(h.dt("Auth / Authz / Cap"), h.dd.class("metric-value", "metric-small").children(
              `${status.authenticationRejected} / ${status.authorizationRejected} / ${status.capacityRejected}`
            ))
          )
        ),
        h.section.class("admin-card").attr("aria-label", "Expiry radar").children(
          h.div.class("admin-card-head").children(
            h.h2("Expiry radar"),
            statusPill(
              h,
              (status.expiryRadar.devices.expired + status.expiryRadar.enrollments.expired
                + status.expiryRadar.devices.within24h + status.expiryRadar.enrollments.within24h) > 0
                ? "danger"
                : (status.expiryRadar.devices.within7d + status.expiryRadar.enrollments.within7d) > 0
                  ? "warn"
                  : "live",
              (status.expiryRadar.devices.expired + status.expiryRadar.enrollments.expired
                + status.expiryRadar.devices.within24h + status.expiryRadar.enrollments.within24h) > 0
                ? "Action needed"
                : (status.expiryRadar.devices.within7d + status.expiryRadar.enrollments.within7d) > 0
                  ? "Expiring soon"
                  : "All healthy"
            )
          ),
          h.div.class("expiry-radar-grid").children(
            h.div.class("expiry-radar-tile").children(
              h.div.class("expiry-radar-head").children(
                h.strong("Device certificates"),
                h.button.class("control", "quiet").on("click", dispatch(AdminMessage.SelectedSection({ section: "devices" }))).children("Review")
              ),
              h.div.class("expiry-radar-counts").children(
                statusPill(h, status.expiryRadar.devices.expired > 0 ? "danger" : "neutral", `Expired: ${status.expiryRadar.devices.expired}`),
                statusPill(h, status.expiryRadar.devices.within24h > 0 ? "danger" : "neutral", `< 24h: ${status.expiryRadar.devices.within24h}`),
                statusPill(h, status.expiryRadar.devices.within7d > 0 ? "warn" : "neutral", `< 7d: ${status.expiryRadar.devices.within7d}`),
                statusPill(h, "live", `OK: ${status.expiryRadar.devices.ok}`),
                status.expiryRadar.devices.unknown > 0 && statusPill(h, "neutral", `Unknown: ${status.expiryRadar.devices.unknown}`)
              )
            ),
            h.div.class("expiry-radar-tile").children(
              h.div.class("expiry-radar-head").children(
                h.strong("Enrollment scopes"),
                h.button.class("control", "quiet").on("click", dispatch(AdminMessage.SelectedSection({ section: "enrollments" }))).children("Review")
              ),
              h.div.class("expiry-radar-counts").children(
                statusPill(h, status.expiryRadar.enrollments.expired > 0 ? "danger" : "neutral", `Expired: ${status.expiryRadar.enrollments.expired}`),
                statusPill(h, status.expiryRadar.enrollments.within24h > 0 ? "danger" : "neutral", `< 24h: ${status.expiryRadar.enrollments.within24h}`),
                statusPill(h, status.expiryRadar.enrollments.within7d > 0 ? "warn" : "neutral", `< 7d: ${status.expiryRadar.enrollments.within7d}`),
                statusPill(h, "live", `OK: ${status.expiryRadar.enrollments.ok}`)
              )
            )
          )
        ),
        h.section.class("admin-card").attr("aria-label", "Policy inventory").children(
          h.h2("Policy inventory"),
          h.div.class("admin-inventory-grid").children(
            h.button.class("inventory-tile").on("click", dispatch(AdminMessage.SelectedSection({ section: "sessions" }))).children(
              h.span.class("inventory-label").children("Live sessions"),
              h.strong.class("metric-value").children(String(state.sessions.length)),
              h.small("Active authenticated mTLS CoT streams")
            ),
            h.button.class("inventory-tile").on("click", dispatch(AdminMessage.SelectedSection({ section: "devices" }))).children(
              h.span.class("inventory-label").children("Devices"),
              h.strong.class("metric-value").children(String(status.counts.devices.total)),
              h.small(`${status.counts.devices.enabled} enabled · ${status.counts.devices.disabled} disabled · ${status.counts.devices.admins} admin`)
            ),
            h.button.class("inventory-tile").on("click", dispatch(AdminMessage.SelectedSection({ section: "channels" }))).children(
              h.span.class("inventory-label").children("Channels"),
              h.strong.class("metric-value").children(String(status.counts.channels.total)),
              h.small(`${status.counts.channels.memberships} channel grants`)
            ),
            h.button.class("inventory-tile").on("click", dispatch(AdminMessage.SelectedSection({ section: "enrollments" }))).children(
              h.span.class("inventory-label").children("Enrollment grants"),
              h.strong.class("metric-value").children(String(status.counts.enrollments.total)),
              h.small(`${status.counts.enrollments.active} active · ${status.counts.enrollments.disabled} disabled · ${status.counts.enrollments.expired} expired`)
            )
          )
        ),
        h.section.class("admin-card").attr("aria-label", "Content and audit").children(
          h.h2("Content & audit"),
          h.div.class("admin-inventory-grid").children(
            h.button.class("inventory-tile").on("click", dispatch(AdminMessage.SelectedSection({ section: "missions" }))).children(
              h.span.class("inventory-label").children("Missions"),
              h.strong.class("metric-value").children(status.counts.missions.configured ? String(status.counts.missions.total) : "—"),
              h.small(status.counts.missions.configured ? "Configured mission store" : "Not configured on this server")
            ),
            h.button.class("inventory-tile").on("click", dispatch(AdminMessage.SelectedSection({ section: "packages" }))).children(
              h.span.class("inventory-label").children("Data packages"),
              h.strong.class("metric-value").children(status.counts.packages.configured ? String(status.counts.packages.total) : "—"),
              h.small(status.counts.packages.configured ? "Uploaded ZIP archives" : "Not configured on this server")
            ),
            h.button.class("inventory-tile").on("click", dispatch(AdminMessage.SelectedSection({ section: "profiles" }))).children(
              h.span.class("inventory-label").children("Device profiles"),
              h.strong.class("metric-value").children(status.counts.profiles.configured ? String(status.counts.profiles.total) : "—"),
              h.small(status.counts.profiles.configured ? "Assigned profile archives" : "Not configured on this server")
            ),
            h.button.class("inventory-tile").on("click", dispatch(AdminMessage.SelectedSection({ section: "plugins" }))).children(
              h.span.class("inventory-label").children("ATAK plugins"),
              h.strong.class("metric-value").children(status.counts.plugins.configured ? String(status.counts.plugins.total) : "—"),
              h.small(status.counts.plugins.configured ? "Published catalog packages" : "Not configured on this server")
            ),
            h.button.class("inventory-tile").on("click", dispatch(AdminMessage.SelectedSection({ section: "videos" }))).children(
              h.span.class("inventory-label").children("Video feeds"),
              h.strong.class("metric-value").children(status.counts.videos.configured ? String(status.counts.videos.total) : "—"),
              h.small(status.counts.videos.configured
                ? `${status.counts.videos.active} active · ${status.counts.videos.total - status.counts.videos.active} inactive`
                : "Not configured on this server")
            ),
            h.button.class("inventory-tile").on("click", dispatch(AdminMessage.SelectedSection({ section: "history" }))).children(
              h.span.class("inventory-label").children("Track history"),
              h.strong.class("metric-value").children(status.counts.history.configured ? String(status.counts.history.total) : "—"),
              h.small(status.counts.history.configured
                ? `${status.counts.history.tracks} ${status.counts.history.tracks === 1 ? "track" : "tracks"} · ${status.counts.history.retentionHours ?? 168}h retention`
                : "Not configured on this server")
            ),
            h.button.class("inventory-tile").on("click", dispatch(AdminMessage.SelectedSection({ section: "audit" }))).children(
              h.span.class("inventory-label").children("Audit log"),
              h.strong.class("metric-value").children(String(state.auditTotalBuffered)),
              h.small(`Buffered audit_v1 events (max ${state.auditCapacity})`)
            )
          )
        )
      )
  )
}

function renderHealthSection<M>(
  h: Html.H<M>,
  state: AdminState,
  fmt: AdminFormatters<M>,
  dispatch: AdminDispatch<M>
) {
  const health = state.health
  const fed = health.federation
  const udp = health.udpIngest
  const stores = health.stores
  const refreshing = state.busy === "refreshing" || (state.loading && state.loadedAt === null)

  type StoreRow = {
    readonly key: string
    readonly label: string
    readonly data: AdminStoreHealth
    readonly summary: (s: AdminStoreHealth) => string
  }
  const storeRows: ReadonlyArray<StoreRow> = [
    {
      key: "devices",
      label: "Devices",
      data: stores.devices,
      summary: (s) => `${s.itemCount ?? 0} total · ${s.activeCount ?? 0} enabled`
    },
    {
      key: "history",
      label: "Track History",
      data: stores.history,
      summary: (s) => `${s.itemCount ?? 0} pts · ${s.activeCount ?? 0} tracks`
    },
    {
      key: "videos",
      label: "Video Feeds",
      data: stores.videos,
      summary: (s) => `${s.itemCount ?? 0} total · ${s.activeCount ?? 0} active`
    },
    {
      key: "emergencies",
      label: "Emergencies",
      data: stores.emergencies,
      summary: (s) => `${s.activeCount ?? 0} active`
    },
    {
      key: "geofences",
      label: "Geofences",
      data: stores.geofences,
      summary: (s) => `${s.itemCount ?? 0} rules · ${s.activeCount ?? 0} breaches`
    },
    {
      key: "missions",
      label: "Missions",
      data: stores.missions,
      summary: (s) => `${s.itemCount ?? 0} missions`
    },
    {
      key: "packages",
      label: "Data Packages",
      data: stores.packages,
      summary: (s) => `${s.itemCount ?? 0} packages`
    },
    {
      key: "profiles",
      label: "Device Profiles",
      data: stores.profiles,
      summary: (s) => `${s.itemCount ?? 0} profiles`
    },
    {
      key: "plugins",
      label: "ATAK Plugins",
      data: stores.plugins,
      summary: (s) => `${s.itemCount ?? 0} plugins`
    }
  ]
  const configuredStoreCount = storeRows.filter((row) => row.data.configured).length

  const fedTone = !fed.configured ? "neutral" : fed.connected ? "live" : "warn"
  const fedLabel = !fed.configured
    ? "Not configured"
    : fed.connected
      ? "Connected"
      : "Disconnected"
  const fedTransportLabel = fed.transport === "official-v2"
    ? "Official v2 (gRPC/h2)"
    : fed.transport === "xml"
      ? "XML (pinned mTLS)"
      : "—"

  return h.section.class("admin-main").attr("aria-label", "Federation and ingest health").children(
    sectionHeader(
      h,
      "Health",
      "Federation link state, loopback UDP ingest telemetry, and store storage & retention",
      null,
      h.button.class("control", refreshing && "is-pending").disabled(refreshing)
        .attr("aria-busy", `${refreshing}`)
        .on("click", dispatch(AdminMessage.RefreshRequested()))
        .children(...(refreshing ? fmt.pendingLabel(h, "Refreshing…") : ["Refresh"]))
    ),
    state.error && h.p.class("action-error").attr("role", "alert").children(state.error),
    h.div.class("admin-overview-grid").children(
      h.section.class("admin-card").attr("aria-label", "Federation health").children(
        h.div.class("admin-card-head").children(
          h.h2("Federation"),
          statusPill(h, fedTone, fedLabel)
        ),
        !fed.configured
          ? h.p.class("admin-hint").children(
            "Federation is not configured on this server. Supply --federation-* flags with --device-store to enable a pinned one-hop peer link."
          )
          : h.dl.class("inspector-facts").children(
            h.div(h.dt("Transport"), h.dd(fedTransportLabel)),
            h.div(h.dt("Channel"), h.dd(fed.channel ? statusPill(h, "brand", fed.channel) : "—")),
            h.div(h.dt("Bind address"), h.dd.class("coordinates").children(fed.bindAddr ?? "—")),
            fed.connectAddr && h.div(h.dt("Connect target"), h.dd.class("coordinates").children(fed.connectAddr)),
            h.div(h.dt("Hostname"), h.dd.class("coordinates").children(fed.hostname ?? "—")),
            h.div.class("time-fact").children(
              h.dt("Peer identity"),
              h.dd.class("coordinates", "fingerprint-full").children(fed.peerIdentity ?? "—")
            ),
            h.div.class("time-fact").children(
              h.dt("Last activity"),
              h.dd(
                fed.lastActivityAt
                  ? isoTimestamp(h, fed.lastActivityAt, fmt)
                  : "No peer traffic yet",
                fed.lastActivityAt && h.small(isoTimestamp(h, fed.lastActivityAt, fmt, "utc"))
              )
            )
          )
      ),
      h.section.class("admin-card").attr("aria-label", "Loopback UDP ingest health").children(
        h.div.class("admin-card-head").children(
          h.h2("Loopback UDP Ingest"),
          statusPill(h, udp.configured ? "live" : "neutral", udp.configured ? "Configured" : "Not configured")
        ),
        !udp.configured
          ? h.p.class("admin-hint").children(
            "Loopback UDP CoT ingest is not configured on this server. Supply --udp-ingest LOOPBACK:PORT and --udp-ingest-identity SHA256 to enable local sensor ingest."
          )
          : h.div.class("health-udp-body").children(
            h.dl.class("admin-stat-grid").children(
              h.div(h.dt("Accepted"), h.dd.class("metric-value").children(String(udp.acceptedCount))),
              h.div(
                h.dt("Denied"),
                h.dd.class("metric-value", udp.deniedCount > 0 && "metric-warn").children(String(udp.deniedCount))
              ),
              h.div(
                h.dt("Malformed"),
                h.dd.class("metric-value", udp.malformedCount > 0 && "metric-warn").children(String(udp.malformedCount))
              )
            ),
            h.dl.class("inspector-facts").children(
              h.div(h.dt("Bind address"), h.dd.class("coordinates").children(udp.bindAddr ?? "—")),
              h.div.class("time-fact").children(
                h.dt("Ingest identity"),
                h.dd.class("coordinates", "fingerprint-full").children(udp.identity ?? "—")
              ),
              h.div.class("time-fact").children(
                h.dt("Last accepted"),
                h.dd(
                  udp.lastAcceptedAt
                    ? isoTimestamp(h, udp.lastAcceptedAt, fmt)
                    : "No accepted datagrams yet",
                  udp.lastAcceptedAt && h.small(isoTimestamp(h, udp.lastAcceptedAt, fmt, "utc"))
                )
              )
            )
          )
      ),
      h.section.class("admin-card").attr("aria-label", "Stores and retention health").children(
        h.div.class("admin-card-head").children(
          h.h2("Stores & Retention"),
          statusPill(h, "brand", `${configuredStoreCount} / ${storeRows.length} configured`)
        ),
        h.div.class("health-store-list").attr("role", "table").attr("aria-label", "Stores and retention table").children(
          h.div.class("health-store-row", "health-store-head").attr("role", "row").children(
            h.span.attr("role", "columnheader").children("Store"),
            h.span.attr("role", "columnheader").children("Status"),
            h.span.attr("role", "columnheader").children("Items"),
            h.span.attr("role", "columnheader").children("Disk Size"),
            h.span.attr("role", "columnheader").children("Retention")
          ),
          ...storeRows.map((row) => {
            const s = row.data
            const sizeLabel = !s.configured
              ? "—"
              : s.sharedStore
                ? `Shared (${s.sharedStore})`
                : s.sizeBytes !== null
                  ? formatBytes(s.sizeBytes)
                  : "—"
            const retentionLabel = s.configured
              ? formatRetentionSummary(s.retentionHours, s.maxAgeSecs)
              : "—"
            return h.div.class("health-store-row").attr("role", "row").attr("data-store-key", row.key).children(
              h.span.class("health-store-name").attr("role", "cell").children(h.strong(row.label)),
              h.span.class("health-store-status").attr("role", "cell").children(
                statusPill(h, s.configured ? "live" : "neutral", s.configured ? "Configured" : "Not configured")
              ),
              h.span.class("health-store-cell", "tabular-summary").attr("role", "cell").children(
                s.configured ? row.summary(s) : "—"
              ),
              h.span.class("health-store-cell", "coordinates").attr("role", "cell").children(sizeLabel),
              h.span.class("health-store-cell", "coordinates").attr("role", "cell").children(retentionLabel)
            )
          })
        )
      )
    )
  )
}

function renderSessionInspector<M>(
  h: Html.H<M>,
  state: AdminState,
  fmt: AdminFormatters<M>,
  dispatch: AdminDispatch<M>
) {
  const session = state.selectedId ? state.sessions.find((s) => s.sessionId === state.selectedId) : null
  if (!session) {
    return h.section.class("admin-inspector-empty").attr("aria-label", "Session inspector").children(
      h.p.class("empty").children("Select an active CoT session to inspect its transport encoding, channel grants, or force-disconnect it.")
    )
  }
  const label = sessionDisplayLabel(session)
  const busy = state.busy === `disconnect-session:${session.sessionId}`
  const confirming = state.confirm?.kind === "disconnect-session" && state.confirm.sessionId === session.sessionId

  return h.section.class("inspector", "admin-inspector").attr("aria-label", `Session ${label}`).children(
    h.div.class("inspector-heading").children(
      h.h2(label),
      h.button.class("control", "quiet").on("click", dispatch(AdminMessage.SelectedItem({ id: null }))).children("Close")
    ),
    h.div.class("pill-row").children(
      statusPill(h, "live", "Connected"),
      statusPill(h, session.encoding === "tak-v1" ? "brand" : "neutral", session.encoding === "tak-v1" ? "TAK v1" : "XML"),
      session.isSelf && statusPill(h, "warn", "Your cert")
    ),
    h.dl.class("inspector-facts").children(
      h.div.class("time-fact").children(
        h.dt("Session ID"),
        h.dd.class("coordinates", "fingerprint-full").children(session.sessionId)
      ),
      h.div.class("time-fact").children(
        h.dt("Device fingerprint"),
        h.dd.class("coordinates", "fingerprint-full").children(session.deviceId)
      ),
      h.div(h.dt("Device name"), h.dd(session.deviceName ?? "Unnamed certificate")),
      h.div(h.dt("Observed callsign"), h.dd(session.callsign ?? "Not yet observed")),
      h.div(h.dt("Encoding"), h.dd.class("coordinates").children(session.encoding)),
      h.div(h.dt("Duration"), h.dd.class("coordinates").children(formatDurationMs(session.connectedAt, fmt.now))),
      h.div.class("time-fact").children(
        h.dt("Connected"),
        h.dd(isoTimestamp(h, session.connectedAt, fmt), h.small(isoTimestamp(h, session.connectedAt, fmt, "utc")))
      ),
      h.div.class("time-fact").children(
        h.dt("Last activity"),
        h.dd(
          session.lastActivityAt ? isoTimestamp(h, session.lastActivityAt, fmt) : "Idle",
          session.lastActivityAt && h.small(isoTimestamp(h, session.lastActivityAt, fmt, "utc"))
        )
      ),
      h.div(
        h.dt("Channels"),
        h.dd(
          session.grants.length
            ? session.grants.map((g) => `${g.channel} (${modeBadge(g.mode)})`).join(", ")
            : "None"
        )
      )
    ),
    h.div.class("admin-subsection").children(
      h.h3("Session control"),
      h.p.class("admin-hint").children(
        "Force-disconnect closes only this live TCP/TLS CoT connection. The device certificate remains enabled and may reconnect immediately."
      ),
      confirming || busy
        ? h.div.class("inspector-confirm").children(
          h.p(session.isSelf
            ? `Disconnect your own CoT session ${session.sessionId}? Your browser Admin session will stay open.`
            : `Force-disconnect live session for ${label}? The certificate will remain enabled.`),
          h.div.class("inspector-actions").children(
            h.button.class("control", "danger", busy && "is-pending")
              .disabled(state.busy !== null).attr("aria-busy", `${busy}`)
              .attr("aria-label", busy ? `Disconnecting ${label}` : `Confirm disconnect ${label}`)
              .on("click", dispatch(AdminMessage.ConfirmedAction()))
              .children(...(busy ? fmt.pendingLabel(h, "Disconnecting…") : ["Disconnect session"])),
            h.button.class("control").disabled(busy).on("click", dispatch(AdminMessage.CancelledConfirm())).children("Cancel")
          )
        )
        : h.button.class("control", "danger").disabled(state.busy !== null)
          .attr("aria-label", `Disconnect ${label}`)
          .on("click", dispatch(AdminMessage.RequestedDisconnectSession({ sessionId: session.sessionId, label, isSelf: session.isSelf })))
          .children("Disconnect session")
    )
  )
}

function renderDeviceInspector<M>(
  h: Html.H<M>,
  state: AdminState,
  fmt: AdminFormatters<M>,
  dispatch: AdminDispatch<M>
) {
  if (state.draft?.kind === "register-device") {
    const draft = state.draft
    const pending = state.busy === "register-device"
    const canSubmit = !pending && draft.name.trim().length > 0 && draft.certificate.includes("BEGIN CERTIFICATE")
    return h.section.class("inspector", "admin-inspector").attr("aria-label", "Register local user")
      .attr("aria-busy", `${pending}`).children(
      h.div.class("inspector-heading").children(
        h.h2("Register local user"),
        h.button.class("control", "quiet").disabled(pending).on("click", dispatch(AdminMessage.CancelledDraft())).children("Close")
      ),
      h.label.children(
        "User name",
        h.input.class("field").attr("type", "text").attr("maxlength", "64")
          .attr("placeholder", "e.g. dispatch-east")
          .value(draft.name).disabled(pending)
          .on("input", ({ value }) => dispatch(AdminMessage.UpdatedRegisterName({ value })))
      ),
      h.label.children(
        "Client certificate (PEM)",
        h.textarea.class("field", "pem-field").attr("rows", "8")
          .attr("placeholder", "-----BEGIN CERTIFICATE-----\n...")
          .value(draft.certificate).disabled(pending)
          .on("input", ({ value }) => dispatch(AdminMessage.UpdatedRegisterCert({ value })))
      ),
      h.p.class("admin-hint").children("New local users are created with standard access. Admin roles are managed only via the local CLI."),
      h.div.class("inspector-actions").children(
        h.button.class("control", "primary", pending && "is-pending")
          .disabled(!canSubmit).attr("aria-busy", `${pending}`)
          .on("click", dispatch(AdminMessage.SubmittedRegisterDevice()))
          .children(...(pending ? fmt.pendingLabel(h, "Registering…") : ["Register user"])),
        h.button.class("control").disabled(pending).on("click", dispatch(AdminMessage.CancelledDraft())).children("Cancel")
      )
    )
  }

  const device = state.selectedId ? state.devices.find((d) => d.id === state.selectedId) : null
  if (!device) {
    return h.section.class("admin-inspector-empty").attr("aria-label", "Device inspector").children(
      h.p.class("empty").children("Select a device to inspect its fingerprint, channel grants, and access status.")
    )
  }

  const label = deviceDisplayName(device)
  const isSelf = device.id === state.actor
  const statusBusy = state.busy === `device-status:${device.id}`
  const confirmingDisable = state.confirm?.kind === "disable-device" && state.confirm.id === device.id
  const grantMap = new Map(device.grants.map((g) => [g.channel, g.mode]))

  return h.section.class("inspector", "admin-inspector").attr("aria-label", `Device ${label}`).children(
    h.div.class("inspector-heading").children(
      h.h2(label),
      h.button.class("control", "quiet").on("click", dispatch(AdminMessage.SelectedItem({ id: null }))).children("Close")
    ),
    h.div.class("pill-row").children(
      statusPill(h, device.enabled ? "live" : "danger", device.enabled ? "Enabled" : "Disabled"),
      expiryBadge(h, device.expiryStatus),
      device.admin && statusPill(h, "brand", "Admin"),
      isSelf && statusPill(h, "neutral", "Current session"),
      device.source === "directory" && statusPill(h, "neutral", "Directory")
    ),
    h.dl.class("inspector-facts").children(
      h.div.class("time-fact").children(
        h.dt("SHA-256 fingerprint"),
        h.dd.class("coordinates", "fingerprint-full").children(device.id)
      ),
      h.div(h.dt("Name"), h.dd(device.name ?? "Unnamed certificate")),
      h.div(h.dt("Role"), h.dd(device.admin ? "Administrator (CLI-managed)" : "Standard device")),
      h.div(h.dt("Source"), h.dd(device.source === "directory" ? "Directory enrolled" : "Local store")),
      h.div.class("time-fact").children(
        h.dt("Certificate expiry"),
        h.dd(
          device.expiresAt !== null
            ? fmt.timestamp(h, device.expiresAt)
            : "Unknown",
          device.expiresAt !== null && h.small(fmt.timestamp(h, device.expiresAt, "utc")),
          h.small.class("tabular-summary").children(
            `${expiryStatusLabel(device.expiryStatus)} · ${formatExpiryCountdown(device.expiresAt, fmt.now)}`
          )
        )
      )
    ),
    h.div.class("admin-subsection").children(
      h.h3("Channel grants"),
      device.source === "directory"
        ? h.p.class("admin-hint").children("Channel membership is managed by directory enrollment.")
        : state.channels.length === 0
          ? h.p.class("empty").children("No channels configured yet.")
          : h.div.class("grant-editor-list").children(
            !device.enabled && h.p.class("admin-hint").children("Enable this device to grant channel access. Existing grants can still be removed."),
            ...state.channels.map((ch) => {
              const currentMode: GrantMode = grantMap.get(ch.name) ?? "none"
              const grantBusy = state.busy === `grant:${ch.name}:${device.id}`
              const confirmingRemove = state.confirm?.kind === "remove-grant"
                && state.confirm.channel === ch.name
                && state.confirm.deviceId === device.id
              return h.div.class("grant-editor-row").children(
                h.div.class("grant-editor-main").children(
                  h.span.class("grant-channel-name").children(ch.name),
                  h.select.class("field", "grant-select")
                    .attr("aria-label", `${ch.name} grant for ${label}`)
                    .disabled(state.busy !== null || (!device.enabled && currentMode === "none"))
                    .on("change", ({ value }) => dispatch(AdminMessage.ChangedGrant({ channel: ch.name, deviceId: device.id, deviceLabel: label, mode: value as GrantMode })))
                    .children(
                      h.option.attr("value", "none").selected(currentMode === "none").children("None"),
                      h.option.attr("value", "receive").selected(currentMode === "receive").disabled(!device.enabled).children("IN (Receive)"),
                      h.option.attr("value", "send").selected(currentMode === "send").disabled(!device.enabled).children("OUT (Send)"),
                      h.option.attr("value", "both").selected(currentMode === "both").disabled(!device.enabled).children("IN+OUT (Both)")
                    )
                ),
                grantBusy && h.p.class("admin-busy-note").children(...fmt.pendingLabel(h, "Updating grant…")),
                confirmingRemove && h.div.class("inspector-confirm").children(
                  h.p(`Remove ${label} from ${ch.name}?`),
                  h.div.class("inspector-actions").children(
                    h.button.class("control", "danger", grantBusy && "is-pending")
                      .disabled(state.busy !== null).attr("aria-busy", `${grantBusy}`)
                      .on("click", dispatch(AdminMessage.ConfirmedAction()))
                      .children(...(grantBusy ? fmt.pendingLabel(h, "Removing…") : ["Remove access"])),
                    h.button.class("control").disabled(grantBusy).on("click", dispatch(AdminMessage.CancelledConfirm())).children("Cancel")
                  )
                )
              )
            })
          )
    ),
    h.div.class("admin-subsection").children(
      h.h3("Access"),
      isSelf
        ? h.p.class("admin-hint").children("Your current admin certificate cannot be disabled from this session.")
        : device.enabled
          ? (confirmingDisable
            ? h.div.class("inspector-confirm").children(
              h.p(`Disable ${label}? Active CoT and map sessions for this certificate will be closed immediately.`),
              h.div.class("inspector-actions").children(
                h.button.class("control", "danger", statusBusy && "is-pending")
                  .disabled(state.busy !== null).attr("aria-busy", `${statusBusy}`)
                  .attr("aria-label", statusBusy ? `Disabling ${label}` : `Confirm disable ${label}`)
                  .on("click", dispatch(AdminMessage.ConfirmedAction()))
                  .children(...(statusBusy ? fmt.pendingLabel(h, "Disabling…") : ["Disable device"])),
                h.button.class("control").disabled(statusBusy).on("click", dispatch(AdminMessage.CancelledConfirm())).children("Cancel")
              )
            )
            : h.button.class("control", "danger").disabled(state.busy !== null)
              .attr("aria-label", `Disable ${label}`)
              .on("click", dispatch(AdminMessage.RequestedDisableDevice({ id: device.id, label })))
              .children("Disable device"))
          : h.button.class("control", "primary", statusBusy && "is-pending")
            .disabled(state.busy !== null).attr("aria-busy", `${statusBusy}`)
            .attr("aria-label", statusBusy ? `Enabling ${label}` : `Enable ${label}`)
            .on("click", dispatch(AdminMessage.EnabledDevice({ id: device.id, label })))
            .children(...(statusBusy ? fmt.pendingLabel(h, "Enabling…") : ["Enable device"]))
    )
  )
}

function renderChannelInspector<M>(
  h: Html.H<M>,
  state: AdminState,
  fmt: AdminFormatters<M>,
  dispatch: AdminDispatch<M>
) {
  if (state.draft?.kind === "create-channel") {
    const draft = state.draft
    const pending = state.busy === "create-channel"
    const canSubmit = !pending && draft.name.trim().length > 0
    return h.section.class("inspector", "admin-inspector").attr("aria-label", "Create channel")
      .attr("aria-busy", `${pending}`).children(
      h.div.class("inspector-heading").children(
        h.h2("Create channel"),
        h.button.class("control", "quiet").disabled(pending).on("click", dispatch(AdminMessage.CancelledDraft())).children("Close")
      ),
      h.label.children(
        "Channel name",
        h.input.class("field").attr("type", "text").attr("maxlength", "64")
          .attr("placeholder", "e.g. ops-north")
          .value(draft.name).disabled(pending)
          .on("input", ({ value }) => dispatch(AdminMessage.UpdatedChannelName({ value })))
      ),
      h.p.class("admin-hint").children("1–64 ASCII letters, digits, dots, underscores, or hyphens."),
      h.div.class("inspector-actions").children(
        h.button.class("control", "primary", pending && "is-pending")
          .disabled(!canSubmit).attr("aria-busy", `${pending}`)
          .on("click", dispatch(AdminMessage.SubmittedCreateChannel()))
          .children(...(pending ? fmt.pendingLabel(h, "Creating…") : ["Create channel"])),
        h.button.class("control").disabled(pending).on("click", dispatch(AdminMessage.CancelledDraft())).children("Cancel")
      )
    )
  }

  const channel = state.selectedId ? state.channels.find((c) => c.name === state.selectedId) : null
  if (!channel) {
    return h.section.class("admin-inspector-empty").attr("aria-label", "Channel inspector").children(
      h.p.class("empty").children("Select a channel to inspect authorized members or add a device.")
    )
  }

  const memberIds = new Set(channel.members.map((m) => m.id))
  const candidates = state.devices.filter((d) => d.enabled && d.source === "local" && !memberIds.has(d.id))
  const addBusy = state.busy === `grant:${channel.name}:${state.addMemberDeviceId}`

  return h.section.class("inspector", "admin-inspector").attr("aria-label", `Channel ${channel.name}`).children(
    h.div.class("inspector-heading").children(
      h.h2(channel.name),
      h.button.class("control", "quiet").on("click", dispatch(AdminMessage.SelectedItem({ id: null }))).children("Close")
    ),
    h.dl.class("inspector-facts").children(
      h.div(h.dt("Members"), h.dd.class("coordinates").children(String(channel.memberCount))),
      h.div(h.dt("Senders (OUT)"), h.dd.class("coordinates").children(String(channel.senderCount))),
      h.div(h.dt("Receivers (IN)"), h.dd.class("coordinates").children(String(channel.receiverCount)))
    ),
    h.div.class("admin-subsection").children(
      h.h3("Authorized members"),
      channel.members.length === 0
        ? h.p.class("empty").children("No devices granted access to this channel yet.")
        : h.div.class("grant-editor-list").children(
          ...channel.members.map((member) => {
            const label = deviceDisplayName(member)
            const fullDevice = state.devices.find((d) => d.id === member.id)
            const isDirectory = fullDevice?.source === "directory"
            const grantBusy = state.busy === `grant:${channel.name}:${member.id}`
            const confirmingRemove = state.confirm?.kind === "remove-grant"
              && state.confirm.channel === channel.name
              && state.confirm.deviceId === member.id
            return h.div.class("grant-editor-row").children(
              h.div.class("grant-editor-main").children(
                h.div.class("grant-member-info").children(
                  h.strong(label),
                  h.small.class("coordinates").children(shortFingerprint(member.id))
                ),
                h.select.class("field", "grant-select")
                  .attr("aria-label", `Mode for ${label} on ${channel.name}`)
                  .disabled(state.busy !== null || isDirectory)
                  .on("change", ({ value }) => dispatch(AdminMessage.ChangedGrant({ channel: channel.name, deviceId: member.id, deviceLabel: label, mode: value as GrantMode })))
                  .children(
                    h.option.attr("value", "none").selected(false).children("None (Remove)"),
                    h.option.attr("value", "receive").selected(member.mode === "receive").disabled(!member.enabled).children("IN (Receive)"),
                    h.option.attr("value", "send").selected(member.mode === "send").disabled(!member.enabled).children("OUT (Send)"),
                    h.option.attr("value", "both").selected(member.mode === "both").disabled(!member.enabled).children("IN+OUT (Both)")
                  )
              ),
              grantBusy && h.p.class("admin-busy-note").children(...fmt.pendingLabel(h, "Updating grant…")),
              confirmingRemove && h.div.class("inspector-confirm").children(
                h.p(`Remove ${label} from ${channel.name}?`),
                h.div.class("inspector-actions").children(
                  h.button.class("control", "danger", grantBusy && "is-pending")
                    .disabled(state.busy !== null).attr("aria-busy", `${grantBusy}`)
                    .on("click", dispatch(AdminMessage.ConfirmedAction()))
                    .children(...(grantBusy ? fmt.pendingLabel(h, "Removing…") : ["Remove access"])),
                  h.button.class("control").disabled(grantBusy).on("click", dispatch(AdminMessage.CancelledConfirm())).children("Cancel")
                )
              )
            )
          })
        )
    ),
    h.div.class("admin-subsection").children(
      h.h3("Add device to channel"),
      candidates.length === 0
        ? h.p.class("admin-hint").children("All enabled local devices already have access to this channel.")
        : h.div.class("add-member-form").children(
          h.label.children(
            "Device",
            h.select.class("field").disabled(state.busy !== null)
              .on("change", ({ value }) => dispatch(AdminMessage.ChangedAddMemberDevice({ id: value })))
              .children(
                h.option.attr("value", "").selected(!state.addMemberDeviceId).children("Select an enabled device"),
                ...candidates.map((d) => h.option.attr("value", d.id).selected(state.addMemberDeviceId === d.id)
                  .children(d.name ? `${d.name} (${shortFingerprint(d.id)})` : shortFingerprint(d.id)))
              )
          ),
          h.label.children(
            "Access mode",
            h.select.class("field").disabled(state.busy !== null)
              .on("change", ({ value }) => dispatch(AdminMessage.ChangedAddMemberMode({ mode: value as ChannelMode })))
              .children(
                h.option.attr("value", "both").selected(state.addMemberMode === "both").children("IN+OUT (Both)"),
                h.option.attr("value", "receive").selected(state.addMemberMode === "receive").children("IN (Receive)"),
                h.option.attr("value", "send").selected(state.addMemberMode === "send").children("OUT (Send)")
              )
          ),
          h.button.class("control", "primary", addBusy && "is-pending")
            .disabled(state.busy !== null || !state.addMemberDeviceId)
            .attr("aria-busy", `${addBusy}`)
            .on("click", dispatch(AdminMessage.SubmittedAddMember({ channel: channel.name })))
            .children(...(addBusy ? fmt.pendingLabel(h, "Granting…") : ["Grant access"]))
        )
    )
  )
}

function renderEnrollmentInspector<M>(
  h: Html.H<M>,
  state: AdminState,
  fmt: AdminFormatters<M>,
  dispatch: AdminDispatch<M>
) {
  if (state.batchResult) {
    const batch = state.batchResult
    return h.section.class("inspector", "admin-inspector", "secret-reveal").attr("aria-label", "Batch enrollment secrets").children(
      h.div.class("inspector-heading").children(
        h.h2(`Batch secrets (${batch.grants.length})`),
        h.button.class("control", "quiet").on("click", dispatch(AdminMessage.DismissedBatchResult())).children("Done")
      ),
      h.p.class("secret-warning").children(
        "Download or copy these one-time secrets now. Rusty TAK stores only salted PBKDF2 hashes and will never display them again."
      ),
      batch.templateName && h.p.class("admin-hint").children(`Applied template: ${batch.templateName}`),
      h.div.class("inspector-actions").children(
        h.button.class("control", "primary").on("click", dispatch(AdminMessage.DownloadedBatchManifest({ format: "json" }))).children("Download JSON"),
        h.button.class("control").on("click", dispatch(AdminMessage.DownloadedBatchManifest({ format: "csv" }))).children("Download CSV")
      ),
      h.div.class("batch-secret-list").children(
        ...batch.grants.map((g) =>
          h.div.class("batch-secret-item").children(
            h.div.class("batch-secret-item-head").children(
              h.strong(g.name),
              h.span.class("coordinates").children(g.uid)
            ),
            h.code.class("coordinates", "secret-value").children(g.secret),
            h.button.class("control", "quiet").on("click", dispatch(AdminMessage.CopiedSecret({ secret: g.secret }))).children("Copy secret")
          )
        )
      ),
      h.div.class("inspector-actions").children(
        h.button.class("control").on("click", dispatch(AdminMessage.DismissedBatchResult())).children("Done")
      )
    )
  }

  if (state.createdSecret) {
    const secret = state.createdSecret
    return h.section.class("inspector", "admin-inspector", "secret-reveal").attr("aria-label", "One-time enrollment secret").children(
      h.div.class("inspector-heading").children(
        h.h2("One-time enrollment secret"),
        h.button.class("control", "quiet").on("click", dispatch(AdminMessage.DismissedSecret())).children("Done")
      ),
      h.p.class("secret-warning").children(
        "Copy this secret now. Rusty TAK stores only a hash and will not show it again after you close this panel."
      ),
      h.dl.class("inspector-facts").children(
        h.div(h.dt("Grant name"), h.dd(secret.name)),
        h.div(h.dt("Client UID"), h.dd.class("coordinates").children(secret.uid)),
        h.div.class("time-fact").children(h.dt("Expires"), h.dd(fmt.timestamp(h, secret.expiresAt), h.small(fmt.timestamp(h, secret.expiresAt, "utc"))))
      ),
      h.div.class("secret-box").children(
        h.code.class("coordinates", "secret-value").children(secret.secret)
      ),
      h.div.class("inspector-actions").children(
        h.button.class("control", "primary").on("click", dispatch(AdminMessage.CopiedSecret({ secret: secret.secret })))
          .children(state.copiedSecret ? "Copied secret" : "Copy secret"),
        h.button.class("control").on("click", dispatch(AdminMessage.DismissedSecret())).children("Done")
      )
    )
  }

  if (state.draft?.kind === "create-template") {
    const draft = state.draft
    const pending = state.busy === "create-template"
    const channelMap = new Map(draft.channels.map((c) => [c.channel, c.access]))
    const canSubmit = !pending && draft.name.trim().length > 0 && draft.channels.length > 0
    return h.section.class("inspector", "admin-inspector").attr("aria-label", "Create channel template")
      .attr("aria-busy", `${pending}`).children(
      h.div.class("inspector-heading").children(
        h.h2("Create channel template"),
        h.button.class("control", "quiet").disabled(pending).on("click", dispatch(AdminMessage.CancelledDraft())).children("Close")
      ),
      h.label.children(
        "Template name",
        h.input.class("field").attr("type", "text").attr("maxlength", "64")
          .attr("placeholder", "e.g. platoon-alpha")
          .value(draft.name).disabled(pending)
          .on("input", ({ value }) => dispatch(AdminMessage.UpdatedTemplateName({ value })))
      ),
      h.div.class("admin-subsection").children(
        h.h3("Assigned channels"),
        state.channels.length === 0
          ? h.p.class("empty").children("Create at least one channel before defining a template.")
          : h.div.class("grant-editor-list").children(
            ...state.channels.map((ch) => {
              const current: GrantMode = channelMap.get(ch.name) ?? "none"
              return h.div.class("grant-editor-row").children(
                h.div.class("grant-editor-main").children(
                  h.span.class("grant-channel-name").children(ch.name),
                  h.select.class("field", "grant-select")
                    .attr("aria-label", `Template access for ${ch.name}`)
                    .disabled(pending)
                    .on("change", ({ value }) => dispatch(AdminMessage.ChangedTemplateChannel({ channel: ch.name, mode: value as GrantMode })))
                    .children(
                      h.option.attr("value", "none").selected(current === "none").children("Not included"),
                      h.option.attr("value", "receive").selected(current === "receive").children("IN (Receive)"),
                      h.option.attr("value", "send").selected(current === "send").children("OUT (Send)"),
                      h.option.attr("value", "both").selected(current === "both").children("IN+OUT (Both)")
                    )
                )
              )
            })
          )
      ),
      h.div.class("inspector-actions").children(
        h.button.class("control", "primary", pending && "is-pending")
          .disabled(!canSubmit).attr("aria-busy", `${pending}`)
          .on("click", dispatch(AdminMessage.SubmittedCreateTemplate()))
          .children(...(pending ? fmt.pendingLabel(h, "Saving…") : ["Save template"])),
        h.button.class("control").disabled(pending).on("click", dispatch(AdminMessage.CancelledDraft())).children("Cancel")
      )
    )
  }

  if (state.draft?.kind === "batch-enrollment") {
    const draft = state.draft
    const pending = state.busy === "batch-enrollment"
    const canSubmit = !pending && draft.lines.trim().length > 0
    return h.section.class("inspector", "admin-inspector").attr("aria-label", "Batch enrollment")
      .attr("aria-busy", `${pending}`).children(
      h.div.class("inspector-heading").children(
        h.h2("Batch enrollment"),
        h.button.class("control", "quiet").disabled(pending).on("click", dispatch(AdminMessage.CancelledDraft())).children("Close")
      ),
      h.label.children(
        "Grants (one per line: name or name,uid)",
        h.textarea.class("field", "batch-lines-field").attr("rows", "6")
          .attr("placeholder", "alpha-01\nalpha-02,ATAK-ALPHA-02")
          .value(draft.lines).disabled(pending)
          .on("input", ({ value }) => dispatch(AdminMessage.UpdatedBatchLines({ value })))
      ),
      h.label.children(
        "Channel template (optional)",
        h.select.class("field").disabled(pending)
          .on("change", ({ value }) => dispatch(AdminMessage.UpdatedBatchTemplate({ name: value })))
          .children(
            h.option.attr("value", "").selected(!draft.templateName).children("No template"),
            ...state.templates.map((tpl) =>
              h.option.attr("value", tpl.name).selected(draft.templateName === tpl.name)
                .children(`${tpl.name} (${tpl.channels.map((c) => c.channel).join(", ")})`))
          )
      ),
      h.label.children(
        "Expires after",
        h.select.class("field").disabled(pending)
          .on("change", ({ value }) => dispatch(AdminMessage.UpdatedBatchTtl({ seconds: Number(value) })))
          .children(
            ...ENROLLMENT_TTLS.map(([seconds, label]) =>
              h.option.attr("value", String(seconds)).selected(draft.ttlSeconds === seconds).children(label))
          )
      ),
      h.p.class("admin-hint").children(
        "Creates up to 50 grants atomically with one-time 256-bit secrets and downloadable JSON/CSV manifests. Never grants admin roles."
      ),
      h.div.class("inspector-actions").children(
        h.button.class("control", "primary", pending && "is-pending")
          .disabled(!canSubmit).attr("aria-busy", `${pending}`)
          .on("click", dispatch(AdminMessage.SubmittedBatchEnrollment()))
          .children(...(pending ? fmt.pendingLabel(h, "Creating batch…") : ["Create batch"])),
        h.button.class("control").disabled(pending).on("click", dispatch(AdminMessage.CancelledDraft())).children("Cancel")
      )
    )
  }

  if (state.draft?.kind === "onboarding-package") {
    const draft = state.draft
    const pending = state.busy === "onboarding-package"
    const canSubmit = !pending && draft.name.trim().length > 0 && draft.host.trim().length > 0
    return h.section.class("inspector", "admin-inspector").attr("aria-label", "ATAK onboarding package")
      .attr("aria-busy", `${pending}`).children(
      h.div.class("inspector-heading").children(
        h.h2("ATAK onboarding ZIP"),
        h.button.class("control", "quiet").disabled(pending).on("click", dispatch(AdminMessage.CancelledDraft())).children("Close")
      ),
      h.label.children(
        "Package name",
        h.input.class("field").attr("type", "text").attr("maxlength", "64")
          .attr("placeholder", "e.g. exercise-ops")
          .value(draft.name).disabled(pending)
          .on("input", ({ value }) => dispatch(AdminMessage.UpdatedPackageDraft({ field: "name", value })))
      ),
      h.label.children(
        "Server host / IP",
        h.input.class("field").attr("type", "text").attr("maxlength", "253")
          .attr("placeholder", "e.g. tak.exercise.local")
          .value(draft.host).disabled(pending)
          .on("input", ({ value }) => dispatch(AdminMessage.UpdatedPackageDraft({ field: "host", value })))
      ),
      h.label.children(
        "CoT mTLS port",
        h.input.class("field").attr("type", "number").attr("min", "1").attr("max", "65535")
          .value(draft.port).disabled(pending)
          .on("input", ({ value }) => dispatch(AdminMessage.UpdatedPackageDraft({ field: "port", value })))
      ),
      h.label.children(
        "Enrollment HTTPS port",
        h.input.class("field").attr("type", "number").attr("min", "1").attr("max", "65535")
          .value(draft.enrollmentPort).disabled(pending)
          .on("input", ({ value }) => dispatch(AdminMessage.UpdatedPackageDraft({ field: "enrollmentPort", value })))
      ),
      h.p.class("admin-hint").children(
        "Generates an in-memory ATAK onboarding ZIP (MANIFEST/manifest.xml, PKCS#12 CA truststore (.p12), and preference.pref) with zero client secrets."
      ),
      h.div.class("inspector-actions").children(
        h.button.class("control", "primary", pending && "is-pending")
          .disabled(!canSubmit).attr("aria-busy", `${pending}`)
          .on("click", dispatch(AdminMessage.SubmittedOnboardingPackage()))
          .children(...(pending ? fmt.pendingLabel(h, "Building ZIP…") : ["Download ZIP"])),
        h.button.class("control").disabled(pending).on("click", dispatch(AdminMessage.CancelledDraft())).children("Cancel")
      )
    )
  }

  if (state.draft?.kind === "create-enrollment") {
    const draft = state.draft
    const pending = state.busy === "create-enrollment"
    const canSubmit = !pending && draft.name.trim().length > 0
    return h.section.class("inspector", "admin-inspector").attr("aria-label", "Create enrollment grant")
      .attr("aria-busy", `${pending}`).children(
      h.div.class("inspector-heading").children(
        h.h2("Create enrollment grant"),
        h.button.class("control", "quiet").disabled(pending).on("click", dispatch(AdminMessage.CancelledDraft())).children("Close")
      ),
      h.label.children(
        "Grant name",
        h.input.class("field").attr("type", "text").attr("maxlength", "128")
          .attr("placeholder", "e.g. field-kit-01")
          .value(draft.name).disabled(pending)
          .on("input", ({ value }) => dispatch(AdminMessage.UpdatedEnrollmentName({ value })))
      ),
      h.label.children(
        "Client UID (optional)",
        h.input.class("field").attr("type", "text").attr("maxlength", "128")
          .attr("placeholder", "Defaults to grant name")
          .value(draft.uid).disabled(pending)
          .on("input", ({ value }) => dispatch(AdminMessage.UpdatedEnrollmentUid({ value })))
      ),
      h.label.children(
        "Expires after",
        h.select.class("field").disabled(pending)
          .on("change", ({ value }) => dispatch(AdminMessage.UpdatedEnrollmentTtl({ seconds: Number(value) })))
          .children(
            ...ENROLLMENT_TTLS.map(([seconds, label]) =>
              h.option.attr("value", String(seconds)).selected(draft.ttlSeconds === seconds).children(label))
          )
      ),
      h.p.class("admin-hint").children("Rusty TAK generates a 256-bit one-time secret shown once on creation. Enrollment grants never confer admin privileges."),
      h.div.class("inspector-actions").children(
        h.button.class("control", "primary", pending && "is-pending")
          .disabled(!canSubmit).attr("aria-busy", `${pending}`)
          .on("click", dispatch(AdminMessage.SubmittedCreateEnrollment()))
          .children(...(pending ? fmt.pendingLabel(h, "Creating…") : ["Create grant"])),
        h.button.class("control").disabled(pending).on("click", dispatch(AdminMessage.CancelledDraft())).children("Cancel")
      )
    )
  }

  const grant = state.selectedId ? state.enrollments.find((e) => e.name === state.selectedId) : null
  if (!grant) {
    return h.section.class("admin-inspector-empty").attr("aria-label", "Enrollment inspector").children(
      h.p.class("empty").children("Select an enrollment grant to inspect its status or create a new grant.")
    )
  }

  const busy = state.busy === `disable-enrollment:${grant.name}`
  const confirming = state.confirm?.kind === "disable-enrollment" && state.confirm.name === grant.name
  const tone = !grant.enabled ? "danger" : grant.expired ? "warn" : "live"
  const stateLabel = !grant.enabled ? "Disabled" : grant.expired ? "Expired" : "Active"

  return h.section.class("inspector", "admin-inspector").attr("aria-label", `Enrollment grant ${grant.name}`).children(
    h.div.class("inspector-heading").children(
      h.h2(grant.name),
      h.button.class("control", "quiet").on("click", dispatch(AdminMessage.SelectedItem({ id: null }))).children("Close")
    ),
    h.div.class("pill-row").children(
      statusPill(h, tone, stateLabel),
      grant.enabled && expiryBadge(h, grant.expiryStatus),
      grant.directory && statusPill(h, "neutral", "Directory")
    ),
    h.dl.class("inspector-facts").children(
      h.div(h.dt("Client UID"), h.dd.class("coordinates").children(grant.uid)),
      h.div(h.dt("Type"), h.dd(grant.directory ? "Directory scope" : "Local secret")),
      h.div(h.dt("Issued certs"), h.dd.class("coordinates").children(String(grant.issuedCount))),
      h.div(h.dt("Channels"), h.dd(grant.channels.length ? grant.channels.join(", ") : "None yet")),
      h.div.class("time-fact").children(
        h.dt("Expires"),
        h.dd(
          fmt.timestamp(h, grant.expiresAt),
          h.small(fmt.timestamp(h, grant.expiresAt, "utc")),
          h.small.class("tabular-summary").children(
            `${expiryStatusLabel(grant.expiryStatus)} · ${formatExpiryCountdown(grant.expiresAt, fmt.now)}`
          )
        )
      )
    ),
    grant.enabled && (confirming
      ? h.div.class("inspector-confirm").children(
        h.p(`Disable enrollment grant ${grant.name}? No new certificates can be issued and any devices enrolled under this grant will be disabled.`),
        h.div.class("inspector-actions").children(
          h.button.class("control", "danger", busy && "is-pending")
            .disabled(state.busy !== null).attr("aria-busy", `${busy}`)
            .attr("aria-label", busy ? `Disabling ${grant.name}` : `Confirm disable ${grant.name}`)
            .on("click", dispatch(AdminMessage.ConfirmedAction()))
            .children(...(busy ? fmt.pendingLabel(h, "Disabling…") : ["Disable grant"])),
          h.button.class("control").disabled(busy).on("click", dispatch(AdminMessage.CancelledConfirm())).children("Cancel")
        )
      )
      : h.button.class("control", "danger").disabled(state.busy !== null)
        .attr("aria-label", `Disable enrollment grant ${grant.name}`)
        .on("click", dispatch(AdminMessage.RequestedDisableEnrollment({ name: grant.name })))
        .children("Disable grant"))
  )
}

function unconfiguredNotice<M>(h: Html.H<M>, title: string, detail: string) {
  return h.section.class("admin-card", "admin-unconfigured").attr("aria-label", title).children(
    h.div.class("admin-card-head").children(
      h.h2(title),
      statusPill(h, "neutral", "Not configured")
    ),
    h.p.class("admin-hint").children(detail)
  )
}

function renderMissionInspector<M>(
  h: Html.H<M>,
  state: AdminState,
  fmt: AdminFormatters<M>,
  dispatch: AdminDispatch<M>
) {
  if (!state.missionsConfigured) {
    return h.section.class("admin-inspector-empty").attr("aria-label", "Mission inspector").children(
      h.p.class("empty").children("Missions are not configured on this server.")
    )
  }
  const mission = state.selectedId ? state.missions.find((m) => m.name === state.selectedId) : null
  if (!mission) {
    return h.section.class("admin-inspector-empty").attr("aria-label", "Mission inspector").children(
      h.p.class("empty").children("Select a mission to inspect its bound channel, subscribers, and content items.")
    )
  }
  const selectedChannel = state.missionChannelDraft || mission.channel
  const busy = state.busy === `mission-channel:${mission.name}`
  const channelNames = Array.from(new Set([mission.channel, ...state.channels.map((c) => c.name)])).sort()
  const changed = selectedChannel !== mission.channel && selectedChannel.length > 0

  return h.section.class("inspector", "admin-inspector").attr("aria-label", `Mission ${mission.name}`).children(
    h.div.class("inspector-heading").children(
      h.h2(mission.name),
      h.button.class("control", "quiet").on("click", dispatch(AdminMessage.SelectedItem({ id: null }))).children("Close")
    ),
    h.div.class("pill-row").children(
      statusPill(h, "brand", mission.channel),
      statusPill(h, "neutral", mission.tool)
    ),
    h.dl.class("inspector-facts").children(
      h.div(h.dt("Description"), h.dd(mission.description || "No description")),
      h.div(h.dt("Creator"), h.dd.class("coordinates").children(mission.creator)),
      h.div(h.dt("Owner"), h.dd(mission.ownerName ? `${mission.ownerName} (${shortFingerprint(mission.owner)})` : shortFingerprint(mission.owner))),
      h.div.class("time-fact").children(
        h.dt("Created"),
        h.dd(isoTimestamp(h, mission.createdAt, fmt), h.small(isoTimestamp(h, mission.createdAt, fmt, "utc")))
      ),
      h.div(h.dt("Mission GUID"), h.dd.class("coordinates", "fingerprint-full").children(mission.guid)),
      h.div(h.dt("Changes"), h.dd.class("coordinates").children(String(mission.changeCount)))
    ),
    h.div.class("admin-subsection").children(
      h.h3("Bound channel"),
      h.div.class("add-member-form").children(
        h.label.children(
          "Channel",
          h.select.class("field").attr("aria-label", `Channel for mission ${mission.name}`)
            .disabled(state.busy !== null)
            .on("change", ({ value }) => dispatch(AdminMessage.ChangedMissionChannel({ channel: value })))
            .children(
              ...channelNames.map((ch) => h.option.attr("value", ch).selected(selectedChannel === ch).children(ch))
            )
        ),
        h.button.class("control", "primary", busy && "is-pending")
          .disabled(state.busy !== null || !changed)
          .attr("aria-busy", `${busy}`)
          .on("click", dispatch(AdminMessage.SubmittedMissionChannel({ name: mission.name, channel: selectedChannel })))
          .children(...(busy ? fmt.pendingLabel(h, "Binding…") : ["Bind channel"]))
      )
    ),
    h.div.class("admin-subsection").children(
      h.h3(`Subscribers (${mission.subscriptionCount})`),
      mission.subscriptions.length === 0
        ? h.p.class("empty").children("No active subscribers.")
        : h.div.class("admin-detail-list").children(
          ...mission.subscriptions.map((sub) =>
            h.div.class("admin-detail-item").children(
              h.div.class("admin-detail-head").children(
                h.strong(sub.name ?? sub.username ?? shortFingerprint(sub.identity)),
                statusPill(h, sub.role === "owner" ? "brand" : "neutral", sub.role === "owner" ? "Owner" : "Subscriber")
              ),
              h.small.class("coordinates").children(sub.uid ? `${sub.uid} · ${shortFingerprint(sub.identity)}` : shortFingerprint(sub.identity)),
              h.small("Subscribed ", isoTimestamp(h, sub.createdAt, fmt))
            )
          )
        )
    ),
    h.div.class("admin-subsection").children(
      h.h3(`Contents & markers (${mission.contentCount})`),
      mission.contents.length === 0
        ? h.p.class("empty").children("No active mission contents or markers.")
        : h.div.class("admin-detail-list").children(
          ...mission.contents.map((item) =>
            h.div.class("admin-detail-item").children(
              h.div.class("admin-detail-head").children(
                h.strong(item.label),
                statusPill(h, item.kind === "hash" ? "live" : "neutral", item.kind === "hash" ? "Package" : "Marker")
              ),
              h.small.class("coordinates").children(item.kind === "hash" ? shortFingerprint(item.key) : item.key),
              h.small.class("tabular-summary").children(
                [
                  item.mimeType,
                  item.sizeBytes !== null ? formatBytes(item.sizeBytes) : null,
                  item.creatorUid ? `by ${item.creatorUid}` : null
                ].filter(Boolean).join(" · ") || "Attached item"
              )
            )
          )
        )
    )
  )
}

function renderPackageInspector<M>(
  h: Html.H<M>,
  state: AdminState,
  fmt: AdminFormatters<M>,
  dispatch: AdminDispatch<M>
) {
  if (!state.packagesConfigured) {
    return h.section.class("admin-inspector-empty").attr("aria-label", "Data package inspector").children(
      h.p.class("empty").children("Data packages are not configured on this server.")
    )
  }
  const pkg = state.selectedId ? state.packages.find((p) => p.hash === state.selectedId) : null
  if (!pkg) {
    return h.section.class("admin-inspector-empty").attr("aria-label", "Data package inspector").children(
      h.p.class("empty").children("Select a data package to inspect its SHA-256 hash, channel scope, and upload metadata.")
    )
  }
  const copied = state.copiedHash === pkg.hash
  return h.section.class("inspector", "admin-inspector").attr("aria-label", `Data package ${pkg.filename}`).children(
    h.div.class("inspector-heading").children(
      h.h2(pkg.filename),
      h.button.class("control", "quiet").on("click", dispatch(AdminMessage.SelectedItem({ id: null }))).children("Close")
    ),
    h.div.class("pill-row").children(
      statusPill(h, "brand", pkg.channel),
      statusPill(h, "neutral", pkg.mimeType)
    ),
    h.dl.class("inspector-facts").children(
      h.div.class("time-fact").children(
        h.dt("SHA-256 hash"),
        h.dd.class("coordinates", "fingerprint-full").children(pkg.hash)
      ),
      h.div(h.dt("Size"), h.dd.class("coordinates").children(`${formatBytes(pkg.sizeBytes)} (${pkg.sizeBytes} B)`)),
      h.div(h.dt("Channel"), h.dd(pkg.channel)),
      h.div(h.dt("Uploader"), h.dd(pkg.ownerName ? `${pkg.ownerName} (${shortFingerprint(pkg.owner)})` : shortFingerprint(pkg.owner))),
      h.div(h.dt("Creator UID"), h.dd.class("coordinates").children(pkg.creator ?? "Not reported")),
      h.div.class("time-fact").children(
        h.dt("Submitted"),
        h.dd(isoTimestamp(h, pkg.createdAt, fmt), h.small(isoTimestamp(h, pkg.createdAt, fmt, "utc")))
      ),
      h.div(h.dt("Keywords"), h.dd(pkg.keywords.length ? pkg.keywords.join(", ") : "None"))
    ),
    h.div.class("inspector-actions").children(
      h.button.class("control", "primary")
        .on("click", dispatch(AdminMessage.CopiedHash({ hash: pkg.hash, label: "package SHA-256 hash" })))
        .children(copied ? "Copied hash" : "Copy hash")
    )
  )
}

function renderProfileInspector<M>(
  h: Html.H<M>,
  state: AdminState,
  dispatch: AdminDispatch<M>
) {
  if (!state.profilesConfigured) {
    return h.section.class("admin-inspector-empty").attr("aria-label", "Profile inspector").children(
      h.p.class("empty").children("Device profiles are not configured on this server.")
    )
  }
  const profile = state.selectedId ? state.profiles.find((p) => p.identity === state.selectedId) : null
  if (!profile) {
    return h.section.class("admin-inspector-empty").attr("aria-label", "Profile inspector").children(
      h.p.class("empty").children("Select a device profile to inspect its assigned device, channels, and archive entries.")
    )
  }
  const copied = profile.sha256.length > 0 && state.copiedHash === profile.sha256
  return h.section.class("inspector", "admin-inspector").attr("aria-label", `Device profile ${profile.name}`).children(
    h.div.class("inspector-heading").children(
      h.h2(profile.name),
      h.button.class("control", "quiet").on("click", dispatch(AdminMessage.SelectedItem({ id: null }))).children("Close")
    ),
    h.div.class("pill-row").children(
      statusPill(h, profile.deviceEnabled ? "live" : "danger", profile.deviceEnabled ? "Device enabled" : "Device disabled"),
      ...profile.channels.map((ch) => statusPill(h, "neutral", ch))
    ),
    h.dl.class("inspector-facts").children(
      h.div(h.dt("Assigned device"), h.dd(profile.deviceName ?? shortFingerprint(profile.identity))),
      h.div.class("time-fact").children(
        h.dt("Device fingerprint"),
        h.dd.class("coordinates", "fingerprint-full").children(profile.identity)
      ),
      h.div(h.dt("Channels"), h.dd(profile.channels.length ? profile.channels.join(", ") : "No channel grants")),
      h.div(h.dt("Archive size"), h.dd.class("coordinates").children(`${formatBytes(profile.sizeBytes)} (${profile.sizeBytes} B)`)),
      h.div.class("time-fact").children(
        h.dt("Archive SHA-256"),
        h.dd.class("coordinates", "fingerprint-full").children(profile.sha256 || "Unavailable")
      )
    ),
    profile.sha256 && h.div.class("inspector-actions").children(
      h.button.class("control", "primary")
        .on("click", dispatch(AdminMessage.CopiedHash({ hash: profile.sha256, label: "profile SHA-256 hash" })))
        .children(copied ? "Copied hash" : "Copy hash")
    ),
    h.div.class("admin-subsection").children(
      h.h3(`Included files (${profile.fileCount})`),
      profile.files.length === 0
        ? h.p.class("admin-hint").children("Opaque profile archive with no readable ZIP directory entries.")
        : h.ul.class("admin-file-list").children(
          ...profile.files.map((entry) => h.li.class("coordinates").children(entry))
        )
    )
  )
}

function renderPluginInspector<M>(
  h: Html.H<M>,
  state: AdminState,
  dispatch: AdminDispatch<M>
) {
  if (!state.pluginsConfigured) {
    return h.section.class("admin-inspector-empty").attr("aria-label", "Plugin inspector").children(
      h.p.class("empty").children("ATAK plugins are not configured on this server.")
    )
  }
  const plugin = state.selectedId ? state.plugins.find((p) => p.filename === state.selectedId) : null
  if (!plugin) {
    return h.section.class("admin-inspector-empty").attr("aria-label", "Plugin inspector").children(
      h.p.class("empty").children("Select a plugin to inspect its package ID, version, prerequisite, and SHA-256 digest.")
    )
  }
  const copied = state.copiedHash === plugin.hash
  return h.section.class("inspector", "admin-inspector").attr("aria-label", `Plugin ${plugin.name}`).children(
    h.div.class("inspector-heading").children(
      h.h2(plugin.name),
      h.button.class("control", "quiet").on("click", dispatch(AdminMessage.SelectedItem({ id: null }))).children("Close")
    ),
    h.div.class("pill-row").children(
      statusPill(h, "brand", plugin.channel),
      statusPill(h, "neutral", `Repo ${plugin.repository}`),
      statusPill(h, plugin.enabled ? "live" : "warn", plugin.enabled ? "Available" : "Disabled")
    ),
    h.dl.class("inspector-facts").children(
      h.div(h.dt("Package ID"), h.dd.class("coordinates", "fingerprint-full").children(plugin.package)),
      h.div(h.dt("Version"), h.dd.class("coordinates").children(`${plugin.version} (rev ${plugin.revision})`)),
      h.div(h.dt("Filename"), h.dd.class("coordinates").children(plugin.filename)),
      h.div(h.dt("Description"), h.dd(plugin.description)),
      h.div(h.dt("Channel"), h.dd(plugin.channel)),
      h.div(h.dt("TAK prerequisite"), h.dd.class("coordinates").children(plugin.takPrerequisite)),
      h.div(h.dt("Min Android SDK"), h.dd.class("coordinates").children(String(plugin.minSdk))),
      h.div(h.dt("APK size"), h.dd.class("coordinates").children(`${formatBytes(plugin.sizeBytes)} (${plugin.sizeBytes} B)`)),
      h.div.class("time-fact").children(
        h.dt("APK SHA-256"),
        h.dd.class("coordinates", "fingerprint-full").children(plugin.hash)
      )
    ),
    h.div.class("inspector-actions").children(
      h.button.class("control", "primary")
        .on("click", dispatch(AdminMessage.CopiedHash({ hash: plugin.hash, label: "plugin SHA-256 hash" })))
        .children(copied ? "Copied hash" : "Copy hash")
    )
  )
}

function renderVideoInspector<M>(
  h: Html.H<M>,
  state: AdminState,
  fmt: AdminFormatters<M>,
  dispatch: AdminDispatch<M>
) {
  if (!state.videosConfigured) {
    return h.section.class("admin-inspector-empty").attr("aria-label", "Video feed inspector").children(
      h.p.class("empty").children("Video feed catalog is not configured on this server.")
    )
  }

  if (state.draft?.kind === "add-video") {
    const draft = state.draft
    const pending = state.busy === "add-video"
    const channelNames = state.channels.map((c) => c.name)
    const canSubmit = !pending
      && draft.uid.trim().length > 0
      && draft.alias.trim().length > 0
      && draft.url.trim().length > 0
      && draft.channel.trim().length > 0
    return h.section.class("inspector", "admin-inspector").attr("aria-label", "Add video feed")
      .attr("aria-busy", `${pending}`).children(
      h.div.class("inspector-heading").children(
        h.h2("Add video feed"),
        h.button.class("control", "quiet").disabled(pending).on("click", dispatch(AdminMessage.CancelledDraft())).children("Close")
      ),
      h.label.children(
        "Feed UID",
        h.input.class("field").attr("type", "text").attr("maxlength", "128")
          .attr("placeholder", "e.g. cam-north-01")
          .value(draft.uid).disabled(pending)
          .on("input", ({ value }) => dispatch(AdminMessage.UpdatedVideoDraft({ field: "uid", value })))
      ),
      h.label.children(
        "Alias",
        h.input.class("field").attr("type", "text").attr("maxlength", "128")
          .attr("placeholder", "e.g. North Gate RTSP")
          .value(draft.alias).disabled(pending)
          .on("input", ({ value }) => dispatch(AdminMessage.UpdatedVideoDraft({ field: "alias", value })))
      ),
      h.label.children(
        "Stream URL",
        h.input.class("field").attr("type", "url").attr("maxlength", "1024")
          .attr("placeholder", "rtsp://10.10.0.50:8554/live/north")
          .value(draft.url).disabled(pending)
          .on("input", ({ value }) => dispatch(AdminMessage.UpdatedVideoDraft({ field: "url", value })))
      ),
      channelNames.length > 0
        ? h.label.children(
          "Channel",
          h.select.class("field").disabled(pending)
            .on("change", ({ value }) => dispatch(AdminMessage.UpdatedVideoDraft({ field: "channel", value })))
            .children(
              h.option.attr("value", "").selected(!draft.channel).children("Select a channel"),
              ...channelNames.map((ch) =>
                h.option.attr("value", ch).selected(draft.channel === ch).children(ch))
            )
        )
        : h.label.children(
          "Channel",
          h.input.class("field").attr("type", "text").attr("maxlength", "64")
            .attr("placeholder", "e.g. ops")
            .value(draft.channel).disabled(pending)
            .on("input", ({ value }) => dispatch(AdminMessage.UpdatedVideoDraft({ field: "channel", value })))
        ),
      h.label.class("admin-checkbox").children(
        h.input.attr("type", "checkbox").checked(draft.active).disabled(pending)
          .on("change", () => dispatch(AdminMessage.ToggledVideoDraftActive({ active: !draft.active }))),
        h.span("Active (discoverable via /Marti/vcm)")
      ),
      h.p.class("admin-hint").children(
        "Supported schemes: rtsp, rtsps, http, https, rtmp, rtmps, srt, udp, tcp. Embedded URL credentials (user:pass@) are rejected."
      ),
      h.div.class("inspector-actions").children(
        h.button.class("control", "primary", pending && "is-pending")
          .disabled(!canSubmit).attr("aria-busy", `${pending}`)
          .on("click", dispatch(AdminMessage.SubmittedAddVideo()))
          .children(...(pending ? fmt.pendingLabel(h, "Saving…") : ["Save feed"])),
        h.button.class("control").disabled(pending).on("click", dispatch(AdminMessage.CancelledDraft())).children("Cancel")
      )
    )
  }

  const feed = state.selectedId ? state.videos.find((v) => v.uid === state.selectedId) : null
  if (!feed) {
    return h.section.class("admin-inspector-empty").attr("aria-label", "Video feed inspector").children(
      h.p.class("empty").children("Select a video feed to inspect its stream endpoint, toggle active status, or delete it.")
    )
  }

  const toggleBusy = state.busy === `video-active:${feed.uid}`
  const deleteBusy = state.busy === `video-delete:${feed.uid}`
  const confirmingDelete = state.confirm?.kind === "delete-video" && state.confirm.uid === feed.uid

  return h.section.class("inspector", "admin-inspector").attr("aria-label", `Video feed ${feed.alias}`).children(
    h.div.class("inspector-heading").children(
      h.h2(feed.alias),
      h.button.class("control", "quiet").on("click", dispatch(AdminMessage.SelectedItem({ id: null }))).children("Close")
    ),
    h.div.class("pill-row").children(
      statusPill(h, feed.active ? "live" : "warn", feed.active ? "Active" : "Inactive"),
      statusPill(h, "brand", feed.channel),
      statusPill(h, "neutral", feed.protocol.toUpperCase())
    ),
    h.dl.class("inspector-facts").children(
      h.div(h.dt("Feed UID"), h.dd.class("coordinates", "fingerprint-full").children(feed.uid)),
      h.div.class("time-fact").children(
        h.dt("Stream URL"),
        h.dd.class("coordinates", "fingerprint-full").children(feed.url)
      ),
      h.div(h.dt("Host"), h.dd.class("coordinates").children(feed.host)),
      h.div(h.dt("Port"), h.dd.class("coordinates").children(feed.port !== null ? String(feed.port) : "Default")),
      h.div(h.dt("Path"), h.dd.class("coordinates", "fingerprint-full").children(feed.path || "/")),
      h.div(h.dt("Channel"), h.dd(feed.channel)),
      h.div.class("time-fact").children(
        h.dt("Created"),
        h.dd(isoTimestamp(h, feed.createdAt, fmt), h.small(isoTimestamp(h, feed.createdAt, fmt, "utc")))
      ),
      h.div.class("time-fact").children(
        h.dt("Updated"),
        h.dd(isoTimestamp(h, feed.updatedAt, fmt), h.small(isoTimestamp(h, feed.updatedAt, fmt, "utc")))
      )
    ),
    h.div.class("admin-subsection").children(
      h.h3("Discovery & lifecycle"),
      h.div.class("inspector-actions").children(
        h.button.class("control", feed.active ? "quiet" : "primary", toggleBusy && "is-pending")
          .disabled(state.busy !== null).attr("aria-busy", `${toggleBusy}`)
          .attr("aria-label", feed.active ? `Deactivate ${feed.alias}` : `Activate ${feed.alias}`)
          .on("click", dispatch(AdminMessage.ToggledVideoActive({ uid: feed.uid, alias: feed.alias, active: !feed.active })))
          .children(...(toggleBusy
            ? fmt.pendingLabel(h, feed.active ? "Deactivating…" : "Activating…")
            : [feed.active ? "Deactivate feed" : "Activate feed"]))
      ),
      confirmingDelete || deleteBusy
        ? h.div.class("inspector-confirm").children(
          h.p(`Delete video feed ${feed.alias}? Clients will no longer discover it via /Marti/vcm.`),
          h.div.class("inspector-actions").children(
            h.button.class("control", "danger", deleteBusy && "is-pending")
              .disabled(state.busy !== null).attr("aria-busy", `${deleteBusy}`)
              .attr("aria-label", deleteBusy ? `Deleting ${feed.alias}` : `Confirm delete ${feed.alias}`)
              .on("click", dispatch(AdminMessage.ConfirmedAction()))
              .children(...(deleteBusy ? fmt.pendingLabel(h, "Deleting…") : ["Delete feed"])),
            h.button.class("control").disabled(deleteBusy).on("click", dispatch(AdminMessage.CancelledConfirm())).children("Cancel")
          )
        )
        : h.div.class("inspector-actions").children(
          h.button.class("control", "danger").disabled(state.busy !== null)
            .attr("aria-label", `Delete ${feed.alias}`)
            .on("click", dispatch(AdminMessage.RequestedDeleteVideo({ uid: feed.uid, alias: feed.alias })))
            .children("Delete feed")
        )
    )
  )
}

function renderAuditInspector<M>(
  h: Html.H<M>,
  state: AdminState,
  fmt: AdminFormatters<M>,
  dispatch: AdminDispatch<M>
) {
  const entry = state.selectedId ? state.auditEntries.find((e) => String(e.seq) === state.selectedId) : null
  if (!entry) {
    return h.section.class("admin-inspector-empty").attr("aria-label", "Audit event inspector").children(
      h.p.class("empty").children("Select an audit event to inspect its full sanitized audit_v1 fields.")
    )
  }
  const seconds = entry.timestampMs / 1000
  return h.section.class("inspector", "admin-inspector").attr("aria-label", `Audit event #${entry.seq}`).children(
    h.div.class("inspector-heading").children(
      h.h2(entry.event),
      h.button.class("control", "quiet").on("click", dispatch(AdminMessage.SelectedItem({ id: null }))).children("Close")
    ),
    h.div.class("pill-row").children(
      statusPill(h, auditOutcomeTone(entry.outcome), entry.outcome),
      statusPill(h, "neutral", entry.actor)
    ),
    h.dl.class("inspector-facts").children(
      h.div(h.dt("Sequence"), h.dd.class("coordinates").children(`#${entry.seq}`)),
      h.div.class("time-fact").children(
        h.dt("Timestamp"),
        h.dd(
          fmt.timestamp(h, seconds),
          h.small(fmt.timestamp(h, seconds, "utc")),
          h.small.class("coordinates").children(`${entry.timestampMs} ms`)
        )
      ),
      h.div(h.dt("Event"), h.dd.class("coordinates").children(entry.event)),
      h.div(h.dt("Outcome"), h.dd.class("coordinates").children(entry.outcome)),
      h.div(h.dt("Actor"), h.dd.class("coordinates").children(entry.actor)),
      h.div.class("time-fact").children(
        h.dt("Identity"),
        h.dd.class("coordinates", "fingerprint-full").children(entry.identity)
      ),
      h.div.class("time-fact").children(
        h.dt("Session"),
        h.dd.class("coordinates", "fingerprint-full").children(entry.session)
      )
    ),
    h.p.class("admin-hint").children("Sanitized audit_v1 record. Credentials, PEM certificates, and CoT payloads are never recorded.")
  )
}

export function renderAdminWorkspace<M>(
  h: Html.H<M>,
  state: AdminState,
  fmt: AdminFormatters<M>,
  dispatch: AdminDispatch<M>
) {
  const q = state.query.trim().toLowerCase()
  const filteredSessions = state.sessions.filter((s) =>
    !q || s.sessionId.toLowerCase().includes(q) || s.deviceId.toLowerCase().includes(q)
      || (s.deviceName?.toLowerCase().includes(q) ?? false)
      || (s.callsign?.toLowerCase().includes(q) ?? false)
      || s.encoding.toLowerCase().includes(q)
      || s.channels.some((ch) => ch.toLowerCase().includes(q))
  )
  const filteredDevices = state.devices.filter((d) =>
    !q || d.id.toLowerCase().includes(q) || (d.name?.toLowerCase().includes(q) ?? false)
      || d.grants.some((g) => g.channel.toLowerCase().includes(q))
  )
  const filteredChannels = state.channels.filter((c) => !q || c.name.toLowerCase().includes(q))
  const filteredEnrollments = state.enrollments.filter((e) =>
    !q || e.name.toLowerCase().includes(q) || e.uid.toLowerCase().includes(q)
  )
  const filteredMissions = state.missions.filter((m) =>
    !q || m.name.toLowerCase().includes(q) || m.description.toLowerCase().includes(q)
      || m.channel.toLowerCase().includes(q) || m.creator.toLowerCase().includes(q)
      || m.guid.toLowerCase().includes(q)
  )
  const filteredPackages = state.packages.filter((p) =>
    !q || p.filename.toLowerCase().includes(q) || p.hash.toLowerCase().includes(q)
      || p.channel.toLowerCase().includes(q) || p.owner.toLowerCase().includes(q)
      || (p.ownerName?.toLowerCase().includes(q) ?? false)
      || (p.creator?.toLowerCase().includes(q) ?? false)
      || p.keywords.some((kw) => kw.toLowerCase().includes(q))
  )
  const filteredProfiles = state.profiles.filter((p) =>
    !q || p.name.toLowerCase().includes(q) || p.identity.toLowerCase().includes(q)
      || (p.deviceName?.toLowerCase().includes(q) ?? false)
      || p.channels.some((c) => c.toLowerCase().includes(q))
      || p.files.some((f) => f.toLowerCase().includes(q))
  )
  const filteredPlugins = state.plugins.filter((p) =>
    !q || p.name.toLowerCase().includes(q) || p.package.toLowerCase().includes(q)
      || p.filename.toLowerCase().includes(q) || p.version.toLowerCase().includes(q)
      || p.channel.toLowerCase().includes(q) || p.repository.toLowerCase().includes(q)
      || p.hash.toLowerCase().includes(q)
  )
  const filteredVideos = state.videos.filter((v) =>
    !q || v.alias.toLowerCase().includes(q) || v.uid.toLowerCase().includes(q)
      || v.url.toLowerCase().includes(q) || v.channel.toLowerCase().includes(q)
      || v.protocol.toLowerCase().includes(q) || v.host.toLowerCase().includes(q)
  )
  const filteredAudit = state.auditEntries.filter((e) =>
    !q || e.event.toLowerCase().includes(q) || e.outcome.toLowerCase().includes(q)
      || e.actor.toLowerCase().includes(q) || e.identity.toLowerCase().includes(q)
      || e.session.toLowerCase().includes(q) || String(e.seq).includes(q)
  )

  type NavItem = { readonly id: AdminSection; readonly label: string; readonly count?: number | undefined }
  const coreNavItems: ReadonlyArray<NavItem> = [
    { id: "overview", label: "Overview" },
    { id: "health", label: "Health" },
    { id: "sessions", label: "Sessions", count: state.sessions.length },
    { id: "devices", label: "Devices", count: state.devices.length },
    { id: "channels", label: "Channels", count: state.channels.length },
    { id: "enrollments", label: "Enrollment", count: state.enrollments.length }
  ]
  const contentNavItems: ReadonlyArray<NavItem> = [
    { id: "missions", label: "Missions", count: state.missionsConfigured ? state.missions.length : undefined },
    { id: "packages", label: "Packages", count: state.packagesConfigured ? state.packages.length : undefined },
    { id: "profiles", label: "Profiles", count: state.profilesConfigured ? state.profiles.length : undefined },
    { id: "plugins", label: "Plugins", count: state.pluginsConfigured ? state.plugins.length : undefined },
    { id: "videos", label: "Video Feeds", count: state.videosConfigured ? state.videos.length : undefined },
    { id: "history", label: "History", count: state.history.configured ? state.history.recordCount : undefined },
    { id: "audit", label: "Audit Log", count: state.auditTotalBuffered }
  ]

  const hasInspector = state.section !== "overview" && state.section !== "health" && state.section !== "history"
  const inspectorOpen = hasInspector && (
    state.selectedId !== null || state.draft !== null || state.createdSecret !== null || state.batchResult !== null
  )

  let mainContent: View.Input<M>
  let inspectorContent: View.Input<M> = null

  if (state.section === "overview") {
    mainContent = renderOverview(h, state, fmt, dispatch)
  } else if (state.section === "health") {
    mainContent = renderHealthSection(h, state, fmt, dispatch)
  } else if (state.section === "sessions") {
    inspectorContent = renderSessionInspector(h, state, fmt, dispatch)
    mainContent = h.section.class("admin-main").attr("aria-label", "Live sessions").children(
      sectionHeader(
        h,
        "Sessions",
        "Live authenticated mTLS CoT sessions and targeted force-disconnect",
        null,
        h.button.class("control", "quiet").disabled(state.busy !== null)
          .on("click", dispatch(AdminMessage.RefreshRequested())).children("Refresh")
      ),
      state.error && h.p.class("action-error").attr("role", "alert").children(state.error),
      h.div.class("admin-search").children(
        h.input.class("field").attr("type", "search")
          .attr("placeholder", "Search sessions by callsign, device, ID, encoding, or channel")
          .attr("aria-label", "Search sessions")
          .value(state.query)
          .on("input", ({ value }) => dispatch(AdminMessage.Searched({ query: value })))
      ),
      h.div.class("item-list", "admin-list").children(
        filteredSessions.length === 0
          ? h.p.class("empty").children(state.sessions.length ? "No matching sessions" : "No active CoT sessions connected")
          : null,
        ...filteredSessions.map((session) => {
          const title = sessionDisplayLabel(session)
          const channelSummary = session.channels.length ? session.channels.join(", ") : "No channels"
          const duration = formatDurationMs(session.connectedAt, fmt.now)
          return h.button.class("item-row", "admin-row", "session-row")
            .attr("aria-pressed", `${state.selectedId === session.sessionId}`)
            .on("click", dispatch(AdminMessage.SelectedItem({ id: session.sessionId })))
            .children(
              h.span.class("admin-row-main").children(
                h.span.class("admin-row-title").children(
                  h.strong(title),
                  h.span.class("coordinates", "row-fingerprint").children(session.sessionId)
                ),
                h.small.class("tabular-summary").children(
                  `Connected ${duration} · ${channelSummary}`
                )
              ),
              h.span.class("admin-row-pills").children(
                statusPill(h, session.encoding === "tak-v1" ? "brand" : "neutral", session.encoding === "tak-v1" ? "TAK v1" : "XML"),
                session.isSelf && statusPill(h, "warn", "You")
              )
            )
        })
      )
    )
  } else if (state.section === "devices") {
    inspectorContent = renderDeviceInspector(h, state, fmt, dispatch)
    const selectedSet = new Set(state.bulkDeviceIds)
    const visibleIds = filteredDevices.map((d) => d.id)
    const allVisibleSelected = visibleIds.length > 0 && visibleIds.every((id) => selectedSet.has(id))
    const bulkCount = state.bulkDeviceIds.length
    const bulkIncludesSelf = state.bulkDeviceIds.includes(state.actor)
    const bulkBusy = state.busy === "bulk-grants" || state.busy === "bulk-status"
    const confirmingBulkDisable = state.confirm?.kind === "bulk-disable-devices"
    const bulkChannelValue = state.bulkChannel || (state.channels[0]?.name ?? "")
    mainContent = h.section.class("admin-main").attr("aria-label", "Devices").children(
      sectionHeader(
        h,
        "Devices",
        "Authorized client certificates, expiry status, and bulk channel/access management",
        h.button.class("control", "primary").disabled(state.busy !== null)
          .on("click", dispatch(AdminMessage.OpenedDraft({ draft: { kind: "register-device", name: "", certificate: "" } })))
          .children(h.span.class("control-symbol").attr("aria-hidden", "true").children("+"), "Register local user"),
        h.button.class("control", "quiet").disabled(state.busy !== null)
          .on("click", dispatch(AdminMessage.RefreshRequested())).children("Refresh")
      ),
      state.error && h.p.class("action-error").attr("role", "alert").children(state.error),
      h.div.class("bulk-select-all-row").children(
        h.div.class("admin-search").children(
          h.input.class("field").attr("type", "search")
            .attr("placeholder", "Search devices by name, fingerprint, or channel")
            .attr("aria-label", "Search devices")
            .value(state.query)
            .on("input", ({ value }) => dispatch(AdminMessage.Searched({ query: value })))
        ),
        visibleIds.length > 0 && h.label.class("bulk-select-all-label").children(
          h.input.attr("type", "checkbox")
            .attr("aria-label", "Select all visible devices")
            .checked(allVisibleSelected)
            .on("change", () => dispatch(AdminMessage.ToggledBulkSelectAll({ ids: visibleIds }))),
          h.span(allVisibleSelected ? "Deselect visible" : "Select visible")
        )
      ),
      bulkCount > 0 && h.section.class("bulk-toolbar").attr("aria-label", "Bulk device actions").children(
        h.div.class("bulk-toolbar-summary").children(
          h.span(`${bulkCount} ${bulkCount === 1 ? "device" : "devices"} selected`),
          h.button.class("control", "quiet").disabled(bulkBusy)
            .on("click", dispatch(AdminMessage.ClearedBulkSelection())).children("Clear")
        ),
        h.div.class("bulk-toolbar-controls").children(
          state.channels.length > 0 && h.select.class("field", "bulk-select")
            .attr("aria-label", "Bulk channel")
            .disabled(state.busy !== null)
            .on("change", ({ value }) => dispatch(AdminMessage.ChangedBulkChannel({ channel: value })))
            .children(
              ...state.channels.map((ch) =>
                h.option.attr("value", ch.name).selected(bulkChannelValue === ch.name).children(ch.name))
            ),
          state.channels.length > 0 && h.select.class("field", "bulk-select")
            .attr("aria-label", "Bulk access mode")
            .disabled(state.busy !== null)
            .on("change", ({ value }) => dispatch(AdminMessage.ChangedBulkAccess({ access: value as GrantMode })))
            .children(
              h.option.attr("value", "both").selected(state.bulkAccess === "both").children("IN+OUT (Both)"),
              h.option.attr("value", "receive").selected(state.bulkAccess === "receive").children("IN (Receive)"),
              h.option.attr("value", "send").selected(state.bulkAccess === "send").children("OUT (Send)"),
              h.option.attr("value", "none").selected(state.bulkAccess === "none").children("None (Revoke)")
            ),
          state.channels.length > 0 && h.button.class("control", "primary", state.busy === "bulk-grants" && "is-pending")
            .disabled(state.busy !== null || !bulkChannelValue)
            .attr("aria-busy", `${state.busy === "bulk-grants"}`)
            .on("click", dispatch(AdminMessage.SubmittedBulkGrants()))
            .children(...(state.busy === "bulk-grants" ? fmt.pendingLabel(h, "Applying…") : ["Apply grant"])),
          bulkIncludesSelf
            ? h.span.class("admin-hint").children("Deselect your current admin certificate to bulk disable.")
            : confirmingBulkDisable || state.busy === "bulk-status"
              ? h.div.class("inspector-confirm").children(
                h.p(`Disable ${bulkCount} selected ${bulkCount === 1 ? "device" : "devices"}?`),
                h.div.class("inspector-actions").children(
                  h.button.class("control", "danger", state.busy === "bulk-status" && "is-pending")
                    .disabled(state.busy !== null).attr("aria-busy", `${state.busy === "bulk-status"}`)
                    .attr("aria-label", "Confirm bulk disable selected devices")
                    .on("click", dispatch(AdminMessage.ConfirmedAction()))
                    .children(...(state.busy === "bulk-status" ? fmt.pendingLabel(h, "Disabling…") : ["Confirm disable"])),
                  h.button.class("control").disabled(state.busy === "bulk-status")
                    .on("click", dispatch(AdminMessage.CancelledConfirm())).children("Cancel")
                )
              )
              : h.button.class("control", "danger").disabled(state.busy !== null)
                .on("click", dispatch(AdminMessage.RequestedBulkDisableDevices()))
                .children("Disable selected")
        )
      ),
      h.div.class("item-list", "admin-list").children(
        filteredDevices.length === 0
          ? h.p.class("empty").children(state.devices.length ? "No matching devices" : "No devices registered")
          : null,
        ...filteredDevices.map((device) => {
          const isSelf = device.id === state.actor
          const checked = selectedSet.has(device.id)
          const channelSummary = device.grants.length
            ? device.grants.map((g) => `${g.channel} (${modeBadge(g.mode)})`).join(" · ")
            : "No channels"
          return h.div.class("device-select-row").children(
            h.label.class("bulk-check-cell").children(
              h.input.attr("type", "checkbox")
                .attr("aria-label", `Select ${deviceDisplayName(device)} for bulk action`)
                .checked(checked)
                .disabled(state.busy !== null)
                .on("change", () => dispatch(AdminMessage.ToggledBulkDevice({ id: device.id })))
            ),
            h.button.class("item-row", "admin-row")
              .attr("aria-pressed", `${state.selectedId === device.id && state.draft === null}`)
              .on("click", dispatch(AdminMessage.SelectedItem({ id: device.id })))
              .children(
                h.span.class("admin-row-main").children(
                  h.span.class("admin-row-title").children(
                    h.strong(deviceDisplayName(device)),
                    device.name && h.span.class("coordinates", "row-fingerprint").children(shortFingerprint(device.id))
                  ),
                  h.small(channelSummary)
                ),
                h.span.class("admin-row-pills").children(
                  statusPill(h, device.enabled ? "live" : "danger", device.enabled ? "Enabled" : "Disabled"),
                  device.enabled && expiryBadge(h, device.expiryStatus),
                  device.admin && statusPill(h, "brand", "Admin"),
                  isSelf && statusPill(h, "neutral", "You")
                )
              )
          )
        })
      )
    )
  } else if (state.section === "channels") {
    inspectorContent = renderChannelInspector(h, state, fmt, dispatch)
    mainContent = h.section.class("admin-main").attr("aria-label", "Channels").children(
      sectionHeader(
        h,
        "Channels",
        "Directional CoT and map routing groups",
        h.button.class("control", "primary").disabled(state.busy !== null)
          .on("click", dispatch(AdminMessage.OpenedDraft({ draft: { kind: "create-channel", name: "" } })))
          .children(h.span.class("control-symbol").attr("aria-hidden", "true").children("+"), "Create channel"),
        h.button.class("control", "quiet").disabled(state.busy !== null)
          .on("click", dispatch(AdminMessage.RefreshRequested())).children("Refresh")
      ),
      state.error && h.p.class("action-error").attr("role", "alert").children(state.error),
      h.div.class("admin-search").children(
        h.input.class("field").attr("type", "search")
          .attr("placeholder", "Search channels")
          .attr("aria-label", "Search channels")
          .value(state.query)
          .on("input", ({ value }) => dispatch(AdminMessage.Searched({ query: value })))
      ),
      h.div.class("item-list", "admin-list").children(
        filteredChannels.length === 0
          ? h.p.class("empty").children(state.channels.length ? "No matching channels" : "No channels configured")
          : null,
        ...filteredChannels.map((channel) =>
          h.button.class("item-row", "admin-row")
            .attr("aria-pressed", `${state.selectedId === channel.name && state.draft === null}`)
            .on("click", dispatch(AdminMessage.SelectedItem({ id: channel.name })))
            .children(
              h.span.class("admin-row-main").children(
                h.strong(channel.name),
                h.small.class("tabular-summary").children(
                  `${channel.senderCount} senders · ${channel.receiverCount} receivers`
                )
              ),
              h.span.class("panel-count").children(`${channel.memberCount} ${channel.memberCount === 1 ? "member" : "members"}`)
            )
        )
      )
    )
  } else if (state.section === "enrollments") {
    inspectorContent = renderEnrollmentInspector(h, state, fmt, dispatch)
    const defaultHost = typeof window !== "undefined" ? (window.location.hostname || "localhost") : "localhost"
    mainContent = h.section.class("admin-main").attr("aria-label", "Enrollment grants").children(
      sectionHeader(
        h,
        "Enrollment",
        "Scoped client certificate grants, channel templates, batch onboarding, and ATAK ZIP packages",
        h.div.class("admin-header-actions").children(
          h.button.class("control").disabled(state.busy !== null)
            .on("click", dispatch(AdminMessage.OpenedDraft({ draft: {
              kind: "batch-enrollment",
              lines: "",
              ttlSeconds: 30 * 86400,
              templateName: state.templates[0]?.name ?? ""
            } })))
            .children("Batch enroll"),
          h.button.class("control").disabled(state.busy !== null || !state.status?.onboardingPackageConfigured)
            .on("click", dispatch(AdminMessage.OpenedDraft({ draft: {
              kind: "onboarding-package",
              name: "exercise-ops",
              host: defaultHost,
              port: "8089",
              enrollmentPort: "8446"
            } })))
            .children("Onboarding ZIP"),
          h.button.class("control", "primary").disabled(state.busy !== null)
            .on("click", dispatch(AdminMessage.OpenedDraft({ draft: { kind: "create-enrollment", name: "", uid: "", ttlSeconds: 90 * 86400 } })))
            .children(h.span.class("control-symbol").attr("aria-hidden", "true").children("+"), "Create enrollment grant")
        ),
        h.button.class("control", "quiet").disabled(state.busy !== null)
          .on("click", dispatch(AdminMessage.RefreshRequested())).children("Refresh")
      ),
      state.error && h.p.class("action-error").attr("role", "alert").children(state.error),
      h.section.class("template-card").attr("aria-label", "Channel templates").children(
        h.div.class("template-card-head").children(
          h.h2(`Channel templates (${state.templates.length})`),
          h.button.class("control").disabled(state.busy !== null || state.channels.length === 0)
            .on("click", dispatch(AdminMessage.OpenedDraft({ draft: { kind: "create-template", name: "", channels: [] } })))
            .children(h.span.class("control-symbol").attr("aria-hidden", "true").children("+"), "New template")
        ),
        state.templates.length === 0
          ? h.p.class("admin-hint").children("No reusable channel templates yet. Create a template to assign channel grants automatically during batch enrollment.")
          : h.div.class("template-list").children(
            ...state.templates.map((tpl) => {
              const confirmingDelete = state.confirm?.kind === "delete-template" && state.confirm.name === tpl.name
              const deleteBusy = state.busy === `delete-template:${tpl.name}`
              return h.div.class("template-row").children(
                h.div.class("template-row-info").children(
                  h.strong(tpl.name),
                  h.div.class("pill-row").children(
                    ...tpl.channels.map((c) => statusPill(h, "brand", `${c.channel} (${modeBadge(c.access)})`))
                  )
                ),
                confirmingDelete || deleteBusy
                  ? h.div.class("inspector-actions").children(
                    h.button.class("control", "danger", deleteBusy && "is-pending")
                      .disabled(state.busy !== null).attr("aria-busy", `${deleteBusy}`)
                      .attr("aria-label", `Confirm delete template ${tpl.name}`)
                      .on("click", dispatch(AdminMessage.ConfirmedAction()))
                      .children(...(deleteBusy ? fmt.pendingLabel(h, "Deleting…") : ["Confirm delete"])),
                    h.button.class("control").disabled(deleteBusy)
                      .on("click", dispatch(AdminMessage.CancelledConfirm())).children("Cancel")
                  )
                  : h.button.class("control", "quiet").disabled(state.busy !== null)
                    .attr("aria-label", `Delete template ${tpl.name}`)
                    .on("click", dispatch(AdminMessage.RequestedDeleteTemplate({ name: tpl.name })))
                    .children("Delete")
              )
            })
          )
      ),
      h.div.class("admin-search").children(
        h.input.class("field").attr("type", "search")
          .attr("placeholder", "Search enrollment grants by name or UID")
          .attr("aria-label", "Search enrollment grants")
          .value(state.query)
          .on("input", ({ value }) => dispatch(AdminMessage.Searched({ query: value })))
      ),
      h.div.class("item-list", "admin-list").children(
        filteredEnrollments.length === 0
          ? h.p.class("empty").children(state.enrollments.length ? "No matching enrollment grants" : "No enrollment grants created")
          : null,
        ...filteredEnrollments.map((grant) => {
          const tone = !grant.enabled ? "danger" : grant.expired ? "warn" : "live"
          const statusLabel = !grant.enabled ? "Disabled" : grant.expired ? "Expired" : "Active"
          return h.button.class("item-row", "admin-row")
            .attr("aria-pressed", `${state.selectedId === grant.name && state.draft === null && state.createdSecret === null && state.batchResult === null}`)
            .on("click", dispatch(AdminMessage.SelectedItem({ id: grant.name })))
            .children(
              h.span.class("admin-row-main").children(
                h.span.class("admin-row-title").children(
                  h.strong(grant.name),
                  h.span.class("coordinates", "row-fingerprint").children(grant.uid)
                ),
                h.small(
                  "Expires ",
                  fmt.timestamp(h, grant.expiresAt),
                  ` · ${grant.issuedCount} issued`,
                  grant.channels.length ? ` · ${grant.channels.join(", ")}` : ""
                )
              ),
              h.span.class("admin-row-pills").children(
                statusPill(h, tone, statusLabel),
                grant.enabled && !grant.expired && expiryBadge(h, grant.expiryStatus),
                grant.directory && statusPill(h, "neutral", "Directory")
              )
            )
        })
      )
    )
  } else if (state.section === "missions") {
    inspectorContent = renderMissionInspector(h, state, fmt, dispatch)
    mainContent = h.section.class("admin-main").attr("aria-label", "Missions").children(
      sectionHeader(
        h,
        "Missions",
        "Certificate-bound mission workspaces, channel bindings, and sync contents",
        null,
        h.button.class("control", "quiet").disabled(state.busy !== null)
          .on("click", dispatch(AdminMessage.RefreshRequested())).children("Refresh")
      ),
      state.error && h.p.class("action-error").attr("role", "alert").children(state.error),
      !state.missionsConfigured
        ? unconfiguredNotice(
          h,
          "Missions not configured",
          "Missions are not configured on this server. Start Rusty TAK with --missions enabled and --https-bind after initializing the device store with mission init."
        )
        : h.div.class("admin-section-body").children(
          h.div.class("admin-search").children(
            h.input.class("field").attr("type", "search")
              .attr("placeholder", "Search missions by name, channel, description, or creator")
              .attr("aria-label", "Search missions")
              .value(state.query)
              .on("input", ({ value }) => dispatch(AdminMessage.Searched({ query: value })))
          ),
          h.div.class("item-list", "admin-list").children(
            filteredMissions.length === 0
              ? h.p.class("empty").children(state.missions.length ? "No matching missions" : "No missions created yet")
              : null,
            ...filteredMissions.map((mission) =>
              h.button.class("item-row", "admin-row")
                .attr("aria-pressed", `${state.selectedId === mission.name}`)
                .on("click", dispatch(AdminMessage.SelectedItem({ id: mission.name })))
                .children(
                  h.span.class("admin-row-main").children(
                    h.span.class("admin-row-title").children(
                      h.strong(mission.name),
                      h.span.class("coordinates", "row-fingerprint").children(mission.creator)
                    ),
                    h.small.class("tabular-summary").children(
                      `${mission.description ? `${mission.description} · ` : ""}${mission.subscriptionCount} ${mission.subscriptionCount === 1 ? "subscriber" : "subscribers"} · ${mission.contentCount} ${mission.contentCount === 1 ? "item" : "items"}`
                    )
                  ),
                  h.span.class("admin-row-pills").children(
                    statusPill(h, "brand", mission.channel)
                  )
                )
            )
          )
        )
    )
  } else if (state.section === "packages") {
    inspectorContent = renderPackageInspector(h, state, fmt, dispatch)
    mainContent = h.section.class("admin-main").attr("aria-label", "Data packages").children(
      sectionHeader(
        h,
        "Data Packages",
        "Uploaded mission and team ZIP archives scoped by channel",
        null,
        h.button.class("control", "quiet").disabled(state.busy !== null)
          .on("click", dispatch(AdminMessage.RefreshRequested())).children("Refresh")
      ),
      state.error && h.p.class("action-error").attr("role", "alert").children(state.error),
      !state.packagesConfigured
        ? unconfiguredNotice(
          h,
          "Data packages not configured",
          "Data packages are not configured on this server. Start Rusty TAK with --package-store PATH --package-origin URL and --https-bind."
        )
        : h.div.class("admin-section-body").children(
          h.div.class("admin-search").children(
            h.input.class("field").attr("type", "search")
              .attr("placeholder", "Search packages by filename, SHA-256 hash, channel, or uploader")
              .attr("aria-label", "Search data packages")
              .value(state.query)
              .on("input", ({ value }) => dispatch(AdminMessage.Searched({ query: value })))
          ),
          h.div.class("item-list", "admin-list").children(
            filteredPackages.length === 0
              ? h.p.class("empty").children(state.packages.length ? "No matching data packages" : "No data packages uploaded yet")
              : null,
            ...filteredPackages.map((pkg) =>
              h.button.class("item-row", "admin-row")
                .attr("aria-pressed", `${state.selectedId === pkg.hash}`)
                .on("click", dispatch(AdminMessage.SelectedItem({ id: pkg.hash })))
                .children(
                  h.span.class("admin-row-main").children(
                    h.span.class("admin-row-title").children(
                      h.strong(pkg.filename),
                      h.span.class("coordinates", "row-fingerprint").children(shortFingerprint(pkg.hash))
                    ),
                    h.small.class("tabular-summary").children(
                      `${formatBytes(pkg.sizeBytes)} · ${pkg.ownerName ?? shortFingerprint(pkg.owner)}`
                    )
                  ),
                  h.span.class("admin-row-pills").children(
                    statusPill(h, "brand", pkg.channel)
                  )
                )
            )
          )
        )
    )
  } else if (state.section === "profiles") {
    inspectorContent = renderProfileInspector(h, state, dispatch)
    mainContent = h.section.class("admin-main").attr("aria-label", "Device profiles").children(
      sectionHeader(
        h,
        "Device Profiles",
        "Operator-assigned opaque TAK configuration archives",
        null,
        h.button.class("control", "quiet").disabled(state.busy !== null)
          .on("click", dispatch(AdminMessage.RefreshRequested())).children("Refresh")
      ),
      state.error && h.p.class("action-error").attr("role", "alert").children(state.error),
      !state.profilesConfigured
        ? unconfiguredNotice(
          h,
          "Device profiles not configured",
          "Device profiles are not configured on this server. Start Rusty TAK with --profile-store PATH and --https-bind."
        )
        : h.div.class("admin-section-body").children(
          h.div.class("admin-search").children(
            h.input.class("field").attr("type", "search")
              .attr("placeholder", "Search profiles by name, device, channel, or included file")
              .attr("aria-label", "Search device profiles")
              .value(state.query)
              .on("input", ({ value }) => dispatch(AdminMessage.Searched({ query: value })))
          ),
          h.div.class("item-list", "admin-list").children(
            filteredProfiles.length === 0
              ? h.p.class("empty").children(state.profiles.length ? "No matching device profiles" : "No device profiles assigned yet")
              : null,
            ...filteredProfiles.map((profile) =>
              h.button.class("item-row", "admin-row")
                .attr("aria-pressed", `${state.selectedId === profile.identity}`)
                .on("click", dispatch(AdminMessage.SelectedItem({ id: profile.identity })))
                .children(
                  h.span.class("admin-row-main").children(
                    h.span.class("admin-row-title").children(
                      h.strong(profile.name),
                      h.span.class("coordinates", "row-fingerprint").children(profile.deviceName ?? shortFingerprint(profile.identity))
                    ),
                    h.small.class("tabular-summary").children(
                      `${formatBytes(profile.sizeBytes)} · ${profile.fileCount} ${profile.fileCount === 1 ? "file" : "files"}${profile.channels.length ? ` · ${profile.channels.join(", ")}` : ""}`
                    )
                  ),
                  h.span.class("admin-row-pills").children(
                    statusPill(h, profile.deviceEnabled ? "live" : "danger", profile.deviceEnabled ? "Enabled" : "Disabled")
                  )
                )
            )
          )
        )
    )
  } else if (state.section === "plugins") {
    inspectorContent = renderPluginInspector(h, state, dispatch)
    mainContent = h.section.class("admin-main").attr("aria-label", "ATAK plugins").children(
      sectionHeader(
        h,
        "Plugins",
        "Locally provisioned ATAK plugin catalog packages",
        null,
        h.button.class("control", "quiet").disabled(state.busy !== null)
          .on("click", dispatch(AdminMessage.RefreshRequested())).children("Refresh")
      ),
      state.error && h.p.class("action-error").attr("role", "alert").children(state.error),
      !state.pluginsConfigured
        ? unconfiguredNotice(
          h,
          "ATAK plugins not configured",
          "ATAK plugins are not configured on this server. Start Rusty TAK with --plugin-store PATH and --https-bind."
        )
        : h.div.class("admin-section-body").children(
          h.div.class("admin-search").children(
            h.input.class("field").attr("type", "search")
              .attr("placeholder", "Search plugins by name, package ID, version, channel, or hash")
              .attr("aria-label", "Search plugins")
              .value(state.query)
              .on("input", ({ value }) => dispatch(AdminMessage.Searched({ query: value })))
          ),
          h.div.class("item-list", "admin-list").children(
            filteredPlugins.length === 0
              ? h.p.class("empty").children(state.plugins.length ? "No matching plugins" : "No plugins published yet")
              : null,
            ...filteredPlugins.map((plugin) =>
              h.button.class("item-row", "admin-row")
                .attr("aria-pressed", `${state.selectedId === plugin.filename}`)
                .on("click", dispatch(AdminMessage.SelectedItem({ id: plugin.filename })))
                .children(
                  h.span.class("admin-row-main").children(
                    h.span.class("admin-row-title").children(
                      h.strong(plugin.name),
                      h.span.class("coordinates", "row-fingerprint").children(plugin.package)
                    ),
                    h.small.class("tabular-summary").children(
                      `v${plugin.version} · Repo ${plugin.repository} · ${formatBytes(plugin.sizeBytes)}`
                    )
                  ),
                  h.span.class("admin-row-pills").children(
                    statusPill(h, "brand", plugin.channel)
                  )
                )
            )
          )
        )
    )
  } else if (state.section === "videos") {
    inspectorContent = renderVideoInspector(h, state, fmt, dispatch)
    const defaultChannel = state.channels.length === 1 ? state.channels[0].name : ""
    mainContent = h.section.class("admin-main").attr("aria-label", "Video feeds").children(
      sectionHeader(
        h,
        "Video Feeds",
        "Channel-scoped live video endpoints served via /Marti/vcm",
        state.videosConfigured
          ? h.button.class("control", "primary").disabled(state.busy !== null)
            .on("click", dispatch(AdminMessage.OpenedDraft({ draft: {
              kind: "add-video",
              uid: "",
              alias: "",
              url: "",
              channel: defaultChannel,
              active: true
            } })))
            .children(h.span.class("control-symbol").attr("aria-hidden", "true").children("+"), "Add feed")
          : null,
        h.button.class("control", "quiet").disabled(state.busy !== null)
          .on("click", dispatch(AdminMessage.RefreshRequested())).children("Refresh")
      ),
      state.error && h.p.class("action-error").attr("role", "alert").children(state.error),
      !state.videosConfigured
        ? unconfiguredNotice(
          h,
          "Video feeds not configured",
          "Video feed catalog is not configured on this server. Start Rusty TAK with --video-store PATH and --device-store PATH."
        )
        : h.div.class("admin-section-body").children(
          h.div.class("admin-search").children(
            h.input.class("field").attr("type", "search")
              .attr("placeholder", "Search video feeds by alias, UID, URL, protocol, or channel")
              .attr("aria-label", "Search video feeds")
              .value(state.query)
              .on("input", ({ value }) => dispatch(AdminMessage.Searched({ query: value })))
          ),
          h.div.class("item-list", "admin-list").children(
            filteredVideos.length === 0
              ? h.p.class("empty").children(state.videos.length ? "No matching video feeds" : "No video feeds configured yet")
              : null,
            ...filteredVideos.map((feed) =>
              h.button.class("item-row", "admin-row")
                .attr("aria-pressed", `${state.selectedId === feed.uid && state.draft === null}`)
                .on("click", dispatch(AdminMessage.SelectedItem({ id: feed.uid })))
                .children(
                  h.span.class("admin-row-main").children(
                    h.span.class("admin-row-title").children(
                      h.strong(feed.alias),
                      h.span.class("coordinates", "row-fingerprint").children(feed.uid)
                    ),
                    h.small.class("coordinates").children(
                      `${feed.protocol.toUpperCase()} · ${feed.url}`
                    )
                  ),
                  h.span.class("admin-row-pills").children(
                    statusPill(h, feed.active ? "live" : "warn", feed.active ? "Active" : "Inactive"),
                    statusPill(h, "brand", feed.channel)
                  )
                )
            )
          )
        )
    )
  } else if (state.section === "history") {
    const hist = state.history
    const pruning = state.busy === "prune-history"
    const exportingKml = state.busy === "export-kml"
    const exportingGeoJson = state.busy === "export-geojson"
    const confirmingPrune = state.confirm?.kind === "prune-history"
    mainContent = h.section.class("admin-main").attr("aria-label", "Track history").children(
      sectionHeader(
        h,
        "History",
        hist.configured
          ? `Persisted CoT track history · ${hist.retentionHours ?? 168}h retention · max ${hist.maxRows.toLocaleString()} points`
          : "Persisted CoT track history and KML/GeoJSON export",
        null,
        h.button.class("control", "quiet").disabled(state.busy !== null)
          .on("click", dispatch(AdminMessage.RefreshRequested())).children("Refresh")
      ),
      state.error && h.p.class("action-error").attr("role", "alert").children(state.error),
      !hist.configured
        ? unconfiguredNotice(
          h,
          "Track history not configured",
          "Track history is not configured on this server. Start Rusty TAK with --history-store PATH and --device-store PATH."
        )
        : h.div.class("admin-overview-grid").children(
          h.section.class("admin-card").attr("aria-label", "History storage and retention").children(
            h.div.class("admin-card-head").children(
              h.h2("Storage & retention"),
              statusPill(h, "live", `${hist.retentionHours ?? 168}h window`)
            ),
            h.dl.class("admin-stat-grid").children(
              h.div(h.dt("Stored points"), h.dd.class("metric-value").children(String(hist.recordCount))),
              h.div(h.dt("Distinct tracks"), h.dd.class("metric-value").children(String(hist.trackCount))),
              h.div(h.dt("Retention window"), h.dd.class("metric-value", "metric-small").children(`${hist.retentionHours ?? 168} hours`)),
              h.div(h.dt("Row cap"), h.dd.class("metric-value", "metric-small").children(hist.maxRows.toLocaleString()))
            ),
            h.dl.class("inspector-facts").children(
              h.div.class("time-fact").children(
                h.dt("Oldest record"),
                h.dd(
                  isoTimestamp(h, hist.oldestAt, fmt),
                  hist.oldestAt && h.small(isoTimestamp(h, hist.oldestAt, fmt, "utc"))
                )
              ),
              h.div.class("time-fact").children(
                h.dt("Newest record"),
                h.dd(
                  isoTimestamp(h, hist.newestAt, fmt),
                  hist.newestAt && h.small(isoTimestamp(h, hist.newestAt, fmt, "utc"))
                )
              )
            )
          ),
          h.section.class("admin-card").attr("aria-label", "Export history").children(
            h.h2("Export track history"),
            h.p.class("admin-hint").children(
              "Exports are filtered strictly to channels where your current certificate holds a receive (OUT) grant."
            ),
            h.div.class("inspector-actions").children(
              h.button.class("control", "primary", exportingKml && "is-pending")
                .disabled(state.busy !== null)
                .attr("aria-busy", `${exportingKml}`)
                .on("click", dispatch(AdminMessage.ExportedHistory({ format: "kml" })))
                .children(...(exportingKml ? fmt.pendingLabel(h, "Exporting KML…") : ["Export KML"])),
              h.button.class("control", exportingGeoJson && "is-pending")
                .disabled(state.busy !== null)
                .attr("aria-busy", `${exportingGeoJson}`)
                .on("click", dispatch(AdminMessage.ExportedHistory({ format: "geojson" })))
                .children(...(exportingGeoJson ? fmt.pendingLabel(h, "Exporting GeoJSON…") : ["Export GeoJSON"]))
            )
          ),
          h.section.class("admin-card").attr("aria-label", "Retention maintenance").children(
            h.h2("Retention maintenance"),
            h.p.class("admin-hint").children(
              "Expired records are pruned automatically on startup and write cadence. Trigger an immediate prune below."
            ),
            confirmingPrune || pruning
              ? h.div.class("inspector-confirm").children(
                h.p(`Prune expired track history records older than ${hist.retentionHours ?? 168} hours?`),
                h.div.class("inspector-actions").children(
                  h.button.class("control", "danger", pruning && "is-pending")
                    .disabled(state.busy !== null)
                    .attr("aria-busy", `${pruning}`)
                    .attr("aria-label", "Confirm prune expired history")
                    .on("click", dispatch(AdminMessage.ConfirmedAction()))
                    .children(...(pruning ? fmt.pendingLabel(h, "Pruning…") : ["Confirm prune"])),
                  h.button.class("control").disabled(pruning)
                    .on("click", dispatch(AdminMessage.CancelledConfirm())).children("Cancel")
                )
              )
              : h.div.class("inspector-actions").children(
                h.button.class("control", "danger")
                  .disabled(state.busy !== null)
                  .on("click", dispatch(AdminMessage.RequestedPruneHistory()))
                  .children("Prune expired")
              )
          )
        )
    )
  } else {
    inspectorContent = renderAuditInspector(h, state, fmt, dispatch)
    const eventOptions = Array.from(new Set([
      "operator_access",
      "operator_request",
      "operator_device_create",
      "operator_device_status",
      "operator_bulk_grants",
      "operator_bulk_status",
      "operator_channel_create",
      "operator_channel_grant",
      "operator_enrollment_grant",
      "operator_enrollment_batch",
      "operator_enrollment_template",
      "operator_enrollment_package",
      "operator_enrollment_disable",
      "operator_mission_channel",
      "operator_video_upsert",
      "operator_video_active",
      "operator_video_delete",
      "operator_history_prune",
      "session_disconnect",
      "video_vcm",
      "video_feed_upsert",
      "video_feed_delete",
      "video_store",
      "history_export",
      "history_prune",
      "history_store",
      "connection",
      "authentication",
      "session",
      "configuration",
      "enrollment",
      "device_admin",
      "channel_create",
      "channel_membership",
      ...state.auditEntries.map((e) => e.event),
      ...(state.auditFilter.event ? [state.auditFilter.event] : [])
    ])).sort()
    const outcomeOptions = Array.from(new Set([
      "allowed",
      "committed",
      "enabled",
      "disabled",
      "granted",
      "forbidden",
      "unauthenticated",
      "rejected",
      "csrf_rejected",
      "self_disable_refused",
      "success",
      "opened",
      "closed",
      "accepted",
      ...state.auditEntries.map((e) => e.outcome),
      ...(state.auditFilter.outcome ? [state.auditFilter.outcome] : [])
    ])).sort()
    const hasFilter = Boolean(state.auditFilter.event || state.auditFilter.outcome || state.auditFilter.actor || state.query.trim())
    const exportingJsonl = state.busy === "export-audit-jsonl"
    const exportingCsv = state.busy === "export-audit-csv"

    mainContent = h.section.class("admin-main").attr("aria-label", "Audit log").children(
      sectionHeader(
        h,
        "Audit Log",
        `Recent sanitized audit_v1 events (${state.auditTotalBuffered} buffered, max ${state.auditCapacity})`,
        h.div.class("admin-header-actions").children(
          h.button.class("control", exportingJsonl && "is-pending")
            .disabled(state.busy !== null)
            .attr("aria-busy", `${exportingJsonl}`)
            .on("click", dispatch(AdminMessage.ExportedAudit({ format: "jsonl" })))
            .children(...(exportingJsonl ? fmt.pendingLabel(h, "Exporting…") : ["Export JSONL"])),
          h.button.class("control", exportingCsv && "is-pending")
            .disabled(state.busy !== null)
            .attr("aria-busy", `${exportingCsv}`)
            .on("click", dispatch(AdminMessage.ExportedAudit({ format: "csv" })))
            .children(...(exportingCsv ? fmt.pendingLabel(h, "Exporting…") : ["Export CSV"]))
        ),
        h.button.class("control", "quiet").disabled(state.busy !== null)
          .on("click", dispatch(AdminMessage.RefreshRequested())).children("Refresh")
      ),
      state.error && h.p.class("action-error").attr("role", "alert").children(state.error),
      h.div.class("audit-filters").children(
        h.select.class("field", "audit-filter-select")
          .attr("aria-label", "Filter by event")
          .on("change", ({ value }) => dispatch(AdminMessage.ChangedAuditFilter({ field: "event", value })))
          .children(
            h.option.attr("value", "").selected(!state.auditFilter.event).children("All events"),
            ...eventOptions.map((ev) => h.option.attr("value", ev).selected(state.auditFilter.event === ev).children(ev))
          ),
        h.select.class("field", "audit-filter-select")
          .attr("aria-label", "Filter by outcome")
          .on("change", ({ value }) => dispatch(AdminMessage.ChangedAuditFilter({ field: "outcome", value })))
          .children(
            h.option.attr("value", "").selected(!state.auditFilter.outcome).children("All outcomes"),
            ...outcomeOptions.map((oc) => h.option.attr("value", oc).selected(state.auditFilter.outcome === oc).children(oc))
          ),
        h.select.class("field", "audit-filter-select")
          .attr("aria-label", "Filter by actor")
          .on("change", ({ value }) => dispatch(AdminMessage.ChangedAuditFilter({ field: "actor", value })))
          .children(
            h.option.attr("value", "").selected(!state.auditFilter.actor).children("All actors"),
            h.option.attr("value", "peer").selected(state.auditFilter.actor === "peer").children("peer"),
            h.option.attr("value", "server").selected(state.auditFilter.actor === "server").children("server"),
            h.option.attr("value", "local_cli").selected(state.auditFilter.actor === "local_cli").children("local_cli")
          ),
        h.input.class("field", "audit-filter-search").attr("type", "search")
          .attr("placeholder", "Search identity, session, event…")
          .attr("aria-label", "Search audit log")
          .value(state.query)
          .on("input", ({ value }) => dispatch(AdminMessage.Searched({ query: value }))),
        hasFilter && h.button.class("control", "quiet").on("click", dispatch(AdminMessage.ClearedAuditFilters())).children("Clear")
      ),
      h.div.class("item-list", "admin-list").children(
        filteredAudit.length === 0
          ? h.p.class("empty").children(state.auditTotalBuffered ? "No matching audit events" : "No audit events recorded yet")
          : null,
        ...filteredAudit.map((entry) => {
          const seconds = entry.timestampMs / 1000
          const idSummary = entry.identity !== "unknown" ? `id ${shortFingerprint(entry.identity)}` : null
          const sessionSummary = entry.session !== "none" ? `session ${shortFingerprint(entry.session)}` : null
          return h.button.class("item-row", "admin-row", "audit-row")
            .attr("aria-pressed", `${state.selectedId === String(entry.seq)}`)
            .on("click", dispatch(AdminMessage.SelectedItem({ id: String(entry.seq) })))
            .children(
              h.span.class("admin-row-main").children(
                h.span.class("admin-row-title").children(
                  h.strong.class("coordinates").children(entry.event),
                  h.span.class("audit-time", "tabular-summary").children(
                    fmt.timestamp(h, seconds),
                    " · ",
                    fmt.timestamp(h, seconds, "utc")
                  )
                ),
                h.small.class("coordinates").children(
                  [entry.actor, idSummary, sessionSummary].filter(Boolean).join(" · ")
                )
              ),
              h.span.class("admin-row-pills").children(
                statusPill(h, auditOutcomeTone(entry.outcome), entry.outcome)
              )
            )
        })
      )
    )
  }

  const renderNavButton = (item: NavItem) =>
    h.button.class("admin-nav-item")
      .attr("aria-current", state.section === item.id ? "page" : "false")
      .on("click", dispatch(AdminMessage.SelectedSection({ section: item.id })))
      .children(
        h.span(item.label),
        item.count !== undefined && h.span.class("panel-count").attr("aria-hidden", "true").children(String(item.count))
      )

  return h.div.class("admin-workspace", !hasInspector && "no-inspector", inspectorOpen && "inspector-open").children(
    h.nav.class("admin-nav").attr("aria-label", "Admin sections").children(
      h.span.class("admin-nav-group-label").attr("aria-hidden", "true").children("Core Operations"),
      ...coreNavItems.map(renderNavButton),
      h.span.class("admin-nav-divider").attr("aria-hidden", "true"),
      h.span.class("admin-nav-group-label").attr("aria-hidden", "true").children("Content & Audit"),
      ...contentNavItems.map(renderNavButton)
    ),
    h.div.class("admin-body").children(
      mainContent,
      hasInspector && h.aside.class("admin-inspector-rail").attr("aria-label", "Inspector").children(inspectorContent)
    )
  )
}
