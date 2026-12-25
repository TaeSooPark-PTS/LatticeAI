export function hiddenRanges(hidden: ReadonlySet<number>): [number, number][] {
  const ranges: [number, number][] = [];
  for (const at of [...hidden].sort((one, other) => one - other)) {
    const last = ranges.at(-1);
    if (last?.[1] === at) last[1] = at + 1;
    else ranges.push([at, at + 1]);
  }
  return ranges;
}

export function placesOf(pieces: string[], words: string): number[] {
  const wanted = words.trim().toLowerCase();
  if (!wanted) return [];
  const lowered = pieces.map((piece) => piece.toLowerCase());
  const text = lowered.join("");
  const found: number[] = [];
  let start = 0;
  let next = text.indexOf(wanted);
  lowered.forEach((piece, at) => {
    const end = start + piece.length;
    let isTouched = false;
    while (next >= 0 && next < end) {
      isTouched = true;
      if (next + wanted.length > end) break;
      next = text.indexOf(wanted, next + wanted.length);
    }
    if (isTouched) found.push(at);
    start = end;
  });
  return found;
}
