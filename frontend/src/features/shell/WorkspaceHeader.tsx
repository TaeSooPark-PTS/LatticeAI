import { Brain, Ellipsis, Moon, Search, Sun } from "lucide-react";
import { WorkspaceProfileSwitcher } from "@/components/WorkspaceProfileSwitcher";
import { LanguageSwitcher } from "@/components/LanguageSwitcher";
import { BrainVitalPill } from "@/components/BrainVitalPill";
import { ScreenLight } from "@/features/screen/ScreenLight";
import { useAppStore } from "@/store/appStore";
import { t } from "@/i18n";
import type { useShellMenu } from "@/hooks/useAppBootstrap";

export function WorkspaceHeader({ menuOpen, desktopMenuButtonRef, toggleMenu }: ReturnType<typeof useShellMenu>) {
  const language = useAppStore((state) => state.language);
  const theme = useAppStore((state) => state.theme);
  const setTheme = useAppStore((state) => state.setTheme);
  return (
    <header className="brain-topbar">
      <a className="brain-shell-brand" href="#/brain" aria-label={t(language, "brain.title")}>
        <span className="brain-shell-brand-mark" aria-hidden="true">
          <Brain aria-hidden="true" />
        </span>
        <span className="spatial-brand-name">{t(language, "shell.brand")}</span>
      </a>
      <span className="brain-local-badge" data-testid="brain-local-badge">
        {t(language, "shell.localBadge")}
      </span>
      <BrainVitalPill language={language} />
      <ScreenLight language={language} />

      <div className="spatial-workspace"><WorkspaceProfileSwitcher language={language} /></div>

      <button
        type="button"
        className="brain-theme-toggle brain-command-button"
        data-testid="topbar-command-button"
        aria-label={t(language, "command.title")}
        aria-haspopup="dialog"
        title={t(language, "command.title")}
        onClick={() => window.dispatchEvent(new Event("lattice:open-command"))}
      >
        <Search aria-hidden="true" />
        <kbd>{t(language, "shell.shortcut")}</kbd>
      </button>

      <div className="brain-shell-actions">
        <LanguageSwitcher compact />
        <button
          type="button"
          className="brain-theme-toggle"
          data-testid="topbar-theme-toggle"
          aria-label={t(language, theme === "dark" ? "shell.theme.toLight" : "shell.theme.toDark")}
          title={t(language, theme === "dark" ? "shell.theme.toLight" : "shell.theme.toDark")}
          onClick={() => setTheme(theme === "dark" ? "light" : "dark")}
        >
          {theme === "dark" ? <Sun aria-hidden="true" /> : <Moon aria-hidden="true" />}
        </button>
        <button
          ref={desktopMenuButtonRef}
          type="button"
          className={`brain-more-button brain-menu-button${menuOpen ? " is-open" : ""}`}
          aria-expanded={menuOpen}
          aria-controls="brain-more-popover"
          aria-haspopup="dialog"
          aria-label={t(language, menuOpen ? "shell.menu.close" : "shell.menu.open")}
          onClick={(event) => toggleMenu(event.currentTarget)}
        >
          <Ellipsis aria-hidden="true" />
          <span>{t(language, "shell.menu.title")}</span>
        </button>
      </div>
    </header>
  );
}
