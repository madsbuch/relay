# Relay

One quiet switchboard for every channel and person.

Relay is a personal Android-first communications and contacts app built with:
- **Tauri v2** (Android target: `dk.madsbuch.relay`, debug suffix `.dev`)
- **Elm 0.19.1** frontend (`src/Main.elm`, `src/Ports.elm`)
- **Rust** backend (`src-tauri/`)
- **Diesel + SQLite** persistence with bundled `libsqlite3-sys` and embedded migrations

## Default SMS app

Relay can be the phone's default SMS app (Messages tab → **Make default**, or Android
Settings → Apps → Default apps → SMS app). It then receives texts (stored in Android's
SMS store, so other apps still see them), notifies per sender, sends texts, and opens
`sms:`/`smsto:` links from other apps. The Android components live in the plugin's
manifest: `src-tauri/crates/tauri-plugin-relay-phone/android/src/main/AndroidManifest.xml`.

Picture messages (MMS) show in threads: pictures above the text, tap one for full
screen. As default SMS app Relay downloads incoming MMS itself (Android fetches them over
mobile data into a file Relay shares with it, `MmsDownloader.kt`), stores them in
Android's message store and notifies; a failed download says why. Group MMS land in one
conversation with everyone.

Sending: the **+** beside the composer attaches pictures or files (Android's picker). Relay
shrinks pictures to the carrier's MMS size limit (often 300 KB-1 MB), sends other files as
they are if they fit, and says so when they don't (`MmsSender.kt`). Relay is also a share
target: share pictures, files or text to Relay from any app and pick who gets them under
**New message**. Not supported: RCS chat.

On a dual-SIM phone, pick the SIM texts leave from under the composer ("Send from"; Relay
asks to read the phone state to list the SIMs). The pick is kept. With none picked, Relay
uses the SIM chosen for texts in Android, else the SIM of the conversation's latest
text, else the first SIM.

Messages splits conversations into **People** (contacts, Signal, and any number you've
written to) and **Other** (named senders like "PostNord", short codes, and numbers that only
ever wrote to you: one-time codes, shops, deliveries). The dock badge counts People only.
Move a conversation by hand from its thread; Relay remembers it (`src-tauri/src/categories.rs`).

When Relay isn't the default SMS app, Android won't let it mark texts read, so Relay
keeps its own read marks (`sms_read_marks`).

## Reminders and the to-do notification

A reminder belongs to a person and has a due date; add one on the person's page. Monitor
lists the open ones, soonest first. Tapping a reminder opens its own page, to reword it,
move it to another day, tick it off or delete it. The operator can also set one for a time
of day (stored as `YYYY-MM-DDTHH:MM`), which then joins the notification at that time.

Due check-ins and reminders due today or earlier sit in one silent, ongoing notification
("To do") until they're done. Relay hands Android every open item with the time it falls
due (`syncAgenda` in `src/main.js`); `Agenda.kt` shows the due ones and wakes itself when the
next one falls due, at midnight and after a restart, without Relay running. Android 14+
lets ongoing notifications be swiped away; Relay puts it back.

## Waiting on you

Monitor's "Waiting on You" lists conversations where the other person wrote last, so a
message doesn't go unanswered. No AI: a conversation waits on you when its latest message
is theirs, it's one-to-one with someone in People (not a group, not Other), it arrived in the
last 14 days, and 4 hours have passed (`src-tauri/src/replies.rs`). Writing back clears it;
so does **Conversation over** on Monitor, until they write again. Waiting conversations also join the to-do notification.

Relay can't see replies written inside WhatsApp or Messenger, only their notifications. So
a chat counts as handled once it was opened in its app: its notification tapped, or taken
down by the app as you read it there (`ChatListener.kt`). Swiping a notification away
doesn't count.

## The operator

Its own tab in the dock (the sparkle), a chat where you write what happened or what you
want to know:

- "chatted with Mona yesterday on WhatsApp" logs a touchpoint on Mona, which counts as
  being in touch.
- "who haven't I spoken to in three months?", "how often do I text Søren?" are answered
  from Relay's data: last contacts, cadences, and counts of calls, texts, Signal messages
  and logged touchpoints.
- "remind me Friday at 15 to ask Kim about the AI network" sets a reminder; "put Thomas on
  monthly" sets a check-in cadence.

What the operator changed is listed under its answer, each with an **Undo**.

Conversations are saved in Relay's database. **New** starts a fresh one, and
**Conversations** lists them all, the one last written in first (back returns to the
current one); open one to read it or to carry on where it left off. Undo works in old
conversations too.

It asks a model through [OpenRouter](https://openrouter.ai) with your own API key: add it
under Settings → Operator → Model & key. The model is picked from OpenRouter's list of
models that can use tools, with each one's price per million tokens in and out (default
`anthropic/claude-opus-5.5`; any id can be typed in too). Relay asks OpenRouter to report
what each request cost and adds it up in `operator_usage`: Settings → Operator → Usage
shows the total, the last 30 days, tokens and cost per model. The key is kept in Relay's database on the phone. What you
write to the operator and what its tools return is sent to OpenRouter: names, companies,
tags, cadences, dates, counts and the notes of logged touchpoints. Message texts are not;
the history tool counts messages and drops their bodies before anything leaves the phone.
The tools and the conversation loop are in `src-tauri/src/agent.rs`.

## Mass texts

People tab → **Mass text** (it starts from the tag you're filtering by). Pick one or more
tags, say what the message should do ("wish them a merry Christmas", "invite them to my
birthday on the 10th"), then **Write**. The operator's model writes one message for each
person with any of the tags, a few at a time, each fitted to the person and its channel.
Nothing is sent by itself: each message has **Edit** and a send button, tapped one by one.

Each message has its own channel, picked from those that can reach the person. It starts on
the one you last wrote with them on, marked **last**: their latest one-to-one conversation
in Messages (SMS, Signal, WhatsApp, Messenger), or a touchpoint logged on one of those, if
later. Without either, it starts on the first that reaches them. Switching a message to
another channel keeps its text and offers to write it again for that channel.

How each channel sends:

- **SMS**: Relay sends the text (or opens it in the SMS app, when Relay can't send texts).
- **WhatsApp**: opens the chat with the message written (`wa.me/<number>?text=`); tap send there.
- **Signal** and **Messenger**: their apps can't take a message from another app, so Relay
  copies it and opens the chat, and you paste it.
- **Email**: opens the mail app with subject and body; the model writes the subject as the
  first line, `Subject: …`.

People no channel reaches (no number, no email…) are listed with the reason and not
written for. Written messages stay while Relay runs, so the
page can be closed and opened again. It uses the operator's key and model, and its cost
counts in the operator's usage. What leaves the phone, per person: the purpose, the
channel, and their name, company, job title, tags, the note on their contact card, when
and on which channel you were last in touch, and the notes of their last three logged
touchpoints. Message texts don't. The drafting is in `src-tauri/src/drafts.rs`.

## Signal

Relay links to Signal as a secondary device of your phone, like Signal Desktop
(Settings → Signal → **Link**), through [presage](https://github.com/whisperfish/presage),
an unofficial Rust client built on Signal's libsignal. It then:

- lists Signal chats (1:1 and groups) in the Messages tab, under the channel menu;
- opens a chat in Signal's own app when you tap it (1:1 chats through a `signal.me`
  link to the contact's number; groups, and contacts whose number Relay doesn't know,
  open Signal's chat list); Relay doesn't show or send Signal messages itself;
- counts 1:1 messages as touches, matching Signal contacts to people by phone number;
- finds which of your contacts are on Signal (Signal's contact discovery, once after
  linking and when you open someone not yet known; "not on Signal" is asked again
  after a week, `signal_discovery`), so you can write to anyone on Signal from their
  page, chat or not. People who hide their number from discovery aren't found.

How it works: `src-tauri/src/signal.rs` runs the presage client on its own thread
(its store is not `Send`), keeps a connection open while the app runs and copies each
message into Relay's own tables (`signal_messages`, `signal_contacts`, `signal_groups`;
`src-tauri/src/signal_index.rs`). presage keeps the protocol state and keys in
`signal.sqlite` in the app's private storage.

Limits:

- **Linking needs a second screen.** Signal links devices by scanning a QR code with
  the phone's camera, and Relay runs on that same phone: share the code (Share code)
  to a computer or tablet and scan it there. A code lasts about 90 seconds; Relay
  shows a new one when it expires, and stays awake meanwhile (a foreground service).
- **No history.** A linked device only receives messages from the moment it's linked.
  Signal offers to transfer recent history; presage can't import it yet, so decline.
- **Receiving needs the app running.** Signal queues messages for the device, and
  Relay catches up when it opens. Signal's own app still delivers notifications.
- Text only: attachments, stickers and reactions show as labels, not content.
- It is an unofficial client using Signal's servers. Signal tolerates such clients
  (signal-cli, Whisperfish, Flare) but doesn't support them.
- presage and libsignal are AGPL-3.0, which applies to Relay if it's distributed.
- Building needs `protoc` (`apt-get install protobuf-compiler`).

## WhatsApp (linked device)

Relay links to WhatsApp as a linked device of your phone, like WhatsApp Web (Settings →
WhatsApp: enter your number, then **Link**), through
[whatsapp-rust](https://github.com/oxidezap/whatsapp-rust), an unofficial Rust client.
It only reads. It then:

- logs every message in every chat, yours and theirs, including what you send from the
  phone, and asks WhatsApp for your full history when it links (WhatsApp sends it in
  batches over the following minutes);
- lists WhatsApp chats in the Messages tab from that log, in place of the notification
  reader's copies, and shows each chat as a thread (in groups, with who wrote each
  message); edits replace the text, and messages deleted for everyone stay as "[Deleted]";
- counts 1:1 chats as touches, by number;
- opens a chat in WhatsApp's own app (wa.me to the chat's number) to answer.

Linking needs no second screen: Relay asks WhatsApp for an 8-character code for your
number, and you type it into WhatsApp on the same phone (Linked devices → Link a device →
Link with phone number instead). Relay stays awake meanwhile (the same foreground
service as Signal linking).

How it works: `src-tauri/src/whatsapp.rs` runs the client on its own thread and runtime,
keeps a connection open while the app runs (the library reconnects by itself) and
copies each message, history batch, contact name and read mark into Relay's own tables
(`whatsapp_messages`, `whatsapp_chats`, `whatsapp_lids`; `src-tauri/src/whatsapp_index.rs`).
WhatsApp sometimes names a person by a hidden id (a LID) instead of their number; Relay
files such a chat under the hidden id until WhatsApp reveals the number, then merges it
into the chat with the number. whatsapp-rust keeps the keys and protocol state in
`whatsapp.sqlite` in the app's private storage; `whatsapp.linked` marks that a link exists.

Limits:

- **It's against WhatsApp's terms.** WhatsApp doesn't allow unofficial clients and could
  block the account from linked devices, or worse. Reading only lowers that risk.
- **Receiving needs the app running.** WhatsApp queues messages for the device, and Relay
  catches up when it opens. If Relay isn't opened for a long time, WhatsApp logs it out;
  Relay keeps what it logged, and linking again goes on from there.
- Text only: pictures, voice messages, files and stickers show as labels ("[Photo]
  caption"). Reactions aren't logged.
- whatsapp-rust shares Relay's SQLite (Diesel's `libsqlite3-sys` 0.36): its own bundled
  SQLite is off, since only one copy can be linked into the app.
- Unlink (Settings → WhatsApp) removes Relay from your linked devices and forgets the
  messages it logged.

## Messenger (Facebook session, in progress)

Relay can log Messenger by reading it the way Messenger works in a web browser. In
Settings → Messenger, "Log in with Facebook" opens Facebook's own login page (Facebook
handles the password, two-factor codes and security checks). Relay keeps only the
session cookies, in its private storage, and uses them to load facebook.com/messages and
sync the inbox. It only reads.

What works so far:

- Chats that aren't end-to-end encrypted (group chats, older chats): messages, yours and
  theirs, with names, edits and unsends. While Relay runs it keeps Facebook's realtime
  connection open, as the Messenger website does, so new messages arrive as they are
  sent. If that connection fails, Relay falls back to checking every few minutes.
- Their history: once caught up, Relay walks back through the chat list and then through
  each chat, a page every few seconds (newest chats first), until it has every message.
  It remembers how far it got.
- Encrypted chats (most one-to-one chats now): Relay registers itself as one more
  Messenger device on the account, the way a browser does when you open Messenger, and
  receives every encrypted message from then on over Messenger's encrypted-chat
  connection (the WhatsApp protocol). It decrypts them with its own Signal keys, kept in
  relay.sqlite and `messenger_e2ee.json`. Messages sent before Relay joined aren't sent
  to new devices; they stay in Messenger's PIN-protected backup.

Every step is written to a connection log (without cookies or message text). "Copy
connection log" in Settings copies it, for reporting problems.

Limits:

- It uses Facebook's private web interfaces, which change without notice, and Facebook's
  terms don't allow unofficial clients: Facebook may ask you to confirm the login, or
  restrict the account.
- Log out in Settings to end it. Relay then removes its encrypted-chat device, and forgets
  the session, its keys and the messages it logged.

## WhatsApp and Messenger from notifications (experiment)

WhatsApp and Messenger have no API for other apps, so Relay reads their messages from
their notifications (Settings → WhatsApp & Messenger → **Turn on**, which opens
Android's notification access). `ChatListener` reads only `com.whatsapp`,
`com.whatsapp.w4b`, `com.facebook.orca` and `com.facebook.mlite`; it changes and
dismisses nothing. Messages go to `relay_chats.db` (`ChatStore`), natively, since the
listener runs whether or not Relay is open. Then Relay:

- lists the chats in Messages, under WhatsApp and Messenger in the channel menu (WhatsApp
  only until it's linked as a device, above, which logs all of it);
- shows each chat as a thread (in groups, with who wrote each message);
- answers through the notification's Reply button while the chat's notification is
  showing, and otherwise opens the chat in its app;
- counts one-to-one chats as touches: WhatsApp by the number in the chat id, Messenger
  by name (only if exactly one person has that name).

What it can't do:

- It only sees what notifications show: messages from when access was turned on, in
  chats that aren't muted, and not ones read in the app before the notification
  appeared. Your own messages are mostly missing. Pictures and other media show as "📷 Photo" or the app's own text.
- A chat counts as read when its notification goes away.
- Android 13+ blocks notification access for apps installed outside an app store
  ("restricted setting"). App info → ⋮ → **Allow restricted settings** unblocks it.

## Local Development

```bash
bun install
bun run build          # compile Elm + Vite bundle
bun run test           # run Rust & Diesel SQLite tests
bun run app            # launch desktop preview
```

### Android

```bash
export ANDROID_HOME="$HOME/Library/Android/sdk"
export NDK_HOME="$ANDROID_HOME/ndk/28.0.12674087"
export JAVA_HOME="/Applications/Android Studio.app/Contents/jbr/Contents/Home"

bun run android:init   # generates src-tauri/gen/android, patches release signing, generates icons
bun run android:dev    # run on connected device/emulator
bun run build:android  # build aarch64 release APK
```

### Release Signing

The permanent RSA-4096 release keystore lives in `../signing-keys/relay/` (never committed).
For a local signed release build, create `src-tauri/gen/android/keystore.properties` (gitignored):

```properties
keyAlias=relay
password=<password from ../signing-keys/relay/signing.json>
storeFile=/Users/madsbuch/personal-apps/signing-keys/relay/relay-release.jks
```

GitHub Actions reads `ANDROID_KEYSTORE`, `ANDROID_KEYSTORE_PASSWORD`, and `ANDROID_KEY_ALIAS` secrets to build and publish signed APKs to the `latest` prerelease.
