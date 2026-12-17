import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { pluginInstalls } from "../api";
import type { PluginInstallProgress } from "../types";

export function usePluginInstalls() {
  const [jobs, setJobs] = useState<Record<string, PluginInstallProgress>>({});
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    void listen<PluginInstallProgress>("plugin-install", (event) => {
      if (!active) return;
      setJobs((old) => {
        const next = { ...old };
        if (event.payload.phase === "removed") delete next[event.payload.id];
        else next[event.payload.id] = event.payload;
        return next;
      });
    }).then((stop) => {
      if (!active) { stop(); return; }
      unlisten = stop;
      return pluginInstalls().then((snapshot) => {
        if (!active) return;
        setJobs((old) => {
          const next = Object.fromEntries(snapshot.map((job) => [job.id, job]));
          return { ...next, ...old };
        });
      });
    }).catch(() => {});
    return () => { active = false; unlisten?.(); };
  }, []);
  return jobs;
}
