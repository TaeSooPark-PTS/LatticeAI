import * as React from "react";
import cytoscape, { type Core, type StylesheetJson } from "cytoscape";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import type { ExplorerModel } from "./graphExplorer";
import { drawnOver, graphGroupColor, resolveTokenColor } from "./graphExplorer";

function canvasTheme() {
  return {
    ink: resolveTokenColor("--fg", "43 26% 94%"),
    field: resolveTokenColor("--bg", "92 6% 8%"),
    // WHY: cytoscape draws every arrowhead twice when an edge is see-through.
    edge: drawnOver(resolveTokenColor("--border-strong", "90 8% 28%"), resolveTokenColor("--surface-sunken", "228 32% 5%"), 0.72),
    match: resolveTokenColor("--brain-halo", "40 54% 72%"),
    connected: resolveTokenColor("--brain-core", "36 60% 56%"),
    focus: resolveTokenColor("--primary", "163 38% 52%"),
  };
}

function canvasStyle(): StylesheetJson {
  const paint = canvasTheme();
  return [
        {
          selector: "node",
          style: {
            "background-color": "data(color)",
            "border-color": "data(borderColor)",
            "border-width": 1.5,
            color: paint.ink,
            label: "data(displayLabel)",
            "font-size": 10,
            "min-zoomed-font-size": 7,
            "font-weight": 600,
            "text-outline-color": paint.field,
            "text-outline-width": 2.5,
            width: "data(size)",
            height: "data(size)",
            "overlay-opacity": 0,
          },
        },
        {
          selector: "node.cluster",
          style: {
            shape: "round-rectangle",
            "background-opacity": 0.46,
            "border-width": 2,
            "font-size": 12,
            "text-valign": "center",
            "text-halign": "center",
          },
        },
        ...["knowledge", "source", "activity", "memory", "people", "system", "other"].map((group) => ({
          selector: `node[groupId = "${group}"]`,
          style: { "background-color": graphGroupColor(group) },
        })),
        {
          selector: "node.selected",
          style: {
            "border-width": 4,
            "border-color": paint.focus,
          },
        },
        {
          selector: "node.match",
          style: {
            "border-width": 4,
            "border-color": paint.match,
          },
        },
        {
          selector: "node.kb-focus",
          style: {
            "border-width": 4,
            "border-color": paint.ink,
          },
        },
        {
          selector: "edge",
          style: {
            width: "data(width)",
            "line-color": paint.edge,
            "target-arrow-shape": "triangle",
            "target-arrow-color": paint.edge,
            "curve-style": "bezier",
            "arrow-scale": 0.7,
          },
        },
        {
          selector: "edge.connected",
          style: {
            width: 2.6,
            "line-color": paint.connected,
            "target-arrow-color": paint.connected,
          },
        },
      ];
}

export function CytoscapeGraph({
  model,
  selectedId,
  onSelect,
  fitSignal,
  ariaLabel,
}: {
  model: ExplorerModel;
  selectedId: string | null;
  onSelect: (id: string | null) => void;
  fitSignal: number;
  ariaLabel?: string;
}) {
  const language = useAppStore((state) => state.language);
  const hostRef = React.useRef<HTMLDivElement | null>(null);
  const cyRef = React.useRef<Core | null>(null);
  const [kbIndex, setKbIndex] = React.useState<number | null>(null);
  React.useEffect(() => {
    if (!hostRef.current) return;
    const preset = model.elements.every((element) => element.data.source !== undefined || element.position !== undefined);
    const host = hostRef.current;
    delete host.dataset.layout;
    const chunked = preset && model.elements.length > 512;
    cyRef.current?.destroy();
    const cy = cytoscape({
      container: host,
      elements: chunked ? [] : model.elements,
      style: canvasStyle(),
      layout: preset ? { name: "preset", fit: !chunked, padding: 32 } : {
        name: "cose",
        animate: false,
        idealEdgeLength: 120,
        nodeRepulsion: 5800,
        gravity: 0.28,
        numIter: 1200,
        fit: true,
        padding: 32,
      },
      maxZoom: 1.4,
    });
    cyRef.current = cy;
    if (cy.zoom() > 1.4) {
      cy.zoom(1.4);
      cy.center();
    }
    cy.on("tap", "node", (event) => onSelect(String(event.target.id())));
    cy.on("tap", (event) => {
      if (event.target === cy) onSelect(null);
    });
    setKbIndex(null);
    let frame = 0;
    if (chunked) {
      let offset = 0;
      const populate = () => {
        const next = offset + 24;
        cy.batch(() => {
          cy.add(model.elements.slice(offset, next));
        });
        offset = next;
        if (offset < model.elements.length) {
          frame = requestAnimationFrame(populate);
        } else {
          frame = requestAnimationFrame(() => {
            cy.fit(undefined, 32);
            host.dataset.layout = "preset";
          });
        }
      };
      frame = requestAnimationFrame(populate);
    } else {
      host.dataset.layout = preset ? "preset" : "cose";
    }
    return () => {
      cancelAnimationFrame(frame);
      cy.destroy();
      cyRef.current = null;
    };
  }, [model.elements, onSelect]);

  React.useEffect(() => useAppStore.subscribe((current, previous) => {
    if (current.theme !== previous.theme || current.paletteRevision !== previous.paletteRevision) cyRef.current?.style(canvasStyle()).update();
  }), []);

  React.useEffect(() => {
    if (!cyRef.current) return;
    cyRef.current.fit(undefined, 32);
    if (cyRef.current.zoom() > 1.4) {
      cyRef.current.zoom(1.4);
      cyRef.current.center();
    }
  }, [fitSignal]);

  React.useEffect(() => {
    if (!cyRef.current || !selectedId) return;
    const node = cyRef.current.getElementById(selectedId);
    if (node.length) {
      cyRef.current.animate({ center: { eles: node }, zoom: Math.min(Math.max(cyRef.current.zoom(), 1.15), 1.4) }, { duration: 180 });
    }
  }, [selectedId]);

  const kbNode = kbIndex !== null ? model.visibleNodes[kbIndex] : undefined;

  React.useEffect(() => {
    const cy = cyRef.current;
    if (!cy) return;
    cy.nodes().removeClass("kb-focus");
    if (!kbNode) return;
    const element = cy.getElementById(kbNode.id);
    if (element.length) {
      element.addClass("kb-focus");
      cy.animate({ center: { eles: element } }, { duration: 120 });
    }
  }, [kbNode]);

  const onKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    const count = model.visibleNodes.length;
    if (!count) return;
    const move = (next: number) => {
      event.preventDefault();
      setKbIndex(((next % count) + count) % count);
    };
    if (event.key === "ArrowRight" || event.key === "ArrowDown") {
      move(kbIndex === null ? 0 : kbIndex + 1);
    } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
      move(kbIndex === null ? count - 1 : kbIndex - 1);
    } else if (event.key === "Home") {
      move(0);
    } else if (event.key === "End") {
      move(count - 1);
    } else if ((event.key === "Enter" || event.key === " ") && kbNode) {
      event.preventDefault();
      onSelect(kbNode.id);
    } else if (event.key === "Escape") {
      event.preventDefault();
      setKbIndex(null);
      onSelect(null);
    }
  };

  return (
    <div className="graph-cy-wrap">
      {model.visibleNodes.length <= 1 ? (
        <div className="graph-cy-hint">
          {t(language, "graph.search.hintSingle")}
        </div>
      ) : null}
      <div
        ref={hostRef}
        data-testid="brain-cytoscape"
        role="application"
        aria-label={ariaLabel}
        tabIndex={0}
        onKeyDown={onKeyDown}
        className="graph-cy-canvas"
      />
      <span className="sr-only" role="status" aria-live="polite">
        {kbNode ? kbNode.label : ""}
      </span>
    </div>
  );
}
