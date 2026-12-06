import "./styles.css";
import { invoke } from "@tauri-apps/api/core";
import { Elm } from "./elm-compiled.js";

const app = Elm.Main.init({
  node: document.getElementById("app"),
});

async function callBackend(cmd, payload = {}) {
  try {
    const overview = await invoke(cmd, payload);
    app.ports.onOverview.send(overview);
  } catch (err) {
    app.ports.onError.send(typeof err === "string" ? err : String(err));
  }
}

app.ports.requestOverview.subscribe(() => {
  callBackend("list_overview");
});

app.ports.createContact.subscribe((input) => {
  callBackend("create_contact", { input });
});

app.ports.toggleContactStar.subscribe((contactId) => {
  callBackend("toggle_contact_star", { contactId });
});

app.ports.createChannel.subscribe((input) => {
  callBackend("create_channel", { input });
});

app.ports.markMessageRead.subscribe((messageId) => {
  callBackend("mark_message_read", { messageId });
});
