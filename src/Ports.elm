port module Ports exposing
    ( addCadencePreset
    , addTag
    , createReminder
    , deleteReminder
    , dismissReply
    , draftMessages
    , onDraft
    , openWithMessage
    , loadConversations
    , loadSmsThread
    , markSmsRead
    , openAppInfo
    , openChat
    , openChatAccess
    , openSignalChat
    , loadTimeline
    , logTouchpoint
    , onError
    , onConversations
    , onLaunchRequest
    , onNavBack
    , onSignalStatus
    , onWhatsAppStatus
    , onMessengerStatus
    , messengerLogin
    , messengerLoginCookies
    , messengerLogout
    , messengerCopyLog
    , whatsappLink
    , whatsappCancelLink
    , whatsappUnlink
    , signalLink
    , signalCancelLink
    , signalUnlink
    , signalDiscover
    , shareImage
    , copyText
    , onSmsChanged
    , onSmsSent
    , onAttachments
    , pickAttachments
    , discardAttachment
    , onSims
    , onClock
    , setConversationCategory
    , setSmsSim
    , onSmsThread
    , onSnapshot
    , onTimeline
    , openContact
    , openDialer
    , openEmail
    , openDefaultAppsSettings
    , openSms
    , removeCadencePreset
    , removeTag
    , requestDefaultSms
    , requestPermission
    , sendSms
    , setCheckin
    , setNavDepth
    , setReplyAgenda
    , setTheme
    , syncAndLoad
    , toggleReminder
    , operatorSend
    , operatorUndo
    , operatorOpen
    , onOperatorConversations
    , onOperatorConversation
    , saveOperatorSettings
    , onOperatorReply
    , onOperatorError
    , onOperatorUndone
    , onOperatorSettings
    , loadOperatorModels
    , onOperatorModels
    , resetOperatorUsage
    , updateReminder
    )

import Json.Encode as Encode


port syncAndLoad : () -> Cmd msg


{-| Has the operator's model write a mass text's messages, one per person, each for its
own channel: `{ batch, purpose, people: [{ lookupKey, channel }] }`. A new batch drops what is left of the last one;
the same batch adds to it. Each arrives on `onDraft`.
-}
port draftMessages : Encode.Value -> Cmd msg


{-| One mass text message: `{ batch, lookup_key, text }` or `{ batch, lookup_key, error }`.
-}
port onDraft : (Encode.Value -> msg) -> Sub msg


{-| Opens a message, written, in the app that sends it (WhatsApp, Signal, Messenger, email,
or the SMS app); where the app can't take the text, it is copied to paste. Reports on
`onSmsSent` under `requestKey`.
-}
port openWithMessage : Encode.Value -> Cmd msg


port requestPermission : String -> Cmd msg


port loadTimeline : String -> Cmd msg


port loadSmsThread : Encode.Value -> Cmd msg


port loadConversations : () -> Cmd msg


port markSmsRead : Encode.Value -> Cmd msg


port sendSms : Encode.Value -> Cmd msg


{-| Looks up whether this person (lookup key) is on Signal.
-}
port signalDiscover : String -> Cmd msg


{-| Opens the file picker for the thread with this request key.
-}
port pickAttachments : String -> Cmd msg


port discardAttachment : String -> Cmd msg


port requestDefaultSms : () -> Cmd msg


port openDefaultAppsSettings : () -> Cmd msg




port setCheckin : Encode.Value -> Cmd msg


port addCadencePreset : Int -> Cmd msg


port removeCadencePreset : Int -> Cmd msg


port addTag : Encode.Value -> Cmd msg


port removeTag : Encode.Value -> Cmd msg


port logTouchpoint : Encode.Value -> Cmd msg


port createReminder : Encode.Value -> Cmd msg


port toggleReminder : Int -> Cmd msg


{-| Rewords a reminder or moves it to another day: { id, title, due_at }.
-}
port updateReminder : Encode.Value -> Cmd msg


port deleteReminder : Int -> Cmd msg


{-| Marks a conversation (by category key) "Conversation over".
-}
port dismissReply : String -> Cmd msg


{-| The conversations waiting on a reply, for the to-do notification: when each falls due.
-}
port setReplyAgenda : List { title : String, dueAt : Int } -> Cmd msg


port openContact : String -> Cmd msg


port openSms : Encode.Value -> Cmd msg


port openDialer : String -> Cmd msg


port openEmail : String -> Cmd msg


port setTheme : String -> Cmd msg


port onSnapshot : (Encode.Value -> msg) -> Sub msg


port onTimeline : (Encode.Value -> msg) -> Sub msg


port onSmsThread : (Encode.Value -> msg) -> Sub msg


port onConversations : (Encode.Value -> msg) -> Sub msg


port onSmsChanged : (Encode.Value -> msg) -> Sub msg


port onLaunchRequest : (Encode.Value -> msg) -> Sub msg


port onSmsSent : (Encode.Value -> msg) -> Sub msg


port onAttachments : (Encode.Value -> msg) -> Sub msg


port onError : (String -> msg) -> Sub msg


{-| Mirror how many layers are open as browser history entries, so the Android
back button pops them instead of closing the app.
-}
port setNavDepth : Int -> Cmd msg


{-| The back button popped this many history entries.
-}
port onNavBack : (Int -> msg) -> Sub msg


-- SIGNAL


port signalLink : () -> Cmd msg


port signalCancelLink : () -> Cmd msg


port signalUnlink : () -> Cmd msg


{-| Share an image (a data URL; SVG is converted to PNG) through the share sheet.
-}
port shareImage : { dataUrl : String, fileName : String, text : String } -> Cmd msg


port copyText : String -> Cmd msg


port onSignalStatus : (Encode.Value -> msg) -> Sub msg


-- WHATSAPP


{-| Starts linking WhatsApp for this number (with country code).
-}
port whatsappLink : String -> Cmd msg


port whatsappCancelLink : () -> Cmd msg


port whatsappUnlink : () -> Cmd msg


port onWhatsAppStatus : (Encode.Value -> msg) -> Sub msg


-- MESSENGER


{-| Opens Facebook's login page (Android); Relay then reads Messenger with that session.
-}
port messengerLogin : () -> Cmd msg


{-| Logs in with pasted facebook.com cookies ("c_user=…; xs=…; datr=…"), where there is
no login page (desktop).
-}
port messengerLoginCookies : String -> Cmd msg


port messengerLogout : () -> Cmd msg


{-| Copies Relay's Messenger connection log (for reporting problems).
-}
port messengerCopyLog : () -> Cmd msg


port onMessengerStatus : (Encode.Value -> msg) -> Sub msg


{-| The phone's SIMs: `{ canList, sims : [{ id, label }], selected }` (-1: none picked). -}
port onSims : (Encode.Value -> msg) -> Sub msg


{-| Picks the SIM texts are sent from; kept across restarts. -}
port setSmsSim : Int -> Cmd msg


{-| The local time (milliseconds, as `now_local`), once a minute. -}
port onClock : (Int -> msg) -> Sub msg


{-| Moves a conversation between People and Other; it stays there. -}
port setConversationCategory : { key : String, category : String } -> Cmd msg


{-| Opens a WhatsApp or Messenger chat in its app: { channel, threadKey }, or with a
number: { channel, threadKey = "", phone }.
-}
port openChat : Encode.Value -> Cmd msg


{-| Android's notification access page, for reading WhatsApp and Messenger.
-}
port openChatAccess : () -> Cmd msg


{-| Relay's App info page (Android 13+: "Allow restricted settings").
-}
port openAppInfo : () -> Cmd msg


{-| Opens a Signal chat (by thread key) in Signal's own app.
-}
port openSignalChat : String -> Cmd msg


{-| A line to the operator: `{ text, conversationId }`, with a null id for a new
conversation. The answer comes on `onOperatorReply` (`{ conversation_id, text, actions }`,
each action `{ id, label, undone }`), or as a message on `onOperatorError`.
-}
port operatorSend : Encode.Value -> Cmd msg


port onOperatorReply : (Encode.Value -> msg) -> Sub msg


port onOperatorError : (String -> msg) -> Sub msg


{-| Takes back one thing the operator did, by its action id; echoed on `onOperatorUndone`.
-}
port operatorUndo : Int -> Cmd msg


port onOperatorUndone : (Int -> msg) -> Sub msg


{-| Opens a saved conversation; it comes on `onOperatorConversation` as
`{ id, title, entries }`, each entry `{ who, text, actions }`.
-}
port operatorOpen : Int -> Cmd msg


port onOperatorConversation : (Encode.Value -> msg) -> Sub msg


{-| All saved conversations, the one last written in first: `[{ id, title, at_local }]`.
-}
port onOperatorConversations : (Encode.Value -> msg) -> Sub msg


{-| Stores `{ key?, model? }`; the new state comes on `onOperatorSettings`.
-}
port saveOperatorSettings : Encode.Value -> Cmd msg


{-| `{ configured, model, usage }`: whether an API key is stored, the model asked, and
what the operator has cost (`{ total_cost, recent_cost, requests, prompt_tokens,
completion_tokens, since, by_model }`).
-}
port onOperatorSettings : (Encode.Value -> msg) -> Sub msg


{-| Asks OpenRouter for the models the operator can use; they come on `onOperatorModels`
as `{ ok: [{ id, name, input_price, output_price, context_length }] }` (prices in dollars
per million tokens) or `{ error }`.
-}
port loadOperatorModels : () -> Cmd msg


port onOperatorModels : (Encode.Value -> msg) -> Sub msg


{-| Starts the operator's cost count from zero; the new state comes on `onOperatorSettings`.
-}
port resetOperatorUsage : () -> Cmd msg
