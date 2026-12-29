import type * as React from "react";
import { Ellipsis, X } from "lucide-react";
import { SpatialRail } from "./SpatialRail";
import { WorkspaceHeader } from "./WorkspaceHeader";
import { useSpatialLayout, SpatialQuality, qualities } from "./useSpatialLayout";
import { useAppStore } from "@/store/appStore";
import { primaryRoutes, secondaryRoutes } from "@/routes";
import { WorkspaceProfileSwitcher } from "@/components/WorkspaceProfileSwitcher";
import { AdminAccessGate } from "@/components/AdminAccessGate";
import { t, type Language } from "@/i18n";
import { latticeApi } from "@/api/client";
import { useQuery } from "@tanstack/react-query";
import { restoreFocusTo, useShellMenu } from "@/hooks/useAppBootstrap";
import "@/i18n/spatial";

export function SpatialShell({
  active,
  contentOwnsMain = false,
  children,
}: {
  active: string;
  contentOwnsMain?: boolean;
  children: React.ReactNode;
}) {
  const language = useAppStore((state) => state.language);
  const menu = useShellMenu(active);
  const { menuOpen, menuPanelRef, mobileMenuButtonRef, closeMenu, toggleMenu } = menu;
  const layout = useSpatialLayout();

  const secondaryIsActive = secondaryRoutes.some((item) => item.id === active);
  const Content = contentOwnsMain ? "div" : "main";
  const skipLabel = t(language, "shell.skip");

  return (
    <div className="brain-shell-page" data-rail-collapsed={layout.collapsed}>
      <a
        className="brain-skip-link"
        href="#brain-main-content"
        onClick={(event) => {
          event.preventDefault();
          const content = document.getElementById("brain-main-content");
          if (menuOpen) closeMenu(false);
          restoreFocusTo(content);
          content?.scrollIntoView?.({ block: "nearest" });
        }}
      >
        {skipLabel}
      </a>

      <WorkspaceHeader {...menu} />
      <SpatialRail active={active} collapsed={layout.collapsed} onToggle={layout.toggleRail} />

      {menuOpen ? (
        <>
          <div className="brain-sidebar-scrim brain-more-scrim" aria-hidden="true" />
          <div
            ref={menuPanelRef}
            id="brain-more-popover"
            data-kept
            className="brain-more-popover"
            role="dialog"
            aria-label={t(language, "shell.menu.title")}
          >
            <div className="brain-more-popover-head">
              <strong>{t(language, "shell.menu.title")}</strong>
              <button
                type="button"
                className="brain-menu-button"
                aria-label={t(language, "shell.menu.close")}
                onClick={() => closeMenu()}
              >
                <X aria-hidden="true" />
              </button>
            </div>

            <section
              className="brain-more-section brain-more-section-compact-only"
              aria-labelledby="brain-more-navigation-label"
            >
              <span id="brain-more-navigation-label" className="brain-more-section-label">
                {t(language, "shell.menu.manage")}
              </span>
              <nav className="brain-more-nav" aria-label={t(language, "shell.nav.utility")}>
                {secondaryRoutes.map((item) => {
                  const Icon = item.icon;
                  return (
                    <a
                      key={item.id}
                      className={`brain-more-nav-item brain-sidebar-item${item.id === active ? " is-active" : ""}`}
                      href={`#/${item.path}`}
                      aria-current={item.id === active ? "page" : undefined}
                      onClick={() => closeMenu(false)}
                    >
                      <Icon className="nav-icon" aria-hidden="true" />
                      <span>{t(language, item.labelKey)}</span>
                    </a>
                  );
                })}
              </nav>
            </section>

            <section
              className="brain-more-section brain-more-utilities brain-sidebar-foot"
              aria-labelledby="brain-more-workspace-label"
            >
              <span id="brain-more-workspace-label" className="brain-more-section-label brain-sidebar-section-label">
                {t(language, "shell.menu.workspace")}
              </span>
              <WorkspaceProfileSwitcher language={language} />
              <label className="spatial-quality">
                {t(language, "spatial.quality")}
                <select value={layout.quality} onChange={(event) => layout.setQuality(event.target.value)}>
                  {qualities.map((key) => <option key={key} value={key}>{t(language, `spatial.${key}`)}</option>)}
                </select>
              </label>
              <VsCodeSyncStatus language={language} />
              <AdminAccessGate language={language} />
            </section>
          </div>
        </>
      ) : null}

      <Content
        id="brain-main-content"
        className="brain-shell-content"
        tabIndex={-1}
        {...(!contentOwnsMain ? { "aria-label": t(language, "brain.title") } : {})}
      >
        <SpatialQuality.Provider value={layout.quality}>{children}</SpatialQuality.Provider>
      </Content>

      <nav className="brain-mobile-nav" aria-label={t(language, "shell.menu.nav")}>
        {primaryRoutes.map((item) => {
          const Icon = item.icon;
          return (
            <a
              key={item.id}
              className={`brain-mobile-nav-item${item.id === active ? " is-active" : ""}`}
              href={`#/${item.path}`}
              aria-current={item.id === active ? "page" : undefined}
            >
              <Icon className="nav-icon" aria-hidden="true" />
              <span>{t(language, item.labelKey)}</span>
            </a>
          );
        })}
        <button
          ref={mobileMenuButtonRef}
          type="button"
          className={`brain-mobile-nav-item brain-mobile-menu-button${
            menuOpen || secondaryIsActive ? " is-active" : ""
          }`}
          aria-expanded={menuOpen}
          aria-controls="brain-more-popover"
          aria-haspopup="dialog"
          aria-label={t(language, menuOpen ? "shell.menu.close" : "shell.menu.open")}
          onClick={(event) => toggleMenu(event.currentTarget)}
        >
          <Ellipsis className="nav-icon" aria-hidden="true" />
          <span>{t(language, "shell.menu.title")}</span>
        </button>
      </nav>
    </div>
  );
}

function VsCodeSyncStatus({ language }: { language: Language }) {
  const mode = useAppStore((state) => state.mode);
  if (mode === "basic") return null;
  return <VsCodeSyncStatusInner language={language} />;
}

function VsCodeSyncStatusInner({ language }: { language: Language }) {
  const bridge = useQuery({
    queryKey: ["workspaceVscodeStatus"],
    queryFn: latticeApi.workspaceVscodeStatus,
    refetchInterval: 15000,
  });
  const index = useQuery({
    queryKey: ["index"],
    queryFn: latticeApi.indexStatus,
    refetchInterval: 15000,
  });
  const data = bridge.data?.data as Record<string, unknown> | undefined;
  const lastSeen = Number(data?.last_seen_ms || 0);
  const connected = Boolean(data?.connected) || (lastSeen > 0 && Date.now() - lastSeen < 60000);
  const indexData = index.data?.data as Record<string, unknown> | undefined;
  const indexStatus = String(indexData?.status || indexData?.state || "");
  const indexing = /index|build|running|pending/i.test(indexStatus);
  const state = bridge.isLoading
    ? "checking"
    : !connected
      ? "offline"
      : indexing
        ? "indexing"
        : "synced";
  const labelKey = `shell.sync.${state}`;
  const detail = connected
    ? t(language, "shell.sync.detail")
    : t(language, "shell.sync.detailOffline");

  return (
    <button
      type="button"
      className={`vscode-sync-status is-${state}`}
      aria-label={`${t(language, "shell.sync.label")}: ${t(language, labelKey)}`}
      title={`${t(language, "shell.sync.label")}: ${t(language, labelKey)}\n${detail}`}
      onClick={() => {
        window.location.hash = "/settings";
      }}
    >
      <span className="vscode-sync-dot" aria-hidden="true" />
      <span className="vscode-sync-copy">
        <strong>{t(language, "shell.sync.label")}</strong>
        <small>{t(language, labelKey)}</small>
      </span>
    </button>
  );
}
