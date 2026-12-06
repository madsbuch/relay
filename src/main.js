import "./styles.css";
import { invoke } from "@tauri-apps/api/core";
import { Elm } from "./elm-compiled.js";

function readThemePref() {
  try {
    return localStorage.getItem("relay.theme") || "system";
  } catch {
    return "system";
  }
}

function applyTheme(pref, animate) {
  try {
    localStorage.setItem("relay.theme", pref);
  } catch {
    // ignore storage errors
  }
  const sysDark =
    window.matchMedia &&
    window.matchMedia("(prefers-color-scheme: dark)").matches;
  const resolved =
    pref === "light" || pref === "dark" ? pref : sysDark ? "dark" : "light";

  if (animate) {
    document.documentElement.classList.add("theme-transitioning");
    window.setTimeout(() => {
      document.documentElement.classList.remove("theme-transitioning");
    }, 580);
  }

  document.documentElement.dataset.theme = resolved;
  const meta = document.querySelector('meta[name="theme-color"]');
  if (meta) {
    meta.setAttribute("content", resolved === "light" ? "#f4f7f5" : "#030404");
  }
  styleSystemBars(resolved);
}

// Android's status and navigation bars ignore theme-color, so style them natively.
function styleSystemBars(resolved) {
  invoke("set_system_bars", {
    dark: resolved !== "light",
    color: resolved === "light" ? "#f4f7f5" : "#030404",
  }).catch(() => {});
}

// Wall-clock time as "milliseconds since a local-midnight epoch": UTC ms shifted by the
// device's UTC offset *at that instant*, so calendar days and clock times stay right
// across daylight-saving changes (Elm's Time.here only knows today's offset).
function localMs(ms) {
  return ms - new Date(ms).getTimezoneOffset() * 60000;
}

function localizeSnapshot(snap) {
  snap.now_local = localMs(Date.now());
  for (const person of snap.people) {
    person.last_touch_local =
      person.last_touch_at == null ? null : localMs(person.last_touch_at);
  }
  return snap;
}

styleSystemBars(document.documentElement.dataset.theme || "dark");

const app = Elm.Main.init({
  node: document.getElementById("app"),
  flags: {
    themePref: readThemePref(),
    nowLocal: localMs(Date.now()),
  },
});

async function callSnapshot(cmd, payload = {}) {
  try {
    const snap = await invoke(cmd, payload);
    app.ports.onSnapshot.send(localizeSnapshot(snap));
  } catch (err) {
    app.ports.onError.send(typeof err === "string" ? err : String(err));
  }
}

async function callVoid(cmd, payload = {}) {
  try {
    await invoke(cmd, payload);
  } catch (err) {
    app.ports.onError.send(typeof err === "string" ? err : String(err));
  }
}

app.ports.syncAndLoad.subscribe(() => {
  callSnapshot("sync_and_load");
});

app.ports.requestPermission.subscribe((kind) => {
  callSnapshot("request_permission", { kind });
});

app.ports.loadTimeline.subscribe(async (lookupKey) => {
  try {
    const events = await invoke("get_person_timeline", { lookupKey });
    for (const ev of events) ev.at_local = localMs(ev.at);
    app.ports.onTimeline.send({ lookupKey, events, now_local: localMs(Date.now()) });
  } catch (err) {
    app.ports.onError.send(typeof err === "string" ? err : String(err));
  }
});

function errorText(err) {
  return typeof err === "string" ? err : String(err);
}

app.ports.loadSmsThread.subscribe(
  async ({ requestKey, lookupKey, threadId, address, before }) => {
    try {
      const thread = await invoke("get_sms_thread", {
        lookupKey,
        threadId,
        address,
        before,
      });
      for (const m of thread.messages) m.at_local = localMs(m.at);
      thread.now_local = localMs(Date.now());
      thread.request_key = requestKey;
      app.ports.onSmsThread.send(thread);
    } catch (err) {
      app.ports.onError.send(errorText(err));
    }
  },
);

app.ports.loadConversations.subscribe(async () => {
  try {
    const conversations = await invoke("list_conversations");
    for (const c of conversations) c.at_local = localMs(c.at);
    app.ports.onConversations.send({
      conversations,
      now_local: localMs(Date.now()),
    });
  } catch (err) {
    app.ports.onError.send(errorText(err));
  }
});

app.ports.markSmsRead.subscribe(({ lookupKey, threadId, address }) => {
  callVoid("mark_sms_read", { lookupKey, threadId, address });
});

app.ports.sendSms.subscribe(async ({ requestKey, to, body }) => {
  try {
    await invoke("send_sms", { to, body });
    app.ports.onSmsSent.send({ request_key: requestKey, ok: true });
  } catch (err) {
    app.ports.onSmsSent.send({
      request_key: requestKey,
      ok: false,
      error: errorText(err),
    });
  }
});

app.ports.requestDefaultSms.subscribe(() => {
  callSnapshot("request_default_sms");
});

app.ports.openDefaultAppsSettings.subscribe(() => {
  callVoid("open_default_apps_settings");
});

// Native side: texts arrived, were sent or failed.
window.addEventListener("relay:sms-changed", () => {
  app.ports.onSmsChanged.send(null);
});

// Native side: a notification or another app asked to open a conversation.
async function checkLaunchRequest() {
  try {
    const request = await invoke("take_launch_request");
    if (request) app.ports.onLaunchRequest.send(request);
  } catch {
    // Not available off Android.
  }
}
window.addEventListener("relay:launch", checkLaunchRequest);
checkLaunchRequest();

app.ports.toggleStar.subscribe((lookupKey) => {
  callSnapshot("toggle_star", { lookupKey });
});

app.ports.setCheckin.subscribe(({ lookupKey, days }) => {
  callSnapshot("set_checkin", { lookupKey, days });
});

app.ports.addCadencePreset.subscribe((days) => {
  callSnapshot("add_cadence_preset", { days });
});

app.ports.removeCadencePreset.subscribe((days) => {
  callSnapshot("remove_cadence_preset", { days });
});

app.ports.saveNote.subscribe(({ lookupKey, note }) => {
  callSnapshot("save_note", { lookupKey, note });
});

app.ports.addTag.subscribe(({ lookupKey, tag }) => {
  callSnapshot("add_tag", { lookupKey, tag });
});

app.ports.removeTag.subscribe(({ lookupKey, tag }) => {
  callSnapshot("remove_tag", { lookupKey, tag });
});

app.ports.logTouchpoint.subscribe((input) => {
  callSnapshot("log_touchpoint", { input });
});

app.ports.createReminder.subscribe((input) => {
  callSnapshot("create_reminder", { input });
});

app.ports.toggleReminder.subscribe((id) => {
  callSnapshot("toggle_reminder", { id });
});

app.ports.openContact.subscribe((lookupKey) => {
  callVoid("open_contact", { lookupKey });
});

app.ports.openSms.subscribe(({ phone, body }) => {
  callVoid("open_sms", { phone, body });
});

app.ports.openDialer.subscribe((phone) => {
  callVoid("open_dialer", { phone });
});

app.ports.openEmail.subscribe((email) => {
  callVoid("open_email", { email });
});

app.ports.setTheme.subscribe((pref) => {
  applyTheme(pref, true);
});

// Navigation stack. Android's back button goes back in the WebView's history and
// only closes the app once there is none left, so each layer Elm has open (tab,
// page, sheet) is one history entry. Elm reports its depth after every change;
// a back press pops an entry and tells Elm how many layers to close.
const navDepthOf = (state) =>
  state && typeof state.relayDepth === "number" ? state.relayDepth : 0;
let navDepth = navDepthOf(history.state); // entries above the app's base entry
let navTarget = 0; // the depth Elm wants
let navTraversing = false; // a history.go() we started has not landed yet
if (navDepth !== 0) {
  // A reload left entries behind: Elm starts at the root again.
  navTraversing = true;
  history.go(-navDepth);
} else {
  history.replaceState({ relayDepth: 0 }, "");
}

function syncNav() {
  if (navTraversing) return;
  if (navTarget > navDepth) {
    while (navDepth < navTarget) {
      navDepth += 1;
      history.pushState({ relayDepth: navDepth }, "");
    }
  } else if (navTarget < navDepth) {
    navTraversing = true;
    history.go(navTarget - navDepth);
  }
}

app.ports.setNavDepth.subscribe((depth) => {
  navTarget = depth;
  syncNav();
});

window.addEventListener("popstate", (event) => {
  const depth = navDepthOf(event.state);
  if (navTraversing) {
    navTraversing = false;
    navDepth = depth;
    syncNav();
    return;
  }
  navDepth = depth;
  if (depth < navTarget) {
    // Elm answers with the new depth, which then matches.
    app.ports.onNavBack.send(navTarget - depth);
  } else {
    syncNav();
  }
});

// Re-sync contacts & channels whenever the app returns to foreground.
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible") {
    callSnapshot("sync_and_load");
  }
});

if (window.matchMedia) {
  window
    .matchMedia("(prefers-color-scheme: dark)")
    .addEventListener("change", () => {
      if (readThemePref() === "system") {
        applyTheme("system", true);
      }
    });
}
