// Tells the background script the kind of the focused form field and the page signals that
// need no page text: the og:type category, a visible password field, a playing video. It reads
// element types and attributes only, never a value, a name, a placeholder or page text.
"use strict";

(() => {
  const api = globalThis.browser ?? globalThis.chrome;

  const OPEN_GRAPH_TYPES = new Set(["website", "article", "video", "music", "profile", "book"]);
  const INPUT_KINDS = new Map([
    ["password", "password"],
    ["email", "email"],
    ["url", "url"],
    ["search", "search"],
    ["text", "text"],
    ["tel", "text"],
    ["number", "text"],
  ]);
  const MAX_ONE_TIME_CODE_LENGTH = 8;
  const HAVE_FUTURE_DATA = 3;

  let lastField = "none";
  let lastSignals = "";

  function post(message) {
    try {
      api.runtime.sendMessage(message)?.catch?.(() => {});
    } catch {
      // The extension was reloaded; this old content script has no background any more.
    }
  }

  function inputKind(input) {
    const autocomplete = (input.getAttribute("autocomplete") ?? "").toLowerCase().split(/\s+/);
    const shortNumeric = input.inputMode === "numeric"
      && input.maxLength > 0
      && input.maxLength <= MAX_ONE_TIME_CODE_LENGTH;
    if (autocomplete.includes("one-time-code") || shortNumeric) {
      return "one_time_code";
    }
    return INPUT_KINDS.get(input.type) ?? "none";
  }

  function fieldKind(element) {
    if (!(element instanceof Element)) {
      return "none";
    }
    switch (element.localName) {
      case "input":
        return inputKind(element);
      case "textarea":
        return "textarea";
      default:
        return element.isContentEditable ? "contenteditable" : "none";
    }
  }

  function reportField(kind) {
    if (kind !== lastField) {
      lastField = kind;
      post({ kind: "field", field: kind });
    }
  }

  function openGraphType() {
    const content = document.querySelector('meta[property="og:type"]')?.getAttribute("content");
    if (!content) {
      return "none";
    }
    const category = content.trim().toLowerCase().split(".")[0];
    return OPEN_GRAPH_TYPES.has(category) ? category : "other";
  }

  function hasVisiblePasswordField() {
    for (const input of document.querySelectorAll('input[type="password" i]')) {
      if (input.getClientRects().length > 0) {
        return true;
      }
    }
    return false;
  }

  function isVideoPlaying() {
    for (const video of document.querySelectorAll("video")) {
      if (!video.paused && !video.ended && video.readyState >= HAVE_FUTURE_DATA) {
        return true;
      }
    }
    return false;
  }

  function reportSignals(evenIfUnchanged) {
    if (window !== window.top) {
      return;
    }
    const signals = {
      kind: "signals",
      og_type: openGraphType(),
      password_field: hasVisiblePasswordField(),
      video_playing: isVideoPlaying(),
    };
    const key = JSON.stringify(signals);
    if (key !== lastSignals || evenIfUnchanged) {
      lastSignals = key;
      post(signals);
    }
  }

  document.addEventListener("focusin", (event) => {
    reportField(fieldKind(event.composedPath()[0]));
    reportSignals(false);
  }, true);

  document.addEventListener("focusout", (event) => {
    if (event.relatedTarget === null) {
      reportField("none");
    }
  }, true);

  for (const type of ["playing", "pause", "ended"]) {
    document.addEventListener(type, () => reportSignals(false), true);
  }

  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") {
      reportSignals(true);
    }
  });

  api.runtime.onMessage.addListener((message) => {
    if (message?.kind === "report_signals") {
      reportSignals(true);
    }
  });

  reportSignals(true);
})();
