import * as React from "react";
import { canvasBoards, canvasSources } from "@/api/canvas";
import KnowledgeCanvas from "./KnowledgeCanvas";

export default function ConnectedCanvas(props: Pick<React.ComponentProps<typeof KnowledgeCanvas>, "graph" | "language" | "refresh">) {
  return <KnowledgeCanvas {...props} sources={canvasSources} boards={canvasBoards} />;
}
