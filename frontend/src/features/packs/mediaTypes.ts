const byEnding: Record<string, string> = {
  arrow: "application/vnd.apache.arrow.file",
  arrows: "application/vnd.apache.arrow.stream",
  atom: "application/atom+xml",
  csv: "text/csv",
  dxf: "image/vnd.dxf",
  fcpxml: "application/vnd.apple.fcpxml",
  geojson: "application/geo+json",
  gz: "application/gzip",
  icc: "application/vnd.iccprofile",
  ics: "text/calendar",
  ipynb: "application/x-ipynb+json",
  json: "application/json",
  jsonl: "application/x-ndjson",
  log: "text/x-log",
  mid: "audio/midi",
  parquet: "application/vnd.apache.parquet",
  pdf: "application/pdf",
  rss: "application/rss+xml",
  srt: "application/x-subrip",
  sqlite: "application/vnd.sqlite3",
  tsv: "text/tab-separated-values",
  ttf: "font/ttf",
  txt: "text/plain",
  vtt: "text/vtt",
  xml: "text/xml",
  y4m: "video/x-yuv4mpeg",
};

const covers = (pattern: string, type: string) => (pattern.endsWith("/*") ? type.startsWith(pattern.slice(0, -1)) : pattern === type);

export function mediaTypeFor(file: { name: string; type: string }, accepted: string[]): string {
  const ending = file.name.slice(file.name.lastIndexOf(".") + 1).toLowerCase();
  const guesses = [byEnding[ending], file.type.split(";")[0]].filter((type): type is string => Boolean(type));
  const fits = guesses.find((type) => accepted.some((pattern) => covers(pattern, type)));
  if (fits) return fits;
  if (accepted.includes("application/octet-stream")) return "application/octet-stream";
  return accepted.find((pattern) => !pattern.endsWith("/*")) ?? guesses[0] ?? "application/octet-stream";
}
