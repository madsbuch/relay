import "./styles.css";
import { invoke } from "@tauri-apps/api/core";
import { Elm } from "./elm-compiled.js";

// Android reports the status bar, navigation bar and keyboard sizes here
// (WindowInsetsBridge.kt). The WebView itself ends at the top of the keyboard.
window.__relayApplyInsets = (insets) => {
  const root = document.documentElement;
  for (const side of ["top", "bottom", "left", "right"]) {
    root.style.setProperty(`--inset-${side}`, `${insets[side]}px`);
  }
  root.style.setProperty("--keyboard", `${insets.keyboard}px`);
  const opening = insets.keyboard > 0 && !root.classList.contains("keyboard-open");
  root.classList.toggle("keyboard-open", insets.keyboard > 0);
  if (opening) {
    // The viewport just got shorter: keep the field being typed in on screen.
    requestAnimationFrame(() => {
      const field = document.activeElement;
      if (field && field !== document.body) field.scrollIntoView({ block: "nearest" });
    });
  }
};
if (window.__relayInsets) window.__relayApplyInsets(window.__relayInsets);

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
  const root = document.documentElement;
  if (root.dataset.theme === resolved) return;

  const swap = () => {
    root.dataset.theme = resolved;
    const meta = document.querySelector('meta[name="theme-color"]');
    if (meta) {
      meta.setAttribute("content", resolved === "light" ? "#f4f7f5" : "#030404");
    }
  };

  // The switch itself is instant: nothing fades on its own (`theme-switching` turns off
  // every transition, the background's included). Where the WebView can, the old screen
  // and the new one are crossfaded as two pictures (a view transition), which costs the
  // same however many blurred cards are on screen. Fading each element instead redrew
  // every blur on every frame, which Android couldn't keep up with: it flickered.
  const reduced =
    window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  root.classList.add("theme-switching");
  if (animate && !reduced && document.startViewTransition) {
    const transition = document.startViewTransition(swap);
    // The system bars change halfway through the crossfade.
    transition.ready
      .then(() => window.setTimeout(() => styleSystemBars(resolved), THEME_FADE_MS / 2))
      .catch(() => styleSystemBars(resolved));
    transition.finished.finally(() => root.classList.remove("theme-switching"));
  } else {
    swap();
    styleSystemBars(resolved);
    // Two frames: the new colours are painted before transitions come back on.
    requestAnimationFrame(() =>
      requestAnimationFrame(() => root.classList.remove("theme-switching")),
    );
  }
}

// Matches the view transition's duration in styles.css.
const THEME_FADE_MS = 320;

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

// The to-do notification (Agenda.kt): every open check-in, dated reminder and
// conversation waiting on a reply, with the moment it falls due; Android shows the due
// ones and wakes itself for the rest.
// A check-in falls due at local midnight once its cadence has passed in calendar days,
// like isCheckinDue in Main.elm; a reminder at the start of its day; a reply a few hours
// after they wrote (Rust `replies`).
let lastAgenda = null;
let lastSnap = null;
let replyItems = [];
function syncAgenda(snap = lastSnap) {
  if (!snap) return;
  lastSnap = snap;
  const items = [];
  for (const person of snap.people) {
    const cadence = person.checkin_days;
    if (!cadence || cadence <= 0) continue;
    let dueAt = 0;
    if (person.last_touch_at != null) {
      const day = new Date(person.last_touch_at);
      day.setHours(0, 0, 0, 0);
      day.setDate(day.getDate() + cadence);
      dueAt = day.getTime();
    }
    items.push({ kind: "checkin", title: `Check in with ${person.display_name}`, dueAt });
  }
  for (const reminder of snap.reminders) {
    // A day, or a time on a day: the start of the day, or that moment.
    const date = /^(\d{4})-(\d{2})-(\d{2})(?:T(\d{2}):(\d{2}))?$/.exec(reminder.due_at || "");
    if (reminder.completed || !date) continue;
    const dueAt = new Date(+date[1], +date[2] - 1, +date[3], +(date[4] || 0), +(date[5] || 0)).getTime();
    const title = reminder.person_name ? `${reminder.person_name}: ${reminder.title}` : reminder.title;
    items.push({ kind: "reminder", title, dueAt });
  }
  for (const reply of replyItems) {
    items.push({ kind: "reply", title: reply.title, dueAt: reply.dueAt });
  }
  const json = JSON.stringify(items);
  if (json === lastAgenda) return;
  lastAgenda = json;
  invoke("set_agenda", { items }).catch(() => {
    lastAgenda = null;
  });
}

async function callSnapshot(cmd, payload = {}) {
  try {
    const snap = await invoke(cmd, payload);
    app.ports.onSnapshot.send(localizeSnapshot(snap));
    syncAgenda(snap);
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
  callSnapshot("request_permission", { kind }).then(refreshSims);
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
  async ({ requestKey, lookupKey, threadId, address, chat, before }) => {
    try {
      const thread = chat
        ? await invoke("get_chat_thread", { channel: chat.channel, threadKey: chat.threadKey, before })
        : await invoke("get_sms_thread", { lookupKey, threadId, address, before });
      for (const m of thread.messages) m.at_local = localMs(m.at);
      thread.now_local = localMs(Date.now());
      thread.request_key = requestKey;
      app.ports.onSmsThread.send(thread);
    } catch (err) {
      app.ports.onError.send(errorText(err));
    }
  },
);

async function loadConversations() {
  try {
    const conversations = await invoke("list_conversations");
    for (const c of conversations) {
      c.at_local = localMs(c.at);
      c.reply_due_local = c.reply_due_at == null ? null : localMs(c.reply_due_at);
    }
    app.ports.onConversations.send({
      conversations,
      now_local: localMs(Date.now()),
    });
  } catch (err) {
    app.ports.onError.send(errorText(err));
  }
}

app.ports.loadConversations.subscribe(loadConversations);

app.ports.dismissReply.subscribe(async (key) => {
  await callVoid("dismiss_reply", { key });
});

// Conversations waiting on a reply, from Main.elm (which names them), for the to-do
// notification.
app.ports.setReplyAgenda.subscribe((items) => {
  replyItems = items;
  syncAgenda();
});

app.ports.markSmsRead.subscribe(({ lookupKey, threadId, address, chat }) => {
  if (chat) {
    callVoid("mark_chat_read", { channel: chat.channel, threadKey: chat.threadKey });
  } else {
    callVoid("mark_sms_read", { lookupKey, threadId, address });
  }
});

// SIMs for the composer's "Send from" picker (dual-SIM phones).
async function refreshSims() {
  try {
    app.ports.onSims.send(await invoke("list_sims"));
  } catch (_) {
    // Not on Android, or no telephony.
  }
}
refreshSims();

app.ports.setConversationCategory.subscribe(({ key, category }) => {
  callVoid("set_conversation_category", { key, category });
});

app.ports.setSmsSim.subscribe(async (id) => {
  await invoke("set_sms_sim", { id }).catch(() => {});
  refreshSims();
});

app.ports.sendSms.subscribe(async ({ requestKey, to, chat, body, attachments }) => {
  try {
    if (chat) {
      // WhatsApp or Messenger: through the chat's notification.
      await invoke("send_chat", { channel: chat.channel, threadKey: chat.threadKey, body });
    } else if (attachments && attachments.length > 0) {
      // A picture message (MMS): files plus the text, if any.
      await invoke("send_mms", { to, body, attachments });
    } else {
      await invoke("send_sms", { to, body });
    }
    app.ports.onSmsSent.send({ request_key: requestKey, ok: true });
  } catch (err) {
    app.ports.onSmsSent.send({
      request_key: requestKey,
      ok: false,
      error: errorText(err),
    });
  }
});

app.ports.pickAttachments.subscribe(async (requestKey) => {
  try {
    const picked = await invoke("pick_attachments");
    app.ports.onAttachments.send({
      request_key: requestKey,
      attachments: picked.attachments || [],
      problems: picked.problems || "",
    });
  } catch (err) {
    app.ports.onAttachments.send({ request_key: requestKey, attachments: [], error: errorText(err) });
  }
});

app.ports.discardAttachment.subscribe((id) => {
  callVoid("discard_attachment", { id });
});

app.ports.requestDefaultSms.subscribe(() => {
  callSnapshot("request_default_sms");
});

app.ports.openDefaultAppsSettings.subscribe(() => {
  callVoid("open_default_apps_settings");
});

// Mass texts: the operator's model writes one message per person, a few at a time.
const DRAFTS_AT_ONCE = 3;
let draftBatch = null;
let draftQueue = [];
let draftsRunning = 0;
// Each person's message is written for their own channel.
app.ports.draftMessages.subscribe(({ batch, purpose, people }) => {
  if (batch !== draftBatch) {
    draftBatch = batch;
    draftQueue = [];
  }
  for (const { lookupKey, channel } of people) draftQueue.push({ batch, purpose, channel, lookupKey });
  pumpDrafts();
});

function pumpDrafts() {
  while (draftsRunning < DRAFTS_AT_ONCE && draftQueue.length > 0) {
    const job = draftQueue.shift();
    draftsRunning += 1;
    invoke("draft_message", {
      lookupKey: job.lookupKey,
      purpose: job.purpose,
      channel: job.channel,
      nowMs: Date.now(),
      offsetMinutes: -new Date().getTimezoneOffset(),
    })
      .then((text) => app.ports.onDraft.send({ batch: job.batch, lookup_key: job.lookupKey, text }))
      .catch((err) => app.ports.onDraft.send({ batch: job.batch, lookup_key: job.lookupKey, error: errorText(err) }))
      .finally(() => {
        draftsRunning -= 1;
        if (draftsRunning === 0 && draftQueue.length === 0) refreshOperatorSettings();
        pumpDrafts();
      });
  }
}

app.ports.openWithMessage.subscribe(
  async ({ requestKey, channel, phone, email, threadKey, text, subject, copy }) => {
    try {
      if (copy) await navigator.clipboard.writeText(text);
      if (channel === "whatsapp") {
        await invoke("open_chat", { channel, threadKey: "", phone, text });
      } else if (channel === "signal") {
        await invoke("open_signal_chat", { threadKey });
      } else if (channel === "messenger") {
        await invoke("open_chat", { channel, threadKey, phone: null, text: null });
      } else if (channel === "email") {
        await invoke("open_email", { email, subject, body: text });
      } else {
        await invoke("open_sms", { phone, body: text });
      }
      app.ports.onSmsSent.send({ request_key: requestKey, ok: true });
    } catch (err) {
      app.ports.onSmsSent.send({ request_key: requestKey, ok: false, error: errorText(err) });
    }
  },
);

app.ports.openChat.subscribe(({ channel, threadKey, phone }) => {
  invoke("open_chat", { channel, threadKey, phone: phone || null }).catch((err) => app.ports.onError.send(errorText(err)));
});

// Signal chats are read and answered in Signal's own app.
app.ports.openSignalChat.subscribe(async (threadKey) => {
  try {
    await invoke("open_signal_chat", { threadKey });
  } catch (err) {
    app.ports.onError.send(errorText(err));
  }
  app.ports.onSmsChanged.send(null);
});

app.ports.openChatAccess.subscribe(() => {
  callVoid("open_chat_access");
});

app.ports.openAppInfo.subscribe(() => {
  callVoid("open_app_info");
});

// Native side: texts arrived, were sent or failed.
// Reactivity: Android reports every change to texts, calls and contacts (DataWatcher.kt),
// whoever made it. Lists and the open thread reload at once; the snapshot (touches,
// check-ins, the person's history, the to-do notification) re-syncs once a burst settles.
let syncTimer = null;
let syncRunning = false;
let syncAgain = false;

function scheduleSync(delay = 1200) {
  window.clearTimeout(syncTimer);
  syncTimer = window.setTimeout(runSync, delay);
}

async function runSync() {
  if (syncRunning) {
    syncAgain = true;
    return;
  }
  syncRunning = true;
  try {
    await callSnapshot("sync_and_load");
  } finally {
    syncRunning = false;
    if (syncAgain) {
      syncAgain = false;
      scheduleSync(0);
    }
  }
}

window.addEventListener("relay:sms-changed", () => {
  app.ports.onSmsChanged.send(null);
  scheduleSync();
});
window.addEventListener("relay:calls-changed", () => scheduleSync());
window.addEventListener("relay:contacts-changed", () => scheduleSync(3000));

// The clock: "Due", "Today" and "2d ago" move on without a reload.
window.setInterval(() => app.ports.onClock.send(localMs(Date.now())), 60000);

// Signal: its status, and (when its messages change) the lists and touches.
async function refreshSignalStatus() {
  try {
    app.ports.onSignalStatus.send(await invoke("signal_status"));
  } catch {
    // Not available.
  }
}

let signalRefresh = null;
window.addEventListener("relay:signal-changed", () => {
  // Signal reports in bursts (a backlog arriving): refresh once per burst.
  if (signalRefresh) return;
  signalRefresh = window.setTimeout(async () => {
    signalRefresh = null;
    await refreshSignalStatus();
    app.ports.onSmsChanged.send(null);
    callSnapshot("load_snapshot");
  }, 400);
});
refreshSignalStatus();

app.ports.signalDiscover.subscribe(async (lookupKey) => {
  // Quiet: a page opening shouldn't show an error if Signal can't be asked right now.
  try {
    const snap = await invoke("signal_discover", { lookupKey });
    app.ports.onSnapshot.send(localizeSnapshot(snap));
  } catch {
    // Not on Android, or Signal unreachable.
  }
});

app.ports.signalLink.subscribe(() => callVoid("signal_link"));
app.ports.signalCancelLink.subscribe(() => callVoid("signal_cancel_link"));
app.ports.signalUnlink.subscribe(async () => {
  await callVoid("signal_unlink");
  refreshSignalStatus();
});

// WhatsApp (linked device, read-only): its status, and (when its messages change) the
// lists and touches.
async function refreshWhatsAppStatus() {
  try {
    app.ports.onWhatsAppStatus.send(await invoke("whatsapp_status"));
  } catch {
    // Not available.
  }
}

let whatsappRefresh = null;
window.addEventListener("relay:whatsapp-changed", () => {
  // History arrives in large bursts: refresh once per burst.
  if (whatsappRefresh) return;
  whatsappRefresh = window.setTimeout(async () => {
    whatsappRefresh = null;
    await refreshWhatsAppStatus();
    app.ports.onSmsChanged.send(null);
    callSnapshot("load_snapshot");
  }, 800);
});
refreshWhatsAppStatus();

app.ports.whatsappLink.subscribe(async (phone) => {
  await callVoid("whatsapp_link", { phone });
  refreshWhatsAppStatus();
});
app.ports.whatsappCancelLink.subscribe(() => callVoid("whatsapp_cancel_link"));
app.ports.whatsappUnlink.subscribe(async () => {
  await callVoid("whatsapp_unlink");
  refreshWhatsAppStatus();
  app.ports.onSmsChanged.send(null);
});

// Messenger (read-only, through a Facebook session): its status, and (when its messages
// change) the lists and touches.
async function refreshMessengerStatus() {
  try {
    app.ports.onMessengerStatus.send(await invoke("messenger_status"));
  } catch {
    // Not available.
  }
}

let messengerRefresh = null;
window.addEventListener("relay:messenger-changed", () => {
  if (messengerRefresh) return;
  messengerRefresh = window.setTimeout(async () => {
    messengerRefresh = null;
    await refreshMessengerStatus();
    app.ports.onSmsChanged.send(null);
    callSnapshot("load_snapshot");
  }, 800);
});
refreshMessengerStatus();

app.ports.messengerLogin.subscribe(async () => {
  await callVoid("messenger_login");
  refreshMessengerStatus();
});
app.ports.messengerLoginCookies.subscribe(async (cookies) => {
  await callVoid("messenger_login_cookies", { cookies });
  refreshMessengerStatus();
});
app.ports.messengerLogout.subscribe(async () => {
  await callVoid("messenger_logout");
  refreshMessengerStatus();
  app.ports.onSmsChanged.send(null);
});
app.ports.messengerCopyLog.subscribe(async () => {
  try {
    await navigator.clipboard.writeText(await invoke("messenger_log"));
  } catch (err) {
    app.ports.onError.send("Could not copy the log: " + errorText(err));
  }
});

// SVG data URLs (the link code) become PNGs, which every share target opens.
function toPngBase64(dataUrl) {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => {
      const size = 1024;
      const canvas = document.createElement("canvas");
      canvas.width = size;
      canvas.height = size;
      const ctx = canvas.getContext("2d");
      ctx.fillStyle = "#ffffff";
      ctx.fillRect(0, 0, size, size);
      ctx.imageSmoothingEnabled = false;
      ctx.drawImage(img, 0, 0, size, size);
      resolve(canvas.toDataURL("image/png").split(",")[1]);
    };
    img.onerror = () => reject(new Error("Could not render the image"));
    img.src = dataUrl;
  });
}

app.ports.shareImage.subscribe(async ({ dataUrl, fileName, text }) => {
  try {
    const pngBase64 = await toPngBase64(dataUrl);
    await invoke("share_image", { pngBase64, fileName, text });
  } catch (err) {
    app.ports.onError.send(errorText(err));
  }
});

app.ports.copyText.subscribe(async (text) => {
  try {
    await navigator.clipboard.writeText(text);
  } catch (err) {
    app.ports.onError.send("Could not copy: " + errorText(err));
  }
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


// The operator: lines go to the model (through Rust, which runs its tools); what it
// changed shows up by reloading the snapshot.
async function refreshOperatorSettings() {
  try {
    app.ports.onOperatorSettings.send(await invoke("operator_settings"));
  } catch {
    // Not available.
  }
}
refreshOperatorSettings();

async function refreshOperatorConversations() {
  try {
    const list = await invoke("operator_conversations");
    app.ports.onOperatorConversations.send(
      list.map((c) => ({ id: c.id, title: c.title, at_local: localMs(c.updated_at) })),
    );
  } catch {
    // Not available.
  }
}
refreshOperatorConversations();

app.ports.operatorSend.subscribe(async ({ text, conversationId }) => {
  try {
    const reply = await invoke("operator_send", {
      conversationId,
      text,
      nowMs: Date.now(),
      offsetMinutes: -new Date().getTimezoneOffset(),
    });
    app.ports.onOperatorReply.send(reply);
    refreshOperatorConversations();
    refreshOperatorSettings();
    if (reply.actions.length > 0) callSnapshot("load_snapshot");
  } catch (err) {
    app.ports.onOperatorError.send(typeof err === "string" ? err : String(err));
    // A failed turn may still have been paid for.
    refreshOperatorSettings();
  }
});

app.ports.operatorOpen.subscribe(async (id) => {
  try {
    app.ports.onOperatorConversation.send(await invoke("operator_conversation", { id }));
  } catch (err) {
    app.ports.onError.send(typeof err === "string" ? err : String(err));
  }
});

app.ports.operatorUndo.subscribe(async (id) => {
  try {
    await invoke("operator_undo", { id });
    app.ports.onOperatorUndone.send(id);
    callSnapshot("load_snapshot");
  } catch (err) {
    app.ports.onError.send(typeof err === "string" ? err : String(err));
  }
});

app.ports.saveOperatorSettings.subscribe(async (settings) => {
  try {
    app.ports.onOperatorSettings.send(await invoke("set_operator_settings", settings));
  } catch (err) {
    app.ports.onError.send(typeof err === "string" ? err : String(err));
  }
});

app.ports.loadOperatorModels.subscribe(async () => {
  try {
    app.ports.onOperatorModels.send({ ok: await invoke("operator_models") });
  } catch (err) {
    app.ports.onOperatorModels.send({ error: typeof err === "string" ? err : String(err) });
  }
});

app.ports.resetOperatorUsage.subscribe(async () => {
  try {
    app.ports.onOperatorSettings.send(await invoke("reset_operator_usage"));
  } catch (err) {
    app.ports.onError.send(typeof err === "string" ? err : String(err));
  }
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

app.ports.addTag.subscribe(({ lookupKey, tag }) => {
  callSnapshot("add_tag", { lookupKey, tag });
});

app.ports.removeTag.subscribe(({ lookupKey, tag }) => {
  callSnapshot("remove_tag", { lookupKey, tag });
});

app.ports.logTouchpoint.subscribe(({ at_local, ...input }) => {
  // The form's date and time are local wall-clock time.
  const at = at_local ? new Date(at_local).getTime() : NaN;
  callSnapshot("log_touchpoint", { input: { ...input, at: Number.isFinite(at) ? at : null } });
});

app.ports.createReminder.subscribe((input) => {
  callSnapshot("create_reminder", { input });
});

app.ports.toggleReminder.subscribe((id) => {
  callSnapshot("toggle_reminder", { id });
});

app.ports.updateReminder.subscribe((input) => {
  callSnapshot("update_reminder", { input });
});

app.ports.deleteReminder.subscribe((id) => {
  callSnapshot("delete_reminder", { id });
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
  callVoid("open_email", { email, subject: null, body: null });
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

// Scroll memory for lists marked data-scroll-key (scrollKey in Main.elm): going back or
// switching tabs returns a list to where it was; a screen opened anew starts at the top.
// Elm sets the nav depth (setNavDepth, below) before it renders the new screen, so a
// rising depth here means "opened anew". Lists fill in after they appear (conversations
// load), so a restore is retried as the page changes, until it lands, the user touches
// the screen, or 2 seconds pass.
const scrollMemory = new Map();
let scrollDepth = 0;
let restoring = null; // { el, top, until }

function settleScroll() {
  for (const el of document.querySelectorAll("[data-scroll-key]")) {
    const key = el.dataset.scrollKey;
    if (el.relayScrollKey === key) continue;
    el.relayScrollKey = key;
    const fresh = navTarget > scrollDepth;
    if (fresh) scrollMemory.delete(key);
    const top = fresh ? 0 : scrollMemory.get(key) || 0;
    el.scrollTop = top;
    restoring = top > 0 ? { el, top, until: Date.now() + 2000 } : null;
  }
  scrollDepth = navTarget;
  if (restoring) {
    const r = restoring;
    if (!r.el.isConnected || Date.now() > r.until) {
      restoring = null;
    } else {
      r.el.scrollTop = r.top;
      if (Math.abs(r.el.scrollTop - r.top) <= 1) restoring = null;
    }
  }
}

new MutationObserver(settleScroll).observe(document.body, {
  childList: true,
  subtree: true,
  attributes: true,
  attributeFilter: ["data-scroll-key"],
});

document.addEventListener(
  "scroll",
  (event) => {
    const el = event.target;
    if (!(el instanceof HTMLElement) || !el.dataset.scrollKey) return;
    if (el.relayScrollKey !== el.dataset.scrollKey) return; // not settled yet
    if (restoring && restoring.el === el) return; // our restore, or clamped while loading
    scrollMemory.set(el.dataset.scrollKey, el.scrollTop);
  },
  true,
);

for (const type of ["touchstart", "wheel"]) {
  document.addEventListener(type, () => (restoring = null), { capture: true, passive: true });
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
    invoke("signal_resume").catch(() => {});
    scheduleSync(0);
    refreshSims();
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

// Info tips (`details.info-tip` in Main.elm): tapping the "i" shows its text in one
// bubble, placed on screen beside the icon; tapping anywhere else, scrolling or going
// back hides it. The bubble lives on <body>, so no scrolling card or sheet clips it.
const infoPop = document.createElement("div");
infoPop.className = "info-pop";
infoPop.setAttribute("role", "tooltip");
infoPop.hidden = true;
document.body.appendChild(infoPop);

function closeInfoTips() {
  infoPop.hidden = true;
  document.querySelectorAll("details.info-tip[open]").forEach((tip) => {
    tip.open = false;
  });
}

function placeInfoPop(tip) {
  const icon = tip.querySelector("summary").getBoundingClientRect();
  const margin = 12;
  const vw = document.documentElement.clientWidth;
  const vh = window.innerHeight;
  infoPop.style.maxWidth = `${Math.min(320, vw - margin * 2)}px`;
  infoPop.style.left = "0px";
  infoPop.style.top = "0px";
  const pop = infoPop.getBoundingClientRect();
  const left = Math.min(Math.max(icon.left + icon.width / 2 - pop.width / 2, margin), vw - pop.width - margin);
  const below = icon.bottom + 8;
  const top = below + pop.height <= vh - margin ? below : Math.max(margin, icon.top - 8 - pop.height);
  infoPop.style.left = `${left}px`;
  infoPop.style.top = `${top}px`;
  infoPop.style.setProperty("--arrow-x", `${icon.left + icon.width / 2 - left}px`);
  infoPop.dataset.side = top >= below ? "below" : "above";
}

// `toggle` doesn't bubble, so it's caught on the way down.
document.addEventListener(
  "toggle",
  (e) => {
    const tip = e.target;
    if (!(tip instanceof HTMLDetailsElement) || !tip.classList.contains("info-tip")) return;
    if (!tip.open) {
      if (!document.querySelector("details.info-tip[open]")) infoPop.hidden = true;
      return;
    }
    document.querySelectorAll("details.info-tip[open]").forEach((other) => {
      if (other !== tip) other.open = false;
    });
    infoPop.textContent = tip.querySelector(".info-bubble")?.textContent ?? "";
    infoPop.hidden = false;
    placeInfoPop(tip);
  },
  true,
);

// A tap on the "i" itself toggles it (the browser does that); any other tap closes.
// The tap still goes through, so one tap both closes the tip and does what it hits.
document.addEventListener(
  "pointerdown",
  (e) => {
    if (infoPop.hidden) return;
    if (e.target instanceof Element && e.target.closest("details.info-tip > summary")) return;
    closeInfoTips();
  },
  true,
);
document.addEventListener("scroll", () => infoPop.hidden || closeInfoTips(), true);
window.addEventListener("resize", () => infoPop.hidden || closeInfoTips());
window.addEventListener("popstate", closeInfoTips);
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") closeInfoTips();
});
