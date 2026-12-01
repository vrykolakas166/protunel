// Who gets a WebGL context. A webview only keeps a limited number alive (the
// oldest is dropped when one more is made), and every pane, hidden tabs
// included, used to hold one for good: past the limit a pane lost its context
// and stayed on the DOM renderer, whose text looks different. Panes on screen
// always get one; hidden ones keep theirs (so switching back is instant) only
// while there are few.

export interface WebglMember {
  /** Switches the pane to WebGL; false when it could not. */
  attach: () => boolean;
  /** Back to the DOM renderer, freeing the context. */
  detach: () => void;
}

/** Contexts kept before hidden panes give theirs up. */
const KEEP = 8;

export class WebglPool {
  /** In order of when each pane was last on screen. */
  private members = new Map<WebglMember, { live: boolean; visible: boolean }>();

  constructor(private keep = KEEP) {}

  private trimming = false;

  /** The pane is on screen. True when it renders with WebGL. */
  show(member: WebglMember): boolean {
    const entry = this.touch(member, true);
    if (!entry.live) {
      this.trim(this.keep - 1);
      entry.live = member.attach();
    }
    return entry.live;
  }

  /** Out of sight: keeps its context until another pane needs the room. */
  hide(member: WebglMember) {
    if (!this.members.has(member)) return;
    this.touch(member, false);
    // Once the panes shown by the same change have settled.
    if (this.trimming) return;
    this.trimming = true;
    queueMicrotask(() => {
      this.trimming = false;
      this.trim(this.keep);
    });
  }

  /** The pane closed, or WebGL was turned off. */
  remove(member: WebglMember) {
    const entry = this.members.get(member);
    if (!entry) return;
    this.members.delete(member);
    if (entry.live) member.detach();
  }

  /** The webview took the context away (the member has already detached). */
  lost(member: WebglMember) {
    const entry = this.members.get(member);
    if (entry) entry.live = false;
  }

  /**
   * Drops every context and gives the panes on screen new ones. The glyph
   * atlas xterm shares between panes goes with its last user, so this is also
   * a clean atlas for all of them.
   */
  rebuild() {
    for (const [member, entry] of this.members) {
      if (entry.live) member.detach();
      entry.live = false;
    }
    for (const [member, entry] of this.members) {
      if (entry.visible) entry.live = member.attach();
    }
  }

  private touch(member: WebglMember, visible: boolean) {
    const entry = this.members.get(member) ?? { live: false, visible };
    entry.visible = visible;
    this.members.delete(member);
    this.members.set(member, entry);
    return entry;
  }

  /** Hidden panes give up contexts, the one hidden longest first, until `most` are live. */
  private trim(most: number) {
    let live = [...this.members.values()].filter((entry) => entry.live).length;
    for (const [member, entry] of this.members) {
      if (live <= most) return;
      if (!entry.live || entry.visible) continue;
      member.detach();
      entry.live = false;
      live--;
    }
  }
}

export const webglPool = new WebglPool();

const REBUILD_GAP_MS = 5000;
let rebuildTimer = 0;
let rebuiltAt = -Infinity;

/**
 * A full atlas merges its pages in the middle of a frame, so cells already
 * placed point at the wrong page, and a pane may keep an old texture whose
 * version number happens to match: glyphs show up in other colours. Called
 * for every merge; rebuilds once the frame is over, at most every few seconds.
 */
export function atlasMerged() {
  if (rebuildTimer) return;
  const wait = Math.max(0, rebuiltAt + REBUILD_GAP_MS - performance.now());
  rebuildTimer = window.setTimeout(() => {
    rebuildTimer = 0;
    rebuiltAt = performance.now();
    webglPool.rebuild();
  }, wait);
}
