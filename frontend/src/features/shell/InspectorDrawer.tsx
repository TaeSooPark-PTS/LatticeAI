import { useLayoutEffect, useRef, type ReactNode } from "react";
import { X } from "lucide-react";
import "@/i18n/spatial";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";

type Props = { title: string; children: ReactNode; onClose: () => void };

export function InspectorDrawer({ title, children, onClose }: Props) {
  const language = useAppStore((state) => state.language);
  const close = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    const previous = document.activeElement;
    close.current!.focus();
    return () => {
      if (previous instanceof HTMLElement) previous.focus();
    };
  }, []);
  return (
    <aside className="spatial-inspector" aria-label={title} onKeyDown={(event) => {
      if (event.key === "Escape") onClose();
    }}>
      <header>
        <h2>{title}</h2>
        <button ref={close} type="button" aria-label={t(language, "spatial.close")} onClick={onClose}>
          <X aria-hidden="true" />
        </button>
      </header>
      {children}
    </aside>
  );
}
