let waits = false;

export const commandIsWaiting = () => waits;

export function setCommandWaiting(waiting: boolean) {
  waits = waiting;
}
