import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Channel } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { readText, writeText } from "@tauri-apps/plugin-clipboard-manager";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { WebglAddon } from "@xterm/addon-webgl";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebLinksAddon } from "@xterm/addon-web-links";
import "@xterm/xterm/css/xterm.css";
import { terminalClose, terminalNotify, terminalOpen, terminalResize, terminalWrite } from "../api";
import type { TerminalExit, Tunnel } from "../types";
import { MouseGate } from "./mouseGate";
import { matchShortcut } from "./shortcuts";
import { isTerminalReport, type CommandResult } from "./shellWatch";
import { SmartSession, type Chip } from "./smartSession";
import { SuggestionChip, TabHint } from "./SuggestionChip";
import { OutputClock } from "./paneWatch";
import type { ITheme } from "@xterm/xterm";
import { cwdFromOsc7, cwdFromPrompt } from "./files/paths";
import { atlasMerged, webglPool, type WebglMember } from "./webglPool";

export type SessionPhase = "connecting" | "open" | "closed";

/** What the window may ask of a pane's terminal from outside. */
export interface PaneHandle {
  focus: () => void;
  /**
   * Scrolls the history to `fromBottom` lines above the newest line (0: the
   * bottom), clamped to what this shell has. Ignored in the alternate screen
   * (vim, htop), which has no history.
   */
  scrollFromBottom: (fromBottom: number) => void;
  /**
   * The shell's directory, for the file panel: what the shell last reported
   * by OSC 7, else read off a `user@host:path$` prompt on the cursor line.
   * May start with `~`. Null when unknown; the panel validates it over SFTP.
   */
  cwd: () => string | null;
}

/** Keys with which xterm scrolls its own history (with Shift). */
const SCROLL_KEYS = new Set(["PageUp", "PageDown"]);

export interface SessionInfo {
  phase: SessionPhase;
  cols: number;
  rows: number;
  /** Keystroke → first byte of output back, for the most recent keystroke. */
  echoMs: number | null;
  /** Output bytes over the last second. */
  bytesPerSec: number;
  renderer: "webgl" | "dom";
  /**
   * The remote program (tmux with mouse on, vim, htop, mc…) has the mouse, so
   * a plain drag goes to it; Shift+drag still selects.
   */
  mouseMode: boolean;
  /** The program asked for the mouse but the setting withholds it. */
  mouseWanted: boolean;
  /**
   * `user@host:port` this shell was opened with. The host can be edited while
   * the shell is open; the header must show where the shell really is.
   */
  target: string | null;
}

const FONT_FAMILY = '"IBM Plex Mono", "Cascadia Mono", Consolas, monospace';
const FONT_SIZE = 13;

/**
 * Light backgrounds read thinner than dark ones at the same weight: grayscale
 * antialiasing (all a WebGL canvas gets) bleeds dark-on-light strokes into
 * the background, so 13px regular looks washed out. The 500 weight is
 * bundled, so it is a real face, not a synthesized bold.
 */
function weightsFor(theme: ITheme): { fontWeight: "normal" | 500; fontWeightBold: "bold" | 700 } {
  const hex = (theme.background ?? "#000000").replace("#", "");
  const [r, g, b] = [0, 2, 4].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255);
  const light = 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.5;
  return light ? { fontWeight: 500, fontWeightBold: 700 } : { fontWeight: "normal", fontWeightBold: "bold" };
}

function formatDuration(ms: number): string {
  const secs = Math.round(ms / 1000);
  if (secs < 60) return `${secs}s`;
  const mins = Math.floor(secs / 60);
  return mins < 60 ? `${mins}m ${secs % 60}s` : `${Math.floor(mins / 60)}h ${mins % 60}m`;
}

/** Context losses and failed attempts before a pane stays on the DOM renderer. */
const MAX_WEBGL_FAILURES = 3;

const dim = (text: string) => `\x1b[2m${text}\x1b[0m`;
const red = (text: string) => `\x1b[31m${text}\x1b[0m`;

interface Props {
  tunnel: Tunnel;
  /** Laid out on screen (its tab is active and it isn't hidden by a zoom). */
  visible: boolean;
  /** The pane that owns the keyboard in its tab. */
  focused: boolean;
  /** xterm colours of the active app theme. */
  theme: ITheme;
  /** Programs on the server may take over the mouse (see `MouseGate`). */
  appMouse: boolean;
  /** GPU (WebGL) rendering; off uses xterm's DOM renderer and native text. */
  webgl: boolean;
  /** Asked before taking the keyboard; false while a dialog has it. Stable. */
  mayFocus: () => boolean;
  /** Bumped by the window to hand keyboard focus back to the focused pane. */
  focusSignal: number;
  onInfo: (info: SessionInfo) => void;
  onFocus: () => void;
  /** The backend terminal id once the shell is open, null once it ends. */
  onTerminalId: (id: string | null) => void;
  /** Delivers typed input: to this terminal only, or fanned out by broadcast. */
  send: (data: string, ownId: string) => void;
  /** Lets the window veto a paste, e.g. multi-line text about to be broadcast. */
  confirmPaste: (text: string) => Promise<boolean>;
  /** Remember commands and suggest sequences and fixes (`settings.terminalSuggestions`). */
  suggestions: boolean;
  /** Notify when a command at least this long ends out of sight; 0 = never. */
  longCommandSecs: number;
  /** A long command finished while this pane was out of sight. */
  onAttention: () => void;
  /** Output arrived after the shell had been quiet a while (`paneWatch.ts`). */
  onBurst: () => void;
  /** Watched for output: the next output counts as news even mid-stream. */
  outputWatch: boolean;
  /** Watch for silence: `onSilence` fires once per quiet spell. */
  silenceWatch: boolean;
  onSilence: () => void;
  /** The user scrolled this pane's history; `fromBottom` is where it now is. */
  onUserScroll: (fromBottom: number) => void;
  /** This pane's handle once its terminal exists, null when it goes. */
  onHandle: (handle: PaneHandle | null) => void;
}

/**
 * One xterm instance bound to one remote shell. Stays mounted while hidden so
 * scrollback survives tab switches and layout changes; `visible` decides who
 * fits, `focused` who takes the keyboard.
 */
export function TerminalView({
  tunnel,
  visible,
  focused,
  theme,
  appMouse,
  webgl,
  mayFocus,
  focusSignal,
  onInfo,
  onFocus,
  onTerminalId,
  send,
  confirmPaste,
  suggestions,
  longCommandSecs,
  onAttention,
  onBurst,
  outputWatch,
  silenceWatch,
  onSilence,
  onUserScroll,
  onHandle,
}: Props) {
  const { t } = useTranslation("terminal");
  const containerRef = useRef<HTMLDivElement>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const gateRef = useRef<MouseGate | null>(null);
  const appMouseRef = useRef(appMouse);
  appMouseRef.current = appMouse;
  const webglRef = useRef(webgl);
  webglRef.current = webgl;
  /** Picks the renderer for the setting and visibility; set once the terminal is open. */
  const syncRendererRef = useRef<(() => void) | null>(null);
  const memberRef = useRef<WebglMember | null>(null);
  // Everything the xterm callbacks read lives in refs: those callbacks are
  // registered once, at mount, and must not see stale props.
  const tunnelRef = useRef(tunnel);
  tunnelRef.current = tunnel;
  const tRef = useRef(t);
  tRef.current = t;
  const onInfoRef = useRef(onInfo);
  onInfoRef.current = onInfo;
  const themeRef = useRef(theme);
  themeRef.current = theme;
  const focusedRef = useRef(focused);
  focusedRef.current = focused;
  const callbacks = useRef({ onFocus, onTerminalId, send, confirmPaste, onAttention, onBurst, onSilence, onUserScroll, onHandle });
  callbacks.current = { onFocus, onTerminalId, send, confirmPaste, onAttention, onBurst, onSilence, onUserScroll, onHandle };
  const silenceWatchRef = useRef(silenceWatch);
  silenceWatchRef.current = silenceWatch;
  /** Output timing for "new output" and the silence watch. */
  const clockRef = useRef(new OutputClock());
  const smartRef = useRef({ suggestions, longCommandSecs, visible });
  smartRef.current = { suggestions, longCommandSecs, visible };
  const [chip, setChip] = useState<Chip | null>(null);
  /** "Use → for the suggestion" reminder after Tab was pressed for it. */
  const [tabHint, setTabHint] = useState(false);
  const tabHintTimer = useRef(0);
  const chipRef = useRef(chip);
  chipRef.current = chip;
  /** The pane's suggestions and command tracking, once its terminal exists. */
  const smartSessionRef = useRef<SmartSession | null>(null);
  // Characters in the last copy, shown briefly as a toast; null when hidden.
  const [copied, setCopied] = useState<number | null>(null);
  const copiedTimer = useRef(0);
  const onCopiedRef = useRef((chars: number) => {
    setCopied(chars);
    window.clearTimeout(copiedTimer.current);
    copiedTimer.current = window.setTimeout(() => setCopied(null), 1400);
  });

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;

    let disposed = false;
    let terminalId: string | null = null;
    let phase: SessionPhase = "connecting";
    let target: string | null = null;
    let renderer: SessionInfo["renderer"] = "dom";
    let echoMs: number | null = null;
    let keyAt: number | null = null;
    let bytesThisSecond = 0;
    let bytesPerSec = 0;

    const term = new Terminal({
      fontFamily: FONT_FAMILY,
      fontSize: FONT_SIZE,
      lineHeight: 1.15,
      cursorBlink: true,
      cursorStyle: "bar",
      scrollback: 10_000,
      allowProposedApi: true, // required by the unicode11 addon
      theme: themeRef.current,
      ...weightsFor(themeRef.current),
      // Colours a program picks (grey prompts, 256-colour and truecolor
      // output) are nudged until they read on this background; palette
      // colours already meeting it are left alone.
      minimumContrastRatio: 4.5,
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    const unicode = new Unicode11Addon();
    term.loadAddon(unicode);
    term.unicode.activeVersion = "11";
    term.loadAddon(new WebLinksAddon((_event, uri) => void openUrl(uri)));
    termRef.current = term;
    fitRef.current = fit;
    // `report` is defined below; the gate only calls back once data flows.
    const gate = new MouseGate(term, appMouseRef.current, () => report());
    const gateHandlers = gate.attach();
    gateRef.current = gate;

    // Commands typed at the prompt: remembered per host, offered back as
    // suggestions, timed for a notification (`smartSession.ts`).
    const smart = new SmartSession(
      term,
      { fontFamily: FONT_FAMILY, fontSize: FONT_SIZE, color: () => themeRef.current.foreground ?? "#888" },
      {
        hostId: () => tunnelRef.current.id,
        options: () => smartRef.current,
        isOpen: () => phase === "open",
        writeOwn: (data) => {
          if (terminalId) void terminalWrite(terminalId, data).catch(() => {});
        },
        getChip: () => chipRef.current,
        setChip: (next) => {
          chipRef.current = next; // read again before the re-render lands
          setChip(next);
        },
        showTabHint: () => {
          setTabHint(true);
          window.clearTimeout(tabHintTimer.current);
          tabHintTimer.current = window.setTimeout(() => setTabHint(false), 5000);
        },
        hideTabHint: () => setTabHint(false),
        onLongCommand: (result: CommandResult) => {
          const status =
            result.exitCode === null
              ? ""
              : result.exitCode === 0
                ? ` · ${tRef.current("smart.ok")}`
                : ` · ${tRef.current("exitCode", { code: result.exitCode })}`;
          void terminalNotify(
            tRef.current("smart.doneTitle", { host: tunnelRef.current.name }),
            `${result.command} · ${formatDuration(result.durationMs)}${status}`,
          ).catch(() => {});
          callbacks.current.onAttention();
        },
        focus: () => term.focus(),
      },
    );
    const smartHandlers = smart.attach();
    smartSessionRef.current = smart;

    // Every report re-renders the whole terminal window, so an unchanged one
    // (an idle pane on the 1 s tick) is not sent.
    let lastReport = "";
    const report = () => {
      const info: SessionInfo = {
        phase,
        cols: term.cols,
        rows: term.rows,
        echoMs,
        bytesPerSec,
        renderer,
        mouseMode: term.modes.mouseTrackingMode !== "none",
        mouseWanted: gate.wanted,
        target,
      };
      const key = JSON.stringify(info);
      if (key === lastReport) return;
      lastReport = key;
      onInfoRef.current(info);
    };

    const fitIfVisible = () => {
      // A hidden tab measures 0×0; fitting it would shrink the remote PTY.
      if (container.clientWidth > 0 && container.clientHeight > 0) fit.fit();
    };

    const copy = (text: string) => {
      writeText(text)
        .then(() => onCopiedRef.current(text.length))
        .catch(() => {});
    };
    const copySelection = () => {
      const text = term.getSelection();
      if (!text) return false;
      copy(text);
      term.clearSelection();
      return true;
    };
    const paste = async () => {
      try {
        const text = await readText();
        if (text && (await callbacks.current.confirmPaste(text))) term.paste(text);
      } catch {
        // Empty or non-text clipboard: nothing to paste.
      }
    };
    const setTerminalId = (id: string | null) => {
      terminalId = id;
      callbacks.current.onTerminalId(id);
    };

    const connect = async () => {
      if (disposed) return;
      phase = "connecting";
      smart.reset();
      report();
      const { username, host, port } = tunnelRef.current;
      target = `${username}@${host}:${port}`;
      term.write(dim(tRef.current("connecting", { target: `${username}@${host}:${port}` })) + "\r\n");

      // Per-attempt flag: the exit channel can fire before `terminalOpen`
      // resolves when the shell dies immediately.
      let ended = false;
      const output = new Channel<ArrayBuffer>();
      output.onmessage = (buffer) => {
        const bytes = new Uint8Array(buffer);
        bytesThisSecond += bytes.length;
        // The banner and login output before the shell is open are not news.
        if (clockRef.current.output(performance.now()) && phase === "open") callbacks.current.onBurst();
        if (keyAt !== null) {
          echoMs = performance.now() - keyAt;
          keyAt = null;
        }
        const wasMouseMode = term.modes.mouseTrackingMode !== "none";
        term.write(bytes, () => {
          smart.onOutput();
          // Mouse mode is switched by escape sequences in the output; surface
          // the change right away, not on the next 1 s tick.
          if ((term.modes.mouseTrackingMode !== "none") !== wasMouseMode) report();
        });
      };
      const exit = new Channel<TerminalExit>();
      exit.onmessage = ({ exitStatus, message }) => {
        ended = true;
        setTerminalId(null);
        phase = "closed";
        keyAt = null;
        const detail =
          message ?? (exitStatus !== null ? tRef.current("exitCode", { code: exitStatus }) : null);
        term.write(
          "\r\n" +
            dim(`── ${tRef.current("sessionEnded")}${detail ? ` (${detail})` : ""} ──`) +
            "\r\n" +
            dim(tRef.current("pressEnterReconnect")) +
            "\r\n",
        );
        report();
      };

      try {
        const { cols, rows } = term;
        const id = await terminalOpen(tunnelRef.current.id, cols, rows, output, exit);
        if (disposed) {
          void terminalClose(id);
          return;
        }
        if (ended) return;
        setTerminalId(id);
        // Resized while connecting (more panes opened beside it): `onResize` had
        // no shell to tell. A shell with the wrong width puts the cursor in the
        // wrong place as soon as a line wraps.
        if (term.cols !== cols || term.rows !== rows) {
          terminalResize(id, term.cols, term.rows).catch(() => {});
        }
        phase = "open";
        clockRef.current.arm(performance.now());
        smart.opened();
      } catch (err) {
        phase = "closed";
        term.write(red(String(err)) + "\r\n" + dim(tRef.current("pressEnterRetry")) + "\r\n");
      }
      report();
    };

    term.attachCustomKeyEventHandler((e) => {
      if (e.type !== "keydown") return true;
      if (matchShortcut(e)) return false; // the window handles these
      if (e.shiftKey && SCROLL_KEYS.has(e.key)) scrollIntent();
      const key = e.key.toLowerCase();
      // Alt+Enter (chip) and → / Ctrl+→ (ghost); see `SmartSession.handleKey`.
      if (smart.handleKey(e)) {
        e.preventDefault();
        return false;
      }
      // Ctrl+C is always SIGINT, selection or not. Copy is Ctrl+Shift+C (or
      // just selecting); paste is Ctrl+Shift+V (or right-click).
      if (e.ctrlKey && e.shiftKey && !e.altKey && key === "c") {
        e.preventDefault(); // Ctrl+Shift+C is WebView2's inspect-element shortcut
        copySelection();
        return false;
      }
      if (e.ctrlKey && !e.altKey && key === "v") {
        // Both must stop the browser's native paste. Plain Ctrl+V belongs to
        // the shell (readline's quoted-insert), so it is sent as ^V.
        e.preventDefault();
        if (e.shiftKey) void paste();
        else term.input("\x16", true);
        return false;
      }
      return true;
    });

    term.onData((data) => {
      if (phase === "open" && terminalId) {
        // xterm's own replies answer this pane's shell; broadcast, the other
        // shells would take them for typing.
        if (isTerminalReport(data)) {
          terminalWrite(terminalId, data).catch(() => {});
          return;
        }
        smart.onInput(data);
        if (keyAt === null) keyAt = performance.now();
        callbacks.current.send(data, terminalId);
      } else if (phase === "closed" && data.includes("\r")) {
        term.write("\r\n");
        void connect();
      }
    });

    // Dragging a divider refits every frame; the server only needs the size
    // the drag settles on.
    let resizeTimer = 0;
    term.onResize(({ cols, rows }) => {
      window.clearTimeout(resizeTimer);
      resizeTimer = window.setTimeout(() => {
        if (terminalId) terminalResize(terminalId, cols, rows).catch(() => {});
      }, 60);
      report();
    });

    // Scrolls the user makes (wheel, Shift+PgUp/PgDn, the scrollbar) are
    // reported for synchronized scrolling, read a frame after the gesture
    // as the distance from the bottom. Output never counts: at the bottom it
    // keeps that distance at 0, and it never triggers a report itself; nor
    // does a scroll another pane's sync applied here, so syncing never
    // echoes back and forth.
    const fromBottom = () => term.buffer.active.baseY - term.buffer.active.viewportY;
    let reported = 0;
    let intentFrame = 0;
    const reportScroll = () => {
      intentFrame = 0;
      if (term.buffer.active.type === "alternate") return;
      const now = fromBottom();
      if (now === reported) return;
      reported = now;
      callbacks.current.onUserScroll(now);
    };
    function scrollIntent() {
      // Taken before the first event of a gesture only: a later one that
      // moves nothing (the wheel past the top) must not swallow the report
      // of the scroll its predecessors made.
      if (!intentFrame && term.buffer.active.type !== "alternate") reported = fromBottom();
      cancelAnimationFrame(intentFrame);
      intentFrame = requestAnimationFrame(reportScroll);
    }
    const onWheel = () => scrollIntent();
    const onScrollbarMove = () => {
      cancelAnimationFrame(intentFrame);
      intentFrame = requestAnimationFrame(reportScroll);
    };
    const endScrollbarDrag = () => {
      window.removeEventListener("pointerup", endScrollbarDrag, true);
      window.removeEventListener("pointercancel", endScrollbarDrag, true);
      window.removeEventListener("blur", endScrollbarDrag);
      window.removeEventListener("pointermove", onScrollbarMove, true);
    };
    const onPointerDown = (e: PointerEvent) => {
      if (!(e.target as HTMLElement).closest?.(".scrollbar")) return;
      scrollIntent();
      window.addEventListener("pointerup", endScrollbarDrag, true);
      window.addEventListener("pointercancel", endScrollbarDrag, true);
      window.addEventListener("blur", endScrollbarDrag);
      window.addEventListener("pointermove", onScrollbarMove, true);
    };
    container.addEventListener("wheel", onWheel, { capture: true, passive: true });
    container.addEventListener("pointerdown", onPointerDown, true);
    // OSC 7 (file://host/path): shells with integration report every cd.
    let reportedCwd: string | null = null;
    const osc7 = term.parser.registerOscHandler(7, (data) => {
      reportedCwd = cwdFromOsc7(data) ?? reportedCwd;
      return true;
    });
    callbacks.current.onHandle({
      focus: () => term.focus(),
      cwd: () => {
        if (reportedCwd) return reportedCwd;
        const buffer = term.buffer.active;
        if (buffer.type === "alternate") return null;
        const line = buffer.getLine(buffer.baseY + buffer.cursorY)?.translateToString(true) ?? "";
        return cwdFromPrompt(line);
      },
      scrollFromBottom: (lines) => {
        const buffer = term.buffer.active;
        if (buffer.type === "alternate") return;
        term.scrollToLine(Math.max(0, buffer.baseY - Math.max(0, Math.round(lines))));
      },
    });

    // PuTTY conventions: releasing a selection copies it, right-click pastes.
    // The release is watched on the window, not the pane: a drag that ends
    // past the pane's edge (overshooting a line end, the usual case) still
    // selected text, and xterm itself tracks that drag on the document.
    let releaseArmed = false;
    const onRelease = (e: MouseEvent) => {
      if (e.button !== 0) return;
      window.removeEventListener("mouseup", onRelease, true);
      releaseArmed = false;
      // xterm finalises the selection in its own mouseup; read it after.
      requestAnimationFrame(() => {
        if (!disposed && term.hasSelection()) copy(term.getSelection());
      });
    };
    const onMouseDown = (e: MouseEvent) => {
      if (e.button !== 0 || releaseArmed) return;
      releaseArmed = true;
      window.addEventListener("mouseup", onRelease, true);
    };
    const onContextMenu = (e: MouseEvent) => {
      e.preventDefault();
      void paste();
    };
    // Middle click pastes like right-click, through `paste()` so the broadcast
    // guard still asks; the native PRIMARY paste is blocked in useWindowKeys.
    const onAuxClick = (e: MouseEvent) => {
      if (e.button !== 1) return;
      e.preventDefault();
      void paste();
    };
    const onFocusIn = () => callbacks.current.onFocus();
    container.addEventListener("mousedown", onMouseDown, true);
    container.addEventListener("contextmenu", onContextMenu);
    container.addEventListener("auxclick", onAuxClick);
    container.addEventListener("focusin", onFocusIn);

    // While focus enlarge glides the panes, the terminal keeps its size and is
    // refitted once when they stop: refitting every frame would reflow the
    // scrollback each frame and stutter.
    let frame = 0;
    let glideTimer = 0;
    const fitWhenSettled = () => {
      window.clearTimeout(glideTimer);
      if (container.closest("[data-pane-animating]")) {
        glideTimer = window.setTimeout(fitWhenSettled, 50);
        return;
      }
      fitIfVisible();
    };
    const observer = new ResizeObserver(() => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(fitWhenSettled);
    });

    const ticker = window.setInterval(() => {
      bytesPerSec = bytesThisSecond;
      bytesThisSecond = 0;
      if (silenceWatchRef.current && phase === "open" && clockRef.current.silent(performance.now())) {
        callbacks.current.onSilence();
      }
      report();
    }, 1000);

    // Disposing the WebGL addon drops xterm back to its DOM renderer, so the
    // pool (or the setting) can switch a live terminal without reopening it.
    let opened = false;
    let webglAddon: WebglAddon | null = null;
    // Lost contexts and failed attempts; a minute without one starts over.
    let failures = 0;
    let failedAt = -Infinity;
    let retryTimer = 0;
    const noteFailure = () => {
      const now = performance.now();
      failures = now - failedAt > 60_000 ? 1 : failures + 1;
      failedAt = now;
    };
    const glCanvases = () => [...container.querySelectorAll<HTMLCanvasElement>(".xterm-screen canvas")];
    const freeContext = (canvas: HTMLCanvasElement) =>
      canvas.getContext("webgl2")?.getExtension("WEBGL_lose_context")?.loseContext();
    const dropAddon = () => {
      const addon = webglAddon;
      if (!addon) return;
      webglAddon = null;
      const canvases = glCanvases();
      addon.dispose();
      // The context would otherwise live until the canvas is collected.
      for (const canvas of canvases) {
        if (!canvas.isConnected) freeContext(canvas);
      }
      renderer = "dom";
    };
    const member: WebglMember = {
      attach: () => {
        const before = glCanvases();
        let addon: WebglAddon | null = null;
        try {
          const made = (addon = new WebglAddon());
          made.onContextLoss(() => {
            if (webglAddon !== made) return;
            noteFailure();
            dropAddon();
            webglPool.lost(member);
            syncRenderer();
          });
          made.onRemoveTextureAtlasCanvas(atlasMerged);
          term.loadAddon(made);
          webglAddon = made;
          renderer = "webgl";
          if (!disposed) report();
          return true;
        } catch {
          // xterm registers an addon before activating it.
          addon?.dispose();
          for (const canvas of glCanvases().filter((c) => !before.includes(c))) {
            canvas.remove();
            freeContext(canvas);
          }
          renderer = "dom";
          noteFailure();
          window.clearTimeout(retryTimer);
          if (failures <= MAX_WEBGL_FAILURES) retryTimer = window.setTimeout(() => syncRenderer(), 1000 * failures);
          return false;
        }
      },
      detach: () => {
        dropAddon();
        if (!disposed) report();
      },
    };
    memberRef.current = member;
    const syncRenderer = () => {
      if (!opened || disposed) return;
      // A context lost again and again (a broken driver) stays on the DOM renderer.
      const givenUp = failures > MAX_WEBGL_FAILURES && performance.now() - failedAt <= 60_000;
      if (!webglRef.current || givenUp) webglPool.remove(member);
      else if (!smartRef.current.visible) webglPool.hide(member);
      else if (webglPool.show(member)) return;
      // A DOM renderer made while hidden measured a zero-width font; any
      // option change makes it measure again.
      if (smartRef.current.visible) {
        term.options.scrollSensitivity = 1.001;
        term.options.scrollSensitivity = 1;
      }
      report();
    };

    // The WebGL renderer measures glyphs once; measuring before the bundled
    // font has loaded would lock in the fallback font's cell size.
    void document.fonts.load(`${FONT_SIZE}px "IBM Plex Mono"`).finally(() => {
      if (disposed) return;
      term.open(container);
      opened = true;
      syncRenderer();
      syncRendererRef.current = syncRenderer;
      fitIfVisible();
      observer.observe(container);
      if (focusedRef.current && mayFocus()) term.focus();
      void connect();
    });

    return () => {
      disposed = true;
      window.clearTimeout(copiedTimer.current);
      window.clearTimeout(tabHintTimer.current);
      cancelAnimationFrame(frame);
      window.clearTimeout(glideTimer);
      window.clearInterval(ticker);
      observer.disconnect();
      container.removeEventListener("mousedown", onMouseDown, true);
      container.removeEventListener("auxclick", onAuxClick);
      window.removeEventListener("mouseup", onRelease, true);
      container.removeEventListener("contextmenu", onContextMenu);
      container.removeEventListener("focusin", onFocusIn);
      container.removeEventListener("wheel", onWheel, true);
      container.removeEventListener("pointerdown", onPointerDown, true);
      endScrollbarDrag();
      cancelAnimationFrame(intentFrame);
      callbacks.current.onHandle(null);
      osc7.dispose();
      window.clearTimeout(resizeTimer);
      if (terminalId) void terminalClose(terminalId);
      gateHandlers.forEach((handler) => handler.dispose());
      smartHandlers.forEach((handler) => handler.dispose());
      smart.dispose();
      smartSessionRef.current = null;
      gateRef.current = null;
      syncRendererRef.current = null;
      memberRef.current = null;
      window.clearTimeout(retryTimer);
      webglPool.remove(member);
      term.dispose();
      termRef.current = null;
      fitRef.current = null;
    };
  }, []);

  useEffect(() => {
    const term = termRef.current;
    if (!term) return;
    term.options.theme = theme;
    Object.assign(term.options, weightsFor(theme));
  }, [theme]);

  // A layout effect, hiding in its cleanup: React runs every cleanup before
  // any effect, so a tab being left frees its contexts before the one being
  // shown asks, and the new one never paints a frame with the DOM renderer.
  useLayoutEffect(() => {
    syncRendererRef.current?.();
    return () => {
      if (visible && memberRef.current) webglPool.hide(memberRef.current);
    };
  }, [visible, webgl]);

  useEffect(() => {
    gateRef.current?.setAllowed(appMouse);
  }, [appMouse]);

  // Arming the silence watch starts its count now, not at the last output.
  useEffect(() => {
    if (silenceWatch) clockRef.current.arm(performance.now());
  }, [silenceWatch]);

  // Arming the output watch makes the very next output news, even in a
  // steady stream that would otherwise need a quiet spell first.
  useEffect(() => {
    if (outputWatch) clockRef.current.expectNews();
  }, [outputWatch]);

  useEffect(() => {
    if (!visible) return;
    const frame = requestAnimationFrame(() => {
      const container = containerRef.current;
      if (container && container.clientWidth > 0) fitRef.current?.fit();
      if (focused && mayFocus()) termRef.current?.focus();
    });
    return () => cancelAnimationFrame(frame);
  }, [visible, focused, focusSignal]);

  return (
    <div
      data-pin-scroll
      className="relative h-full w-full overflow-hidden px-3 pb-1 pt-2"
      style={{ background: theme.background }}
    >
      <div ref={containerRef} className="h-full w-full" />
      {copied !== null && (
        <div
          role="status"
          className="search-drop-in pointer-events-none absolute right-4 top-3 flex items-center gap-1.5 rounded-md border border-border bg-surface px-2 py-1 text-[11px] text-text shadow-lg"
        >
          <svg width="11" height="11" viewBox="0 0 16 16" fill="none" aria-hidden="true" className="text-accent">
            <path d="M3 8.5L6.5 12L13 4.5" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
          {t("copied", { count: copied })}
        </div>
      )}
      {tabHint && !chip && <TabHint onClose={() => setTabHint(false)} />}
      {chip && (
        <SuggestionChip
          chip={chip}
          onRun={() => smartSessionRef.current?.runChip()}
          onInsert={() => smartSessionRef.current?.insertChip()}
          onDismiss={() => smartSessionRef.current?.dismissChip()}
        />
      )}
    </div>
  );
}

