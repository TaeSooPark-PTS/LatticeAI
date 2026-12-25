const DAY = /^\d{4}-\d{2}-\d{2}$/;
const STAMP = /^\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}/;
const WITHOUT_ZONE = /^\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}(:\d{2}(\.\d+)?)?$/;

const two = (value: number) => String(value).padStart(2, "0");

export function storedMs(stamp: string | null | undefined): number {
  const text = (stamp ?? "").trim();
  if (DAY.test(text)) return new Date(`${text}T00:00:00`).getTime();
  return Date.parse(WITHOUT_ZONE.test(text) ? `${text.replace(" ", "T")}Z` : text);
}

export function localMinute(stamp: string | null | undefined): string {
  const text = (stamp ?? "").trim();
  const at = new Date(storedMs(text));
  if (!STAMP.test(text) || Number.isNaN(at.getTime())) return text;
  return `${localDay(text)} ${two(at.getHours())}:${two(at.getMinutes())}`;
}

export function localDay(stamp: string | null | undefined): string {
  const text = (stamp ?? "").trim();
  const at = new Date(storedMs(text));
  if (!STAMP.test(text) || Number.isNaN(at.getTime())) return text;
  return `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())}`;
}
