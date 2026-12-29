import React from "react";
import ReactDOM from "react-dom/client";
import { QueryClientProvider } from "@tanstack/react-query";
import App from "./App";
import "./styles.css";
import "./styles/experience.css";
import { clearScopedClientState, queryClient } from "@/queryClient";
import { useAppStore } from "@/store/appStore";
import { startAppearance } from "@/features/theme/appearance";
import { listenBeforeTheApp } from "@/features/command/waiting";

startAppearance();
listenBeforeTheApp();

useAppStore.subscribe((state, previousState) => {
  if (state.workspaceId !== previousState.workspaceId) {
    clearScopedClientState();
  }
});

const show = () => ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <QueryClientProvider client={queryClient}>
      <App />
    </QueryClientProvider>
  </React.StrictMode>,
);

const resting = import("@/features/shell/rest").then(({ startRest }) => startRest()).catch(() => undefined);
if (window.__LATTICE_RESUME__) void resting.then(show);
else show();
