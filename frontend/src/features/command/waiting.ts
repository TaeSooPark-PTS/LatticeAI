let waits = false;

export const commandIsWaiting = () => waits;

export function setCommandWaiting(waiting: boolean) {
  waits = waiting;
}

export const asksForCommand = (event: KeyboardEvent) =>
  (event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k";

function keep(event: KeyboardEvent) {
  if (!asksForCommand(event)) return;
  event.preventDefault();
  waits = true;
}

export const listenBeforeTheApp = () => window.addEventListener("keydown", keep);

export function takeWaitingCommand() {
  window.removeEventListener("keydown", keep);
  const waited = waits;
  waits = false;
  return waited;
}
