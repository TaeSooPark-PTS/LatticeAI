import * as React from "react";
import { Button } from "@/components/ui/button";
import { t, type Language } from "@/i18n";
import { scrollPage } from "@/lib/pageScroll";
import { askLab } from "./labs";

const WIDTH = 96;
const HEIGHT = 72;
const EVERY_MS = 125;
const TOGETHER = 8;
const ASK_AFTER = 4;
const REST_MS = 1_200;
const STILL = 3;

type Movement = "left" | "right" | "up" | "down" | "hold";
const pages = ["/brain", "/capture", "/memory", "/chronicle", "/knowledge-graph", "/review", "/settings"];

function turnPage(by: 1 | -1) {
  const now = window.location.hash.replace(/^#/, "");
  const at = Math.max(0, pages.findIndex((page) => now.startsWith(page)));
  window.location.hash = pages[(at + by + pages.length) % pages.length]!;
}

function withoutAlpha(pixels: Uint8ClampedArray): Uint8Array {
  const rgb = new Uint8Array(WIDTH * HEIGHT * 3);
  for (let at = 0; at < WIDTH * HEIGHT; at += 1) rgb.set(pixels.subarray(at * 4, at * 4 + 3), at * 3);
  return rgb;
}

function difference(one: Uint8Array, other: Uint8Array): number {
  let sum = 0;
  for (let at = 0; at < one.length; at += 1) sum += Math.abs(one[at]! - other[at]!);
  return sum / one.length;
}

function base64(pictures: Uint8Array[]): string {
  let text = "";
  for (const picture of pictures) {
    for (let at = 0; at < picture.length; at += 0x3000) text += String.fromCharCode(...picture.subarray(at, at + 0x3000));
  }
  return btoa(text);
}

export function watchHand(picture: () => Uint8Array | null, onMovement: (movement: Movement) => void): () => void {
  let pictures: Uint8Array[] = [];
  let fresh = 0;
  let asking = false;
  let restUntil = 0;
  let nothingIn: Uint8Array | null = null;
  let left = false;

  const ask = async () => {
    const sent = pictures;
    asking = true;
    fresh = 0;
    const answer = await askLab<{ movement: Movement | null }>("hand-gesture-cmd", "read", { width: WIDTH, height: HEIGHT, pictures: base64(sent) }).catch(() => null);
    asking = false;
    if (left) return;
    const movement = answer?.movement ?? null;
    nothingIn = movement ? null : sent.at(-1) ?? null;
    if (!movement) return;
    pictures = [];
    restUntil = Date.now() + REST_MS;
    onMovement(movement);
  };

  const timer = window.setInterval(() => {
    if (Date.now() < restUntil) return;
    const next = picture();
    if (!next) return;
    pictures = [...pictures, next].slice(-TOGETHER);
    fresh += 1;
    if (asking || pictures.length < TOGETHER || fresh < ASK_AFTER) return;
    const known = nothingIn;
    if (known && pictures.every((one) => difference(one, known) < STILL)) return;
    void ask();
  }, EVERY_MS);
  return () => {
    left = true;
    window.clearInterval(timer);
  };
}

export function HandMoves({ language }: { language: Language }) {
  const video = React.useRef<HTMLVideoElement>(null);
  const [stream, setStream] = React.useState<MediaStream | null>(null);
  const [notice, setNotice] = React.useState<"refused" | "held" | null>(null);
  const [last, setLast] = React.useState<Movement | null>(null);
  const here = React.useRef(true);
  React.useEffect(() => {
    here.current = true;
    return () => { here.current = false; };
  }, []);

  React.useEffect(() => {
    const element = video.current;
    if (!stream || !element) return;
    const canvas = document.createElement("canvas");
    canvas.width = WIDTH;
    canvas.height = HEIGHT;
    const paper = canvas.getContext("2d", { willReadFrequently: true });
    element.srcObject = stream;
    void element.play()?.catch(() => undefined);
    const stop = () => setStream(null);
    const leave = watchHand(() => {
      if (!paper || !element.videoWidth) return null;
      paper.drawImage(element, 0, 0, WIDTH, HEIGHT);
      return withoutAlpha(paper.getImageData(0, 0, WIDTH, HEIGHT).data);
    }, (movement) => {
      setLast(movement);
      if (movement === "hold") {
        setNotice("held");
        stop();
      } else if (movement === "up" || movement === "down") scrollPage(movement);
      else turnPage(movement === "right" ? 1 : -1);
    });
    const hidden = () => { if (document.hidden) stop(); };
    document.addEventListener("visibilitychange", hidden);
    stream.getVideoTracks().forEach((track) => track.addEventListener("ended", stop));
    return () => {
      leave();
      document.removeEventListener("visibilitychange", hidden);
      stream.getTracks().forEach((track) => track.stop());
    };
  }, [stream]);

  const start = async () => {
    setNotice(null);
    setLast(null);
    try {
      const opened = await navigator.mediaDevices.getUserMedia({ audio: false, video: { width: { ideal: 320 }, height: { ideal: 240 }, frameRate: { ideal: 15 } } });
      if (here.current) setStream(opened);
      else opened.getTracks().forEach((track) => track.stop());
    } catch {
      if (here.current) setNotice("refused");
    }
  };

  return (
    <section className="labs-card" aria-label={t(language, "labs.hand.name")}>
      <video ref={video} hidden muted playsInline />
      <p role="status">{t(language, stream ? (last ? `labs.hand.did.${last}` : "labs.hand.on") : notice ? `labs.hand.${notice}` : "labs.hand.off")}</p>
      {stream ? <p className="text-xs text-muted-foreground">{t(language, "labs.hand.help")}</p> : null}
      <Button size="sm" variant="outline" onClick={() => (stream ? setStream(null) : void start())}>{t(language, stream ? "labs.hand.stop" : "labs.hand.start")}</Button>
    </section>
  );
}
