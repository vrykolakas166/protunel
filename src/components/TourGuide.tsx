import { useCallback } from "react";
import { isWindows } from "../platform";
import { GuidedTour, type TourStep } from "./GuidedTour";
import type { SettingsPage } from "./SettingsPanel";

export type TourPanel = "add" | "preferences" | `settings:${SettingsPage}`;

// First run: get to a working tunnel fast. Theme, language and startup are
// one line in "settings", not cards of their own.
const stepDefinitions: (TourStep & { panel?: TourPanel; platform?: "windows" | "linux" })[] = [
  { id: "welcome", chapter: "basics", target: null, keys: ["F1"] },
  { id: "linux-setup", chapter: "basics", target: "linux-setup", platform: "linux" },
  { id: "add", chapter: "tunnels", target: "add" },
  { id: "add-auth", chapter: "tunnels", target: "add-auth", panel: "add" },
  { id: "add-jump", chapter: "tunnels", target: "add-jump", panel: "add" },
  { id: "add-group", chapter: "tunnels", target: "add-group", panel: "add" },
  { id: "add-networks", chapter: "tunnels", target: "add-networks", panel: "add" },
  // Centred on a fresh install: there is no row to point at yet.
  { id: "forwards", chapter: "tunnels", target: "tunnel-forwards", center: true },
  { id: "bulk", chapter: "tunnels", target: "bulk", keys: ["Ctrl+F"] },
  { id: "footer", chapter: "tunnels", target: "main-footer" },
  // Networks first (in the form above), then what connects, then the switch that
  // opens the way, then checking. No VPN yet: "add" names where to add one.
  { id: "vpns", chapter: "networks", target: "vpns" },
  { id: "access", chapter: "networks", target: "access", platform: "windows" },
  { id: "access-linux", chapter: "networks", target: "access", platform: "linux" },
  { id: "network-pac", chapter: "networks", target: "router-pac", panel: "settings:network", platform: "linux" },
  { id: "network-direct", chapter: "networks", target: "settings-direct", panel: "settings:network" },
  { id: "network-recent", chapter: "networks", target: "settings-recent", panel: "settings:network" },
  { id: "terminal", chapter: "terminal", target: "terminal", keys: ["Ctrl+T"] },
  { id: "settings", chapter: "settings", target: "settings" },
  { id: "settings-config", chapter: "settings", target: "settings-config", panel: "settings:backup" },
  { id: "settings-winscp", chapter: "settings", target: ["settings-winscp", "settings-config"], panel: "settings:backup" },
  { id: "settings-hosts", chapter: "settings", target: "settings-hosts", panel: "settings:backup" },
];
const steps = stepDefinitions.filter(({ platform }) => !platform || platform === (isWindows ? "windows" : "linux"));

interface Props {
  onFinish: () => void;
  onRequestPanel: (panel: TourPanel | null) => void;
}

export function TourGuide({ onFinish, onRequestPanel }: Props) {
  const showStep = useCallback((index: number) => onRequestPanel(steps[index].panel ?? null), [onRequestPanel]);
  return <GuidedTour steps={steps} onShowStep={showStep} onFinish={() => {
    onRequestPanel(null);
    onFinish();
  }} />;
}
