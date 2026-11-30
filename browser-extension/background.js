// Tells the crown-context-browser native host which tab the user sees, and forwards the field
// kinds and page signals of the content script. No page text and no field value is sent.
"use strict";

const api = globalThis.browser ?? globalThis.chrome;

const NATIVE_HOST = "org.crownos.context";
const MAX_TITLE_LENGTH = 512;
const RECONNECT_DELAY_MS = 5000;
const URL_SCHEMES = new Set(["http:", "https:", "file:", "about:", "chrome:", "brave:"]);
const FIELD_KINDS = new Set([
  "none", "password", "one_time_code", "email", "url", "search", "text", "textarea",
  "contenteditable",
]);
const OPEN_GRAPH_TYPES = new Set([
  "none", "website", "article", "video", "music", "profile", "book", "other",
]);

let port = null;
let reconnectAfter = 0;
let lastReportedTabId = null;

function ignore() {}

function connect() {
  port = api.runtime.connectNative(NATIVE_HOST);
  port.onDisconnect.addListener(() => {
    void api.runtime.lastError;
    port = null;
    reconnectAfter = Date.now() + RECONNECT_DELAY_MS;
  });
}

function send(message) {
  if (port === null && Date.now() < reconnectAfter) {
    return;
  }
  try {
    if (port === null) {
      connect();
    }
    port.postMessage(message);
  } catch {
    port = null;
    reconnectAfter = Date.now() + RECONNECT_DELAY_MS;
  }
}

function stripUrl(raw) {
  try {
    const url = new URL(raw);
    if (!URL_SCHEMES.has(url.protocol)) {
      return null;
    }
    url.search = "";
    url.hash = "";
    url.username = "";
    url.password = "";
    return url.href;
  } catch {
    return null;
  }
}

function reportTab(tab, windowFocused) {
  if (!tab) {
    return;
  }
  if (tab.incognito) {
    lastReportedTabId = null;
    send({ kind: "tab", incognito: true });
    return;
  }
  lastReportedTabId = tab.id;
  send({
    kind: "tab",
    url: typeof tab.url === "string" ? stripUrl(tab.url) : null,
    title: (tab.title ?? "").slice(0, MAX_TITLE_LENGTH),
    incognito: false,
    tab_id: tab.id,
    window_focused: windowFocused,
  });
}

async function reportActiveTabOf(windowId) {
  const [tab] = await api.tabs.query({ active: true, windowId });
  const browserWindow = await api.windows.get(windowId);
  reportTab(tab, browserWindow.focused);
}

function askForSignals(tabId) {
  api.tabs.sendMessage(tabId, { kind: "report_signals" }, { frameId: 0 }).catch(ignore);
}

api.tabs.onActivated.addListener(({ windowId }) => {
  reportActiveTabOf(windowId).catch(ignore);
});

api.tabs.onUpdated.addListener((tabId, change, tab) => {
  if (!tab.active || (change.url === undefined && change.title === undefined)) {
    return;
  }
  reportActiveTabOf(tab.windowId).catch(ignore);
  if (change.url !== undefined) {
    askForSignals(tabId);
  }
});

api.windows.onFocusChanged.addListener((windowId) => {
  if (windowId !== api.windows.WINDOW_ID_NONE) {
    reportActiveTabOf(windowId).catch(ignore);
  } else if (lastReportedTabId !== null) {
    api.tabs.get(lastReportedTabId).then((tab) => reportTab(tab, false), ignore);
  }
});

api.runtime.onMessage.addListener((message, sender) => {
  const tab = sender.tab;
  if (sender.id !== api.runtime.id || !tab || tab.incognito || typeof message !== "object") {
    return;
  }
  if (message.kind === "field" && FIELD_KINDS.has(message.field)) {
    send({ kind: "field", tab_id: tab.id, field: message.field });
  } else if (message.kind === "signals" && sender.frameId === 0) {
    send({
      kind: "signals",
      tab_id: tab.id,
      og_type: OPEN_GRAPH_TYPES.has(message.og_type) ? message.og_type : "other",
      password_field: message.password_field === true,
      video_playing: message.video_playing === true,
    });
  }
});

api.windows.getLastFocused().then((browserWindow) => reportActiveTabOf(browserWindow.id), ignore);
