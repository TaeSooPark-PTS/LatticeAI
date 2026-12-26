import { FrameLoop } from "@/lib/frameLoop";
import { centerOf, type Board, type Card } from "./board";
import { drawBoard, readCanvasPalette, viewportOf, type Camera, type CanvasCopy, type CardViews, type DrawStats } from "./drawBoard";

export const MIN_SCALE = 0.02;
export const MAX_SCALE = 3;
const FIT_MARGIN = 40;
const DRAG_THRESHOLD = 4;
const PAN_STEP = 60;
const NUDGE_STEP = 10;

type Drag = {
  pointer: number;
  x: number;
  y: number;
  moved: boolean;
  before: Card[] | null;
};

export type CanvasEvents = { selected: () => void; edited: () => void };

export class CanvasController {
  camera: Camera = { x: 0, y: 0, scale: 1 };
  readonly selection = new Set<string>();
  stats: DrawStats = { cards: 0, links: 0, detail: "full" };
  private context: CanvasRenderingContext2D;
  private width = 1;
  private height = 1;
  private ratio = 1;
  private palette = readCanvasPalette();
  private views: CardViews = { segments: new Map(), media: new Map() };
  private drag: Drag | null = null;
  private fitted = false;
  private loop = new FrameLoop(() => this.draw());
  private observer = new ResizeObserver(() => this.resize());

  constructor(
    private canvas: HTMLCanvasElement,
    readonly board: Board,
    private copy: CanvasCopy,
    private events: CanvasEvents,
  ) {
    const context = canvas.getContext("2d");
    if (!context) throw new Error("2D canvas is unavailable");
    this.context = context;
    canvas.addEventListener("wheel", this.wheel, { passive: false });
    canvas.addEventListener("pointerdown", this.press);
    canvas.addEventListener("pointermove", this.move);
    canvas.addEventListener("pointerup", this.release);
    canvas.addEventListener("pointercancel", this.release);
    canvas.addEventListener("keydown", this.key);
    this.observer.observe(canvas);
    this.resize();
  }

  dispose() {
    this.finishDrag();
    this.loop.stop();
    this.observer.disconnect();
    this.canvas.removeEventListener("wheel", this.wheel);
    this.canvas.removeEventListener("pointerdown", this.press);
    this.canvas.removeEventListener("pointermove", this.move);
    this.canvas.removeEventListener("pointerup", this.release);
    this.canvas.removeEventListener("pointercancel", this.release);
    this.canvas.removeEventListener("keydown", this.key);
  }

  restyle(copy: CanvasCopy) {
    this.copy = copy;
    this.palette = readCanvasPalette();
    this.loop.invalidate();
  }

  show(views: CardViews) {
    this.views = views;
    this.loop.invalidate();
  }

  center() {
    return { x: (this.width / 2 - this.camera.x) / this.camera.scale, y: (this.height / 2 - this.camera.y) / this.camera.scale };
  }

  look(camera: Camera) {
    this.camera = camera;
    this.loop.invalidate();
  }

  pan(dx: number, dy: number) {
    this.look({ ...this.camera, x: this.camera.x + dx, y: this.camera.y + dy });
  }

  zoom(factor: number, x = this.width / 2, y = this.height / 2) {
    const scale = Math.max(MIN_SCALE, Math.min(MAX_SCALE, this.camera.scale * factor));
    const ratio = scale / this.camera.scale;
    this.look({ scale, x: x - (x - this.camera.x) * ratio, y: y - (y - this.camera.y) * ratio });
  }

  fit() {
    const box = this.board.bounds();
    if (!box) {
      this.look({ x: this.width / 2, y: this.height / 2, scale: 1 });
      return;
    }
    const scale = Math.max(MIN_SCALE, Math.min(
      1,
      (this.width - FIT_MARGIN) / (box.maxX - box.minX),
      (this.height - FIT_MARGIN) / (box.maxY - box.minY),
    ));
    const middle = centerOf(box);
    this.look({ scale, x: this.width / 2 - middle.x * scale, y: this.height / 2 - middle.y * scale });
  }

  focus(id: string) {
    const middle = centerOf(this.board.cards.get(id)!);
    const scale = Math.max(this.camera.scale, 1);
    this.select([id]);
    this.look({ scale, x: this.width / 2 - middle.x * scale, y: this.height / 2 - middle.y * scale });
  }

  select(ids: Iterable<string>) {
    this.selection.clear();
    for (const id of ids) this.selection.add(id);
    this.events.selected();
    this.loop.invalidate();
  }

  edited() {
    for (const id of [...this.selection]) if (!this.board.cards.has(id)) this.selection.delete(id);
    this.events.edited();
    this.loop.invalidate();
  }

  removeSelected() {
    this.board.remove(this.selection);
    this.edited();
  }

  private resize() {
    this.width = Math.max(1, this.canvas.clientWidth);
    this.height = Math.max(1, this.canvas.clientHeight);
    this.ratio = Math.min(window.devicePixelRatio, 2);
    this.canvas.width = Math.round(this.width * this.ratio);
    this.canvas.height = Math.round(this.height * this.ratio);
    if (!this.fitted) {
      this.fitted = this.canvas.clientWidth > 0;
      this.fit();
    }
    this.draw();
  }

  private draw() {
    this.stats = drawBoard(this.context, {
      board: this.board,
      camera: this.camera,
      width: this.width,
      height: this.height,
      ratio: this.ratio,
      selection: this.selection,
      views: this.views,
      palette: this.palette,
      copy: this.copy,
    });
  }

  private locate(event: MouseEvent) {
    const box = this.canvas.getBoundingClientRect();
    return { x: event.clientX - box.left, y: event.clientY - box.top };
  }

  private wheel = (event: WheelEvent) => {
    event.preventDefault();
    const unit = event.deltaMode === WheelEvent.DOM_DELTA_LINE ? 16 : 1;
    if (event.ctrlKey || event.metaKey) {
      const { x, y } = this.locate(event);
      this.zoom(Math.exp(-event.deltaY * unit * 0.01), x, y);
    } else {
      this.pan(-event.deltaX * unit, -event.deltaY * unit);
    }
  };

  private press = (event: PointerEvent) => {
    if (event.button !== 0 || this.drag) return;
    const { x, y } = this.locate(event);
    const area = viewportOf({ camera: this.camera, width: this.width, height: this.height });
    const card = this.board.at(area.minX + x / this.camera.scale, area.minY + y / this.camera.scale);
    if (card && event.shiftKey) {
      const next = new Set(this.selection);
      if (!next.delete(card.id)) next.add(card.id);
      this.select(next);
    } else if (!card) {
      if (!event.shiftKey) this.select([]);
    } else if (!this.selection.has(card.id)) {
      this.select([card.id]);
    }
    const holding = card !== undefined && this.selection.has(card.id);
    this.drag = { pointer: event.pointerId, x, y, moved: false, before: holding ? [] : null };
    this.canvas.setPointerCapture?.(event.pointerId);
  };

  private move = (event: PointerEvent) => {
    const { drag } = this;
    if (!drag || drag.pointer !== event.pointerId) return;
    const { x, y } = this.locate(event);
    const dx = x - drag.x;
    const dy = y - drag.y;
    if (!drag.moved && Math.hypot(dx, dy) < DRAG_THRESHOLD) return;
    drag.x = x;
    drag.y = y;
    if (drag.before) {
      const before = this.board.shift(this.selection, dx / this.camera.scale, dy / this.camera.scale);
      if (!drag.moved) drag.before = before;
      this.loop.invalidate();
    } else {
      this.pan(dx, dy);
    }
    drag.moved = true;
  };

  private release = (event: PointerEvent) => {
    if (this.drag?.pointer === event.pointerId) this.finishDrag();
  };

  private finishDrag() {
    const { drag } = this;
    this.drag = null;
    if (!drag?.moved || !drag.before) return;
    this.board.settle(drag.before);
    this.edited();
  }

  private key = (event: KeyboardEvent) => {
    if (this.drag) return;
    const horizontal = Number(event.key === "ArrowRight") - Number(event.key === "ArrowLeft");
    const vertical = Number(event.key === "ArrowDown") - Number(event.key === "ArrowUp");
    if (horizontal || vertical) {
      if (this.selection.size) {
        this.board.settle(this.board.shift(this.selection, horizontal * NUDGE_STEP, vertical * NUDGE_STEP));
        this.edited();
      } else {
        this.pan(-horizontal * PAN_STEP, -vertical * PAN_STEP);
      }
    } else if (event.key === "+" || event.key === "=") this.zoom(1.25);
    else if (event.key === "-") this.zoom(0.8);
    else if (event.key === "0") this.fit();
    else if (event.key === "Escape") this.select([]);
    else if (event.key === "Delete" || event.key === "Backspace") this.removeSelected();
    else return;
    event.preventDefault();
  };
}
