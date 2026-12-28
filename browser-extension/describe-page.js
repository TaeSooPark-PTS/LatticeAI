(() => {
  const MOST_FORMS = 200;
  const MOST_FIELDS = 500;
  const MOST_ROOTS = 2_000;
  const PLACES = {
    terminal: ".xterm, .hterm, .wterm, .gotty, .ttyd, .jquery-terminal, .terminal-container, iframe[src*='hterm'], x-term",
    notebook: ".jp-Notebook, .notebook_app, #notebook-container, .code_cell, colab-shaded-scroller, .vscode-notebook",
    console: ".jp-CodeConsole, .devtools-console, .sql-console",
    code_editor: ".monaco-editor, .cm-editor, .CodeMirror, .ace_editor",
    remote_screen: "#noVNC_container, #noVNC_canvas, .guac-display, #rdp-canvas, canvas[data-remote-screen]",
  };
  const REMOTE_HOSTS = ["remotedesktop.google.com"];
  const cut = (value, limit) => String(value ?? "").replace(/\s+/g, " ").trim().slice(0, limit);

  function roots() {
    const found = [document];
    for (let index = 0; index < found.length && found.length < MOST_ROOTS; index += 1) {
      for (const element of found[index].querySelectorAll("*")) {
        if (!element.localName.includes("-") && !element.shadowRoot) continue;
        const inner = element.openOrClosedShadowRoot
          ?? globalThis.chrome?.dom?.openOrClosedShadowRoot?.(element)
          ?? element.shadowRoot;
        if (inner && found.length < MOST_ROOTS) found.push(inner);
      }
    }
    return found;
  }

  const all = (places, selector) => places.flatMap((root) => Array.from(root.querySelectorAll(selector)));

  function isVisible(element) {
    const style = getComputedStyle(element);
    if (style.display === "none" || style.visibility !== "visible" || Number(style.opacity) === 0) return false;
    const box = element.getBoundingClientRect();
    return box.width > 1 && box.height > 1;
  }

  function label(field) {
    const named = field.getAttribute("aria-label") || field.getAttribute("placeholder");
    return cut(Array.from(field.labels ?? []).map((element) => element.textContent).join(" ") || named, 1_000);
  }

  function describeField(field) {
    return {
      name: cut(field.getAttribute("name") || field.id, 500),
      type: cut(field.localName === "input" ? field.getAttribute("type") || "text" : field.localName, 50),
      label: label(field),
      autocomplete: cut(field.getAttribute("autocomplete"), 200),
      required: field.hasAttribute("required"),
      read_only: field.hasAttribute("readonly") || field.hasAttribute("disabled"),
      visible: field.getAttribute("type") !== "hidden" && isVisible(field),
    };
  }

  function describeForms(places) {
    const fields = all(places, "input, textarea, select").slice(0, MOST_FIELDS);
    const buttons = all(places, "button, input[type=submit], input[type=image]");
    const forms = [];
    for (const [index, form] of all(places, "form").entries()) {
      if (forms.length >= MOST_FORMS) break;
      const own = fields.filter((field) => field.form === form && !["submit", "image", "button", "reset"].includes(field.type));
      const senders = buttons.filter((button) => button.form === form && ["submit", "image"].includes(button.type));
      const told = {
        id: cut(form.getAttribute("id"), 400) || `form-${index}`,
        name: cut(form.getAttribute("aria-label") || form.getAttribute("name"), 500),
        action: String(form.getAttribute("action") ?? "").slice(0, 8_000),
        method: cut(form.getAttribute("method"), 20),
        role: cut(form.getAttribute("role"), 50),
        fields: own.map(describeField),
        submits: senders.slice(0, 50).map((button) => cut(button.textContent || button.getAttribute("value") || button.getAttribute("aria-label"), 500)),
      };
      forms.push(told);
      for (const button of senders.filter((sender) => sender.hasAttribute("formaction"))) {
        if (forms.length >= MOST_FORMS) break;
        forms.push({ ...told, id: `${told.id}-${forms.length}`, action: button.getAttribute("formaction").slice(0, 8_000) });
      }
    }
    const loose = fields.filter((field) => !field.form);
    if (loose.length && forms.length < MOST_FORMS) forms.push({ id: "page", fields: loose.map(describeField) });
    return forms;
  }

  function describePlaces(places) {
    const found = Object.entries(PLACES).filter(([, selector]) => all(places, selector).length).map(([place]) => place);
    if (REMOTE_HOSTS.includes(location.hostname) && !found.includes("remote_screen")) found.push("remote_screen");
    return found;
  }

  function describe() {
    const places = roots();
    const page = {
      url: location.href,
      origin: globalThis.origin,
      base: document.baseURI,
      title: String(document.title || "").slice(0, 2_000),
      forms: describeForms(places),
      places: describePlaces(places),
    };
    const seen = JSON.stringify(page);
    if (seen !== kept.seen) {
      kept.seen = seen;
      kept.revision = Math.max(kept.revision + 1, Date.now());
    }
    page.revision = kept.revision;
    return { page, loaded: Math.round(performance.timeOrigin), secret: places.length >= MOST_ROOTS || places.some((root) => root.querySelector('input[type="password" i]') !== null) };
  }

  const known = globalThis.latticePage;
  const kept = known ?? { seen: "", revision: 0 };
  if (!known) {
    globalThis.latticePage = kept;
    let waiting = false;
    const watcher = new MutationObserver(() => {
      if (waiting) return;
      waiting = true;
      const before = kept.seen;
      setTimeout(async () => {
        waiting = false;
        describe();
        if (kept.seen === before) return;
        const answer = await chrome.runtime.sendMessage({ lattice: "page-changed" }).catch(() => ({ stop: true }));
        if (answer?.stop) {
          watcher.disconnect();
          delete globalThis.latticePage;
        }
      }, 500);
    });
    watcher.observe(document, {
      subtree: true, childList: true, attributes: true, characterData: true,
      attributeFilter: ["action", "formaction", "name", "type", "class", "id", "hidden", "disabled", "readonly"],
    });
  }
  return describe();
})();
