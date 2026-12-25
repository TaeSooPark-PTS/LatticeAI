const PART = 0.8;

function scroller(): Element {
  let element = document.elementFromPoint?.(window.innerWidth / 2, window.innerHeight / 2) ?? null;
  while (element) {
    if (element.scrollHeight > element.clientHeight && /auto|scroll/.test(getComputedStyle(element).overflowY)) return element;
    element = element.parentElement;
  }
  return document.scrollingElement ?? document.documentElement;
}

export function scrollPage(way: "up" | "down") {
  scroller().scrollBy?.({ top: window.innerHeight * (way === "down" ? PART : -PART), behavior: "smooth" });
}
