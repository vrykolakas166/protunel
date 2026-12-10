import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { AddTunnelForm } from "./components/AddTunnelForm";
import { CapturePanel } from "./components/CapturePanel";
import { isWindows } from "./platform";
import { ConfirmDialog } from "./components/ConfirmDialog";
import { PromptDialog } from "./components/PromptDialog";
import { groupNames, groupOf } from "./groups";
import { HostKeyPrompt } from "./components/HostKeyPrompt";
import { KnownHostsPanel } from "./components/KnownHostsPanel";
import { LocalIps } from "./components/LocalIps";
import { MessageBar } from "./components/MessageBar";
import { RouterPanel, type RouterTab } from "./components/RouterPanel";
import { Sample1 } from "./components/Sample1";
import { LanguageMenu } from "./components/LanguageMenu";
import { PreferencesPanel } from "./components/PreferencesPanel";
import { SettingsIcon, SettingsPanel, type SettingsPage } from "./components/SettingsPanel";
import { useUpdates } from "./hooks/useUpdates";
import { useRestartToUpdate } from "./hooks/useRestartToUpdate";
import { useTunnelSearch } from "./hooks/useTunnelSearch";
import { plainSshError } from "./simpleMode";
import { ReleaseNotes } from "./components/ReleaseNotes";
import { Modal } from "./components/Modal";
import { SetupNotice } from "./components/SetupNotice";
import { requestTerminalTour } from "./terminal/TerminalTour";
import { TourGuide, type TourPanel } from "./components/TourGuide";
import { TunnelList } from "./components/TunnelList";
import { useRouterEvents } from "./hooks/useRouterEvents";
import { useLanguage } from "./hooks/useLanguage";
import { usedLocalPorts } from "./hostRange";
import { useTheme } from "./themes";
import { useTunnelEvents } from "./hooks/useTunnelEvents";
import { useVpns } from "./hooks/useVpns";
import { VpnSection } from "./components/VpnSection";
import { hostKeyId, useHostKeyMismatches } from "./hooks/useHostKeyMismatches";
import { HostKeyChangedDialog } from "./components/HostKeyChangedDialog";
import { SimpleHome } from "./components/SimpleHome";
import { VpnPromptDialog } from "./components/VpnPromptDialog";
import { useVpnPrompts } from "./hooks/useVpnPrompts";
import { ModeChooser } from "./components/ModeChooser";
import { UpdateBanner } from "./components/UpdateBanner";
import { MainFooter } from "./components/MainFooter";
import { TunnelToolbar } from "./components/TunnelToolbar";
import { AddVpnDialog } from "./components/AddVpnDialog";
import { VpnIdentityDialog } from "./components/VpnIdentityDialog";
import { useVpnFileDrop } from "./hooks/useVpnFileDrop";
import { openMenu } from "./contextMenu";
import { DevToolsPage } from "./components/DevToolsPage";
import {
  addTunnel,
  addTunnels,
  connectAll,
  connectTunnel,
  debugWhatsNew,
  devToolsEnabled,
  forgetKnownHost,
  takeWhatsNew,
  deleteTunnel,
  disconnectAll,
  disconnectTunnel,
  disconnectVpn,
  disconnectVpnAndDependents,
  getSettings,
  listVpnDependents,
  listVpns,
  setSimpleVpn,
  listTunnels,
  openTerminalWindow,
  quitApp,
  reorderTunnels,
  setTunnelsGroup,
  updateSettings,
  updateTunnel,
} from "./api";
import type { Settings, Tunnel, TunnelInput, UiMode, VpnConnection, VpnDependent, VpnImported, WhatsNew } from "./types";

interface Message {
  text: string;
  isError: boolean;
}

/**
 * The panels that replace each other: the add/edit form, Router, Capture,
 * the theme drawer and Settings. Confirmations and prompts stack on top.
 */
type Panel =
  | { kind: "form"; form: FormState }
  | { kind: "router"; tab?: RouterTab }
  | { kind: "capture" }
  | { kind: "preferences" }
  | { kind: "settings"; page: SettingsPage };

type FormState =
  | { mode: "add" }
  | { mode: "edit"; tunnel: Tunnel }
  | { mode: "clone"; tunnel: Tunnel };

/** Statuses on their way up, counted apart from "connected" in the toolbar. */
const CONNECTING = ["connecting", "reconnecting"];

function suggestPort(tunnels: Tunnel[], settings: Settings | null): number {
  if (!settings) return 1080;
  const used = usedLocalPorts(tunnels);
  for (let port = settings.portRangeMin; port <= settings.portRangeMax; port++) {
    if (!used.has(port)) return port;
  }
  return settings.portRangeMin;
}

function App() {
  const { t } = useTranslation("app");
  const { t: tVpn } = useTranslation("vpn");
  const [tunnels, setTunnels] = useState<Tunnel[]>([]);
  const [settings, setSettings] = useState<Settings | null>(null);
  const search = useTunnelSearch(tunnels);
  /** The one big panel open at a time (the tour relies on that). */
  const [panel, setPanel] = useState<Panel | null>(null);
  const closePanel = () => setPanel(null);
  const formState = panel?.kind === "form" ? panel.form : null;
  const setFormState = (form: FormState | null) => setPanel(form ? { kind: "form", form } : null);
  /** Stacks on Settings (opened from its Backup page), so not a `panel`. */
  const [showKnownHosts, setShowKnownHosts] = useState(false);
  const [dismissedVpnIdentity, setDismissedVpnIdentity] = useState<string | null>(null);
  const { mismatches: hostKeyMismatches, dismiss: dismissMismatch } = useHostKeyMismatches();
  /** Tunnel whose changed host key is being reviewed. */
  const [reviewingKey, setReviewingKey] = useState<Tunnel | null>(null);
  const [showTour, setShowTour] = useState(false);
  const [message, setMessage] = useState<Message | null>(null);
  const [addVpnPath, setAddVpnPath] = useState<string | null | undefined>(undefined);
  const [pendingDelete, setPendingDelete] = useState<Tunnel | null>(null);
  /** A group header's Rename / Ungroup, waiting for its dialog. */
  const [groupAction, setGroupAction] = useState<{ kind: "rename" | "ungroup"; name: string } | null>(null);
  const [pendingBulkAction, setPendingBulkAction] = useState<"connect" | "disconnect" | null>(null);
  const [confirmQuit, setConfirmQuit] = useState(false);
  const [pendingVpnOff, setPendingVpnOff] = useState<{ vpn: VpnConnection; dependents: VpnDependent[]; simple: boolean } | null>(null);
  const updates = useUpdates();
  /** Release notes of the version this launch just updated to, shown once. */
  const [whatsNewChecked, setWhatsNewChecked] = useState(false);
  const [whatsNew, setWhatsNew] = useState<WhatsNew | null>(null);
  /** Settings › Developer tools exists (debug builds, PROTUNEL_DEVTOOLS=1). */
  const [devTools, setDevTools] = useState(false);

  useTheme(settings);
  useLanguage(settings?.language);

  const router = useRouterEvents();

  // Simple mode says what went wrong on the tunnel's row, in plain words;
  // the raw SSH error up top would only alarm.
  const simpleRef = useRef(false);
  const tunnelsRef = useRef(tunnels);
  tunnelsRef.current = tunnels;
  simpleRef.current = settings?.uiMode === "simple";
  const vpnState = useVpns();
  const requestVpnOff = useCallback(async (vpn: VpnConnection) => {
    const simple = settings?.uiMode === "simple";
    try {
      const dependents = await listVpnDependents(vpn.id);
      if (dependents.length) setPendingVpnOff({ vpn, dependents, simple });
      else if (simple) await setSimpleVpn(vpn.id, false);
      else await disconnectVpn(vpn.id);
    } catch (err) {
      setMessage({ text: String(err), isError: true });
    }
  }, [settings?.uiMode]);
  useEffect(() => {
    const listener = listen<string>("vpn-disconnect-requested", async (event) => {
      try {
        const vpn = (await listVpns()).find((item) => item.id === event.payload);
        if (vpn) await requestVpnOff(vpn);
      } catch (err) { setMessage({ text: String(err), isError: true }); }
    });
    return () => { void listener.then((unlisten) => unlisten()); };
  }, [requestVpnOff]);
  const vpnPrompts = useVpnPrompts();
  const { statuses, stats, throughput, hostKeyQueue, dismissHostKey } = useTunnelEvents(
    (tunnelId, text) => {
      if (simpleRef.current) return;
      // Same plain words as the tunnel row, the server's text kept after them.
      const plain = plainSshError(text);
      const name = tunnelsRef.current.find((tun) => tun.id === tunnelId)?.name;
      const body = plain ? `${plain} · ${text}` : text;
      setMessage({ text: name ? `${name}: ${body}` : body, isError: true });
    },
  );

  useEffect(() => {
    listTunnels()
      .then(setTunnels)
      .catch((err) => setMessage({ text: String(err), isError: true }));
    getSettings().then((loaded) => {
      setSettings(loaded);
      // Runs itself once on a fresh install, then never again unless replayed.
      // The tour shows the full app; with no mode chosen yet, the mode
      // question comes first and starts it (see `chooseMode`).
      if (!loaded.tourCompleted && loaded.uiMode === "full") setShowTour(true);
    });
    devToolsEnabled().then(setDevTools).catch(() => {});
    takeWhatsNew()
      .then((notes) => notes && setWhatsNew(notes))
      .catch(() => {})
      .finally(() => setWhatsNewChecked(true));
    // The terminal window can add and edit hosts too.
    const unlisten = listen("tunnels-changed", () => {
      listTunnels().then(setTunnels).catch(() => {});
    });
    // Settings saved anywhere else (the terminal window's mouse chip, an
    // import). Every save sends the whole object, so a stale copy here would
    // put the other window's change back on this window's next save.
    const unlistenSettings = listen<Settings>("settings-changed", (e) => setSettings(e.payload));
    // "Close to tray" off: the close button asks before quitting.
    const unlistenClose = listen("app-close-requested", () => setConfirmQuit(true));
    return () => {
      unlisten.then((f) => f());
      unlistenSettings.then((f) => f());
      unlistenClose.then((f) => f());
    };
  }, []);

  const restart = useRestartToUpdate(statuses, (text) => setMessage({ text, isError: true }));

  useEffect(() => {
    if (!message) return;
    const timer = setTimeout(() => setMessage(null), 5000);
    return () => clearTimeout(timer);
  }, [message]);

  const refresh = async () => setTunnels(await listTunnels());

  const simple = settings?.uiMode === "simple";
  const importedVpn = (result: VpnImported) => setMessage({
    text: result.rulesAdded > 0
      ? tVpn("importedRules", { name: result.vpn.name, count: result.rulesAdded })
      : tVpn("imported", { name: result.vpn.name }),
    isError: false,
  });
  useVpnFileDrop(settings?.uiMode === "full" || settings?.uiMode === "simple", importedVpn, setAddVpnPath,
    (text) => setMessage({ text, isError: true }));
  /** No mode picked yet: a fresh install, or the first launch after updating. */
  const askMode = !!settings && settings.uiMode === null;

  const chooseMode = async (mode: UiMode) => {
    if (!settings) return;
    try {
      const saved = await updateSettings({ uiMode: mode });
      setSettings(saved);
      if (mode === "full" && !saved.tourCompleted) setShowTour(true);
    } catch (err) {
      setMessage({ text: String(err), isError: true });
    }
  };

  const openSettings = (page: SettingsPage) => setPanel({ kind: "settings", page });

  // The tour drives the modals itself so it can point at things inside them.
  // Everything it opens is closed again when it moves on or ends.
  const showTourPanel = useCallback((target: TourPanel | null) => {
    if (target === null) setPanel(null);
    else if (target === "add") setPanel({ kind: "form", form: { mode: "add" } });
    else if (target.startsWith("settings:")) setPanel({ kind: "settings", page: target.slice(9) as SettingsPage });
    else if (target.startsWith("router:")) setPanel({ kind: "router", tab: target.slice(7) as RouterTab });
    else setPanel({ kind: target as "capture" | "preferences" });
  }, []);

  // Ctrl+T (Full mode): open the terminal and hide this window. Plain
  // Ctrl+letter is fine here, unlike the terminal window: no shell to own it.
  useEffect(() => {
    if (simple) return;
    const onKey = (e: KeyboardEvent) => {
      if (!e.ctrlKey || e.altKey || e.metaKey || e.shiftKey || e.repeat || e.key.toLowerCase() !== "t") return;
      e.preventDefault();
      openTerminalWindow(true).catch((err) => setMessage({ text: String(err), isError: true }));
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [simple]);

  // F1 replays the tour (Full mode); the toolbar has no button for something
  // used once. Not in the terminal window, where F1 belongs to htop or mc.
  useEffect(() => {
    if (simple) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "F1" || e.ctrlKey || e.altKey || e.metaKey || e.shiftKey) return;
      e.preventDefault();
      // Not over a form, prompt or panel: the tour closes panels, which
      // would throw away what was being typed.
      if (document.querySelector('[aria-modal="true"]')) return;
      setShowTour(true);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [simple]);

  const finishTour = async () => {
    setShowTour(false);
    if (!settings || settings.tourCompleted) return;
    try {
      setSettings(await updateSettings({ tourCompleted: true }));
    } catch {
      // Not worth interrupting anyone over; worst case the tour offers itself
      // again next launch.
    }
  };

  const handleToggle = async (tunnel: Tunnel) => {
    const status = statuses[tunnel.id]?.status ?? "disconnected";
    try {
      if (status === "connected" || status === "connecting" || status === "reconnecting") {
        await disconnectTunnel(tunnel.id);
      } else {
        await connectTunnel(tunnel.id);
      }
    } catch (err) {
      setMessage({ text: String(err), isError: true });
    }
  };

  /** Hosts filed under `name` (case-insensitive, like the sections). */
  const hostsInGroup = (name: string) =>
    tunnels.filter((tun) => groupOf(tun)?.toLowerCase() === name.toLowerCase()).map((tun) => tun.id);

  const applyGroup = async (ids: string[], group: string | null) => {
    setGroupAction(null);
    try {
      await setTunnelsGroup(ids, group);
      await refresh();
    } catch (err) {
      setMessage({ text: String(err), isError: true });
    }
  };

  const confirmDelete = async () => {
    if (!pendingDelete) return;
    try {
      await deleteTunnel(pendingDelete.id);
      await refresh();
    } catch (err) {
      setMessage({ text: String(err), isError: true });
    } finally {
      setPendingDelete(null);
    }
  };

  const handleConnectAll = async () => {
    try {
      await connectAll();
    } catch (err) {
      setMessage({ text: String(err), isError: true });
    }
  };

  const handleDisconnectAll = async () => {
    try {
      await disconnectAll();
    } catch (err) {
      setMessage({ text: String(err), isError: true });
    }
  };

  const confirmBulkAction = async () => {
    const action = pendingBulkAction;
    setPendingBulkAction(null);
    if (action === "connect") await handleConnectAll();
    else if (action === "disconnect") await handleDisconnectAll();
  };

  // `ids` is the new order of the rows on screen, which may be a search-filtered
  // subset: those take the slots the visible tunnels held in the full list,
  // and hidden tunnels keep theirs.
  const handleReorder = async (ids: string[]) => {
    const byId = new Map(tunnels.map((tun) => [tun.id, tun]));
    const visible = new Set(ids);
    let next = 0;
    const merged = tunnels.map((tun) => (visible.has(tun.id) ? byId.get(ids[next++])! : tun));
    setTunnels(merged);
    try {
      await reorderTunnels(merged.map((tun) => tun.id));
    } catch (err) {
      setMessage({ text: String(err), isError: true });
      await refresh();
    }
  };

  // A clone with the secret field left blank reuses the original's secret;
  // the backend copies it vault-to-vault so it never reaches the webview.
  const copySecretFrom = formState?.mode === "clone" ? formState.tunnel.id : undefined;

  const handleSubmit = async (input: TunnelInput, secret?: string) => {
    if (formState?.mode === "edit") {
      await updateTunnel(formState.tunnel.id, input, secret);
    } else {
      await addTunnel(input, secret, copySecretFrom);
    }
    await refresh();
    setFormState(null);
  };

  const handleSubmitMany = async (inputs: TunnelInput[], secret?: string) => {
    try {
      const created = await addTunnels(inputs, secret, copySecretFrom);
      setMessage({ text: t("bulkAdded", { count: created.length }), isError: false });
      setFormState(null);
    } finally {
      await refresh();
    }
  };

  // Nothing until settings load: the window must not flash the full app at
  // someone about to be asked for (or already in) Simple mode.
  // Asked from every screen, the mode chooser included: the close button
  // must always be able to close the app.
  const quitDialog = confirmQuit && (
        <ConfirmDialog
          title={t("quitTitle")}
          message={
            Object.values(statuses).some((s) => s.status !== "disconnected" && s.status !== "error")
              ? t("quitMessageRunning")
              : t("quitMessage")
          }
          confirmLabel={t("quit")}
          tone="danger"
          onConfirm={() => {
            setConfirmQuit(false);
            quitApp().catch((err) => setMessage({ text: String(err), isError: true }));
          }}
          onCancel={() => setConfirmQuit(false)}
        />
  );

  if (!settings) return <main className="h-screen bg-bg">{quitDialog}</main>;

  if (askMode) {
    return (
      <main className="flex h-screen flex-col bg-bg text-text">
        <ModeChooser
          settings={settings}
          afterUpdate={tunnels.length > 0}
          onChoose={(mode) => void chooseMode(mode)}
          onSettingsChange={setSettings}
        />
        {/* A resumed tunnel can still need its key confirmed. */}
        {hostKeyQueue[0] && <HostKeyPrompt request={hostKeyQueue[0]} onResolved={dismissHostKey} />}
        {quitDialog}
      </main>
    );
  }

  return (
    <main className="flex h-screen flex-col bg-bg text-text">
      <header className="flex items-center gap-3 border-b border-border bg-surface px-4 py-3">
        <h1 className="sr-only">protunel</h1>
        <Sample1 size={40} className="shrink-0" />
        <LocalIps className="flex-1" />

        <div className="ml-auto flex items-center gap-1.5">
          {!simple && (
            <>
              <button
                onClick={() =>
                  openTerminalWindow().catch((err) => setMessage({ text: String(err), isError: true }))
                }
                data-tour="terminal"
                title={t("terminalTooltip")}
                className="flex items-center gap-1.5 rounded border border-border px-2 py-1 text-xs font-medium text-text hover:border-accent hover:bg-surface-hover"
              >
                {/* Prompt glyph: this opens a shell, not a panel. */}
                <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                  <rect x="1.5" y="2.5" width="13" height="11" rx="1.5" />
                  <path d="M4.5 6l2 2-2 2M8 10h3" />
                </svg>
                {t("terminal")}
                {/* Arrow out of a box: opens in its own window. */}
                <svg width="10" height="10" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" className="text-muted" aria-hidden="true">
                  <path d="M7 1.5h3.5V5M10.5 1.5 5.5 6.5M9 7.5v2.5a.5.5 0 0 1-.5.5h-6.5a.5.5 0 0 1-.5-.5V3.5a.5.5 0 0 1 .5-.5H4.5" />
                </svg>
              </button>
              <span className="mx-0.5 h-4 w-px bg-border" aria-hidden="true" />
              <button
                onClick={() => setPanel({ kind: "router" })}
                data-tour="router"
                title={
                  router.status === "running"
                    ? t("routerListening", { port: router.port })
                    : t("routerTooltip")
                }
                className="flex items-center gap-1.5 rounded px-2 py-1 text-xs font-medium text-muted hover:bg-surface-hover hover:text-text"
              >
                <span
                  className={`h-1.5 w-1.5 rounded-full ${
                    router.status === "running"
                      ? "bg-accent"
                      : router.status === "error"
                        ? "bg-coral"
                        : "bg-slate"
                  }`}
                />
                {t("router")}
              </button>
              {isWindows && (
                <button
                  onClick={() => setPanel({ kind: "capture" })}
                  data-tour="capture"
                  title={t("captureTooltip")}
                  className="rounded px-2 py-1 text-xs font-medium text-muted hover:bg-surface-hover hover:text-text"
                >
                  {t("capture")}
                </button>
              )}
            </>
          )}
          <button
            onClick={() => openSettings("general")}
            data-tour="settings"
            className="flex items-center gap-1.5 rounded px-2 py-1 text-xs font-medium text-muted hover:bg-surface-hover hover:text-text"
          >
            <SettingsIcon name="settings" size={14} />
            {t("settings")}
          </button>
          <span className="mx-0.5 h-4 w-px bg-border" aria-hidden="true" />
          {settings && <LanguageMenu settings={settings} onSettingsChange={setSettings} />}
          {/* At the right edge because the drawer slides out of that edge. The
              swatch is the live accent colour, so it follows a hover preview too. */}
          <button
            onClick={() => setPanel({ kind: "preferences" })}
            data-tour="preferences"
            title={t("preferencesTooltip")}
            aria-label={t("preferences")}
            className="flex items-center gap-1 rounded px-1.5 py-1 text-muted hover:bg-surface-hover hover:text-text"
          >
            <svg width="15" height="15" viewBox="0 0 16 16" fill="none" aria-hidden="true">
              <path
                d="M8 1.6C4.4 1.6 1.6 4.3 1.6 7.8C1.6 11.3 4.4 14.4 7.6 14.4C8.6 14.4 9 13.8 9 13.1C9 12.3 8.3 12 8.3 11.2C8.3 10.4 8.9 9.9 9.7 9.9H11.2C13 9.9 14.4 8.6 14.4 6.8C14.4 3.9 11.5 1.6 8 1.6Z"
                stroke="currentColor"
                strokeWidth="1.3"
                strokeLinejoin="round"
              />
              <circle cx="5" cy="7.4" r="1" fill="currentColor" />
              <circle cx="7.6" cy="4.8" r="1" fill="currentColor" />
              <circle cx="10.9" cy="5.6" r="1" className="fill-accent" />
            </svg>
          </button>
        </div>
      </header>

      <MessageBar text={message?.text ?? null} isError={message?.isError ?? false} />

      <SetupNotice tunnels={tunnels} />

      {pendingVpnOff && <ConfirmDialog
        title={tVpn("disconnectDependentsTitle", { count: pendingVpnOff.dependents.length, name: pendingVpnOff.vpn.name })}
        message={pendingVpnOff.dependents.map((item) => `• ${item.name}`).join("\n")}
        confirmLabel={tVpn("disconnectAll")}
        onConfirm={() => {
          const { vpn, simple } = pendingVpnOff;
          setPendingVpnOff(null);
          void disconnectVpnAndDependents(vpn.id, simple).catch((err) => setMessage({ text: String(err), isError: true }));
        }}
        onCancel={() => setPendingVpnOff(null)}
      />}

      {vpnPrompts.prompts[0] && (
        <VpnPromptDialog
          key={vpnPrompts.prompts[0].vpnId + vpnPrompts.prompts[0].promptId}
          prompt={vpnPrompts.prompts[0]}
          onDone={() => vpnPrompts.dismiss(vpnPrompts.prompts[0].vpnId)}
          onError={(text) => setMessage({ text, isError: true })}
        />
      )}
      {(() => {
        const warning = vpnState.vpns.map((vpn) => ({ vpn, status: vpnState.statuses[vpn.id] }))
          .find(({ vpn, status }) => status?.status === "error" && status.serverIdentity
            && ["untrusted_server", "server_identity_changed"].includes(status.errorCode ?? "")
            && `${vpn.id}:${status.errorCode}:${status.serverIdentity.value}` !== dismissedVpnIdentity);
        return warning && <VpnIdentityDialog vpn={warning.vpn} status={warning.status}
          onClose={() => setDismissedVpnIdentity(`${warning.vpn.id}:${warning.status.errorCode}:${warning.status.serverIdentity?.value}`)}
          onError={(text) => setMessage({ text, isError: true })} />;
      })()}

      <UpdateBanner
        updates={updates}
        restarting={restart.restarting}
        onRestart={restart.request}
        onWhatsNew={() => openSettings("about")}
      />

      {simple ? (
        <SimpleHome
          tunnels={tunnels}
          statuses={statuses}
          router={router}
          hostKeyMismatches={hostKeyMismatches}
          onImport={() => openSettings("backup")}
          vpns={vpnState.vpns}
          vpnStatuses={vpnState.statuses}
          onNewVpn={() => setAddVpnPath(null)}
          onDisconnectVpn={(vpn) => void requestVpnOff(vpn)}
          onError={(text) => setMessage({ text, isError: true })}
        />
      ) : (
        <>
          <TunnelToolbar
            // Whole list, not the search result: the bulk actions act on every tunnel.
            total={tunnels.length}
            connected={tunnels.filter((tun) => statuses[tun.id]?.status === "connected").length}
            connecting={tunnels.filter((tun) => CONNECTING.includes(statuses[tun.id]?.status ?? "")).length}
            searching={search.open}
            onConnectAll={() => setPendingBulkAction("connect")}
            onDisconnectAll={() => setPendingBulkAction("disconnect")}
            onSearch={search.toggle}
            onAdd={() => setFormState({ mode: "add" })}
            onAddVpn={() => setAddVpnPath(null)}
          />

          <div
            data-tour="list"
            className="relative flex min-h-0 flex-1 flex-col"
            onContextMenu={(e) => {
              // Rows and fields have their own menus; this is the empty space.
              const target = e.target as HTMLElement;
              if (target.closest("[data-tunnel-row], input, textarea, button")) return;
              openMenu(e, [
                { label: t("toolbar.addSsh"), action: () => setFormState({ mode: "add" }) },
                { label: t("toolbar.addVpn"), action: () => setAddVpnPath(null) },
                "separator",
                { label: t("importConfig"), action: () => openSettings("backup") },
              ]);
            }}
          >
            {search.open && (
              <div className="search-drop-in absolute inset-x-0 bottom-4 z-10 mx-auto flex w-fit items-center gap-1.5 rounded-lg border border-border bg-surface p-1.5 shadow-lg">
                <input
                  ref={search.inputRef}
                  value={search.query}
                  onChange={(e) => search.setQuery(e.target.value)}
                  onKeyDown={(e) => e.key === "Enter" && e.preventDefault()}
                  placeholder={t("searchPlaceholder")}
                  data-tour="search"
                  className="w-48 rounded border border-border bg-bg px-2 py-1.5 text-sm text-text placeholder:text-muted focus:border-accent focus:outline-none"
                />
                <button
                  onClick={search.close}
                  aria-label={t("closeSearch")}
                  className="rounded p-1 text-muted hover:bg-surface-hover hover:text-text"
                >
                  <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                    <path
                      d="M2 2L14 14M14 2L2 14"
                      stroke="currentColor"
                      strokeWidth="1.6"
                      strokeLinecap="round"
                    />
                  </svg>
                </button>
              </div>
            )}
            <VpnSection
              vpns={vpnState.vpns}
              statuses={vpnState.statuses}
              onError={(text) => setMessage({ text, isError: true })}
              onDisconnect={(vpn) => void requestVpnOff(vpn)}
            />
            <TunnelList
              tunnels={search.filtered}
              statuses={statuses}
              stats={stats}
              throughput={throughput}
              suggestedForwardPort={suggestPort(tunnels, settings)}
              onToggle={handleToggle}
              onEdit={(tunnel) => setFormState({ mode: "edit", tunnel })}
              onClone={(tunnel) => setFormState({ mode: "clone", tunnel })}
              onDelete={setPendingDelete}
              onRefresh={refresh}
              onError={(text) => setMessage({ text, isError: true })}
              onReorder={handleReorder}
              hostKeyMismatches={hostKeyMismatches}
              onReviewHostKey={setReviewingKey}
              searchQuery={search.query}
              onClearSearch={() => search.setQuery("")}
              onRenameGroup={(name) => setGroupAction({ kind: "rename", name })}
              onUngroup={(name) => setGroupAction({ kind: "ungroup", name })}
            />
          </div>
        </>
      )}

      {!simple && (
        <MainFooter
          statuses={statuses}
          throughput={throughput}
          updates={updates}
          restarting={restart.restarting}
          onRestart={restart.request}
          onOpenAbout={() => openSettings("about")}
        />
      )}

      {formState && (
        <AddTunnelForm
          mode={formState.mode}
          initial={formState.mode === "add" ? null : formState.tunnel}
          suggestedPort={suggestPort(tunnels, settings)}
          tunnels={tunnels}
          onSubmit={handleSubmit}
          onSubmitMany={formState.mode === "edit" ? undefined : handleSubmitMany}
          onHostKeyForgotten={dismissMismatch}
          running={
            formState.mode === "edit" &&
            ["connected", "connecting", "reconnecting"].includes(statuses[formState.tunnel.id]?.status ?? "")
          }
          onCancel={() => setFormState(null)}
        />
      )}

      {addVpnPath !== undefined && (
        <AddVpnDialog
          droppedPath={addVpnPath ?? undefined}
          onClose={() => setAddVpnPath(undefined)}
          onDone={(text) => setMessage({ text, isError: false })}
          onError={(text) => setMessage({ text, isError: true })}
        />
      )}

      {panel?.kind === "router" && (
        <RouterPanel tunnels={tunnels} vpns={vpnState.vpns} runtime={router} tab={panel.tab} onClose={closePanel} />
      )}
      {panel?.kind === "capture" && <CapturePanel runtime={router} onClose={closePanel} />}
      {panel?.kind === "preferences" && settings && (
        <PreferencesPanel
          settings={settings}
          onClose={closePanel}
          onSettingsChange={setSettings}
        />
      )}
      {panel?.kind === "settings" && (
        <SettingsPanel
          page={panel.page}
          updates={updates}
          restarting={restart.restarting}
          onRestartToUpdate={restart.request}
          tunnels={tunnels}
          onClose={closePanel}
          onSettingsChange={setSettings}
          onImported={() => {
            void refresh();
            getSettings().then(setSettings);
          }}
          onOpenHosts={() => setShowKnownHosts(true)}
          onShowTour={() => {
            closePanel();
            setShowTour(true);
          }}
          onShowTerminalTour={() => {
            requestTerminalTour();
            openTerminalWindow().catch((err) => setMessage({ text: String(err), isError: true }));
          }}
          devTools={
            devTools ? (
              <DevToolsPage
                tunnels={tunnels}
                onError={(text) => setMessage({ text, isError: true })}
                onShowWhatsNew={() => {
                  closePanel();
                  debugWhatsNew()
                    .then(setWhatsNew)
                    .catch((err) => setMessage({ text: String(err), isError: true }));
                }}
                onAskMode={() => {
                  if (!settings) return;
                  closePanel();
                  updateSettings({ uiMode: null })
                    .then(setSettings)
                    .catch((err) => setMessage({ text: String(err), isError: true }));
                }}
              />
            ) : undefined
          }
        />
      )}
      {restart.confirming && (
        <ConfirmDialog
          title={t("restartTitle", { version: updates?.version ?? "" })}
          message={t("restartMessage", { count: restart.liveTunnels })}
          confirmLabel={t("restartToUpdate")}
          tone="accent"
          onConfirm={restart.confirm}
          onCancel={restart.cancel}
        />
      )}
      {/* Only reached once a mode is chosen, so an update that adds modes asks first. */}
      {whatsNew && (
        <Modal
          size="md"
          title={
            <div>
              <h2 className="font-display text-base font-semibold text-text">
                {t("whatsNewTitle", { version: whatsNew.version })}
              </h2>
              <p className="text-[11px] text-muted">{t("whatsNewHint")}</p>
            </div>
          }
          onClose={() => setWhatsNew(null)}
        >
          {whatsNew.notes ? <ReleaseNotes markdown={whatsNew.notes} /> : <p className="text-sm text-muted">{t("whatsNewEmpty")}</p>}
          <div className="mt-4 flex justify-end">
            <button
              onClick={() => setWhatsNew(null)}
              className="rounded bg-accent px-3 py-1.5 text-sm font-medium text-on-accent hover:bg-accent-hover"
            >
              {t("whatsNewDone")}
            </button>
          </div>
        </Modal>
      )}
      {showKnownHosts && (
        <KnownHostsPanel onClose={() => setShowKnownHosts(false)} onForgotten={dismissMismatch} />
      )}
      {reviewingKey && hostKeyMismatches[hostKeyId(reviewingKey)] && (
        <HostKeyChangedDialog
          mismatch={hostKeyMismatches[hostKeyId(reviewingKey)]}
          tunnelName={reviewingKey.name}
          onCancel={() => setReviewingKey(null)}
          onForget={async () => {
            const keyId = hostKeyId(reviewingKey);
            await forgetKnownHost(keyId);
            dismissMismatch(keyId);
            setReviewingKey(null);
            // The new key now gets the first-connection prompt, fingerprint and all.
            connectTunnel(reviewingKey.id).catch((err) => setMessage({ text: String(err), isError: true }));
          }}
        />
      )}
      {showTour && !simple && whatsNewChecked && !whatsNew && !hostKeyQueue[0] && <TourGuide onFinish={finishTour} onRequestPanel={showTourPanel} />}

      {hostKeyQueue[0] && (
        <HostKeyPrompt request={hostKeyQueue[0]} onResolved={dismissHostKey} />
      )}

      {groupAction?.kind === "rename" && (
        <PromptDialog
          title={t("group.renameTitle")}
          label={t("group.renameLabel")}
          initial={groupAction.name}
          confirmLabel={t("group.renameConfirm")}
          // Renaming onto another group's name merges the two: say so first.
          hint={(value) => {
            const other = groupNames(tunnels).find(
              (g) => g.toLowerCase() === value.trim().toLowerCase() && g.toLowerCase() !== groupAction.name.toLowerCase(),
            );
            return other ? t("group.mergeHint", { name: other }) : null;
          }}
          onConfirm={(value) => {
            const target =
              groupNames(tunnels).find((g) => g.toLowerCase() === value.toLowerCase() && g !== groupAction.name) ?? value;
            void applyGroup(hostsInGroup(groupAction.name), target);
          }}
          onCancel={() => setGroupAction(null)}
        />
      )}
      {groupAction?.kind === "ungroup" && (
        <ConfirmDialog
          title={t("group.ungroupTitle", { name: groupAction.name })}
          message={t("group.ungroupMessage", { count: hostsInGroup(groupAction.name).length })}
          confirmLabel={t("group.ungroupConfirm")}
          tone="accent"
          onConfirm={() => void applyGroup(hostsInGroup(groupAction.name), null)}
          onCancel={() => setGroupAction(null)}
        />
      )}

      {pendingDelete && (
        <ConfirmDialog
          title={t("deleteTunnelTitle")}
          message={t("deleteTunnelMessage", { name: pendingDelete.name })}
          onConfirm={confirmDelete}
          onCancel={() => setPendingDelete(null)}
        />
      )}

      {quitDialog}
      {pendingBulkAction && (
        <ConfirmDialog
          title={pendingBulkAction === "connect" ? t("connectAllTitle") : t("disconnectAllTitle")}
          message={
            // While searching, say that hidden tunnels are included too:
            // the bulk actions never follow the filter.
            search.query.trim()
              ? t(pendingBulkAction === "connect" ? "connectAllFiltered" : "disconnectAllFiltered", {
                  count: tunnels.length,
                })
              : pendingBulkAction === "connect"
                ? t("connectAllMessage")
                : t("disconnectAllMessage")
          }
          confirmLabel={pendingBulkAction === "connect" ? t("connectAll") : t("disconnectAll")}
          tone={pendingBulkAction === "connect" ? "accent" : "danger"}
          onConfirm={confirmBulkAction}
          onCancel={() => setPendingBulkAction(null)}
        />
      )}
    </main>
  );
}

export default App;
