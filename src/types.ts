export type AuthMethod =
  | { kind: "password" }
  | { kind: "privateKey"; path: string }
  | { kind: "agent" };

export interface Tunnel {
  id: string;
  name: string;
  host: string;
  port: number;
  username: string;
  auth: AuthMethod;
  localSocksPort: number;
  autoConnect: boolean;
  forwards: PortForward[];
  jumpTunnelId: string | null;
  socksEnabled: boolean;
  /** One-level folder shown as a section (see `groups.ts`); null: ungrouped. */
  group: string | null;
  /** Remote directories offered first when browsing this host's files. */
  bookmarks: string[];
}

export interface PortForward {
  id: string;
  tunnelId: string;
  remoteHost: string;
  remotePort: number;
  localPort: number;
}

export interface PortForwardInput {
  remoteHost: string;
  remotePort: number;
  localPort: number;
}

export interface TunnelInput {
  name: string;
  host: string;
  port: number;
  username: string;
  auth: AuthMethod;
  localSocksPort: number;
  autoConnect: boolean;
  jumpTunnelId: string | null;
  socksEnabled: boolean;
  /** One-level folder shown as a section (see `groups.ts`); null: ungrouped. */
  group: string | null;
}

export type TunnelStatus =
  | "disconnected"
  | "connecting"
  | "connected"
  | "reconnecting"
  | "error";

export interface StatusEvent {
  tunnelId: string;
  status: TunnelStatus;
  message: string | null;
}

export interface HostKeyPending {
  requestId: string;
  tunnelId: string;
  host: string;
  port: number;
  fingerprint: string;
  algorithm: string;
}

export interface TunnelStats {
  tunnelId: string;
  bytesUp: number;
  bytesDown: number;
  uptimeSecs: number;
}

/** A server offered a different key than the trusted one; the connection was refused. */
export interface HostKeyMismatch {
  /** `host:port`, as tunnels are matched against known hosts. */
  keyId: string;
  knownFingerprint: string;
  knownAlgorithm: string;
  trustedAt: number;
  offeredFingerprint: string;
  offeredAlgorithm: string;
}

export interface KnownHostEntry {
  keyId: string;
  fingerprint: string;
  algorithm: string;
  trustedAt: number;
}


export type RuleKind = "hostWildcard" | "hostRegex" | "ipCidr" | "all";

export type RuleAction = "tunnel" | "direct" | "block" | "vpn";

export interface RouterRule {
  id: string;
  position: number;
  enabled: boolean;
  kind: RuleKind;
  pattern: string;
  port: number | null;
  action: RuleAction;
  targetTunnelId: string | null;
  targetVpnId: string | null;
}

/** Where a network's connections go. */
export type NetworkRoute = { kind: "tunnel"; id: string } | { kind: "vpn"; id: string } | { kind: "direct" };

export interface NetworkEntry {
  /** "10.20.0.0/16", or a domain with everything under it. */
  network: string;
  route: NetworkRoute;
}

/** A network another connection already has. */
export type NetworkTaken = NetworkEntry;

export type OldOutcome = "block" | { route: NetworkRoute };

export type DropReason =
  | "disabled" | "regex" | "wildcard" | "port" | "block" | "everything" | "noTarget" | "taken" | "invalid";

/** What became of the ordered rules from before 0.15 (`networks.rs`). */
export interface NetworkConversion {
  entries: NetworkEntry[];
  dropped: { rule: RouterRule; reason: DropReason }[];
  changes: { host: string; before: OldOutcome; after: NetworkRoute }[];
  defaultDropped: OldOutcome | null;
  bypassDropped: string[];
  needsDomains: string[];
}

export interface NetworkState {
  entries: NetworkEntry[];
  /** Until the person has read it. */
  report: NetworkConversion | null;
  /** Why the old rules could not be converted; they stay in use. */
  error: string | null;
}

export interface RouterConfig {
  enabled: boolean;
  tunnelsAllowed?: boolean;
  port: number;
  defaultAction: RuleAction;
  defaultTunnelId: string | null;
  setSystemProxy: boolean;
  /** All apps (Windows, Full mode). */
  tun?: boolean;
  bypassList: string;
  resolveForIpRules: boolean;
  /** Bring up the VPNs that rules use at launch, without the system proxy. */
  connectVpnsOnStart: boolean;
  /** Set by the backend; see `RouterConfig::for_mode`. */
  alwaysOn: boolean;
  /** Set by the backend: networks are in use, not the old rules. */
  networks?: boolean;
}

export interface RouterSnapshot {
  running: boolean;
  /** Why the router is not running, when it should be. */
  error: string | null;
  port: number | null;
  pacUrl: string | null;
  compileErrors: string[];
}

export interface RoutingDecision {
  at: number;
  host: string;
  port: number;
  ruleId: string | null;
  action: RuleAction;
  targetTunnelId: string | null;
  targetVpnId?: string | null;
  outcome: string;
}

export type TunProblem = "helperMissing" | "needsPermission" | "refused" | "helperOutdated" | "busy" | "routerDown" | "other";

export type TunSkipped = { network: string } & (
  | { reason: "attached"; card: string }
  | { reason: "tooWide" | "reserved" | "tooMany" | "ipv6" }
);

/** All apps: the switch's state and the networks it covers. */
export interface TunSnapshot {
  supported: boolean;
  helperInstalled: boolean;
  phase: "off" | "starting" | "on" | "error";
  problem: TunProblem | null;
  message: string | null;
  networks: string[];
  names: string[];
  skipped: TunSkipped[];
  /** Domains and public ranges that stay closed until an administrator approves them. */
  pending: string[];
  /** The system is asking for that right now. */
  approving: boolean;
}

/** What became of an address the person typed. */
export interface AddressCheck {
  host: string;
  port: number;
  action: RuleAction;
  /** The SSH or VPN connection it goes through. */
  connection: string | null;
  connectionId: string | null;
  reached: boolean;
  message: string | null;
}

export type RouterStatus = "stopped" | "running" | "error";

export interface RouterStatusEvent {
  status: RouterStatus;
  port: number | null;
  message: string | null;
}

export interface RouterStats {
  bytesUp: number;
  bytesDown: number;
  activeConnections: number;
}

export type TunnelDisposition = "new" | "overwrite" | "nameConflict";

export interface TunnelPreview {
  id: string;
  name: string;
  host: string;
  disposition: TunnelDisposition;
  /** Set when the tunnel's private-key file does not exist on this machine. */
  missingKeyPath: string | null;
}

export interface ImportPreview {
  appVersion: string;
  exportedAt: number;
  tunnels: TunnelPreview[];
  routerRuleCount: number;
  currentRouterRuleCount: number;
  knownHostCount: number;
  hasSecrets: boolean;
  secretsUnlocked: boolean;
  secretCount: number;
  /** The UI mode the file asks for ("simple"), if any. */
  uiMode: UiMode | null;
  plugins: PluginPreview[];
  /** The parts that replace the importer's own, when the file has them. */
  included: { router: boolean; settings: boolean };
}

export interface PluginPreview {
  id: string;
  vpnNames: string[];
  /** Already on this machine; otherwise import installs it. */
  installed: boolean;
}

export interface PluginExportChoice {
  id: string;
  /** Also its VPNs (shared settings only) and the router rules to them. */
  includeVpns: boolean;
}

export interface ExportSections {
  tunnels: boolean;
  tunnelIds: string[];
  router: boolean;
  settings: boolean;
  knownHosts: boolean;
  /** The file opens protunel in Simple mode on the importing machine. */
  simpleMode: boolean;
  plugins: PluginExportChoice[];
}

export interface ImportSections {
  tunnels: boolean;
  router: boolean;
  settings: boolean;
  knownHosts: boolean;
  secrets: boolean;
  overwriteNameConflicts: boolean;
  /** Apply the file's UI mode. */
  uiMode: boolean;
  /** Install the file's plugins and create its VPNs. */
  plugins: boolean;
}

export interface ImportResult {
  tunnelsAdded: number;
  tunnelsUpdated: number;
  rulesReplaced: number;
  secretsRestored: number;
  knownHostsAdded: number;
  pluginsInstalled: string[];
  pluginErrors: string[];
  vpnsAdded: number;
}

export interface Settings {
  /** A theme id, or "system" to follow Windows between themeLight and themeDark. */
  theme: string;
  autostartEnabled: boolean;
  portRangeMin: number;
  portRangeMax: number;
  notificationsEnabled: boolean;
  autoReconnectEnabled: boolean;
  keepaliveIntervalSecs: number;
  reconnectMaxAttempts: number;
  tourCompleted: boolean;
  language: string;
  themeLight: string;
  themeDark: string;
  /** Programs on the server may take over the terminal's mouse (tmux, vim, htop). */
  terminalAppMouse: boolean;
  /** Stay in the tray when launched at sign-in. */
  startMinimized: boolean;
  /** Closing the main window hides it to the tray; false quits. */
  closeToTray: boolean;
  /** GPU (WebGL) terminal rendering; off uses native text rendering. */
  terminalWebgl: boolean;
  /** Download updates in the background as soon as they are found. */
  autoUpdate: boolean;
  /** Null until the user picks (first launch, or first after updating). */
  uiMode: UiMode | null;
  /** Remember commands per host to suggest the usual sequence and error fixes. */
  terminalSuggestions: boolean;
  /** Notify when a command this long ends out of sight; 0 = off. */
  terminalLongCommandSecs: number;
  /** Last folder chosen with "Download to folder…" (file panel). */
  filesDownloadDir?: string | null;
  /** Tunnels most recently connected, newest first (the tray's Recent). */
  trayRecent?: string[];
  /** Dim the panes without focus in a tab with several panes. */
  terminalDimInactive: boolean;
  /** Focus enlarge: the focused pane of a multi-pane tab grows (broadcast off). */
  terminalFocusEnlarge: boolean;
  /** How much it grows along each axis, 10–100 (%). */
  terminalFocusEnlargePercent: number;
}

/** `terminal_memory.json`: learned per host, never exported. */
export interface TerminalMemory {
  /** Keyed by tunnel id. */
  hosts: Record<string, HostMemory>;
  workspaces: Workspace[];
}

export interface HostMemory {
  /** Opening commands of recent shells, oldest first. */
  sessions: string[][];
  /** Command → times run. */
  commands: Record<string, number>;
  /** Suggested sequence key → dismissals in a row. */
  dismissed: Record<string, number>;
}

/** A named set of terminal tabs. `tabs` are layout trees (`LayoutNode`). */
export interface Workspace {
  id: string;
  name: string;
  tabs: unknown[];
}

/** Simple: one "internal network" switch for people who only browse. */
export type UiMode = "simple" | "full";

export type DebugTunnelFailure = "auth" | "unreachable" | "hostKey";

export type UpdatePhase = "idle" | "checking" | "available" | "downloading" | "ready" | "error";

/** Mirror of `updates::UpdateSnapshot`. */
export interface UpdateSnapshot {
  /** This build updates itself (Windows, AppImage); package installs don't. */
  supported: boolean;
  phase: UpdatePhase;
  version: string | null;
  notes: string | null;
  /** 0–1 while downloading, when the size is known. */
  progress: number | null;
  error: string | null;
  /** Unix seconds. */
  lastChecked: number | null;
  /** A ready update is applied when protunel quits (AppImage). */
  installsOnExit: boolean;
}

export interface WhatsNew {
  version: string;
  notes: string;
}

export interface TerminalExit {
  /** The remote shell's exit code, when the server reported one. */
  exitStatus: number | null;
  /** Why the terminal ended abnormally (session lost, write failed). */
  message: string | null;
}

export interface PlatformStatus {
  /** `XDG_CURRENT_DESKTOP`, lower-cased ("hyprland", "kde", …); empty on Windows. */
  desktop: string;
  /** Hyprland is configured by `hyprland.lua`, not `hyprland.conf`. */
  hyprlandLua: boolean;
  vaultAvailable: boolean;
  sshAgentAvailable: boolean;
  /** e.g. "sudo pacman -S --needed"; empty when the distro is unknown. */
  installCommand: string;
  /** The AppImage or executable path, for an `exec-once` autostart line. */
  launchCommand: string;
  /** False for a package-manager install, which must not self-update. */
  selfUpdate: boolean;
}

// WinSCP import (`winscp.rs`). Never carries a password.
export type WinscpWarning =
  | { kind: "nameHost"; named: string }
  | { kind: "nameUser"; named: string }
  | { kind: "noPassword" }
  | { kind: "passwordUnreadable" }
  | { kind: "keyPathMissing"; path: string }
  | { kind: "bastionCredentialsDiffer" };

export type WinscpRowStatus =
  | { kind: "new" }
  | { kind: "existing"; id: string; name: string; group: string | null }
  | { kind: "unsupported" };

export interface WinscpRow {
  index: number;
  name: string;
  group: string | null;
  target: string;
  remoteDir: string | null;
  status: WinscpRowStatus;
  bastion: number | null;
  warnings: WinscpWarning[];
}

export interface WinscpBastion {
  index: number;
  target: string;
  candidates: { id: string; name: string }[];
  warnings: WinscpWarning[];
}

export interface WinscpPreview {
  token: string;
  fileName: string;
  rows: WinscpRow[];
  bastions: WinscpBastion[];
}

export interface WinscpImportRequest {
  token: string;
  rows: { index: number; action: "add" | "setGroup" }[];
  bastions: { index: number; useTunnel: string | null }[];
}

export interface WinscpOutcome {
  added: number;
  grouped: number;
  bastionsCreated: number;
  failed: { name: string; error: string }[];
  groups: string[];
}

// File panel (SFTP on a tunnel's live session; `ssh/sftp.rs`).

export type FileKind = "dir" | "file" | "symlink" | "other";

export interface FileEntry {
  name: string;
  kind: FileKind;
  /** A symlink pointing at a folder: opens like one. */
  linkDir: boolean;
  size: number;
  /** Unix seconds. */
  mtime: number | null;
  /** Permission bits, e.g. 0o644. */
  mode: number | null;
  uid: number | null;
  gid: number | null;
}

export interface FileListing {
  /** Canonical: symlinks and `..` resolved. */
  path: string;
  entries: FileEntry[];
}

export interface FileProperties extends FileEntry {
  path: string;
  owner: string | null;
  group: string | null;
  linkTarget: string | null;
  atime: number | null;
}

export interface FileCount {
  files: number;
  dirs: number;
  /** Counting stopped early: there are more. */
  more: boolean;
}

export interface PasteOutcome {
  done: string[];
  skipped: string[];
}

export type FileContent =
  | { kind: "text"; text: string; size: number; mtime: number | null; tail: boolean; hash: string | null; lossy: boolean }
  | { kind: "binary"; size: number }
  | { kind: "tooLarge"; size: number };

export interface SavedFile {
  size: number;
  mtime: number | null;
  hash: string | null;
}

/** What an upload or copy does when its name is taken (Rust `Conflict`). */
export type Conflict = "skip" | "replace" | "keepBoth" | "resume";

export type TransferState = "queued" | "running" | "done" | "skipped" | "failed" | "cancelled";

export type TransferDirection = "upload" | "download" | "copy" | "dragout";
export type CopyRoute = "rsync" | "scp" | "relay";

/** Result of `files_copy_across`. */
export interface CopyAcross {
  route: CopyRoute;
  transferIds: string[];
  /** Relay only: text to type into the source shell (no newline). */
  keyHint: string | null;
}

export interface FileTransfer {
  id: string;
  /** The server the file is on (the source of a copy). */
  tunnelId: string;
  direction: TransferDirection;
  /** Copy only: the destination server; `localPath` is then the folder on it. */
  destTunnelId: string | null;
  /** Copy only: how the bytes travelled. */
  route: CopyRoute | null;
  name: string;
  remotePath: string;
  localPath: string;
  done: number;
  total: number;
  state: TransferState;
  error: string | null;
  openWhenDone: boolean;
  /** Files finished (a folder transfer counts each). */
  filesDone: number;
  /** Files that failed while the rest went on (error "partial"). */
  filesFailed: number;
  /** The first failures, "path: error". */
  failures: string[];
  /** The server (`user@host:port`) the job runs against, as when queued; a copy's B is `destEndpoint`. */
  endpoint: string | null;
  destEndpoint: string | null;
}

/** A VPN connection run by a plugin (`vpn_connections`). */
export interface VpnDependent { id: string; name: string }

export interface VpnConnection {
  id: string;
  name: string;
  pluginId: string;
  /** The plugin's own settings; never a secret. */
  config: Record<string, unknown>;
  group: string | null;
  /** False until the person adds their own profile or details. */
  ready: boolean;
  dnsServers: string[];
  manualOn: boolean;
}

export type PromptFieldKind = "password" | "otp" | "text" | "choice";

export interface PromptField {
  name: string;
  kind: PromptFieldKind;
  label: string;
  options?: { value: string; label: string }[];
  default?: string;
  required?: boolean;
}

/** A plugin asking the person something while connecting. */
export interface VpnPrompt {
  vpnId: string;
  vpnName: string;
  promptId: string;
  message: string | null;
  fields: PromptField[];
  /** It asks again for a password it was given: the server refused that one. */
  refused: boolean;
}

export interface VpnConfigField {
  name: string;
  target: "config" | "secrets";
  kind: "text" | "number" | "boolean" | "select" | "password" | "pem";
  label: string;
  required?: boolean;
  placeholder?: string;
  help?: string;
  default?: string | number | boolean;
  options?: { value: string; label: string }[];
  scope?: "shared" | "personal";
}

export interface VpnForm {
  pluginName: string;
  fields: VpnConfigField[];
  values: Record<string, unknown>;
  secretsSet: string[];
  dnsServers: string[];
  canImport: boolean;
}

export interface VpnStatusEvent {
  vpnId: string;
  status: TunnelStatus;
  message: string | null;
  addresses: string[];
  errorCode?: string;
  serverIdentity?: { kind: string; value: string; subject: string; reason: string };
}

export interface VpnImported {
  vpn: VpnConnection;
  rulesAdded: number;
  warnings: string[];
}

export type PluginInstallPhase = "checking" | "downloading" | "verifying" | "installing" | "done" | "failed" | "removed";

export interface PluginInstallProgress {
  id: string;
  name: string;
  phase: PluginInstallPhase;
  version: string | null;
  bytesDone: number;
  bytesTotal: number | null;
  error: string | null;
}

export interface PluginInfo {
  id: string;
  name: string;
  description: string;
  installed: string | null;
  available: string | null;
  official: boolean;
  dev: boolean;
  kind: string;
  publisher: string | null;
  extensions: string[];
  importLabel: string | null;
  configFields: VpnConfigField[];
}

export interface PluginList {
  plugins: PluginInfo[];
  libraryError: string | null;
}
