import type { TFunction } from "i18next";
import type { PluginInstallProgress } from "./types";

export function pluginInstallLabel(job: PluginInstallProgress, t: TFunction) {
  const percent = job.bytesTotal ? Math.min(100, Math.floor(job.bytesDone * 100 / job.bytesTotal)) : 0;
  return t(`plugins.progress.${job.phase}`, { name: job.name, version: job.version ?? "", percent });
}
