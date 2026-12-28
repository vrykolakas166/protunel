import { invoke, type Channel } from "@tauri-apps/api/core";
import type {
  AddressCheck,
  ImportPreview,
  ImportResult,
  ImportSections,
  ExportSections,
  FileContent,
  FileCount,
  FileListing,
  FileProperties,
  FileTransfer,
  Conflict,
  CopyAcross,
  PasteOutcome,
  SavedFile,
  HostKeyMismatch,
  UpdateSnapshot,
  WhatsNew,
  DebugTunnelFailure,
  KnownHostEntry,
  PlatformStatus,
  PortForward,
  PortForwardInput,
  NetworkRoute,
  NetworkState,
  NetworkTaken,
  RouterConfig,
  RouterRule,
  RouterSnapshot,
  TunSnapshot,
  RoutingDecision,
  Settings,
  StatusEvent,
  TerminalExit,
  TerminalMemory,
  Tunnel,
  TunnelInput,
  WinscpImportRequest,
  WinscpOutcome,
  WinscpPreview,
  VpnConnection,
  VpnDependent,
  VpnStatusEvent,
  VpnImported,
  PluginList,
  PluginInstallProgress,
  VpnPrompt,
  VpnForm,
} from "./types";

export const listTunnels = () => invoke<Tunnel[]>("list_tunnels");

export const listTunnelStatuses = () => invoke<StatusEvent[]>("list_tunnel_statuses");

/** `copySecretFrom`: when no secret is typed, reuse that tunnel's (clone). */
export const addTunnel = (input: TunnelInput, secret?: string, copySecretFrom?: string) =>
  invoke<Tunnel>("add_tunnel", { input, secret, copySecretFrom });

/** Several tunnels sharing one secret (an address range in the add form). */
export const addTunnels = (inputs: TunnelInput[], secret?: string, copySecretFrom?: string) =>
  invoke<Tunnel[]>("add_tunnels", { inputs, secret, copySecretFrom });

export const updateTunnel = (id: string, input: TunnelInput, secret?: string) =>
  invoke<Tunnel>("update_tunnel", { id, input, secret });

export const deleteTunnel = (id: string) => invoke<void>("delete_tunnel", { id });

/** Saves the display order of tunnels; ids are the full list, top to bottom. */
export const reorderTunnels = (ids: string[]) => invoke<void>("reorder_tunnels", { ids });
/** Adds or removes one of a host's bookmarked folders (file panel); never restarts the tunnel. */
export const editTunnelBookmark = (id: string, path: string, add: boolean) =>
  invoke<void>("edit_tunnel_bookmark", { id, path, add });
/** Files hosts under `group`; null or blank ungroups them. */
export const setTunnelsGroup = (ids: string[], group: string | null) =>
  invoke<void>("set_tunnels_group", { ids, group });

export const addPortForward = (tunnelId: string, input: PortForwardInput) =>
  invoke<PortForward>("add_port_forward", { tunnelId, input });

export const deletePortForward = (id: string) => invoke<void>("delete_port_forward", { id });

export const connectTunnel = (id: string) => invoke<void>("connect_tunnel", { id });

export const disconnectTunnel = (id: string) => invoke<void>("disconnect_tunnel", { id });

export const connectAll = () => invoke<void>("connect_all");

export const disconnectAll = () => invoke<void>("disconnect_all");

export const confirmHostKey = (requestId: string) =>
  invoke<void>("confirm_host_key", { requestId });

export const rejectHostKey = (requestId: string) =>
  invoke<void>("reject_host_key", { requestId });

export const listKnownHosts = () => invoke<KnownHostEntry[]>("list_known_hosts");

export const forgetKnownHost = (keyId: string) => invoke<void>("forget_known_host", { keyId });

export const listHostKeyMismatches = () => invoke<HostKeyMismatch[]>("list_host_key_mismatches");

export const updateStatus = () => invoke<UpdateSnapshot>("update_status");
export const checkForUpdates = () => invoke<UpdateSnapshot>("check_for_updates");
export const downloadUpdate = () => invoke<UpdateSnapshot>("download_update");
/** Installs the downloaded update and restarts; resolves only on failure. */
export const installUpdate = () => invoke<void>("install_update");
/** Release notes of the version just installed, once. */
export const takeWhatsNew = () => invoke<WhatsNew | null>("take_whats_new");

/** Simple mode's switch: router + system proxy + routed tunnels, or all off. */
export const setNetworkAccess = (on: boolean) => invoke<void>("set_network_access", { on });

export const devToolsEnabled = () => invoke<boolean>("dev_tools_enabled");
export const debugSimulateUpdate = (step: "available" | "error" | "reset") =>
  invoke<UpdateSnapshot>("debug_simulate_update", { step });
export const debugWhatsNew = () => invoke<WhatsNew>("debug_whats_new");
export const debugFailTunnel = (id: string, kind: DebugTunnelFailure) =>
  invoke<void>("debug_fail_tunnel", { id, kind });

export const getSettings = () => invoke<Settings>("get_settings");

export const updateSettings = (patch: Partial<Settings>): Promise<Settings> =>
  invoke<Settings>("update_settings", { patch });

export const getRouterConfig = () => invoke<RouterConfig>("get_router_config");

export const updateRouterConfig = (config: RouterConfig) =>
  invoke<RouterConfig>("update_router_config", { config });

export const routerSnapshot = () => invoke<RouterSnapshot>("router_snapshot");

export const tunSnapshot = () => invoke<TunSnapshot>("tun_snapshot");

/** Asks Windows for permission; false when the person said no. */
export const installTunHelper = () => invoke<boolean>("install_tun_helper");

/** Asks for an administrator; false when the person said no. */
export const approveNetworks = () => invoke<boolean>("approve_networks");

export const retryTun = () => invoke<void>("retry_tun");

export const listRouterRules = () => invoke<RouterRule[]>("list_router_rules");

/** Full mode's one switch (Windows). */
export const setNetworkSwitch = (on: boolean) => invoke<RouterConfig>("set_network_switch", { on });

export const networkState = () => invoke<NetworkState>("network_state");

/** Which of these belong to another connection; rejects what is not a network. */
export const checkNetworks = (route: NetworkRoute | null, networks: string[]) =>
  invoke<NetworkTaken[]>("check_networks", { route, networks });

/** The whole list of one connection; takes networks from others. */
export const setNetworks = (route: NetworkRoute, networks: string[]) =>
  invoke<void>("set_networks", { route, networks });

export const dismissConversion = () => invoke<void>("dismiss_conversion");

export const checkAddress = (address: string) => invoke<AddressCheck>("check_address", { address });

export const listRouterDecisions = () => invoke<RoutingDecision[]>("list_router_decisions");

/** Returns the written path, or null if the save dialog was cancelled. */
export const exportConfig = (passphrase: string | undefined, sections: ExportSections) =>
  invoke<string | null>("export_config", { passphrase: passphrase || null, sections });

export const pickImportFile = () => invoke<string | null>("pick_import_file");

/** Opens the file dialog (Rust side) and previews a WinSCP.ini; null when cancelled. */
export const winscpPreview = () => invoke<WinscpPreview | null>("winscp_preview");
export const winscpCancel = (token: string) => invoke<void>("winscp_cancel", { token });
export const winscpImport = (request: WinscpImportRequest) => invoke<WinscpOutcome>("winscp_import", { request });

export const previewImport = (path: string, passphrase?: string) =>
  invoke<ImportPreview>("preview_import", { path, passphrase: passphrase || null });

export const applyImport = (path: string, passphrase: string | undefined, sections: ImportSections) =>
  invoke<ImportResult>("apply_import", {
    path,
    passphrase: passphrase || null,
    sections,
  });

export const listLocalIps = () => invoke<string[]>("list_local_ips");

export const platformStatus = () => invoke<PlatformStatus>("platform_status");


/** `hideMain`: Ctrl+T in the main window swaps the windows instead of stacking them. */
export const openTerminalWindow = (hideMain = false) => invoke<void>("open_terminal_window", { hideMain });

/** Opens a PTY shell on the tunnel's session, connecting the tunnel first if
 * needed. Output arrives on `onOutput` as raw bytes. Resolves to the terminal id. */
export const terminalOpen = (
  tunnelId: string,
  cols: number,
  rows: number,
  onOutput: Channel<ArrayBuffer>,
  onExit: Channel<TerminalExit>,
) => invoke<string>("terminal_open", { tunnelId, cols, rows, onOutput, onExit });

export const terminalWrite = (id: string, data: string) =>
  invoke<void>("terminal_write", { id, data });

export const getTerminalMemory = () => invoke<TerminalMemory>("get_terminal_memory");

export const saveTerminalMemory = (memory: TerminalMemory) =>
  invoke<void>("save_terminal_memory", { memory });

/** Forgets every remembered command; workspaces stay. */
export const clearTerminalCommands = () => invoke<void>("clear_terminal_commands");

/** Desktop notification (respects the notifications setting). */
export const terminalNotify = (title: string, body: string) =>
  invoke<void>("terminal_notify", { title, body });

/** Broadcast: the same input to several terminals, in order, in one call. */
export const terminalWriteMany = (ids: string[], data: string) =>
  invoke<void>("terminal_write_many", { ids, data });

export const terminalResize = (id: string, cols: number, rows: number) =>
  invoke<void>("terminal_resize", { id, cols, rows });

export const terminalClose = (id: string) => invoke<void>("terminal_close", { id });

/** Tells Rust whether an editor holds unsaved changes (the close button then asks the page). */
export const terminalSetUnsaved = (unsaved: boolean) => invoke<void>("terminal_set_unsaved", { unsaved });

/** Hides the terminal window and closes its shells, after the page asked about unsaved edits. */
export const terminalWindowHide = () => invoke<void>("terminal_window_hide");
/** Quits protunel (the close button with "close to tray" off, once confirmed). */
export const quitApp = () => invoke<void>("quit_app");
/**
 * Restarts protunel as on a new machine (null), or resolves to why the vault did
 * not delete the passwords; rejects with nothing but passwords touched.
 */
export const removeAllData = (keepPasswords: boolean) => invoke<string | null>("remove_all_data", { keepPasswords });

// File panel: SFTP on the pane's tunnel session. Errors that the UI
// translates are bare codes: "not-connected", "no-such-file",
// "permission-denied", "exists", "conflict", "timeout", "too-large".
export const filesHome = (tunnelId: string) => invoke<string>("files_home", { tunnelId });
export const filesList = (tunnelId: string, path: string) => invoke<FileListing>("files_list", { tunnelId, path });
export const filesProperties = (tunnelId: string, path: string) =>
  invoke<FileProperties>("files_properties", { tunnelId, path });
export const filesDirSize = (tunnelId: string, path: string) => invoke<number>("files_dir_size", { tunnelId, path });
/** `endpoint` (create, rename, delete, save): the server the panel shows; a host edited since gets `"target-changed"`. */
export const filesCreate = (tunnelId: string, path: string, dir: boolean, endpoint: string | null) =>
  invoke<void>("files_create", { tunnelId, path, dir, endpoint });
export const filesRename = (tunnelId: string, from: string, to: string, endpoint: string | null) =>
  invoke<void>("files_rename", { tunnelId, from, to, endpoint });
export const filesCount = (tunnelId: string, paths: string[]) => invoke<FileCount>("files_count", { tunnelId, paths });
export const filesDelete = (tunnelId: string, paths: string[], endpoint: string | null) =>
  invoke<void>("files_delete", { tunnelId, paths, endpoint });
/** `endpoint`: the server the rows were copied or cut on; a host edited since gets nothing moved. */
export const filesPaste = (tunnelId: string, sources: string[], destDir: string, cut: boolean, endpoint: string | null) =>
  invoke<PasteOutcome>("files_paste", { tunnelId, sources, destDir, cut, endpoint });
export const filesCopyAcross = (
  fromTunnelId: string,
  sources: string[],
  toTunnelId: string,
  destDir: string,
  conflict: Conflict,
  /** The endpoints (`user@host:port`) the source and target panels show: another server refuses. */
  fromEndpoint: string | null,
  toEndpoint: string | null,
  targetName: string | null = null,
) =>
  invoke<CopyAcross>("files_copy_across", {
    fromTunnelId,
    sources,
    toTunnelId,
    destDir,
    conflict,
    targetName,
    fromEndpoint,
    toEndpoint,
  });
/** Which of `names` already exist in `dir` (asked before an upload or copy). */
export const filesExisting = (tunnelId: string, dir: string, names: string[], endpoint: string | null) =>
  invoke<string[]>("files_existing", { tunnelId, dir, names, endpoint });
/** Runs a failed or cancelled transfer again, keeping what already arrived. */
/** Runs a failed or cancelled row again; with `conflict`, a skipped row as Replace or Keep both. */
export const filesRetry = (id: string, conflict: Conflict | null = null) => invoke<string[]>("files_retry", { id, conflict });
export const filesReadText = (tunnelId: string, path: string, tail: boolean) =>
  invoke<FileContent>("files_read_text", { tunnelId, path, tail });
export const filesReadImage = (tunnelId: string, path: string) =>
  invoke<ArrayBuffer>("files_read_image", { tunnelId, path });
export const filesWriteText = (
  tunnelId: string,
  path: string,
  text: string,
  expectSize: number,
  expectMtime: number | null,
  expectHash: string | null,
  force: boolean,
  inPlace: boolean,
  endpoint: string | null,
) =>
  invoke<SavedFile>("files_write_text", {
    tunnelId,
    path,
    text,
    expectSize,
    expectMtime,
    expectHash,
    force,
    inPlace,
    endpoint,
  });
/** `endpoint`: the server (`user@host:port`) the panel shows; a job never runs against another. */
export const filesUpload = (tunnelId: string, localPaths: string[], remoteDir: string, conflict: Conflict, endpoint: string | null) =>
  invoke<string[]>("files_upload", { tunnelId, localPaths, remoteDir, conflict, endpoint });
/** The OS file picker; returns the picked local paths (nothing uploaded yet). */
export const filesPickUpload = () => invoke<string[]>("files_pick_upload");
export const filesDownload = (tunnelId: string, remotePaths: string[], endpoint: string | null) =>
  invoke<string[]>("files_download", { tunnelId, remotePaths, endpoint });
/** Windows only: an OS drag of remote rows to Explorer (OLE virtual files); elsewhere "unsupported". */
export const filesDragOut = (tunnelId: string, paths: string[], endpoint: string | null) =>
  invoke<void>("files_drag_out", { tunnelId, paths, endpoint });
export const filesPickDownload = (tunnelId: string, remotePaths: string[], endpoint: string | null) =>
  invoke<string[]>("files_pick_download", { tunnelId, remotePaths, endpoint });
export const filesOpenLocal = (tunnelId: string, remotePath: string, endpoint: string | null) =>
  invoke<string>("files_open_local", { tunnelId, remotePath, endpoint });
export const filesTransfers = () => invoke<FileTransfer[]>("files_transfers");
export const filesCancelTransfer = (id: string) => invoke<void>("files_cancel_transfer", { id });
/** `tunnelId`: only that server's finished rows (a file panel's Clear). */
export const filesClearTransfers = (tunnelId?: string) => invoke<void>("files_clear_transfers", { tunnelId: tunnelId ?? null });
export const filesReveal = (id: string) => invoke<void>("files_reveal", { id });
export const filesSaveDraft = (name: string, text: string) => invoke<string | null>("files_save_draft", { name, text });

/** Animates the window to an inner size and outer position (logical px) in Rust (`window_anim.rs`). */
export const animateWindow = (frame: { width: number; height: number; x: number; y: number }, durationMs: number) =>
  invoke<void>("animate_window", { ...frame, durationMs });

// VPN connections and plugins (src-tauri/src/commands/vpns.rs).
export const listVpns = () => invoke<VpnConnection[]>("list_vpns");
export const listVpnStatuses = () => invoke<VpnStatusEvent[]>("list_vpn_statuses");
export const connectVpn = (id: string) => invoke<void>("connect_vpn", { id });
export const reconnectVpn = (id: string) => invoke<void>("reconnect_vpn", { id });
export const disconnectVpn = (id: string) => invoke<void>("disconnect_vpn", { id });
export const listVpnDependents = (id: string) => invoke<VpnDependent[]>("list_vpn_dependents", { id });
export const disconnectVpnAndDependents = (id: string, simple: boolean) =>
  invoke<void>("disconnect_vpn_and_dependents", { id, simple });
export const setSimpleVpn = (id: string, on: boolean) => invoke<void>("set_simple_vpn", { id, on });
export const renameVpn = (id: string, name: string, group: string | null) =>
  invoke<VpnConnection>("rename_vpn", { id, name, group });
export const deleteVpn = (id: string) => invoke<void>("delete_vpn", { id });
/** Opens the file dialog in Rust; null when the user cancelled. */
export const importVpn = (pluginId: string, addRules: boolean, path?: string | null) =>
  invoke<VpnImported | null>("import_vpn", { pluginId, addRules, path: path ?? null });
export const createVpn = (pluginId: string, name: string, config: Record<string, unknown>, secrets: Record<string, string>) =>
  invoke<VpnConnection | null>("create_vpn", { pluginId, name, config, secrets });
export const resolveVpnIdentity = (id: string, trust: boolean) => invoke<void>("resolve_vpn_identity", { id, trust });
export const listPlugins = () => invoke<PluginList>("list_plugins");
export const pluginInstalls = () => invoke<PluginInstallProgress[]>("plugin_installs");
export const installPlugin = (id: string) => invoke<string>("install_plugin", { id });
export const uninstallPlugin = (id: string) => invoke<void>("uninstall_plugin", { id });
export const importVpnProfile = (id: string) => invoke<VpnConnection | null>("import_vpn_profile", { id });
export const listVpnPrompts = () => invoke<VpnPrompt[]>("list_vpn_prompts");
/** `values` null cancels the sign-in. */
export const answerVpnPrompt = (id: string, promptId: string, values: Record<string, string> | null, remember: boolean) =>
  invoke<void>("answer_vpn_prompt", { id, promptId, values, remember });
export const getVpnForm = (id: string) => invoke<VpnForm>("get_vpn_form", { id });
export const saveVpnForm = (
  id: string,
  values: Record<string, unknown>,
  secrets: Record<string, string>,
  clearSecrets: string[],
  dnsServers: string[],
) => invoke<void>("save_vpn_form", { id, values, secrets, clearSecrets, dnsServers });
