import * as React from "react";

let holds = 0;

export const isHeld = () => holds > 0;

export function hold(): () => void {
  let on = true;
  holds += 1;
  return () => {
    if (!on) return;
    on = false;
    holds -= 1;
  };
}

export function holding<A extends unknown[], T>(work: (...given: A) => Promise<T>): (...given: A) => Promise<T> {
  return async (...given) => {
    const letGo = hold();
    try {
      return await work(...given);
    } finally {
      letGo();
    }
  };
}

export function useHold(wanted: boolean) {
  React.useEffect(() => (wanted ? hold() : undefined), [wanted]);
}
