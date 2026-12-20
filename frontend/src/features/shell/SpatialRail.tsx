import { PanelLeft } from "lucide-react";
import { primaryRoutes, secondaryRoutes } from "@/routes";
import { useAppStore } from "@/store/appStore";
import { t } from "@/i18n";

type Props = { active: string; collapsed: boolean; onToggle: () => void };

export function SpatialRail({ active, collapsed, onToggle }: Props) {
  const language = useAppStore((state) => state.language);
  const toggle = t(language, collapsed ? "shell.expand" : "shell.collapse");
  function link({ id, path, icon: Icon, labelKey }: (typeof primaryRoutes)[number] | (typeof secondaryRoutes)[number]) {
    const label = t(language, labelKey);
    return (
      <a key={id} href={`#/${path}`} title={label} aria-label={label} aria-current={id === active ? "page" : undefined}>
        <Icon aria-hidden="true" />
        <span>{label}</span>
      </a>
    );
  }

  return (
    <div className="spatial-rail">
      <nav aria-label={t(language, "shell.menu.nav")}>
        <button type="button" title={toggle} aria-label={toggle} aria-expanded={!collapsed} onClick={onToggle}>
          <PanelLeft aria-hidden="true" />
        </button>
        {primaryRoutes.map(link)}
      </nav>
      <nav className="brain-utility-quick-nav" aria-label={t(language, "shell.nav.utility")}>
        {secondaryRoutes.map(link)}
      </nav>
    </div>
  );
}
