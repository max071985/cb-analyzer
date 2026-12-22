import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { createContext, useContext, useEffect, useState, type ReactNode } from "react";
import type { WatchStoppedEvent } from "../types";
import { useStrings } from "../useStrings";
import { useTheme } from "../theme/ThemeProvider";
import { useToast } from "../ui";
import { SessionStore, useSession, type SessionState } from "./session";
import { strings } from "./strings";

const Ctx = createContext<SessionStore | null>(null);

export function SessionProvider({ children }: { children: ReactNode }) {
  const [store] = useState(() => new SessionStore());
  const toast = useToast();
  const s = useStrings(strings);
  const theme = useTheme();

  // Environment for the store: always the latest, never a re-subscription.
  store.env = { toast: toast.show, s, installTheme: theme.install };

  useEffect(() => {
    void store.init();
  }, [store]);

  // Exactly one listener per event for the life of the app. `listen` resolves after a
  // StrictMode cleanup may already have run, hence the `dead` flag.
  useEffect(() => {
    let dead = false;
    const offs: (() => void)[] = [];
    const keep = (p: Promise<() => void>) =>
      p.then((off) => (dead ? off() : offs.push(off))).catch(() => {});
    keep(listen<string>("flir-file-detected", (e) => store.onFileDetected(e.payload)));
    keep(listen<WatchStoppedEvent>("flir-watch-stopped", (e) => store.onWatchStopped(e.payload)));
    keep(getCurrentWebview().onDragDropEvent((e) => store.onDrag(e.payload)));
    return () => {
      dead = true;
      offs.forEach((o) => o());
    };
  }, [store]);

  return <Ctx.Provider value={store}>{children}</Ctx.Provider>;
}

export function useStore(): SessionStore {
  const v = useContext(Ctx);
  if (!v) throw new Error("useStore outside SessionProvider");
  return v;
}

export function useSessionState(): SessionState {
  return useSession(useStore());
}
