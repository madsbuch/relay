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

app.ports.loadSmsThread.subscribe(async ({ lookupKey, before }) => {
  try {
    const thread = await invoke("get_sms_thread", { lookupKey, before });
    for (const m of thread.messages) m.at_local = localMs(m.at);
    thread.now_local = localMs(Date.now());
    app.ports.onSmsThread.send(thread);
  } catch (err) {
    app.ports.onError.send(typeof err === "string" ? err : String(err));
  }
});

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
