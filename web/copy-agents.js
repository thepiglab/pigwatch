"use strict";

// Copies AGENTS.md, pointed at this server, for pasting into another project.
// The text is fetched up front so the click can write to the clipboard
// synchronously; Safari drops the user gesture across an awaited fetch.
(() => {
  const buttons = document.querySelectorAll("[data-copy-agents]");
  if (!buttons.length) return;

  let agentsText = null;
  fetch("/AGENTS.md")
    .then((response) => (response.ok ? response.text() : Promise.reject()))
    .then((text) => {
      agentsText = text
        .replaceAll("](docs/agents.md)", "](" + location.origin + "/docs/agents.md)")
        .replaceAll("http://127.0.0.1:4100", location.origin);
    })
    .catch(() => {});

  function copyWithSelection(text) {
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.append(area);
    area.select();
    const copied = document.execCommand("copy");
    area.remove();
    return copied;
  }

  // Switches which stacked label shows; the button's size never changes.
  // A live region announces the result, since the hidden labels are aria-hidden.
  const announcer = document.createElement("span");
  announcer.className = "visually-hidden";
  announcer.setAttribute("role", "status");
  document.body.append(announcer);

  function flash(button, state) {
    clearTimeout(button.copyTimer);
    button.dataset.copyState = state;
    announcer.textContent = state === "copied" ? "AGENTS.md copied." : "Could not copy AGENTS.md.";
    button.copyTimer = setTimeout(() => {
      delete button.dataset.copyState;
      announcer.textContent = "";
    }, 1800);
  }

  for (const button of buttons) {
    button.addEventListener("click", async () => {
      if (agentsText === null) {
        flash(button, "failed");
        return;
      }
      let ok = false;
      try {
        await navigator.clipboard.writeText(agentsText);
        ok = true;
      } catch {
        ok = copyWithSelection(agentsText);
      }
      flash(button, ok ? "copied" : "failed");
    });
  }
})();
