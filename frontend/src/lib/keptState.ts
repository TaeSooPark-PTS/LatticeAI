import * as React from "react";

type Kept = Record<string, string | null>;

const shown = new Map<string, string | null>();
let returned: Kept = {};

export const keptStates = (): Kept => Object.fromEntries(shown);

export function returnKeptStates(kept: Kept) {
  returned = kept;
  window.addEventListener("hashchange", () => { returned = {}; }, { once: true });
}

export function useKeptState<T extends string | null>(name: string, initial: T) {
  const [value, setValue] = React.useState<T>(() => (name in returned ? (returned[name] as T) : initial));
  React.useEffect(() => {
    shown.set(name, value);
    return () => void shown.delete(name);
  }, [name, value]);
  return [value, setValue] as const;
}
