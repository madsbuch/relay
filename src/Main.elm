module Main exposing (main)

import Browser
import Html exposing (..)
import Html.Attributes exposing (..)
import Html.Events exposing (onClick, onInput, onSubmit)
import Html.Keyed as Keyed
import Json.Decode as Decode exposing (Decoder)
import Json.Encode as Encode
import Ports
import Set
import Time


main : Program Flags Model Msg
main =
    Browser.element
        { init = init
        , update = updateWithNav
        , subscriptions = subscriptions
        , view = view
        }



-- TYPES


{-| Times ending in `Local` are wall-clock milliseconds: UTC shifted by the device's
offset at that instant (see `localMs` in main.js). Calendar maths uses those with
`Time.utc`, so day boundaries and clock times match the phone, DST included.
-}
type alias Flags =
    { themePref : String
    , nowLocal : Int
    }


type Tab
    = MonitorTab
    | MessagesTab
    | PeopleTab
    | OperatorTab


type PeopleFilter
    = FilterAll
    | FilterCheckins
    | FilterTag String


type alias Permissions =
    { contacts : Bool
    , sms : Bool
    , calls : Bool
    , canSend : Bool
    , notifications : Bool
    , defaultSms : Bool
    , defaultSmsApp : String
    , chats : Bool
    , whatsapp : Bool
    , messenger : Bool
    }


type alias Person =
    { lookupKey : String
    , displayName : String
    , company : String
    , jobTitle : String
    , phones : List String
    , emails : List String
    , deviceNote : String
    , checkinDays : Maybe Int
    , lastTouchAt : Maybe Int
    , lastTouchChannel : String
    , lastTouchLocal : Maybe Int
    , tags : List String
    , signalThread : Maybe String
    }


type alias Reminder =
    { id : Int
    , lookupKey : Maybe String
    , personName : String
    , title : String

    -- The day it falls due (`YYYY-MM-DD`), and the time on it (`HH:MM`, "" for the whole day).
    , dueAt : String
    , dueTime : String
    , completed : Bool
    }


{-| A line to or from the operator, with what the operator changed in Relay on the way.
-}
type alias OperatorEntry =
    { who : String
    , text : String
    , actions : List OperatorAction
    }


type alias OperatorAction =
    { id : Int
    , label : String
    , undone : Bool
    }


{-| A saved conversation with the operator, in the list of them.
-}
type alias OperatorConversation =
    { id : Int
    , title : String
    , atLocal : Int
    }


type alias Snapshot =
    { permissions : Permissions
    , people : List Person
    , tags : List String
    , reminders : List Reminder
    , cadencePresets : List Int
    }


type alias TimelineEvent =
    { id : String
    , channel : String
    , kind : String
    , direction : String
    , atLocal : Int
    , body : String
    , durationSeconds : Int
    }


type alias SmsMessage =
    { id : Int
    , address : String
    , direction : String
    , status : String
    , at : Int
    , atLocal : Int
    , body : String
    , read : Bool
    , images : List String
    }


{-| Which texts a thread shows: everything with a person (across all their numbers),
or one Android conversation, by thread id (0 when there are no messages yet) and address.
-}
type ThreadTarget
    = PersonThread String
    | ConversationThread Int String
      -- A WhatsApp or Messenger chat seen in notifications: channel, thread key.
    | ChatThread String String


{-| The phone's SIMs, and the one picked in Relay for texts (kept by Android: SmsSender.kt).
-}
type alias Sims =
    { canList : Bool
    , list : List Sim
    , selected : Maybe Int
    }


type alias Sim =
    { id : Int
    , label : String
    }


simsDecoder : Decoder Sims
simsDecoder =
    Decode.map3 Sims
        (Decode.field "canList" Decode.bool)
        (Decode.field "sims" (Decode.list (Decode.map2 Sim (Decode.field "id" Decode.int) (Decode.field "label" Decode.string))))
        (Decode.field "selected" Decode.int
            |> Decode.map
                (\id ->
                    if id >= 0 then
                        Just id

                    else
                        Nothing
                )
        )


{-| A full-screen page above the tabs. The one showing is derived from the model
(`currentScreen`); the ones it was opened from wait in `backStack`, nearest first.
-}
type Screen
    = PersonScreen String
    | ThreadScreen ThreadTarget
    | ReminderScreen Int


{-| A mass text: one purpose, written by the operator's model as a message for each person
with any of the tags, and sent one by one by hand. It stays while Relay runs, so the page
can be closed and opened again without losing what was written.
-}
type alias MassText =
    { tags : List String
    , purpose : String

    -- Who and what are open for changes (always, until something is written).
    , showSetup : Bool

    -- The batch the drafts belong to (`draftMessages`).
    , batch : Int
    , drafts : List MassDraft
    }


{-| One person's message, on its own channel: at first the one last written with them on.
-}
type alias MassDraft =
    { lookupKey : String
    , channel : String

    -- The channel it was written for: a text reads differently from an email.
    , writtenFor : String
    , text : String
    , state : DraftState
    , editing : Bool
    }


type DraftState
    = DraftWriting
    | DraftWritten
    | DraftFailed String
      -- Going out; what to say once it has.
    | DraftSending String
    | DraftSent String


{-| How a mass text reaches one person on the chosen channel.
-}
type MassRoute
    = SmsInApp String
    | SmsApp String
    | WhatsAppTo String
    | SignalChat String
    | MessengerChat String
    | EmailTo String


{-| The reminder page's edits, until saved.
-}
type alias ReminderDraft =
    { id : Int
    , title : String
    , due : String
    , confirmDelete : Bool
    }


{-| The in-app SMS conversation. Messages are kept oldest first.
-}
type alias SmsThread =
    { target : ThreadTarget
    , messages : List SmsMessage
    , hasMore : Bool
    , loading : Bool
    , loadingOlder : Bool
    , draft : String
    , sending : Bool
    , attachments : List Attachment
    , attaching : Bool
    , canReply : Bool
    }


{-| A file waiting to go out in a picture message (staged natively, known by its id).
-}
type alias Attachment =
    { id : String
    , name : String
    , mime : String
    , size : Int
    , preview : String
    }


{-| A notification, a "send SMS" link or the share sheet asked to open a conversation;
with no address, to pick who to send the shared text and files to.
-}
type alias Launch =
    { address : String
    , body : String
    , attachments : List Attachment
    }


type alias SmsThreadPage =
    { requestKey : String
    , before : Maybe Int
    , messages : List SmsMessage
    , hasMore : Bool
    , canReply : Bool
    }


{-| The latest text of one Android conversation, for the Messages tab.
-}
type alias Conversation =
    { channel : String
    , threadKey : String
    , title : String
    , threadId : Int
    , address : String
    , atLocal : Int
    , direction : String
    , status : String
    , snippet : String
    , unread : Int
    , category : String
    , categoryKey : String
      -- Waiting on your reply from then (they wrote last; see Rust `replies`), if it is.
    , replyDueAt : Maybe Int
    , replyDueLocal : Maybe Int

    -- More than one other person: a group text or group chat.
    , isGroup : Bool
    }


{-| Signal, linked as a device of the user's phone. See Rust `signal::SignalStatus`.
-}
type alias SignalStatus =
    { state : String
    , linkUrl : Maybe String
    , linkQr : Maybe String
    , phone : Maybe String
    , connected : Bool
    , synced : Bool
    , error : Maybe String
    }


signalOff : SignalStatus
signalOff =
    { state = "off", linkUrl = Nothing, linkQr = Nothing, phone = Nothing, connected = False, synced = False, error = Nothing }


{-| WhatsApp, linked as a device of the user's phone (read-only). See Rust
`whatsapp::WhatsAppStatus`.
-}
type alias WhatsAppStatus =
    { state : String
    , pairCode : Maybe String
    , phone : Maybe String
    , connected : Bool
    , synced : Bool
    , historyChats : Int
    , error : Maybe String
    }


whatsappOff : WhatsAppStatus
whatsappOff =
    { state = "off", pairCode = Nothing, phone = Nothing, connected = False, synced = False, historyChats = 0, error = Nothing }


{-| Messenger, read through the user's Facebook session (read-only). See Rust
`messenger::MessengerStatus`.
-}
type alias MessengerStatus =
    { state : String
    , name : Maybe String
    , connected : Bool
    , encrypted : String
    , threads : Int
    , messages : Int
    , error : Maybe String
    }


messengerOff : MessengerStatus
messengerOff =
    { state = "off", name = Nothing, connected = False, encrypted = "off", threads = 0, messages = 0, error = Nothing }


{-| The pages of Settings below its menu. Pages open on top of each other, so each is
one step back.
-}
type SettingsPage
    = AppearancePage
    | PresetsPage
    | PhonePage
    | SignalPage
    | WhatsAppPage
    | MessengerPage
    | NotificationsPage
    | OperatorPage
    | ModelPickerPage
    | UsagePage


{-| A model the operator can use; prices in US dollars per million tokens.
-}
type alias ModelInfo =
    { id : String
    , name : String
    , inputPrice : Float
    , outputPrice : Float
    , contextLength : Int
    }


type ModelList
    = ModelsNotLoaded
    | ModelsLoading
    | ModelsLoaded (List ModelInfo)
    | ModelsFailed String


{-| What the operator has cost, in US dollars, as OpenRouter reported it.
-}
type alias Usage =
    { totalCost : Float
    , recentCost : Float
    , requests : Int
    , promptTokens : Int
    , completionTokens : Int
    , since : Maybe Int
    , byModel : List { model : String, cost : Float, requests : Int }
    }


noUsage : Usage
noUsage =
    { totalCost = 0, recentCost = 0, requests = 0, promptTokens = 0, completionTokens = 0, since = Nothing, byModel = [] }


type alias Model =
    { tab : Tab
    , selectedPersonKey : Maybe String
    , smsThread : Maybe SmsThread
    , reminderDraft : Maybe ReminderDraft
    , backStack : List Screen
    , conversations : List Conversation
    , conversationsLoaded : Bool
    , channelFilter : String
    , messageBox : String
    , channelMenuOpen : Bool
    , signal : SignalStatus
    , confirmUnlink : Bool
    , whatsapp : WhatsAppStatus
    , whatsappPhone : String
    , confirmWhatsAppUnlink : Bool
    , messenger : MessengerStatus
    , confirmMessengerLogout : Bool
    , messengerPaste : Bool
    , messengerCookies : String
    , newMessageTo : Maybe String
    , pendingLaunch : Maybe Launch
    , shareDraft : Maybe { body : String, attachments : List Attachment }
    , peopleFilter : PeopleFilter
    , search : String
    , themePref : String
    , nowLocal : Int
    , showSettings : Bool

    -- The Settings pages open, the top one first; none shows the menu.
    , settingsPages : List SettingsPage
    , viewingImage : Maybe String
    , loading : Bool
    , error : Maybe String
    , snapshot : Snapshot
    , timeline : List TimelineEvent
    , timelineLoading : Bool
    , newTag : String
    , showLogForm : Bool
      -- The person page's "…": the ways to reach them that don't work, and why.
    , showUnavailable : Bool
    , logBody : String
      -- When it happened: `YYYY-MM-DD` and `HH:MM` drafts, "" for now.
    , logDate : String
    , logTime : String
    , reminderTitle : String
    , reminderDue : String
    , presetDraft : String
    , sims : Sims

    -- The operator: what is being written, the exchange so far (oldest first), and its setup.
    , operatorDraft : String
    , operatorBusy : Bool
    , operatorLog : List OperatorEntry

    -- The saved conversation on screen (none yet for a new one), and all of them.
    , operatorConversation : Maybe Int
    , operatorConversations : List OperatorConversation
    , operatorShowHistory : Bool
    , operatorConfigured : Bool
    , operatorModel : String
    , operatorKeyDraft : String
    , operatorModels : ModelList
    , modelSearch : String
    , operatorUsage : Usage
    , confirmUsageReset : Bool

    -- The mass text being worked on, whether its page is showing, and batches handed out.
    , massText : Maybe MassText
    , massOpen : Bool
    , massBatches : Int
    }


emptySnapshot : Snapshot
emptySnapshot =
    { permissions =
        { contacts = False
        , sms = False
        , calls = False
        , canSend = False
        , notifications = False
        , defaultSms = False
        , defaultSmsApp = ""
        , chats = False
        , whatsapp = False
        , messenger = False
        }
    , people = []
    , tags = []
    , reminders = []
    , cadencePresets = []
    }


init : Flags -> ( Model, Cmd Msg )
init flags =
    ( { tab = MonitorTab
      , selectedPersonKey = Nothing
      , smsThread = Nothing
      , reminderDraft = Nothing
      , backStack = []
      , conversations = []
      , conversationsLoaded = False
      , channelFilter = "all"
      , messageBox = "people"
      , channelMenuOpen = False
      , signal = signalOff
      , confirmUnlink = False
      , whatsapp = whatsappOff
      , whatsappPhone = ""
      , confirmWhatsAppUnlink = False
      , messenger = messengerOff
      , confirmMessengerLogout = False
      , messengerPaste = False
      , messengerCookies = ""
      , newMessageTo = Nothing
      , pendingLaunch = Nothing
      , shareDraft = Nothing
      , peopleFilter = FilterAll
      , search = ""
      , themePref = flags.themePref
      , nowLocal = flags.nowLocal
      , showSettings = False
      , settingsPages = []
      , viewingImage = Nothing
      , loading = True
      , error = Nothing
      , snapshot = emptySnapshot
      , timeline = []
      , timelineLoading = False
      , newTag = ""
      , showLogForm = False
      , showUnavailable = False
      , logBody = ""
      , logDate = ""
      , logTime = ""
      , reminderTitle = ""
      , reminderDue = ""
      , presetDraft = ""
      , sims = { canList = True, list = [], selected = Nothing }
      , operatorDraft = ""
      , operatorBusy = False
      , operatorLog = []
      , operatorConversation = Nothing
      , operatorConversations = []
      , operatorShowHistory = False
      , operatorConfigured = False
      , operatorModel = ""
      , operatorKeyDraft = ""
      , operatorModels = ModelsNotLoaded
      , modelSearch = ""
      , operatorUsage = noUsage
      , confirmUsageReset = False
      , massText = Nothing
      , massOpen = False
      , massBatches = 0
      }
    , Ports.syncAndLoad ()
    )



-- DECODERS


permissionsDecoder : Decoder Permissions
permissionsDecoder =
    Decode.succeed Permissions
        |> andMap (Decode.field "contacts" Decode.bool)
        |> andMap (Decode.field "sms" Decode.bool)
        |> andMap (Decode.field "calls" Decode.bool)
        |> andMap (optionalBool "canSend")
        |> andMap (optionalBool "notifications")
        |> andMap (optionalBool "defaultSms")
        |> andMap (Decode.oneOf [ Decode.field "defaultSmsApp" Decode.string, Decode.succeed "" ])
        |> andMap (optionalBool "chats")
        |> andMap (optionalBool "whatsapp")
        |> andMap (optionalBool "messenger")


optionalBool : String -> Decoder Bool
optionalBool name =
    Decode.oneOf [ Decode.field name Decode.bool, Decode.succeed False ]


personDecoder : Decoder Person
personDecoder =
    Decode.succeed Person
        |> andMap (Decode.field "lookup_key" Decode.string)
        |> andMap (Decode.field "display_name" Decode.string)
        |> andMap (Decode.field "company" Decode.string)
        |> andMap (Decode.field "job_title" Decode.string)
        |> andMap (Decode.field "phones" (Decode.list Decode.string))
        |> andMap (Decode.field "emails" (Decode.list Decode.string))
        |> andMap (Decode.field "device_note" Decode.string)
        |> andMap (Decode.field "checkin_days" (Decode.nullable Decode.int))
        |> andMap (Decode.field "last_touch_at" (Decode.nullable Decode.int))
        |> andMap (Decode.field "last_touch_channel" Decode.string)
        |> andMap (Decode.field "last_touch_local" (Decode.nullable Decode.int))
        |> andMap (Decode.field "tags" (Decode.list Decode.string))
        |> andMap (Decode.oneOf [ Decode.field "signal_thread" (Decode.nullable Decode.string), Decode.succeed Nothing ])


reminderDecoder : Decoder Reminder
reminderDecoder =
    Decode.map7 Reminder
        (Decode.field "id" Decode.int)
        (Decode.field "lookup_key" (Decode.nullable Decode.string))
        (Decode.field "person_name" Decode.string)
        (Decode.field "title" Decode.string)
        (Decode.field "due_at" Decode.string |> Decode.map (String.left 10))
        (Decode.field "due_at" Decode.string |> Decode.map (String.slice 11 16))
        (Decode.field "completed" Decode.bool)


operatorActionsDecoder : Decoder (List OperatorAction)
operatorActionsDecoder =
    Decode.field "actions"
        (Decode.list
            (Decode.map3 OperatorAction
                (Decode.field "id" Decode.int)
                (Decode.field "label" Decode.string)
                (Decode.field "undone" Decode.bool)
            )
        )


{-| The operator's answer, and the conversation it belongs to.
-}
operatorReplyDecoder : Decoder ( Int, OperatorEntry )
operatorReplyDecoder =
    Decode.map2 Tuple.pair
        (Decode.field "conversation_id" Decode.int)
        (Decode.map2 (OperatorEntry "operator") (Decode.field "text" Decode.string) operatorActionsDecoder)


{-| A saved conversation, opened: its id and its lines.
-}
operatorConversationDecoder : Decoder ( Int, List OperatorEntry )
operatorConversationDecoder =
    Decode.map2 Tuple.pair
        (Decode.field "id" Decode.int)
        (Decode.field "entries"
            (Decode.list
                (Decode.map3 OperatorEntry
                    (Decode.field "who" Decode.string)
                    (Decode.field "text" Decode.string)
                    operatorActionsDecoder
                )
            )
        )


modelInfoDecoder : Decoder ModelInfo
modelInfoDecoder =
    Decode.map5 ModelInfo
        (Decode.field "id" Decode.string)
        (Decode.field "name" Decode.string)
        (Decode.field "input_price" Decode.float)
        (Decode.field "output_price" Decode.float)
        (Decode.oneOf [ Decode.field "context_length" Decode.int, Decode.succeed 0 ])


usageDecoder : Decoder Usage
usageDecoder =
    Decode.succeed Usage
        |> andMap (Decode.field "total_cost" Decode.float)
        |> andMap (Decode.field "recent_cost" Decode.float)
        |> andMap (Decode.field "requests" Decode.int)
        |> andMap (Decode.field "prompt_tokens" Decode.int)
        |> andMap (Decode.field "completion_tokens" Decode.int)
        |> andMap (Decode.field "since" (Decode.nullable Decode.int))
        |> andMap
            (Decode.field "by_model"
                (Decode.list
                    (Decode.map3 (\m c r -> { model = m, cost = c, requests = r })
                        (Decode.field "model" Decode.string)
                        (Decode.field "cost" Decode.float)
                        (Decode.field "requests" Decode.int)
                    )
                )
            )


snapshotDecoder : Decoder Snapshot
snapshotDecoder =
    Decode.map5 Snapshot
        (Decode.field "permissions" permissionsDecoder)
        (Decode.field "people" (Decode.list personDecoder))
        (Decode.field "tags" (Decode.list Decode.string))
        (Decode.field "reminders" (Decode.list reminderDecoder))
        (Decode.field "cadence_presets" (Decode.list Decode.int))


timelineEventDecoder : Decoder TimelineEvent
timelineEventDecoder =
    Decode.map7 TimelineEvent
        (Decode.field "id" Decode.string)
        (Decode.field "channel" Decode.string)
        (Decode.field "kind" Decode.string)
        (Decode.field "direction" Decode.string)
        (Decode.field "at_local" Decode.int)
        (Decode.field "body" Decode.string)
        (Decode.field "duration_seconds" Decode.int)


timelinePayloadDecoder : Decoder ( String, List TimelineEvent )
timelinePayloadDecoder =
    Decode.map2 Tuple.pair
        (Decode.field "lookupKey" Decode.string)
        (Decode.field "events" (Decode.list timelineEventDecoder))


smsMessageDecoder : Decoder SmsMessage
smsMessageDecoder =
    Decode.map2 (<|)
        (Decode.map8 SmsMessage
            (Decode.field "id" Decode.int)
            (Decode.field "address" Decode.string)
            (Decode.field "direction" Decode.string)
            (Decode.field "status" Decode.string)
            (Decode.field "at" Decode.int)
            (Decode.field "at_local" Decode.int)
            (Decode.field "body" Decode.string)
            (Decode.field "read" Decode.bool)
        )
        (Decode.oneOf [ Decode.field "images" (Decode.list Decode.string), Decode.succeed [] ])


smsThreadPageDecoder : Decoder SmsThreadPage
smsThreadPageDecoder =
    Decode.map5 SmsThreadPage
        (Decode.field "request_key" Decode.string)
        (Decode.field "before" (Decode.nullable Decode.int))
        (Decode.field "messages" (Decode.list smsMessageDecoder))
        (Decode.field "has_more" Decode.bool)
        (Decode.oneOf [ Decode.field "can_reply" Decode.bool, Decode.succeed True ])


conversationDecoder : Decoder Conversation
conversationDecoder =
    Decode.succeed Conversation
        |> andMap (Decode.oneOf [ Decode.field "channel" Decode.string, Decode.succeed "sms" ])
        |> andMap (Decode.oneOf [ Decode.field "thread_key" Decode.string, Decode.succeed "" ])
        |> andMap (Decode.oneOf [ Decode.field "title" Decode.string, Decode.succeed "" ])
        |> andMap (Decode.field "thread_id" Decode.int)
        |> andMap (Decode.field "address" Decode.string)
        |> andMap (Decode.field "at_local" Decode.int)
        |> andMap (Decode.field "direction" Decode.string)
        |> andMap (Decode.field "status" Decode.string)
        |> andMap (Decode.field "snippet" Decode.string)
        |> andMap (Decode.field "unread" Decode.int)
        |> andMap (Decode.oneOf [ Decode.field "category" Decode.string, Decode.succeed "people" ])
        |> andMap (Decode.oneOf [ Decode.field "category_key" Decode.string, Decode.succeed "" ])
        |> andMap (Decode.oneOf [ Decode.field "reply_due_at" (Decode.nullable Decode.int), Decode.succeed Nothing ])
        |> andMap (Decode.oneOf [ Decode.field "reply_due_local" (Decode.nullable Decode.int), Decode.succeed Nothing ])
        |> andMap (Decode.oneOf [ Decode.field "is_group" Decode.bool, Decode.succeed False ])


signalStatusDecoder : Decoder SignalStatus
signalStatusDecoder =
    let
        optional name =
            Decode.oneOf [ Decode.field name (Decode.nullable Decode.string), Decode.succeed Nothing ]
    in
    Decode.succeed SignalStatus
        |> andMap (Decode.field "state" Decode.string)
        |> andMap (optional "link_url")
        |> andMap (optional "link_qr")
        |> andMap (optional "phone")
        |> andMap (Decode.oneOf [ Decode.field "connected" Decode.bool, Decode.succeed False ])
        |> andMap (Decode.oneOf [ Decode.field "synced" Decode.bool, Decode.succeed False ])
        |> andMap (optional "error")


whatsappStatusDecoder : Decoder WhatsAppStatus
whatsappStatusDecoder =
    let
        optional name =
            Decode.oneOf [ Decode.field name (Decode.nullable Decode.string), Decode.succeed Nothing ]
    in
    Decode.succeed WhatsAppStatus
        |> andMap (Decode.field "state" Decode.string)
        |> andMap (optional "pair_code")
        |> andMap (optional "phone")
        |> andMap (Decode.oneOf [ Decode.field "connected" Decode.bool, Decode.succeed False ])
        |> andMap (Decode.oneOf [ Decode.field "synced" Decode.bool, Decode.succeed False ])
        |> andMap (Decode.oneOf [ Decode.field "history_chats" Decode.int, Decode.succeed 0 ])
        |> andMap (optional "error")


messengerStatusDecoder : Decoder MessengerStatus
messengerStatusDecoder =
    let
        optional name =
            Decode.oneOf [ Decode.field name (Decode.nullable Decode.string), Decode.succeed Nothing ]
    in
    Decode.succeed MessengerStatus
        |> andMap (Decode.field "state" Decode.string)
        |> andMap (optional "name")
        |> andMap (Decode.oneOf [ Decode.field "connected" Decode.bool, Decode.succeed False ])
        |> andMap (Decode.oneOf [ Decode.field "encrypted" Decode.string, Decode.succeed "off" ])
        |> andMap (Decode.oneOf [ Decode.field "threads" Decode.int, Decode.succeed 0 ])
        |> andMap (Decode.oneOf [ Decode.field "messages" Decode.int, Decode.succeed 0 ])
        |> andMap (optional "error")


andMap : Decoder a -> Decoder (a -> b) -> Decoder b
andMap =
    Decode.map2 (|>)



-- UPDATE


type Msg
    = SelectTab Tab
    | SetPeopleFilter PeopleFilter
    | SetSearch String
    | OpenPerson String
    | ClosePerson
    | NavigateBack Int
    | ViewImage String
    | ToggleSettings
    | SetTheme String
    | SyncNow
    | RequestPermission String
    | ReceivedSnapshot Encode.Value
    | ReceivedTimeline Encode.Value
    | ReceivedError String
    | DismissError
    | SetCheckin String (Maybe Int)
    | SetPresetDraft String
    | SubmitPreset
    | RemovePreset Int
    | ReceivedSims Encode.Value
    | ClockTick Int
    | SetMessageBox String
    | MoveConversation String String
    | PickSim Int
    | SetNewTag String
    | SubmitTag String
    | RemoveTag String String
    | AddExistingTag String String
    | ToggleLogForm
    | SetLogDate String
    | SetLogTime String
    | SetLogBody String
    | SubmitLog String
    | SetReminderTitle String
    | SetReminderDue String
    | SubmitReminder String
    | ToggleReminder Int
    | ConversationOver (List String)
    | SetOperatorDraft String
    | SubmitOperator
    | ReceivedOperatorReply Encode.Value
    | ReceivedOperatorError String
    | UndoOperatorAction Int
    | ReceivedOperatorUndone Int
    | NewOperatorConversation
    | ToggleOperatorHistory
    | OpenOperatorConversation Int
    | ReceivedOperatorConversations Encode.Value
    | ReceivedOperatorConversation Encode.Value
    | ReceivedOperatorSettings Encode.Value
    | SetOperatorKeyDraft String
    | OpenSettingsPage SettingsPage
    | OpenSettingsAt SettingsPage
    | SettingsBack
    | ReceivedOperatorModels Encode.Value
    | LoadOperatorModels
    | SetModelSearch String
    | PickOperatorModel String
    | SetConfirmUsageReset Bool
    | ResetUsage
    | SaveOperatorSettings
    | RemoveOperatorKey
    | OpenReminder Int
    | SetDraftReminderTitle String
    | SetDraftReminderDue String
    | SaveReminder
    | SetConfirmDeleteReminder Bool
    | DeleteReminder
    | OpenNativeContact String
    | OpenNativeSms String
    | OpenNativeDialer String
    | OpenNativeEmail String
    | OpenSmsThread String
    | OpenConversation Conversation
    | CloseSmsThread
    | LoadOlderSms
    | ReceivedSmsThread Encode.Value
    | ReceivedConversations Encode.Value
    | SmsChanged
    | ReceivedLaunch Encode.Value
    | SetSmsDraft String
    | SendSms
    | ReceivedSmsSent Encode.Value
    | RequestDefaultSms
    | OpenDefaultAppsSettings
    | StartNewMessage
    | SetNewMessageTo String
    | CancelNewMessage
    | PickAttachments
    | ReceivedAttachments Decode.Value
    | RemoveAttachment String
    | StartThreadWith ThreadTarget
    | OpenSignalChat String
    | OpenChat String String
    | OpenChatWithNumber String String
    | ToggleUnavailable
    | OpenChatAccess
    | OpenAppInfo
    | ToggleChannelMenu
    | SetChannelFilter String
    | ReceivedSignalStatus Encode.Value
    | SignalLink
    | SignalCancelLink
    | SignalUnlink
    | SetConfirmUnlink Bool
    | ShareSignalCode
    | CopySignalLink
    | ReceivedWhatsAppStatus Encode.Value
    | SetWhatsAppPhone String
    | WhatsAppLink
    | WhatsAppCancelLink
    | WhatsAppUnlink
    | SetConfirmWhatsAppUnlink Bool
    | CopyWhatsAppCode
    | ReceivedMessengerStatus Encode.Value
    | MessengerLogin
    | SetMessengerPaste Bool
    | SetMessengerCookies String
    | MessengerLoginCookies
    | MessengerLogout
    | SetConfirmMessengerLogout Bool
    | MessengerCopyLog
    | OpenMassText (List String)
    | ToggleMassTag String
    | SetMassPurpose String
    | SetDraftChannel String String
    | ToggleMassSetup
    | WriteMassTexts
    | DiscardMassTexts
    | ReceivedDraft Encode.Value
    | ToggleMassEdit String
    | SetMassDraftText String String
    | RewriteMassDraft String
    | SendMassDraft String


update : Msg -> Model -> ( Model, Cmd Msg )
update msg model =
    case msg of
        SelectTab tab ->
            ( { model | channelMenuOpen = False, tab = tab, selectedPersonKey = Nothing, smsThread = Nothing, reminderDraft = Nothing, backStack = [], newMessageTo = Nothing, shareDraft = Nothing, operatorShowHistory = False }
            , if tab == MessagesTab then
                Ports.loadConversations ()

              else
                Cmd.none
            )

        SetPeopleFilter f ->
            ( { model | peopleFilter = f }, Cmd.none )

        SetSearch q ->
            ( { model | search = q }, Cmd.none )

        OpenPerson key ->
            let
                push =
                    showPerson key { model | backStack = stackWithCurrent model, smsThread = Nothing, reminderDraft = Nothing }
            in
            case model.backStack of
                (PersonScreen below) :: _ ->
                    if below == key && (model.smsThread /= Nothing || model.reminderDraft /= Nothing) then
                        -- The person this thread or reminder was opened from: just go back to them.
                        goBack model

                    else
                        push

                _ ->
                    push

        ClosePerson ->
            goBack model

        ViewImage url ->
            ( { model | viewingImage = Just url }, Cmd.none )

        NavigateBack steps ->
            goBackTimes steps model

        ToggleSettings ->
            let
                opening =
                    not model.showSettings
            in
            -- The models (their names and prices) are fetched once, as Settings opens.
            if opening && model.operatorModels == ModelsNotLoaded then
                ( { model | showSettings = True, settingsPages = [], channelMenuOpen = False, operatorModels = ModelsLoading }
                , Ports.loadOperatorModels ()
                )

            else
                ( { model | showSettings = opening, settingsPages = [], channelMenuOpen = False }, Cmd.none )

        OpenSettingsPage page ->
            openSettingsPage page model

        OpenSettingsAt page ->
            openSettingsPage page { model | showSettings = True, settingsPages = [], channelMenuOpen = False }

        SettingsBack ->
            ( { model | settingsPages = List.drop 1 model.settingsPages, confirmUsageReset = False }, Cmd.none )

        LoadOperatorModels ->
            ( { model | operatorModels = ModelsLoading }, Ports.loadOperatorModels () )

        ReceivedOperatorModels value ->
            ( { model
                | operatorModels =
                    case Decode.decodeValue (Decode.field "ok" (Decode.list modelInfoDecoder)) value of
                        Ok list ->
                            ModelsLoaded list

                        Err _ ->
                            ModelsFailed
                                (Decode.decodeValue (Decode.field "error" Decode.string) value
                                    |> Result.withDefault "Couldn't load OpenRouter's models."
                                )
              }
            , Cmd.none
            )

        SetModelSearch query ->
            ( { model | modelSearch = query }, Cmd.none )

        PickOperatorModel id ->
            ( { model | operatorModel = id, settingsPages = List.drop 1 model.settingsPages, modelSearch = "" }
            , Ports.saveOperatorSettings (Encode.object [ ( "model", Encode.string id ) ])
            )

        SetConfirmUsageReset on ->
            ( { model | confirmUsageReset = on }, Cmd.none )

        ResetUsage ->
            ( { model | confirmUsageReset = False }, Ports.resetOperatorUsage () )

        SetTheme pref ->
            ( { model | themePref = pref }, Ports.setTheme pref )

        SyncNow ->
            ( { model | loading = True }, Ports.syncAndLoad () )

        RequestPermission kind ->
            ( { model | loading = True }, Ports.requestPermission kind )

        ReceivedSnapshot value ->
            case Decode.decodeValue snapshotDecoder value of
                Ok snap ->
                    let
                        reloadTimelineCmd =
                            case model.selectedPersonKey of
                                Just key ->
                                    Ports.loadTimeline key

                                Nothing ->
                                    Cmd.none

                        reloadThreadCmd =
                            case model.smsThread of
                                Just thread ->
                                    requestSmsThread thread.target Nothing

                                Nothing ->
                                    Cmd.none

                        -- Also keeps the Messages unread badge current on resume.
                        reloadConversationsCmd =
                            Ports.loadConversations ()

                        refreshed =
                            { model
                                | snapshot = snap
                                , nowLocal = decodeNowLocal value model.nowLocal
                                , loading = False
                                , error = Nothing
                            }
                    in
                    case model.pendingLaunch of
                        Just launch ->
                            openLaunch launch { refreshed | pendingLaunch = Nothing }
                                |> Tuple.mapSecond (\cmd -> Cmd.batch [ cmd, reloadTimelineCmd ])

                        Nothing ->
                            ( refreshed
                            , Cmd.batch [ reloadTimelineCmd, reloadThreadCmd, reloadConversationsCmd ]
                            )

                Err err ->
                    ( { model | loading = False, error = Just (Decode.errorToString err) }, Cmd.none )

        ReceivedTimeline value ->
            case Decode.decodeValue timelinePayloadDecoder value of
                Ok ( key, events ) ->
                    if model.selectedPersonKey == Just key then
                        ( { model
                            | timeline = events
                            , timelineLoading = False
                            , nowLocal = decodeNowLocal value model.nowLocal
                          }
                        , Cmd.none
                        )

                    else
                        ( model, Cmd.none )

                Err err ->
                    ( { model | timelineLoading = False, error = Just (Decode.errorToString err) }, Cmd.none )

        ReceivedError err ->
            ( { model
                | loading = False
                , timelineLoading = False
                , smsThread = Maybe.map (\t -> { t | loading = False, loadingOlder = False, sending = False }) model.smsThread
                , error = Just err
              }
            , Cmd.none
            )

        DismissError ->
            ( { model | error = Nothing }, Cmd.none )

        SetCheckin key maybeDays ->
            let
                payload =
                    Encode.object
                        [ ( "lookupKey", Encode.string key )
                        , ( "days"
                          , case maybeDays of
                                Just d ->
                                    Encode.int d

                                Nothing ->
                                    Encode.null
                          )
                        ]
            in
            ( model, Ports.setCheckin payload )

        SetPresetDraft txt ->
            ( { model | presetDraft = txt }, Cmd.none )

        SubmitPreset ->
            case parseCadence model.presetDraft of
                Just days ->
                    ( { model | presetDraft = "" }, Ports.addCadencePreset days )

                Nothing ->
                    ( model, Cmd.none )

        ReceivedSims value ->
            case Decode.decodeValue simsDecoder value of
                Ok sims ->
                    ( { model | sims = sims }, Cmd.none )

                Err _ ->
                    ( model, Cmd.none )

        SetMessageBox box ->
            ( { model | messageBox = box }, Cmd.none )

        MoveConversation key category ->
            ( { model
                | conversations =
                    List.map
                        (\c ->
                            if c.categoryKey == key then
                                { c | category = category }

                            else
                                c
                        )
                        model.conversations
              }
            , Ports.setConversationCategory { key = key, category = category }
            )

        ClockTick nowLocal ->
            ( { model | nowLocal = nowLocal }, Cmd.none )

        PickSim id ->
            let
                sims =
                    model.sims
            in
            ( { model | sims = { sims | selected = Just id } }, Ports.setSmsSim id )

        RemovePreset days ->
            ( model, Ports.removeCadencePreset days )

        SetNewTag txt ->
            ( { model | newTag = txt }, Cmd.none )

        SubmitTag key ->
            let
                cleaned =
                    String.trim model.newTag
            in
            if String.isEmpty cleaned then
                ( model, Cmd.none )

            else
                ( { model | newTag = "" }
                , addTagCmd key (canonicalTag model.snapshot.tags cleaned)
                )

        AddExistingTag key tagName ->
            ( { model | newTag = "" }, addTagCmd key tagName )

        RemoveTag key tagName ->
            ( model
            , Ports.removeTag
                (Encode.object
                    [ ( "lookupKey", Encode.string key )
                    , ( "tag", Encode.string tagName )
                    ]
                )
            )

        ToggleLogForm ->
            ( { model | showLogForm = not model.showLogForm, logDate = "", logTime = "" }, Cmd.none )

        SetLogDate d ->
            ( { model | logDate = d }, Cmd.none )

        SetLogTime t ->
            ( { model | logTime = t }, Cmd.none )

        SetLogBody b ->
            ( { model | logBody = b }, Cmd.none )

        SubmitLog key ->
            let
                cleaned =
                    String.trim model.logBody
            in
            if String.isEmpty cleaned then
                ( model, Cmd.none )

            else
                ( { model | showLogForm = False, logBody = "", logDate = "", logTime = "" }
                , Ports.logTouchpoint
                    (Encode.object
                        [ ( "lookup_key", Encode.string key )
                        , ( "kind", Encode.string "logged" )
                        , ( "body", Encode.string cleaned )
                        , ( "at_local"
                          , if String.isEmpty model.logDate && String.isEmpty model.logTime then
                                -- Untouched: now, to the second.
                                Encode.null

                            else
                                Encode.string (logDateDraft model ++ "T" ++ logTimeDraft model)
                          )
                        ]
                    )
                )

        SetReminderTitle t ->
            ( { model | reminderTitle = t }, Cmd.none )

        SetReminderDue d ->
            ( { model | reminderDue = d }, Cmd.none )

        SubmitReminder lookupKey ->
            let
                cleaned =
                    String.trim model.reminderTitle

                due =
                    reminderDueDraft model
            in
            if String.isEmpty cleaned || String.isEmpty due then
                ( model, Cmd.none )

            else
                ( { model | reminderTitle = "", reminderDue = "" }
                , Ports.createReminder
                    (Encode.object
                        [ ( "lookup_key", Encode.string lookupKey )
                        , ( "title", Encode.string cleaned )
                        , ( "due_at", Encode.string due )
                        ]
                    )
                )

        ToggleReminder id ->
            ( model, Ports.toggleReminder id )

        ConversationOver keys ->
            let
                over c =
                    if List.member c.categoryKey keys then
                        { c | replyDueAt = Nothing, replyDueLocal = Nothing }

                    else
                        c

                next =
                    { model | conversations = List.map over model.conversations }
            in
            ( next, Cmd.batch (syncReplyAgenda next :: List.map Ports.dismissReply keys) )

        SetOperatorDraft draft ->
            ( { model | operatorDraft = draft }, Cmd.none )

        SubmitOperator ->
            let
                line =
                    String.trim model.operatorDraft
            in
            if String.isEmpty line || model.operatorBusy then
                ( model, Cmd.none )

            else
                ( { model
                    | operatorDraft = ""
                    , operatorBusy = True
                    , operatorLog = model.operatorLog ++ [ OperatorEntry "you" line [] ]
                  }
                , Ports.operatorSend
                    (Encode.object
                        [ ( "text", Encode.string line )
                        , ( "conversationId"
                          , model.operatorConversation |> Maybe.map Encode.int |> Maybe.withDefault Encode.null
                          )
                        ]
                    )
                )

        ReceivedOperatorReply value ->
            case Decode.decodeValue operatorReplyDecoder value of
                Ok ( conversationId, entry ) ->
                    ( { model
                        | operatorBusy = False
                        , operatorConversation = Just conversationId
                        , operatorLog = model.operatorLog ++ [ entry ]
                      }
                    , Cmd.none
                    )

                Err err ->
                    ( { model
                        | operatorBusy = False
                        , operatorLog = model.operatorLog ++ [ OperatorEntry "error" (Decode.errorToString err) [] ]
                      }
                    , Cmd.none
                    )

        ReceivedOperatorError err ->
            ( { model | operatorBusy = False, operatorLog = model.operatorLog ++ [ OperatorEntry "error" err [] ] }
            , Cmd.none
            )

        UndoOperatorAction id ->
            ( model, Ports.operatorUndo id )

        ReceivedOperatorUndone id ->
            let
                mark action =
                    if action.id == id then
                        { action | undone = True }

                    else
                        action
            in
            ( { model | operatorLog = List.map (\entry -> { entry | actions = List.map mark entry.actions }) model.operatorLog }
            , Cmd.none
            )

        NewOperatorConversation ->
            if model.operatorBusy then
                ( model, Cmd.none )

            else
                ( { model | operatorLog = [], operatorConversation = Nothing, operatorShowHistory = False }, Cmd.none )

        ToggleOperatorHistory ->
            ( { model | operatorShowHistory = not model.operatorShowHistory }, Cmd.none )

        OpenOperatorConversation id ->
            if model.operatorBusy then
                ( model, Cmd.none )

            else
                ( { model | operatorShowHistory = False }, Ports.operatorOpen id )

        ReceivedOperatorConversations value ->
            case
                Decode.decodeValue
                    (Decode.list
                        (Decode.map3 OperatorConversation
                            (Decode.field "id" Decode.int)
                            (Decode.field "title" Decode.string)
                            (Decode.field "at_local" Decode.int)
                        )
                    )
                    value
            of
                Ok list ->
                    ( { model | operatorConversations = list }, Cmd.none )

                Err _ ->
                    ( model, Cmd.none )

        ReceivedOperatorConversation value ->
            case Decode.decodeValue operatorConversationDecoder value of
                Ok ( id, entries ) ->
                    if model.operatorBusy then
                        ( model, Cmd.none )

                    else
                        ( { model | operatorConversation = Just id, operatorLog = entries }, Cmd.none )

                Err _ ->
                    ( model, Cmd.none )

        ReceivedOperatorSettings value ->
            case
                Decode.decodeValue
                    (Decode.map3 (\a b c -> ( a, b, c ))
                        (Decode.field "configured" Decode.bool)
                        (Decode.field "model" Decode.string)
                        (Decode.oneOf [ Decode.field "usage" usageDecoder, Decode.succeed noUsage ])
                    )
                    value
            of
                Ok ( configured, modelName, usage ) ->
                    ( { model
                        | operatorConfigured = configured
                        , operatorModel = modelName
                        , operatorKeyDraft = ""
                        , operatorUsage = usage
                      }
                    , Cmd.none
                    )

                Err _ ->
                    ( model, Cmd.none )

        SetOperatorKeyDraft draft ->
            ( { model | operatorKeyDraft = draft }, Cmd.none )

        SaveOperatorSettings ->
            let
                key =
                    String.trim model.operatorKeyDraft
            in
            if String.isEmpty key then
                ( model, Cmd.none )

            else
                ( model, Ports.saveOperatorSettings (Encode.object [ ( "key", Encode.string key ) ]) )

        RemoveOperatorKey ->
            ( model, Ports.saveOperatorSettings (Encode.object [ ( "key", Encode.string "" ) ]) )

        OpenReminder id ->
            case findReminder id model.snapshot.reminders of
                Just r ->
                    ( { model
                        | backStack = stackWithCurrent model
                        , smsThread = Nothing
                        , reminderDraft = Just (draftFor r)
                      }
                    , Cmd.none
                    )

                Nothing ->
                    ( model, Cmd.none )

        SetDraftReminderTitle t ->
            ( { model | reminderDraft = Maybe.map (\d -> { d | title = t }) model.reminderDraft }, Cmd.none )

        SetDraftReminderDue d ->
            ( { model | reminderDraft = Maybe.map (\draft -> { draft | due = d }) model.reminderDraft }, Cmd.none )

        SaveReminder ->
            case model.reminderDraft of
                Just draft ->
                    if canSaveReminder draft then
                        goBack model
                            |> Tuple.mapSecond
                                (\cmd ->
                                    Cmd.batch
                                        [ cmd
                                        , Ports.updateReminder
                                            (Encode.object
                                                [ ( "id", Encode.int draft.id )
                                                , ( "title", Encode.string (String.trim draft.title) )
                                                , ( "due_at", Encode.string (String.trim draft.due) )
                                                ]
                                            )
                                        ]
                                )

                    else
                        ( model, Cmd.none )

                Nothing ->
                    ( model, Cmd.none )

        SetConfirmDeleteReminder on ->
            ( { model | reminderDraft = Maybe.map (\d -> { d | confirmDelete = on }) model.reminderDraft }, Cmd.none )

        DeleteReminder ->
            case model.reminderDraft of
                Just draft ->
                    goBack model
                        |> Tuple.mapSecond (\cmd -> Cmd.batch [ cmd, Ports.deleteReminder draft.id ])

                Nothing ->
                    ( model, Cmd.none )

        OpenNativeContact key ->
            ( model, Ports.openContact key )

        OpenNativeSms phone ->
            ( model
            , Ports.openSms
                (Encode.object
                    [ ( "phone", Encode.string phone )
                    , ( "body", Encode.string "" )
                    ]
                )
            )

        OpenNativeDialer phone ->
            ( model, Ports.openDialer phone )

        OpenSmsThread key ->
            openThread (PersonThread key) "" model

        OpenConversation convo ->
            if convo.channel == "signal" then
                update (OpenSignalChat convo.threadKey) model

            else if isChatChannel convo.channel then
                openThread (ChatThread convo.channel convo.threadKey) "" model

            else
                openThread (targetForAddress model.snapshot.people convo.threadId convo.address) "" model

        StartThreadWith target ->
            case model.shareDraft of
                Just share ->
                    case target of
                        PersonThread _ ->
                            openThread target share.body { model | newMessageTo = Nothing, shareDraft = Nothing }
                                |> Tuple.mapFirst (withAttachments share.attachments)

                        ConversationThread _ _ ->
                            openThread target share.body { model | newMessageTo = Nothing, shareDraft = Nothing }
                                |> Tuple.mapFirst (withAttachments share.attachments)

                        _ ->
                            -- Relay can't send files through chat apps: the text goes, the files stay.
                            openThread target share.body { model | newMessageTo = Nothing, shareDraft = Nothing }
                                |> Tuple.mapSecond
                                    (\cmd -> Cmd.batch (cmd :: List.map (.id >> Ports.discardAttachment) share.attachments))

                Nothing ->
                    openThread target "" { model | newMessageTo = Nothing }

        CloseSmsThread ->
            goBack model

        LoadOlderSms ->
            case model.smsThread of
                Just thread ->
                    case List.head thread.messages of
                        Just oldest ->
                            if thread.hasMore && not thread.loadingOlder then
                                ( { model | smsThread = Just { thread | loadingOlder = True } }
                                , requestSmsThread thread.target (Just oldest.at)
                                )

                            else
                                ( model, Cmd.none )

                        Nothing ->
                            ( model, Cmd.none )

                Nothing ->
                    ( model, Cmd.none )

        ReceivedSmsThread value ->
            case Decode.decodeValue smsThreadPageDecoder value of
                Ok page ->
                    case model.smsThread of
                        Just thread ->
                            if threadKey thread.target == page.requestKey then
                                let
                                    hasUnread =
                                        List.any (\m -> m.direction == "incoming" && not m.read) page.messages
                                in
                                ( { model
                                    | smsThread = Just (mergeSmsPage page thread)
                                    , nowLocal = decodeNowLocal value model.nowLocal
                                    , conversations =
                                        if page.before == Nothing then
                                            markConversationsRead model thread.target model.conversations

                                        else
                                            model.conversations
                                  }
                                , if hasUnread && page.before == Nothing then
                                    Ports.markSmsRead (targetArgs thread.target)

                                  else
                                    Cmd.none
                                )

                            else
                                ( model, Cmd.none )

                        Nothing ->
                            ( model, Cmd.none )

                Err err ->
                    ( { model
                        | smsThread = Maybe.map (\t -> { t | loading = False, loadingOlder = False }) model.smsThread
                        , error = Just (Decode.errorToString err)
                      }
                    , Cmd.none
                    )

        ReceivedConversations value ->
            case Decode.decodeValue (Decode.field "conversations" (Decode.list conversationDecoder)) value of
                Ok list ->
                    let
                        next =
                            { model
                                | conversations = list
                                , conversationsLoaded = True
                                , nowLocal = decodeNowLocal value model.nowLocal
                            }
                    in
                    ( next, syncReplyAgenda next )

                Err err ->
                    ( { model | conversationsLoaded = True, error = Just (Decode.errorToString err) }, Cmd.none )

        SmsChanged ->
            ( model
            , Cmd.batch
                [ case model.smsThread of
                    Just thread ->
                        requestSmsThread thread.target Nothing

                    Nothing ->
                        Cmd.none
                , Ports.loadConversations ()
                ]
            )

        ReceivedLaunch value ->
            case Decode.decodeValue launchDecoder value of
                Ok launch ->
                    if List.isEmpty model.snapshot.people && model.loading then
                        -- Wait for contacts so the number can be matched to a person.
                        ( { model | pendingLaunch = Just launch }, Cmd.none )

                    else
                        openLaunch launch model

                Err _ ->
                    ( model, Cmd.none )

        SetSmsDraft txt ->
            ( { model | smsThread = Maybe.map (\t -> { t | draft = txt }) model.smsThread }, Cmd.none )

        SendSms ->
            case model.smsThread of
                Just thread ->
                    let
                        body =
                            String.trim thread.draft

                        to =
                            case thread.target of
                                ChatThread _ _ ->
                                    Just ( "", Encode.null )

                                _ ->
                                    replyAddress model thread |> Maybe.map (\a -> ( a, Encode.null ))
                    in
                    case to of
                        Just ( address, _ ) ->
                            if (String.isEmpty body && List.isEmpty thread.attachments) || thread.sending || thread.attaching then
                                ( model, Cmd.none )

                            else
                                ( { model | smsThread = Just { thread | sending = True } }
                                , Ports.sendSms
                                    (Encode.object
                                        [ ( "requestKey", Encode.string (threadKey thread.target) )
                                        , ( "to", Encode.string address )
                                        , ( "chat", chatArgs thread.target )
                                        , ( "body", Encode.string body )
                                        , ( "attachments", Encode.list (.id >> Encode.string) thread.attachments )
                                        ]
                                    )
                                )

                        Nothing ->
                            ( model, Cmd.none )

                Nothing ->
                    ( model, Cmd.none )

        ReceivedSmsSent value ->
            case ( model.smsThread, Decode.decodeValue sentDecoder value ) of
                ( _, Ok ( key, result ) ) ->
                    if String.startsWith massKeyPrefix key then
                        massSent (String.dropLeft (String.length massKeyPrefix) key) result model

                    else
                        case model.smsThread of
                            Just thread ->
                                threadSent thread key result model

                            Nothing ->
                                ( model, Cmd.none )

                _ ->
                    ( model, Cmd.none )

        RequestDefaultSms ->
            ( { model | loading = True }, Ports.requestDefaultSms () )

        OpenDefaultAppsSettings ->
            ( model, Ports.openDefaultAppsSettings () )

        StartNewMessage ->
            ( { model | newMessageTo = Just "" }, Cmd.none )

        SetNewMessageTo txt ->
            ( { model | newMessageTo = Just txt }, Cmd.none )

        CancelNewMessage ->
            closeNewMessage model

        PickAttachments ->
            case model.smsThread of
                Just thread ->
                    ( { model | smsThread = Just { thread | attaching = True } }
                    , Ports.pickAttachments (threadKey thread.target)
                    )

                Nothing ->
                    ( model, Cmd.none )

        ReceivedAttachments value ->
            case ( model.smsThread, Decode.decodeValue pickedDecoder value ) of
                ( Just thread, Ok picked ) ->
                    if threadKey thread.target /= picked.requestKey then
                        ( model, Cmd.batch (List.map (.id >> Ports.discardAttachment) picked.attachments) )

                    else
                        ( { model
                            | smsThread = Just { thread | attaching = False, attachments = thread.attachments ++ picked.attachments }
                            , error =
                                if String.isEmpty picked.problem then
                                    model.error

                                else
                                    Just picked.problem
                          }
                        , Cmd.none
                        )

                _ ->
                    ( { model | smsThread = Maybe.map (\t -> { t | attaching = False }) model.smsThread }, Cmd.none )

        RemoveAttachment id ->
            ( { model | smsThread = Maybe.map (\t -> { t | attachments = List.filter (\a -> a.id /= id) t.attachments }) model.smsThread }
            , Ports.discardAttachment id
            )

        OpenNativeEmail email ->
            ( model, Ports.openEmail email )

        OpenSignalChat key ->
            -- Signal chats are read and answered in Signal's own app.
            let
                ( closed, discard ) =
                    if model.newMessageTo /= Nothing then
                        closeNewMessage model

                    else
                        ( model, Cmd.none )
            in
            ( { closed
                | channelMenuOpen = False
                , conversations =
                    List.map
                        (\c ->
                            if c.channel == "signal" && c.threadKey == key then
                                { c | unread = 0 }

                            else
                                c
                        )
                        closed.conversations
              }
            , Cmd.batch [ discard, Ports.openSignalChat key ]
            )

        ToggleChannelMenu ->
            ( { model | channelMenuOpen = not model.channelMenuOpen }, Cmd.none )

        SetChannelFilter channel ->
            ( { model | channelFilter = channel, channelMenuOpen = False }, Cmd.none )

        ReceivedSignalStatus value ->
            case Decode.decodeValue signalStatusDecoder value of
                Ok status ->
                    ( { model
                        | signal = status
                        , confirmUnlink = model.confirmUnlink && status.state == "linked"
                      }
                    , Cmd.none
                    )

                Err _ ->
                    ( model, Cmd.none )

        SignalLink ->
            ( { model | signal = { signalOff | state = "linking" } }, Ports.signalLink () )

        SignalCancelLink ->
            ( model, Ports.signalCancelLink () )

        SignalUnlink ->
            ( { model | confirmUnlink = False }, Ports.signalUnlink () )

        SetConfirmUnlink on ->
            ( { model | confirmUnlink = on }, Cmd.none )

        ShareSignalCode ->
            case model.signal.linkQr of
                Just qr ->
                    ( model, Ports.shareImage { dataUrl = qr, fileName = "relay-signal-link.png", text = signalShareText } )

                Nothing ->
                    ( model, Cmd.none )

        CopySignalLink ->
            ( model, Maybe.map Ports.copyText model.signal.linkUrl |> Maybe.withDefault Cmd.none )

        -- Opens Settings (Signal's, Messenger's and the rest are there).
        OpenChat channel key ->
            ( model, Ports.openChat (Encode.object [ ( "channel", Encode.string channel ), ( "threadKey", Encode.string key ) ]) )

        OpenChatWithNumber channel phone ->
            ( model
            , Ports.openChat
                (Encode.object
                    [ ( "channel", Encode.string channel )
                    , ( "threadKey", Encode.string "" )
                    , ( "phone", Encode.string phone )
                    ]
                )
            )

        ToggleUnavailable ->
            ( { model | showUnavailable = not model.showUnavailable }, Cmd.none )

        OpenChatAccess ->
            ( model, Ports.openChatAccess () )

        ReceivedWhatsAppStatus value ->
            case Decode.decodeValue whatsappStatusDecoder value of
                Ok status ->
                    ( { model
                        | whatsapp = status
                        , confirmWhatsAppUnlink = model.confirmWhatsAppUnlink && status.state == "linked"
                        , whatsappPhone =
                            if String.isEmpty model.whatsappPhone then
                                Maybe.withDefault "" status.phone

                            else
                                model.whatsappPhone
                      }
                    , Cmd.none
                    )

                Err _ ->
                    ( model, Cmd.none )

        SetWhatsAppPhone phone ->
            ( { model | whatsappPhone = phone }, Cmd.none )

        WhatsAppLink ->
            ( { model | whatsapp = { whatsappOff | state = "linking", phone = Just model.whatsappPhone } }
            , Ports.whatsappLink model.whatsappPhone
            )

        WhatsAppCancelLink ->
            ( model, Ports.whatsappCancelLink () )

        WhatsAppUnlink ->
            ( { model | confirmWhatsAppUnlink = False }, Ports.whatsappUnlink () )

        SetConfirmWhatsAppUnlink on ->
            ( { model | confirmWhatsAppUnlink = on }, Cmd.none )

        CopyWhatsAppCode ->
            ( model, Maybe.map Ports.copyText model.whatsapp.pairCode |> Maybe.withDefault Cmd.none )

        ReceivedMessengerStatus value ->
            case Decode.decodeValue messengerStatusDecoder value of
                Ok status ->
                    ( { model
                        | messenger = status
                        , confirmMessengerLogout = model.confirmMessengerLogout && status.state /= "off"
                      }
                    , Cmd.none
                    )

                Err _ ->
                    ( model, Cmd.none )

        MessengerLogin ->
            ( { model | messenger = { messengerOff | state = "logging_in" } }, Ports.messengerLogin () )

        SetMessengerPaste on ->
            ( { model | messengerPaste = on }, Cmd.none )

        SetMessengerCookies cookies ->
            ( { model | messengerCookies = cookies }, Cmd.none )

        MessengerLoginCookies ->
            ( { model | messenger = { messengerOff | state = "connecting" }, messengerCookies = "", messengerPaste = False }
            , Ports.messengerLoginCookies model.messengerCookies
            )

        MessengerLogout ->
            ( { model | confirmMessengerLogout = False }, Ports.messengerLogout () )

        SetConfirmMessengerLogout on ->
            ( { model | confirmMessengerLogout = on }, Cmd.none )

        MessengerCopyLog ->
            ( model, Ports.messengerCopyLog () )

        OpenAppInfo ->
            ( model, Ports.openAppInfo () )

        OpenMassText tags ->
            let
                fresh =
                    { tags = tags
                    , purpose = ""
                    , showSetup = True
                    , batch = 0
                    , drafts = []
                    }

                mass =
                    case model.massText of
                        -- What was written is kept: carry on with it.
                        Just kept ->
                            if List.isEmpty kept.drafts then
                                { kept | tags = tags }

                            else
                                kept

                        Nothing ->
                            fresh
            in
            -- Messenger chats are matched to people from the conversation list.
            ( { model | massText = Just mass, massOpen = True, channelMenuOpen = False }, Ports.loadConversations () )

        ToggleMassTag tag ->
            updateMass
                (\m ->
                    { m
                        | tags =
                            if List.member tag m.tags then
                                List.filter ((/=) tag) m.tags

                            else
                                m.tags ++ [ tag ]
                    }
                )
                model

        SetMassPurpose purpose ->
            updateMass (\m -> { m | purpose = purpose }) model

        SetDraftChannel key channel ->
            updateDraft key (\d -> { d | channel = channel }) model

        ToggleMassSetup ->
            updateMass (\m -> { m | showSetup = not m.showSetup }) model

        WriteMassTexts ->
            case model.massText of
                Just mass ->
                    let
                        drafts =
                            massReachable model mass
                                |> List.filterMap
                                    (\p ->
                                        defaultChannel model p
                                            |> Maybe.map
                                                (\channel ->
                                                    { lookupKey = p.lookupKey
                                                    , channel = channel
                                                    , writtenFor = channel
                                                    , text = ""
                                                    , state = DraftWriting
                                                    , editing = False
                                                    }
                                                )
                                    )

                        batch =
                            model.massBatches + 1
                    in
                    if List.isEmpty drafts || String.isEmpty (String.trim mass.purpose) || not model.operatorConfigured then
                        ( model, Cmd.none )

                    else
                        ( { model
                            | massBatches = batch
                            , massText = Just { mass | batch = batch, showSetup = False, drafts = drafts }
                          }
                        , draftCmd batch mass.purpose drafts
                        )

                Nothing ->
                    ( model, Cmd.none )

        DiscardMassTexts ->
            case model.massText of
                Just mass ->
                    let
                        batch =
                            model.massBatches + 1
                    in
                    -- A new, empty batch: what was still to be written is dropped.
                    ( { model | massBatches = batch, massText = Just { mass | drafts = [], batch = batch, showSetup = True } }
                    , draftCmd batch "" []
                    )

                Nothing ->
                    ( model, Cmd.none )

        ReceivedDraft value ->
            let
                decoder =
                    Decode.map3 (\batch key result -> ( batch, key, result ))
                        (Decode.field "batch" Decode.int)
                        (Decode.field "lookup_key" Decode.string)
                        (Decode.oneOf
                            [ Decode.map Ok (Decode.field "text" Decode.string)
                            , Decode.map Err (Decode.field "error" Decode.string)
                            ]
                        )
            in
            case ( model.massText, Decode.decodeValue decoder value ) of
                ( Just mass, Ok ( batch, key, result ) ) ->
                    if batch /= mass.batch then
                        ( model, Cmd.none )

                    else
                        updateDraft key
                            (\d ->
                                if d.state /= DraftWriting then
                                    d

                                else
                                    case result of
                                        Ok written ->
                                            { d | text = written, state = DraftWritten }

                                        Err problem ->
                                            { d | state = DraftFailed problem }
                            )
                            model

                _ ->
                    ( model, Cmd.none )

        ToggleMassEdit key ->
            updateDraft key (\d -> { d | editing = not d.editing }) model

        SetMassDraftText key draftText ->
            updateDraft key (\d -> { d | text = draftText }) model

        RewriteMassDraft key ->
            case model.massText of
                Just mass ->
                    case findDraft key mass of
                        Just draft ->
                            let
                                ( next, _ ) =
                                    updateDraft key (\d -> { d | state = DraftWriting, editing = False, writtenFor = d.channel }) model
                            in
                            ( next, draftCmd mass.batch mass.purpose [ draft ] )

                        Nothing ->
                            ( model, Cmd.none )

                Nothing ->
                    ( model, Cmd.none )

        SendMassDraft key ->
            case ( model.massText, findPerson key model.snapshot.people ) of
                ( Just mass, Just person ) ->
                    case findDraft key mass |> Maybe.map (\d -> ( d, massRoute model d.channel person )) of
                        Just ( draft, Ok route ) ->
                            let
                                ( subject, body ) =
                                    massMessage draft.channel draft.text
                            in
                            case draft.state of
                                DraftWritten ->
                                    sendMassDraft key route subject body model

                                DraftSent _ ->
                                    sendMassDraft key route subject body model

                                _ ->
                                    ( model, Cmd.none )

                        _ ->
                            ( model, Cmd.none )

                _ ->
                    ( model, Cmd.none )



{-| Opens a Settings page on top of the one showing. The operator's pages fetch
OpenRouter's models (with their prices) if they aren't there yet.
-}
openSettingsPage : SettingsPage -> Model -> ( Model, Cmd Msg )
openSettingsPage page model =
    let
        next =
            { model | settingsPages = page :: model.settingsPages, confirmUsageReset = False }
    in
    case ( page, model.operatorModels ) of
        ( OperatorPage, ModelsNotLoaded ) ->
            ( { next | operatorModels = ModelsLoading }, Ports.loadOperatorModels () )

        ( ModelPickerPage, ModelsNotLoaded ) ->
            ( { next | operatorModels = ModelsLoading }, Ports.loadOperatorModels () )

        ( ModelPickerPage, ModelsFailed _ ) ->
            ( { next | operatorModels = ModelsLoading }, Ports.loadOperatorModels () )

        _ ->
            ( next, Cmd.none )



-- MASS TEXTS


massKeyPrefix : String
massKeyPrefix =
    "mass:"


massChannels : List ( String, String )
massChannels =
    [ ( "sms", "SMS" ), ( "whatsapp", "WhatsApp" ), ( "signal", "Signal" ), ( "messenger", "Messenger" ), ( "email", "Email" ) ]


massChannelName : String -> String
massChannelName channel =
    massChannels
        |> List.filter (\( key, _ ) -> key == channel)
        |> List.head
        |> Maybe.map Tuple.second
        |> Maybe.withDefault channel


updateMass : (MassText -> MassText) -> Model -> ( Model, Cmd Msg )
updateMass change model =
    ( { model | massText = Maybe.map change model.massText }, Cmd.none )


updateDraft : String -> (MassDraft -> MassDraft) -> Model -> ( Model, Cmd Msg )
updateDraft key change =
    updateMass
        (\m ->
            { m
                | drafts =
                    List.map
                        (\d ->
                            if d.lookupKey == key then
                                change d

                            else
                                d
                        )
                        m.drafts
            }
        )


findDraft : String -> MassText -> Maybe MassDraft
findDraft key mass =
    mass.drafts |> List.filter (\d -> d.lookupKey == key) |> List.head


draftCmd : Int -> String -> List MassDraft -> Cmd msg
draftCmd batch purpose drafts =
    Ports.draftMessages
        (Encode.object
            [ ( "batch", Encode.int batch )
            , ( "purpose", Encode.string (String.trim purpose) )
            , ( "people"
              , Encode.list
                    (\d -> Encode.object [ ( "lookupKey", Encode.string d.lookupKey ), ( "channel", Encode.string d.channel ) ])
                    drafts
              )
            ]
        )


{-| Everyone with any of the mass text's tags.
-}
massRecipients : Model -> MassText -> List Person
massRecipients model mass =
    model.snapshot.people
        |> List.filter (\p -> List.any (\t -> List.member t mass.tags) p.tags)


{-| The recipients who can get a message on some channel.
-}
massReachable : Model -> MassText -> List Person
massReachable model mass =
    massRecipients model mass
        |> List.filter (\p -> not (List.isEmpty (reachableChannels model p)))


{-| The channels a message can reach them on, in the order offered.
-}
reachableChannels : Model -> Person -> List String
reachableChannels model person =
    massChannels
        |> List.map Tuple.first
        |> List.filter (\channel -> isOk (massRoute model channel person))


{-| The channel last written with them on: their latest conversation (one-to-one) in
Messages, or a touch logged on a chat channel, whichever is later.
-}
lastWrittenChannel : Model -> Person -> Maybe String
lastWrittenChannel model person =
    let
        isTheirs convo =
            not convo.isGroup
                && (case convo.channel of
                        "signal" ->
                            person.signalThread == Just convo.threadKey

                        "sms" ->
                            (personForAddress model.snapshot.people convo.address |> Maybe.map .lookupKey) == Just person.lookupKey

                        _ ->
                            (chatPerson model convo |> Maybe.map .lookupKey) == Just person.lookupKey
                   )

        fromConversations =
            model.conversations
                |> List.filter isTheirs
                |> List.map (\c -> ( c.atLocal, c.channel ))

        fromTouch =
            case person.lastTouchLocal of
                Just at ->
                    if List.member person.lastTouchChannel [ "sms", "whatsapp", "signal", "messenger" ] then
                        [ ( at, person.lastTouchChannel ) ]

                    else
                        []

                Nothing ->
                    []
    in
    (fromConversations ++ fromTouch)
        |> List.sortBy (Tuple.first >> negate)
        |> List.head
        |> Maybe.map Tuple.second


{-| The channel their message starts on: the last one written with them on, when it can
reach them, else the first that can.
-}
defaultChannel : Model -> Person -> Maybe String
defaultChannel model person =
    let
        reachable =
            reachableChannels model person
    in
    case lastWrittenChannel model person of
        Just last ->
            if List.member last reachable then
                Just last

            else
                List.head reachable

        Nothing ->
            List.head reachable


isOk : Result e a -> Bool
isOk result =
    case result of
        Ok _ ->
            True

        Err _ ->
            False


{-| Their chat on a channel, as Relay knows it (by number, else by exact name).
-}
personChat : Model -> String -> Person -> Maybe Conversation
personChat model channel person =
    model.conversations
        |> List.filter
            (\c ->
                c.channel
                    == channel
                    && (chatPerson model c |> Maybe.map .lookupKey)
                    == Just person.lookupKey
            )
        |> List.head


{-| How a message reaches them on this channel, or why it can't.
-}
massRoute : Model -> String -> Person -> Result String MassRoute
massRoute model channel person =
    let
        perms =
            model.snapshot.permissions

        byPhone toRoute =
            List.head person.phones
                |> Maybe.map toRoute
                |> Result.fromMaybe "No phone number in Contacts."
    in
    case channel of
        "sms" ->
            byPhone
                (if perms.canSend then
                    SmsInApp

                 else
                    SmsApp
                )

        "whatsapp" ->
            if perms.whatsapp then
                byPhone WhatsAppTo

            else
                Err "WhatsApp isn't installed on this phone."

        "signal" ->
            case person.signalThread of
                Just key ->
                    Ok (SignalChat key)

                Nothing ->
                    if model.signal.state /= "linked" then
                        Err "Signal isn't linked to Relay."

                    else
                        Err "Not on Signal, as far as Relay knows."

        "messenger" ->
            personChat model "messenger" person
                |> Maybe.map (.threadKey >> MessengerChat)
                |> Result.fromMaybe "No Messenger chat with them that Relay knows of."

        "email" ->
            List.head person.emails
                |> Maybe.map EmailTo
                |> Result.fromMaybe "No email address in Contacts."

        _ ->
            Err "Relay can't send on this channel."


{-| Where it goes, as the row shows it: the number or address ("" for a chat).
-}
routeTarget : MassRoute -> String
routeTarget route =
    case route of
        SmsInApp phone ->
            phone

        SmsApp phone ->
            phone

        WhatsAppTo phone ->
            phone

        SignalChat _ ->
            ""

        MessengerChat _ ->
            ""

        EmailTo address ->
            address


{-| The send button's label, and what the row says once it has gone.
-}
routeLabels : MassRoute -> ( String, String )
routeLabels route =
    case route of
        SmsInApp _ ->
            ( "Send", "Sent" )

        SmsApp _ ->
            ( "Open in Messages", "Opened in Messages" )

        WhatsAppTo _ ->
            ( "Open in WhatsApp", "Opened in WhatsApp" )

        SignalChat _ ->
            ( "Copy & open Signal", "Copied, Signal opened" )

        MessengerChat _ ->
            ( "Copy & open Messenger", "Copied, Messenger opened" )

        EmailTo _ ->
            ( "Open in email", "Opened in email" )


{-| An email's subject (its first line, "Subject: …") and the body; other channels have
no subject, so a subject line written for email is left out.
-}
massMessage : String -> String -> ( String, String )
massMessage channel draftText =
    let
        trimmed =
            String.trim draftText
    in
    case String.lines trimmed of
        first :: rest ->
            if String.startsWith "subject:" (String.toLower first) then
                ( if channel == "email" then
                    String.trim (String.dropLeft 8 first)

                  else
                    ""
                , String.trim (String.join "\n" rest)
                )

            else
                ( "", trimmed )

        [] ->
            ( "", trimmed )


sendMassDraft : String -> MassRoute -> String -> String -> Model -> ( Model, Cmd Msg )
sendMassDraft key route subject body model =
    let
        requestKey =
            massKeyPrefix ++ key

        open channel fields =
            Ports.openWithMessage
                (Encode.object
                    ([ ( "requestKey", Encode.string requestKey )
                     , ( "channel", Encode.string channel )
                     , ( "text", Encode.string body )
                     ]
                        ++ fields
                    )
                )

        cmd =
            case route of
                SmsInApp phone ->
                    Ports.sendSms
                        (Encode.object
                            [ ( "requestKey", Encode.string requestKey )
                            , ( "to", Encode.string phone )
                            , ( "chat", Encode.null )
                            , ( "body", Encode.string body )
                            , ( "attachments", Encode.list Encode.string [] )
                            ]
                        )

                SmsApp phone ->
                    open "sms" [ ( "phone", Encode.string phone ) ]

                WhatsAppTo phone ->
                    open "whatsapp" [ ( "phone", Encode.string phone ) ]

                SignalChat thread ->
                    open "signal" [ ( "threadKey", Encode.string thread ), ( "copy", Encode.bool True ) ]

                MessengerChat thread ->
                    open "messenger" [ ( "threadKey", Encode.string thread ), ( "copy", Encode.bool True ) ]

                EmailTo address ->
                    open "email" [ ( "email", Encode.string address ), ( "subject", Encode.string subject ) ]

        ( next, _ ) =
            updateDraft key (\d -> { d | state = DraftSending (Tuple.second (routeLabels route)), editing = False }) model
    in
    if String.isEmpty body then
        ( { model | error = Just "The message is empty. Write something first." }, Cmd.none )

    else
        ( next, cmd )


{-| A mass text went out (SMS) or opened in its app, or didn't.
-}
massSent : String -> Result String () -> Model -> ( Model, Cmd Msg )
massSent key result model =
    let
        ( next, _ ) =
            updateDraft key
                (\d ->
                    case ( d.state, result ) of
                        ( DraftSending done, Ok () ) ->
                            { d | state = DraftSent done }

                        ( DraftSending _, Err _ ) ->
                            { d | state = DraftWritten }

                        _ ->
                            d
                )
                model
    in
    case result of
        Ok () ->
            ( next, Cmd.none )

        Err message ->
            ( { next | error = Just message }, Cmd.none )


{-| A text sent from the open thread went out, or didn't.
-}
threadSent : SmsThread -> String -> Result String () -> Model -> ( Model, Cmd Msg )
threadSent thread key result model =
    if threadKey thread.target /= key then
        ( model, Cmd.none )

    else
        case result of
            Ok () ->
                ( { model | smsThread = Just { thread | sending = False, draft = "", attachments = [] } }
                , requestSmsThread thread.target Nothing
                )

            Err message ->
                ( { model | smsThread = Just { thread | sending = False }, error = Just message }
                , Cmd.none
                )


-- NAVIGATION
--
-- Android's back button walks the WebView's history (Tauri's AppPlugin calls
-- `webView.goBack()` while it can, and only closes the app when it cannot). So
-- every layer the user has opened is mirrored as one history entry: after each
-- update the model's depth goes to JS, which pushes or pops entries to match,
-- and a back press arrives as `NavigateBack` to peel off the top layer.


updateWithNav : Msg -> Model -> ( Model, Cmd Msg )
updateWithNav msg model =
    let
        ( next, cmd ) =
            update msg model

        depth =
            navDepth next
    in
    if depth /= navDepth model then
        ( next, Cmd.batch [ cmd, Ports.setNavDepth depth ] )

    else
        ( next, cmd )


{-| How many back presses it takes to reach the Monitor tab with nothing open.
-}
navDepth : Model -> Int
navDepth model =
    let
        count on =
            if on then
                1

            else
                0

        screens =
            case currentScreen model of
                Just _ ->
                    1 + List.length model.backStack

                Nothing ->
                    0
    in
    count (model.tab /= MonitorTab)
        + count (model.tab == OperatorTab && model.operatorShowHistory)
        + count (model.newMessageTo /= Nothing)
        + count model.massOpen
        + screens
        + count model.showSettings
        + List.length model.settingsPages
        + count (model.viewingImage /= Nothing)


currentScreen : Model -> Maybe Screen
currentScreen model =
    case ( model.smsThread, model.reminderDraft ) of
        ( Just thread, _ ) ->
            Just (ThreadScreen thread.target)

        ( Nothing, Just draft ) ->
            Just (ReminderScreen draft.id)

        ( Nothing, Nothing ) ->
            Maybe.map PersonScreen model.selectedPersonKey


stackWithCurrent : Model -> List Screen
stackWithCurrent model =
    case currentScreen model of
        Just screen ->
            screen :: model.backStack

        Nothing ->
            model.backStack


goBackTimes : Int -> Model -> ( Model, Cmd Msg )
goBackTimes steps model =
    if steps <= 0 then
        ( model, Cmd.none )

    else
        let
            ( next, cmd ) =
                goBack model

            ( final, rest ) =
                goBackTimes (steps - 1) next
        in
        ( final, Cmd.batch [ cmd, rest ] )


{-| Close the top-most layer: the settings sheet, then the open page (returning to
the page it was opened from), then the new-message form, then the tab.
-}
goBack : Model -> ( Model, Cmd Msg )
goBack model =
    if model.viewingImage /= Nothing then
        ( { model | viewingImage = Nothing }, Cmd.none )

    else if not (List.isEmpty model.settingsPages) then
        ( { model | settingsPages = List.drop 1 model.settingsPages, confirmUsageReset = False }, Cmd.none )

    else if model.showSettings then
        ( { model | showSettings = False }, Cmd.none )

    else if currentScreen model /= Nothing then
        case model.backStack of
            (PersonScreen key) :: rest ->
                if model.selectedPersonKey == Just key then
                    -- The person page is still loaded underneath the thread or reminder.
                    ( { model | smsThread = Nothing, reminderDraft = Nothing, backStack = rest }, Cmd.none )

                else
                    showPerson key { model | smsThread = Nothing, reminderDraft = Nothing, backStack = rest }

            (ThreadScreen target) :: rest ->
                showThread target "" { model | backStack = rest }

            (ReminderScreen id) :: rest ->
                case findReminder id model.snapshot.reminders of
                    Just r ->
                        ( { model | smsThread = Nothing, reminderDraft = Just (draftFor r), backStack = rest }, Cmd.none )

                    Nothing ->
                        -- Deleted since: skip past it.
                        goBack { model | backStack = rest }

            [] ->
                ( { model
                    | selectedPersonKey = Nothing
                    , smsThread = Nothing
                    , reminderDraft = Nothing
                    , timeline = []
                    , timelineLoading = False
                  }
                , if model.tab == MessagesTab then
                    Ports.loadConversations ()

                  else
                    Cmd.none
                )

    else if model.massOpen then
        -- What was written is kept, and what is being written carries on.
        ( { model | massOpen = False }, Cmd.none )

    else if model.newMessageTo /= Nothing then
        closeNewMessage model

    else if model.tab == OperatorTab && model.operatorShowHistory then
        ( { model | operatorShowHistory = False }, Cmd.none )

    else if model.tab /= MonitorTab then
        update (SelectTab MonitorTab) model

    else
        ( model, Cmd.none )


showPerson : String -> Model -> ( Model, Cmd Msg )
showPerson key model =
    ( { model
        | selectedPersonKey = Just key
        , timeline = []
        , timelineLoading = True
        , showLogForm = False
        , showUnavailable = False
        , logBody = ""
        , logDate = ""
        , logTime = ""
        , newTag = ""
        , reminderTitle = ""
        , reminderDue = ""
      }
    , Cmd.batch
        [ Ports.loadTimeline key
        , case findPerson key model.snapshot.people of
            Just person ->
                if model.signal.state == "linked" && person.signalThread == Nothing && not (List.isEmpty person.phones) then
                    -- Are they on Signal? Then the Signal button lights up, chat or not.
                    Ports.signalDiscover key

                else
                    Cmd.none

            Nothing ->
                Cmd.none
        ]
    )



-- SUBSCRIPTIONS


subscriptions : Model -> Sub Msg
subscriptions _ =
    Sub.batch
        [ Ports.onSnapshot ReceivedSnapshot
        , Ports.onTimeline ReceivedTimeline
        , Ports.onSmsThread ReceivedSmsThread
        , Ports.onConversations ReceivedConversations
        , Ports.onSmsChanged (\_ -> SmsChanged)
        , Ports.onLaunchRequest ReceivedLaunch
        , Ports.onAttachments ReceivedAttachments
        , Ports.onSmsSent ReceivedSmsSent
        , Ports.onSims ReceivedSims
        , Ports.onClock ClockTick
        , Ports.onError ReceivedError
        , Ports.onNavBack NavigateBack
        , Ports.onSignalStatus ReceivedSignalStatus
        , Ports.onWhatsAppStatus ReceivedWhatsAppStatus
        , Ports.onMessengerStatus ReceivedMessengerStatus
        , Ports.onOperatorReply ReceivedOperatorReply
        , Ports.onOperatorError ReceivedOperatorError
        , Ports.onOperatorUndone ReceivedOperatorUndone
        , Ports.onOperatorSettings ReceivedOperatorSettings
        , Ports.onOperatorModels ReceivedOperatorModels
        , Ports.onOperatorConversations ReceivedOperatorConversations
        , Ports.onOperatorConversation ReceivedOperatorConversation
        , Ports.onDraft ReceivedDraft
        ]



-- VIEW


view : Model -> Html Msg
view model =
    div [ class "shell" ]
        [ case model.smsThread of
            Just thread ->
                viewSmsThread model thread

            Nothing ->
                case model.reminderDraft |> Maybe.andThen (\d -> findReminder d.id model.snapshot.reminders |> Maybe.map (Tuple.pair d)) of
                    Just ( draft, reminder ) ->
                        viewReminderPage model reminder draft

                    Nothing ->
                        case model.selectedPersonKey |> Maybe.andThen (\k -> findPerson k model.snapshot.people) of
                            Just person ->
                                viewPersonPage model person

                            Nothing ->
                                case ( model.massOpen, model.massText ) of
                                    ( True, Just mass ) ->
                                        viewMassText model mass

                                    _ ->
                                        viewMainShell model
        , if model.showSettings then
            viewSettingsSheet model

          else
            text ""
        , case model.viewingImage of
            Just url ->
                viewImageOverlay url

            Nothing ->
                text ""
        ]


{-| A picture from a picture message, full screen. Tap or go back to close.
-}
viewImageOverlay : String -> Html Msg
viewImageOverlay url =
    div [ class "image-overlay", onClick (NavigateBack 1) ]
        [ img [ src url, alt "Picture" ] [] ]


viewMainShell : Model -> Html Msg
viewMainShell model =
    let
        dueCount =
            model.snapshot.people |> List.filter (isCheckinDue model) |> List.length

        openRemindersCount =
            model.snapshot.reminders |> List.filter (not << .completed) |> List.length

        waitingCount =
            List.length (waitingOnYou model)
    in
    div [ class "shell" ]
        [ header [ class "topbar" ]
            [ div [ class "topbar-row" ]
                [ div [ class "brand" ]
                    [ span [ class "brand-mark", attribute "aria-hidden" "true" ] []
                    , div []
                        [ h1 [ class "brand-title" ] [ text "Relay" ]
                        , p [ class "brand-sub" ]
                            [ text
                                (if dueCount > 0 || openRemindersCount > 0 || waitingCount > 0 then
                                    String.fromInt dueCount
                                        ++ " check-ins due · "
                                        ++ String.fromInt openRemindersCount
                                        ++ " reminders"
                                        ++ (if waitingCount > 0 then
                                                " · " ++ String.fromInt waitingCount ++ " waiting on you"

                                            else
                                                ""
                                           )

                                 else
                                    String.fromInt (List.length model.snapshot.people) ++ " people synced"
                                )
                            ]
                        ]
                    ]
                , div [ class "topbar-actions" ]
                    [ button [ class "icon-btn", onClick SyncNow, title "Sync contacts & channels" ] [ text "↻" ]
                    , button [ class "icon-btn", onClick ToggleSettings, title "Settings & channels" ] [ text "⚙" ]
                    ]
                ]
            , if model.tab == PeopleTab then
                div [ class "search-wrap" ]
                    [ input
                        [ type_ "search"
                        , class "search-input"
                        , placeholder "Search people, companies, numbers, tags…"
                        , value model.search
                        , onInput SetSearch
                        ]
                        []
                    , if String.isEmpty model.search then
                        text ""

                      else
                        button [ class "search-clear", onClick (SetSearch ""), title "Clear search" ] [ text "×" ]
                    ]

              else
                text ""
            ]
        , viewError model.error
        , case model.tab of
            MonitorTab ->
                main_ [ class "scroll-body", scrollKey (tabScrollKey model.tab) ] [ viewMonitor model ]

            MessagesTab ->
                main_ [ class "scroll-body", scrollKey (tabScrollKey model.tab) ] [ viewMessages model ]

            PeopleTab ->
                main_ [ class "scroll-body", scrollKey (tabScrollKey model.tab) ] [ viewPeople model ]

            OperatorTab ->
                div [ class "operator-page" ] (viewOperator model)
        , viewDock model
        ]


viewError : Maybe String -> Html Msg
viewError maybeErr =
    case maybeErr of
        Nothing ->
            text ""

        Just err ->
            div [ class "error-banner" ]
                [ span [] [ text err ]
                , button [ class "btn-secondary", onClick DismissError ] [ text "Dismiss" ]
                ]


{-| The operator's tab: the conversation fills the page, newest at the bottom, with the
line to write in under it. What it changed in Relay is listed under its answer, each with
an undo. "Conversations" swaps the page for the saved ones; back returns to the current one.
-}
viewOperator : Model -> List (Html Msg)
viewOperator model =
    let
        viewAction action =
            div [ class "operator-action" ]
                [ span
                    [ classList [ ( "operator-action-label", True ), ( "undone", action.undone ) ] ]
                    [ text action.label ]
                , if action.undone then
                    span [ class "operator-undone" ] [ text "Undone" ]

                  else
                    button [ type_ "button", class "btn-secondary", onClick (UndoOperatorAction action.id) ] [ text "Undo" ]
                ]

        viewEntry entry =
            div [ class ("operator-entry " ++ entry.who) ]
                ((if String.isEmpty entry.text then
                    []

                  else
                    [ p [ class "operator-text" ] [ text entry.text ] ]
                 )
                    ++ List.map viewAction entry.actions
                )

        example line =
            button [ type_ "button", class "suggest-row", onClick (SetOperatorDraft line) ] [ text line ]

        toolbar =
            div [ class "operator-toolbar" ]
                [ span [ class "section-label" ]
                    [ text
                        (if model.operatorShowHistory then
                            "Conversations"

                         else if model.operatorConversation == Nothing && List.isEmpty model.operatorLog then
                            "New conversation"

                         else
                            "Conversation"
                        )
                    ]
                , div [ class "operator-tools" ]
                    [ if List.isEmpty model.operatorConversations then
                        text ""

                      else
                        button [ type_ "button", class "operator-link", onClick ToggleOperatorHistory ]
                            [ text
                                (if model.operatorShowHistory then
                                    "Back to conversation"

                                 else
                                    "Conversations · " ++ String.fromInt (List.length model.operatorConversations)
                                )
                            ]
                    , if List.isEmpty model.operatorLog || model.operatorShowHistory then
                        text ""

                      else
                        button
                            [ type_ "button"
                            , class "operator-link"
                            , onClick NewOperatorConversation
                            , disabled model.operatorBusy
                            ]
                            [ text "New" ]
                    ]
                ]
    in
    if not model.operatorConfigured then
        [ main_ [ class "scroll-body", scrollKey (tabScrollKey OperatorTab) ]
            [ div [ class "card operator-setup" ]
                [ div [ class "name-with-info" ]
                    [ p [ class "banner-warn-title" ] [ text "Set up the operator" ]
                    , infoTip "Write \"chatted with Mona yesterday\" and it's logged. Ask about your relations, set reminders. Needs an OpenRouter API key."
                    ]
                , button [ class "btn-primary", onClick (OpenSettingsAt OperatorPage) ] [ text "Set up" ]
                ]
            ]
        ]

    else if model.operatorShowHistory then
        [ toolbar
        , main_ [ class "scroll-body", scrollKey "operator:conversations" ]
            [ div [ class "card-list" ]
                (List.map
                    (\c ->
                        button
                            [ type_ "button"
                            , classList
                                [ ( "operator-conversation", True )
                                , ( "current", model.operatorConversation == Just c.id )
                                ]
                            , onClick (OpenOperatorConversation c.id)
                            ]
                            [ span [ class "operator-conversation-title" ] [ text c.title ]
                            , span [ class "operator-conversation-when mono" ] [ text (dayLabel model.nowLocal c.atLocal) ]
                            ]
                    )
                    model.operatorConversations
                )
            ]
        ]

    else
        [ toolbar
        , main_ [ class "operator-scroll", scrollKey (tabScrollKey OperatorTab) ]
            -- Newest first in the DOM; the list runs bottom-up, so it opens at the bottom.
            (if List.isEmpty model.operatorLog then
                [ div [ class "operator-intro" ]
                    [ p [ class "operator-intro-text" ] [ text "Tell it what happened, ask about your people, or have it remind you." ]
                    , example "Chatted with Mona yesterday on WhatsApp"
                    , example "Who haven't I spoken to in three months?"
                    , example "Remind me Friday at 15 to call Kim"
                    ]
                ]

             else
                (if model.operatorBusy then
                    div [ class "operator-entry operator" ] [ p [ class "operator-text waiting" ] [ text "…" ] ]

                 else
                    text ""
                )
                    :: List.reverse (List.map viewEntry model.operatorLog)
            )
        , footer [ class "operator-footer" ]
            [ Html.form [ class "composer", onSubmit SubmitOperator ]
                [ textarea
                    [ class "composer-input"
                    , placeholder "Tell the operator…"
                    , value model.operatorDraft
                    , onInput SetOperatorDraft
                    , rows (composerRows model.operatorDraft)
                    , attribute "autocapitalize" "sentences"
                    , spellcheck True
                    ]
                    []
                , button
                    [ type_ "submit"
                    , class "btn-primary composer-send"
                    , disabled (model.operatorBusy || String.isEmpty (String.trim model.operatorDraft))
                    ]
                    [ text "Send" ]
                ]
            ]
        ]


viewMonitor : Model -> Html Msg
viewMonitor model =
    let
        perms =
            model.snapshot.permissions

        duePeople =
            model.snapshot.people |> List.filter (isCheckinDue model)

        openReminders =
            model.snapshot.reminders
                |> List.filter (not << .completed)
                |> List.sortBy reminderOrder

        recentPeople =
            model.snapshot.people
                |> List.filter (\p -> p.lastTouchAt /= Nothing)
                |> List.sortBy (\p -> -(Maybe.withDefault 0 p.lastTouchAt))
                |> List.take 20
    in
    div [ class "section" ]
        [ if not perms.contacts then
            div [ class "banner-warn" ]
                [ div [ class "name-with-info" ]
                    [ p [ class "banner-warn-title" ] [ text "Connect your contact book" ]
                    , infoTip "Relay reads your phone's contacts directly — nothing to import."
                    ]
                , button [ class "btn-primary", onClick (RequestPermission "contacts") ] [ text "Allow" ]
                ]

          else
            text ""
        , if perms.contacts && (not perms.sms || not perms.calls) then
            div [ class "banner-warn" ]
                [ div [ class "name-with-info" ]
                    [ p [ class "banner-warn-title" ] [ text "Connect phone channels" ]
                    , infoTip "Grant SMS & Call Log access to build each person's history."
                    ]
                , button [ class "btn-primary", onClick (OpenSettingsAt PhonePage) ] [ text "Set up" ]
                ]

          else
            text ""
        , case waitingOnYou model of
            [] ->
                text ""

            waiting ->
                div [ class "section" ]
                    [ div [ class "section-header" ]
                        [ span [ class "section-label" ] [ text "Waiting on You" ]
                        , span [ class "section-count mono" ] [ text (String.fromInt (List.length waiting)) ]
                        ]
                    , div [ class "card-list" ] (List.map (viewWaitingRow model) waiting)
                    ]
        , div [ class "section" ]
            [ div [ class "section-header" ]
                [ span [ class "section-label" ] [ text "Check-ins Due" ]
                , span [ class "section-count mono" ] [ text (String.fromInt (List.length duePeople)) ]
                ]
            , if List.isEmpty duePeople then
                div [ class "empty-card" ]
                    [ p [] [ text "All caught up.", infoTip "Set a check-in cadence on anyone in People to keep them warm." ] ]

              else
                div [ class "card-list" ] (List.map (viewPersonRow model) duePeople)
            ]
        , div [ class "section" ]
            [ div [ class "section-header" ]
                [ span [ class "section-label" ] [ text "Reminders" ]
                , span [ class "section-count mono" ] [ text (String.fromInt (List.length openReminders)) ]
                ]
            , if List.isEmpty openReminders then
                div [ class "empty-card" ]
                    [ p [] [ text "Nothing to follow up.", infoTip "Add reminders from a person's page." ] ]

              else
                div [ class "card-list" ] (List.map (viewReminderRow model True) openReminders)
            ]
        , div [ class "section" ]
            [ div [ class "section-header" ]
                [ span [ class "section-label" ] [ text "Recent Activity" ]
                , span [ class "section-count mono" ] [ text (String.fromInt (List.length recentPeople)) ]
                ]
            , if List.isEmpty recentPeople then
                div [ class "empty-card" ]
                    [ p [] [ text "Nothing yet.", infoTip "Recent texts, calls, chats and logged check-ins appear here." ] ]

              else
                div [ class "card-list" ] (List.map (viewPersonRow model) recentPeople)
            ]
        ]


viewPeople : Model -> Html Msg
viewPeople model =
    let
        query =
            String.toLower (String.trim model.search)

        inFilter =
            List.filter (matchesPeopleFilter model.peopleFilter) model.snapshot.people

        countFor f =
            List.length (List.filter (matchesPeopleFilter f) model.snapshot.people)

        chip labelText f =
            filterChip (labelText ++ " " ++ String.fromInt (countFor f)) (model.peopleFilter == f) (SetPeopleFilter f)

        filtered =
            inFilter
                |> List.filter
                    (\p ->
                        let
                            matchesQuery =
                                String.isEmpty query
                                    || String.contains query (String.toLower p.displayName)
                                    || String.contains query (String.toLower p.company)
                                    || String.contains query (String.toLower p.jobTitle)
                                    || List.any (\ph -> String.contains query (String.toLower ph)) p.phones
                                    || List.any (\em -> String.contains query (String.toLower em)) p.emails
                                    || List.any (\tg -> String.contains query (String.toLower tg)) p.tags
                        in
                        matchesQuery
                    )

        filterName =
            case model.peopleFilter of
                FilterAll ->
                    "everyone"

                FilterCheckins ->
                    "Check-ins"

                FilterTag t ->
                    t
    in
    div [ class "section" ]
        [ div [ class "chip-row" ]
            (filterChip "All" (model.peopleFilter == FilterAll) (SetPeopleFilter FilterAll)
                :: chip "Check-ins" FilterCheckins
                :: List.map (\t -> chip t (FilterTag t)) model.snapshot.tags
            )
        , div [ class "section-header" ]
            [ span [ class "section-count" ] [ text (String.fromInt (List.length filtered) ++ " people") ]
            , button
                [ class "btn-secondary btn-small"
                , onClick
                    (OpenMassText
                        (case model.peopleFilter of
                            FilterTag t ->
                                [ t ]

                            _ ->
                                []
                        )
                    )
                ]
                [ text
                    (case ( model.massText |> Maybe.map (.drafts >> List.isEmpty), model.peopleFilter ) of
                        ( Just False, _ ) ->
                            "Mass text ›"

                        ( _, FilterTag t ) ->
                            "Mass text " ++ t

                        _ ->
                            "Mass text"
                    )
                ]
            ]
        , if String.isEmpty query then
            text ""

          else
            div [ class "search-note" ]
                [ span []
                    [ text
                        ("Searching “"
                            ++ String.trim model.search
                            ++ "” in "
                            ++ filterName
                            ++ ": "
                            ++ String.fromInt (List.length filtered)
                            ++ " of "
                            ++ String.fromInt (List.length inFilter)
                        )
                    ]
                , button [ class "link-btn", onClick (SetSearch "") ] [ text "Clear search" ]
                ]
        , if model.loading && List.isEmpty model.snapshot.people then
            div [ class "empty-card" ] [ p [] [ text "Syncing contacts…" ] ]

          else if List.isEmpty filtered then
            div [ class "empty-card" ] [ p [] [ text "No matching people found." ] ]

          else
            div [ class "card-list" ] (List.map (viewPersonRow model) filtered)
        ]


viewPersonRow : Model -> Person -> Html Msg
viewPersonRow model person =
    let
        subtitle =
            if not (String.isEmpty person.jobTitle) && not (String.isEmpty person.company) then
                person.jobTitle ++ " · " ++ person.company

            else if not (String.isEmpty person.company) then
                person.company

            else
                List.head person.phones
                    |> Maybe.withDefault (List.head person.emails |> Maybe.withDefault "")
    in
    article [ class "card card-interactive", onClick (OpenPerson person.lookupKey) ]
        [ div [ class "person-row" ]
            [ div [ class "person-main" ]
                [ div [ class "person-info" ]
                    [ div [ class "person-name" ] [ text person.displayName ]
                    , if String.isEmpty subtitle then
                        text ""

                      else
                        div [ class "person-sub" ] [ text subtitle ]
                    ]
                ]
            , div [ class "person-meta" ]
                [ if isCheckinDue model person then
                    span [ class "pill pill-due mono" ] [ text "Due" ]

                  else
                    case daysSinceTouch model person of
                        Just days ->
                            span [ class "pill mono" ] [ text (formatDaysAgo days) ]

                        Nothing ->
                            text ""
                , case person.checkinDays of
                    Just d ->
                        span [ class "section-count mono" ] [ text ("q" ++ String.fromInt d ++ "d") ]

                    Nothing ->
                        text ""
                ]
            ]
        ]


{-| Names a scrolling list so main.js can keep its position: going back (or switching
tabs) returns to where it was; opening a screen anew starts at the top.
-}
scrollKey : String -> Attribute msg
scrollKey key =
    attribute "data-scroll-key" key


tabScrollKey : Tab -> String
tabScrollKey tab =
    case tab of
        MonitorTab ->
            "tab:monitor"

        MessagesTab ->
            "tab:messages"

        PeopleTab ->
            "tab:people"

        OperatorTab ->
            "tab:operator"


viewPersonPage : Model -> Person -> Html Msg
viewPersonPage model person =
    let
        personReminders =
            model.snapshot.reminders
                |> List.filter (\r -> r.lookupKey == Just person.lookupKey)
                |> List.sortBy (\r -> ( boolOrder r.completed, reminderOrder r ))
    in
    div [ class "shell" ]
        [ header [ class "topbar" ]
            [ div [ class "topbar-row" ]
                [ button [ class "btn-secondary", onClick ClosePerson ] [ text "← Back" ]
                , div [ class "topbar-actions" ]
                    [ button
                        [ class "btn-secondary"
                        , onClick (OpenNativeContact person.lookupKey)
                        ]
                        [ text "Contacts ↗" ]
                    ]
                ]
            ]
        , viewError model.error
        , main_ [ class "scroll-body", scrollKey ("person:" ++ person.lookupKey) ]
            [ div [ class "card" ]
                [ div [ class "person-main" ]
                    [ div [ class "person-info" ]
                        [ h2 [ class "brand-title" ] [ text person.displayName ]
                        , if not (String.isEmpty person.jobTitle) || not (String.isEmpty person.company) then
                            p [ class "person-sub" ]
                                [ text
                                    (String.join " · "
                                        (List.filter (not << String.isEmpty) [ person.jobTitle, person.company ])
                                    )
                                ]

                          else
                            text ""
                        , case daysSinceTouch model person of
                            Just d ->
                                p [ class "person-sub mono" ]
                                    [ text
                                        ("Last in touch "
                                            ++ formatDaysAgo d
                                            ++ (if String.isEmpty (touchChannelLabel person.lastTouchChannel) then
                                                    ""

                                                else
                                                    " via " ++ touchChannelLabel person.lastTouchChannel
                                               )
                                        )
                                    ]

                            Nothing ->
                                p [ class "person-sub" ] [ text "No recorded activity yet" ]
                        ]
                    ]
                ]
            , viewActions model person
            , if model.showLogForm then
                Html.form [ class "card section", onSubmit (SubmitLog person.lookupKey) ]
                    [ div [ class "section-header" ]
                        [ span [ class "section-label" ] [ text "Log Touchpoint" ] ]
                    , textarea
                        [ class "textarea"
                        , placeholder "What did you talk about?"
                        , value model.logBody
                        , onInput SetLogBody
                        ]
                        []
                    , div [ class "inline-form log-when" ]
                        [ input
                            [ type_ "date"
                            , class "input"
                            , value (logDateDraft model)
                            , Html.Attributes.max (todayIso model)
                            , required True
                            , onInput SetLogDate
                            , attribute "aria-label" "Date"
                            ]
                            []
                        , input
                            [ type_ "time"
                            , class "input"
                            , value (logTimeDraft model)
                            , required True
                            , onInput SetLogTime
                            , attribute "aria-label" "Time"
                            ]
                            []
                        ]
                    , div [ class "topbar-row" ]
                        [ button [ type_ "button", class "btn-secondary", onClick ToggleLogForm ] [ text "Cancel" ]
                        , button [ type_ "submit", class "btn-primary" ] [ text "Save Check-in" ]
                        ]
                    ]

              else
                text ""
            , div [ class "card section" ]
                [ div [ class "section-header" ]
                    [ span [ class "section-label" ] [ text "Check-in Cadence" ]
                    , div [ class "topbar-actions" ]
                        [ if isCheckinDue model person then
                            span [ class "pill pill-due" ] [ text "Due now" ]

                          else
                            text ""
                        ]
                    ]
                , div [ class "chip-row chip-row-wrap" ]
                    (cadenceChip "Off" (person.checkinDays == Nothing) (SetCheckin person.lookupKey Nothing)
                        :: List.map
                            (\days ->
                                cadenceChip (formatCadence days)
                                    (person.checkinDays == Just days)
                                    (SetCheckin person.lookupKey (Just days))
                            )
                            (cadenceChoices model.snapshot.cadencePresets person.checkinDays)
                    )
                ]
            , div [ class "card section" ]
                [ div [ class "section-header" ]
                    [ span [ class "section-label" ] [ text "Tags" ] ]
                , if List.isEmpty person.tags then
                    text ""

                  else
                    div [ class "chip-row chip-row-wrap" ]
                        (List.map
                            (\t ->
                                button [ class "pill", onClick (RemoveTag person.lookupKey t) ]
                                    [ text (t ++ " ×") ]
                            )
                            person.tags
                        )
                , Html.form [ class "inline-form", onSubmit (SubmitTag person.lookupKey) ]
                    [ input
                        [ type_ "text"
                        , class "input"
                        , placeholder "Add tag (e.g. Founders, Family)…"
                        , value model.newTag
                        , onInput SetNewTag
                        , autocomplete False
                        , spellcheck False
                        , attribute "autocorrect" "off"
                        ]
                        []
                    , button [ type_ "submit", class "btn-secondary" ] [ text "+ Tag" ]
                    ]
                , case tagSuggestions model.newTag model.snapshot.tags person.tags of
                    [] ->
                        text ""

                    suggestions ->
                        div [ class "chip-row chip-row-wrap" ]
                            (List.map
                                (\t ->
                                    button
                                        [ type_ "button"
                                        , class "chip"
                                        , onClick (AddExistingTag person.lookupKey t)
                                        ]
                                        [ text ("+ " ++ t) ]
                                )
                                suggestions
                            )
                ]
            , div [ class "card section" ]
                [ div [ class "section-header" ]
                    [ span [ class "section-label" ] [ text "Reminders" ] ]
                , Html.form [ class "reminder-form", onSubmit (SubmitReminder person.lookupKey) ]
                    [ input
                        [ type_ "text"
                        , class "input"
                        , placeholder "Follow up on…"
                        , value model.reminderTitle
                        , onInput SetReminderTitle
                        ]
                        []
                    , div [ class "inline-form" ]
                        [ input
                            [ type_ "date"
                            , class "input reminder-date"
                            , value (reminderDueDraft model)
                            , Html.Attributes.min (todayIso model)
                            , required True
                            , onInput SetReminderDue
                            ]
                            []
                        , button
                            [ type_ "submit"
                            , class "btn-secondary"
                            , disabled (String.isEmpty (String.trim model.reminderTitle) || String.isEmpty (reminderDueDraft model))
                            ]
                            [ text "Add" ]
                        ]
                    ]
                , if List.isEmpty personReminders then
                    text ""

                  else
                    div [ class "card-list" ] (List.map (viewReminderRow model False) personReminders)
                ]
            , div [ class "section" ]
                [ div [ class "section-header" ]
                    [ span [ class "section-label" ] [ text "History" ]
                    , span [ class "section-count mono" ] [ text (String.fromInt (List.length model.timeline)) ]
                    ]
                , if model.timelineLoading then
                    div [ class "empty-card" ] [ p [] [ text "Loading history from channels…" ] ]

                  else if List.isEmpty model.timeline then
                    div [ class "empty-card" ]
                        [ p [] [ text "No texts, calls, or logged check-ins with this person yet." ] ]

                  else
                    div [ class "timeline" ] (List.map (viewTimelineEvent model.nowLocal person) model.timeline)
                ]
            ]
        ]


viewTimelineEvent : Int -> Person -> TimelineEvent -> Html Msg
viewTimelineEvent nowLocal person ev =
    let
        ageLabel =
            formatRelativeLocal nowLocal ev.atLocal
    in
    if ev.channel == "signal" then
        div
            [ class
                (if ev.direction == "outgoing" then
                    "bubble-wrap outgoing clickable signal"

                 else
                    "bubble-wrap incoming clickable signal"
                )
            , case person.signalThread of
                Just key ->
                    onClick (OpenSignalChat key)

                Nothing ->
                    class ""
            , title "Open Signal chat"
            ]
            [ div [ class "bubble" ] [ text ev.body ]
            , span [ class "bubble-meta mono" ] [ text ("Signal · " ++ ageLabel) ]
            ]

    else if ev.kind == "text" then
        div
            [ class
                (if ev.direction == "outgoing" then
                    "bubble-wrap outgoing clickable"

                 else
                    "bubble-wrap incoming clickable"
                )
            , onClick (OpenSmsThread person.lookupKey)
            , title "Open conversation"
            ]
            [ div [ class "bubble" ] [ text ev.body ]
            , span [ class "bubble-meta mono" ] [ text ("SMS · " ++ ageLabel) ]
            ]

    else
        div [ class "event-card" ]
            [ div []
                [ div [ class "event-body" ]
                    [ text
                        (if ev.kind == "call" && ev.durationSeconds > 0 then
                            ev.body ++ " (" ++ formatDuration ev.durationSeconds ++ ")"

                         else
                            ev.body
                        )
                    ]
                , span [ class "bubble-meta mono" ] [ text (String.toUpper ev.kind ++ " · " ++ ageLabel) ]
                ]
            ]



-- SMS THREAD READER


threadKey : ThreadTarget -> String
threadKey target =
    case target of
        PersonThread key ->
            "p:" ++ key

        ConversationThread threadId address ->
            "t:" ++ String.fromInt threadId ++ ":" ++ address

        ChatThread channel key ->
            "c:" ++ channel ++ ":" ++ key


{-| Clear the unread count of the conversations an opened thread covers, so the
list and the dock badge agree before the next reload.
-}
markConversationsRead : Model -> ThreadTarget -> List Conversation -> List Conversation
markConversationsRead model target conversations =
    let
        covers convo =
            case target of
                ChatThread channel key ->
                    convo.channel == channel && convo.threadKey == key

                _ ->
                    convo.channel == "sms" && coversSms convo

        coversSms convo =
            case target of
                ChatThread _ _ ->
                    False

                PersonThread key ->
                    case findPerson key model.snapshot.people of
                        Just person ->
                            case phoneKey convo.address of
                                Just k ->
                                    List.member k (List.filterMap phoneKey person.phones)

                                Nothing ->
                                    False

                        Nothing ->
                            False

                ConversationThread threadId address ->
                    (threadId > 0 && convo.threadId == threadId) || convo.address == address
    in
    List.map
        (\convo ->
            if covers convo then
                { convo | unread = 0 }

            else
                convo
        )
        conversations


{-| Arguments naming a thread for the backend (get_sms_thread, mark_sms_read).
-}
targetArgs : ThreadTarget -> Encode.Value
targetArgs target =
    Encode.object (targetFields target)


targetFields : ThreadTarget -> List ( String, Encode.Value )
targetFields target =
    ( "chat", chatArgs target ) :: smsTargetFields target


{-| A WhatsApp or Messenger chat for the backend (get_chat_thread, send_chat); null otherwise.
-}
chatArgs : ThreadTarget -> Encode.Value
chatArgs target =
    case target of
        ChatThread channel key ->
            Encode.object [ ( "channel", Encode.string channel ), ( "threadKey", Encode.string key ) ]

        _ ->
            Encode.null


smsTargetFields : ThreadTarget -> List ( String, Encode.Value )
smsTargetFields target =
    case target of
        ChatThread _ _ ->
            [ ( "lookupKey", Encode.null )
            , ( "threadId", Encode.null )
            , ( "address", Encode.null )
            ]

        PersonThread key ->
            [ ( "lookupKey", Encode.string key )
            , ( "threadId", Encode.null )
            , ( "address", Encode.null )
            ]

        ConversationThread threadId address ->
            [ ( "lookupKey", Encode.null )
            , ( "threadId"
              , if threadId > 0 then
                    Encode.int threadId

                else
                    Encode.null
              )
            , ( "address", Encode.string address )
            ]


requestSmsThread : ThreadTarget -> Maybe Int -> Cmd msg
requestSmsThread target before =
    Ports.loadSmsThread
        (Encode.object
            (( "requestKey", Encode.string (threadKey target) )
                :: ( "before"
                   , case before of
                        Just at ->
                            Encode.int at

                        Nothing ->
                            Encode.null
                   )
                :: targetFields target
            )
        )


openThread : ThreadTarget -> String -> Model -> ( Model, Cmd Msg )
openThread target draft model =
    showThread target draft { model | backStack = stackWithCurrent model }


showThread : ThreadTarget -> String -> Model -> ( Model, Cmd Msg )
showThread target draft model =
    ( { model
        | reminderDraft = Nothing
        , smsThread =
            Just
                { target = target
                , messages = []
                , hasMore = False
                , loading = True
                , loadingOlder = False
                , draft = draft
                , sending = False
                , attachments = []
                , attaching = False
                , canReply = True
                }
      }
    , requestSmsThread target Nothing
    )


withAttachments : List Attachment -> Model -> Model
withAttachments attachments model =
    if List.isEmpty attachments then
        model

    else
        { model | smsThread = Maybe.map (\t -> { t | attachments = attachments }) model.smsThread }


{-| Closes the new-message form; files shared to Relay and not sent are let go.
-}
closeNewMessage : Model -> ( Model, Cmd Msg )
closeNewMessage model =
    ( { model | newMessageTo = Nothing, shareDraft = Nothing }
    , case model.shareDraft of
        Just share ->
            Cmd.batch (List.map (.id >> Ports.discardAttachment) share.attachments)

        Nothing ->
            Cmd.none
    )


{-| A notification or another app asked to open the conversation with `address`.
-}
openLaunch : Launch -> Model -> ( Model, Cmd Msg )
openLaunch launch model =
    let
        base =
            { model
                | tab = MessagesTab
                , selectedPersonKey = Nothing
                , smsThread = Nothing
                , reminderDraft = Nothing
                , backStack = []
                , newMessageTo = Nothing
                , shareDraft = Nothing
                , showSettings = False
                , viewingImage = Nothing
            }
    in
    if String.isEmpty (String.trim launch.address) then
        -- Shared to Relay: pick who gets it.
        ( { base
            | newMessageTo = Just ""
            , shareDraft = Just { body = launch.body, attachments = launch.attachments }
          }
        , Ports.loadConversations ()
        )

    else
        openThread (targetForAddress model.snapshot.people 0 launch.address) launch.body base
            |> Tuple.mapFirst (withAttachments launch.attachments)
            |> Tuple.mapSecond (\cmd -> Cmd.batch [ cmd, Ports.loadConversations () ])


{-| A known person's whole conversation when the number is theirs; otherwise the
conversation with that number or sender alone.
-}
targetForAddress : List Person -> Int -> String -> ThreadTarget
targetForAddress people threadId address =
    case personForAddress people address of
        Just person ->
            PersonThread person.lookupKey

        Nothing ->
            ConversationThread threadId address


phoneKey : String -> Maybe String
phoneKey raw =
    let
        digits =
            String.filter Char.isDigit raw
    in
    if String.length digits >= 5 then
        Just (String.right 7 digits)

    else
        Nothing


personForAddress : List Person -> String -> Maybe Person
personForAddress people address =
    case phoneKey address of
        Just key ->
            List.head (List.filter (\p -> List.any (\ph -> phoneKey ph == Just key) p.phones) people)

        Nothing ->
            Nothing


threadPerson : Model -> SmsThread -> Maybe Person
threadPerson model thread =
    case thread.target of
        PersonThread key ->
            findPerson key model.snapshot.people

        ConversationThread _ address ->
            personForAddress model.snapshot.people address

        ChatThread channel key ->
            findChat model channel key |> Maybe.andThen (chatPerson model)


{-| A WhatsApp or Messenger chat in the Messages list.
-}
findChat : Model -> String -> String -> Maybe Conversation
findChat model channel key =
    model.conversations |> List.filter (\c -> c.channel == channel && c.threadKey == key) |> List.head


{-| Whose WhatsApp or Messenger chat this is: by number when the app gives one,
else the one person with exactly the chat's name.
-}
chatPerson : Model -> Conversation -> Maybe Person
chatPerson model convo =
    case personForAddress model.snapshot.people convo.address of
        Just p ->
            Just p

        Nothing ->
            case List.filter (\p -> String.toLower p.displayName == String.toLower (String.trim convo.title)) model.snapshot.people of
                [ p ] ->
                    Just p

                _ ->
                    Nothing


isChatChannel : String -> Bool
isChatChannel channel =
    channel == "whatsapp" || channel == "messenger"


{-| Relay gets this chat app's messages: WhatsApp through its link, or either app
through notification access.
-}
chatChannelOn : Model -> String -> Bool
chatChannelOn model channel =
    (channel == "whatsapp" && model.whatsapp.state == "linked")
        || (channel == "messenger" && messengerOn model)
        || model.snapshot.permissions.chats


{-| Relay reads Messenger through a Facebook session.
-}
messengerOn : Model -> Bool
messengerOn model =
    List.member model.messenger.state [ "connecting", "connected", "offline" ]


{-| The person whose 1:1 Signal chat this is.
-}
signalPerson : Model -> String -> Maybe Person
signalPerson model key =
    model.snapshot.people |> List.filter (\p -> p.signalThread == Just key) |> List.head


{-| Where a reply goes: the number they last texted from, else their first number.
Senders without a number (e.g. "PostNord") can't be replied to.
-}
replyAddress : Model -> SmsThread -> Maybe String
replyAddress model thread =
    let
        lastIncoming =
            thread.messages
                |> List.filter (\m -> m.direction == "incoming")
                |> List.reverse
                |> List.head
                |> Maybe.map .address

        candidate =
            case thread.target of
                ConversationThread _ address ->
                    Just address

                ChatThread _ _ ->
                    Nothing

                PersonThread key ->
                    case lastIncoming of
                        Just address ->
                            Just address

                        Nothing ->
                            findPerson key model.snapshot.people |> Maybe.andThen (.phones >> List.head)
    in
    candidate |> Maybe.andThen (\a -> phoneKey a |> Maybe.map (always a))


launchDecoder : Decoder Launch
launchDecoder =
    Decode.map3 Launch
        (Decode.oneOf [ Decode.field "address" Decode.string, Decode.succeed "" ])
        (Decode.oneOf [ Decode.field "body" Decode.string, Decode.succeed "" ])
        (Decode.oneOf [ Decode.field "attachments" (Decode.list attachmentDecoder), Decode.succeed [] ])


attachmentDecoder : Decoder Attachment
attachmentDecoder =
    Decode.map5 Attachment
        (Decode.field "id" Decode.string)
        (Decode.oneOf [ Decode.field "name" Decode.string, Decode.succeed "file" ])
        (Decode.oneOf [ Decode.field "mime" Decode.string, Decode.succeed "" ])
        (Decode.oneOf [ Decode.field "size" Decode.int, Decode.succeed 0 ])
        (Decode.oneOf [ Decode.field "preview" Decode.string, Decode.succeed "" ])


pickedDecoder : Decoder { requestKey : String, attachments : List Attachment, problem : String }
pickedDecoder =
    Decode.map3 (\k a p -> { requestKey = k, attachments = a, problem = p })
        (Decode.field "request_key" Decode.string)
        (Decode.oneOf [ Decode.field "attachments" (Decode.list attachmentDecoder), Decode.succeed [] ])
        (Decode.oneOf [ Decode.field "problems" Decode.string, Decode.field "error" Decode.string, Decode.succeed "" ])


sentDecoder : Decoder ( String, Result String () )
sentDecoder =
    Decode.map2 Tuple.pair
        (Decode.field "request_key" Decode.string)
        (Decode.field "ok" Decode.bool
            |> Decode.andThen
                (\ok ->
                    if ok then
                        Decode.succeed (Ok ())

                    else
                        Decode.map Err (Decode.field "error" Decode.string)
                )
        )


mergeSmsPage : SmsThreadPage -> SmsThread -> SmsThread
mergeSmsPage page thread =
    case page.before of
        Just _ ->
            let
                known =
                    Set.fromList (List.map .id thread.messages)

                older =
                    List.filter (\m -> not (Set.member m.id known)) page.messages
            in
            { thread
                | messages = older ++ thread.messages
                , hasMore = page.hasMore
                , loadingOlder = False
                , loading = False
            }

        Nothing ->
            mergeLatestPage page { thread | canReply = page.canReply }


mergeLatestPage : SmsThreadPage -> SmsThread -> SmsThread
mergeLatestPage page thread =
    case page.before of
        Just _ ->
            thread

        Nothing ->
            case List.head page.messages of
                Just firstNew ->
                    let
                        keptOlder =
                            List.filter (\m -> m.at < firstNew.at) thread.messages
                    in
                    { thread
                        | messages = keptOlder ++ page.messages
                        , hasMore =
                            if List.isEmpty keptOlder then
                                page.hasMore

                            else
                                thread.hasMore
                        , loading = False
                    }

                Nothing ->
                    { thread | messages = [], hasMore = False, loading = False }


viewSmsThread : Model -> SmsThread -> Html Msg
viewSmsThread model thread =
    let
        perms =
            model.snapshot.permissions

        person =
            threadPerson model thread

        ( threadTitle, subtitle ) =
            case ( person, thread.target ) of
                ( Just p, _ ) ->
                    ( p.displayName, String.join " · " p.phones )

                ( Nothing, ConversationThread _ address ) ->
                    ( address, "Not in your contacts" )

                ( Nothing, PersonThread _ ) ->
                    ( "Conversation", "" )

                ( Nothing, ChatThread channel key ) ->
                    case findChat model channel key of
                        Just convo ->
                            ( convo.title, convo.address )

                        Nothing ->
                            ( channelName channel, "" )

        reply =
            replyAddress model thread

        threadChannel =
            case thread.target of
                ChatThread channel _ ->
                    channelName channel

                _ ->
                    "SMS"

        isSmsTarget =
            case thread.target of
                PersonThread _ ->
                    True

                ConversationThread _ _ ->
                    True

                _ ->
                    False

        -- Label who sent each message: in groups, and when a person texts from several numbers.
        multiNumber =
            (thread.messages |> List.map .address |> Set.fromList |> Set.size) > 1
    in
    div [ class "shell" ]
        [ header [ class "topbar thread-topbar" ]
            [ div [ class "topbar-row" ]
                [ button [ class "btn-secondary", onClick CloseSmsThread ] [ text "← Back" ]
                , div
                    (class "thread-title"
                        :: (case person of
                                Just p ->
                                    [ onClick (OpenPerson p.lookupKey), class "clickable" ]

                                Nothing ->
                                    []
                           )
                    )
                    [ div [ class "person-info" ]
                        [ div [ class "person-name" ] [ text threadTitle ]
                        , div [ class "person-sub mono" ]
                            [ span [ class ("channel-tag channel-" ++ String.toLower threadChannel) ] [ text threadChannel ]
                            , text
                                (if String.isEmpty subtitle then
                                    ""

                                 else
                                    " " ++ subtitle
                                )
                            ]
                        ]
                    ]
                , viewMoveConversation model thread.target
                ]
            ]
        , viewError model.error
        , if not perms.sms && isSmsTarget then
            main_ [ class "scroll-body" ]
                [ div [ class "banner-warn" ]
                    [ div [ class "name-with-info" ]
                        [ p [ class "banner-warn-title" ] [ text "Connect text messages" ]
                        , infoTip "Allow SMS access to read your conversations right here in Relay."
                        ]
                    , button [ class "btn-primary", onClick (RequestPermission "sms") ] [ text "Allow" ]
                    ]
                ]

          else
            Keyed.node "main"
                [ class "thread-scroll", id "sms-thread-scroll" ]
                (viewThreadItems model threadTitle thread multiNumber)
        , footer [ class "thread-footer" ]
            [ viewComposer model thread reply
            ]
        ]


viewComposer : Model -> SmsThread -> Maybe String -> Html Msg
viewComposer model thread reply =
    let
        perms =
            model.snapshot.permissions
    in
    case thread.target of
        ChatThread channel key ->
            viewChatComposer thread channel key

        _ ->
            viewSmsComposer model thread reply perms


{-| WhatsApp and Messenger: Relay answers through the chat's notification while it shows;
otherwise the chat opens in its app.
-}
viewChatComposer : SmsThread -> String -> String -> Html Msg
viewChatComposer thread channel key =
    let
        appName =
            channelName channel

        openButton =
            button [ class "link-btn", type_ "button", onClick (OpenChat channel key) ] [ text ("Open " ++ appName ++ " ↗") ]
    in
    if thread.canReply then
        div [ class "composer-stack" ]
            [ Html.form [ class "composer", onSubmit SendSms ]
                [ textarea
                    [ class "composer-input"
                    , placeholder (appName ++ " reply")
                    , value thread.draft
                    , onInput SetSmsDraft
                    , rows (composerRows thread.draft)
                    , spellcheck True
                    ]
                    []
                , button
                    [ type_ "submit"
                    , class "btn-primary composer-send"
                    , disabled (thread.sending || String.isEmpty (String.trim thread.draft))
                    ]
                    [ text
                        (if thread.sending then
                            "…"

                         else
                            "Send"
                        )
                    ]
                ]
            , div [ class "composer-chat-note" ]
                [ span [ class "composer-note" ] [ text ("Sent through " ++ appName ++ "'s notification.") ]
                , openButton
                ]
            ]

    else
        div [ class "composer-fallback" ]
            [ p [ class "composer-note" ]
                [ text ("Relay can answer while " ++ appName ++ " shows a notification for this chat.") ]
            , openButton
            ]


viewSmsComposer : Model -> SmsThread -> Maybe String -> Permissions -> Html Msg
viewSmsComposer model thread reply perms =
    case reply of
        Nothing ->
            p [ class "composer-note" ] [ text "This sender doesn't accept replies." ]

        Just to ->
            if perms.canSend then
                div [ class "composer-stack" ]
                    [ viewSimPicker model
                    , viewSmsForm thread to
                    ]

            else
                viewSmsNoSend model thread to perms


viewSmsForm : SmsThread -> String -> Html Msg
viewSmsForm thread to =
    div [ class "composer-stack" ]
        [ viewAttachments True thread.attachments
        , Html.form [ class "composer", onSubmit SendSms ]
            [ button
                [ type_ "button"
                , class "composer-attach"
                , onClick PickAttachments
                , disabled (thread.sending || thread.attaching)
                , title "Attach pictures or files"
                , attribute "aria-label" "Attach"
                ]
                [ text
                    (if thread.attaching then
                        "…"

                     else
                        "+"
                    )
                ]
            , textarea
                [ class "composer-input"
                , placeholder
                    (if List.isEmpty thread.attachments then
                        "Text " ++ to

                     else
                        "Add a message"
                    )
                , value thread.draft
                , onInput SetSmsDraft
                , rows (composerRows thread.draft)
                , spellcheck True
                ]
                []
            , button
                [ type_ "submit"
                , class "btn-primary composer-send"
                , disabled
                    (thread.sending
                        || thread.attaching
                        || (String.isEmpty (String.trim thread.draft) && List.isEmpty thread.attachments)
                    )
                ]
                [ text
                    (if thread.sending then
                        "…"

                     else
                        "Send"
                    )
                ]
            ]
        ]


{-| Files about to be sent: thumbnails for pictures, names for the rest.
-}
viewAttachments : Bool -> List Attachment -> Html Msg
viewAttachments removable attachments =
    if List.isEmpty attachments then
        text ""

    else
        div [ class "attachments" ]
            (List.map
                (\a ->
                    div [ class "attachment" ]
                        [ if String.isEmpty a.preview then
                            div [ class "attachment-file" ]
                                [ span [ class "attachment-name" ] [ text a.name ]
                                , span [ class "attachment-size mono" ] [ text (sizeLabel a.size) ]
                                ]

                          else
                            img [ class "attachment-thumb", src a.preview, alt a.name ] []
                        , if removable then
                            button
                                [ type_ "button"
                                , class "attachment-remove"
                                , onClick (RemoveAttachment a.id)
                                , attribute "aria-label" ("Remove " ++ a.name)
                                ]
                                [ text "×" ]

                          else
                            text ""
                        ]
                )
                attachments
            )


sizeLabel : Int -> String
sizeLabel bytes =
    if bytes >= 1024 * 1024 then
        String.fromInt (bytes // (1024 * 1024)) ++ "." ++ String.fromInt (modBy 10 (bytes * 10 // (1024 * 1024))) ++ " MB"

    else if bytes >= 1024 then
        String.fromInt (bytes // 1024) ++ " KB"

    else
        String.fromInt bytes ++ " B"


viewSmsNoSend : Model -> SmsThread -> String -> Permissions -> Html Msg
viewSmsNoSend _ _ to perms =
    div [ class "composer-fallback" ]
        [ button [ class "btn-secondary thread-reply", onClick (OpenNativeSms to) ]
            [ text "Reply in Messages ↗" ]
        , if perms.defaultSms then
            button [ class "link-btn", onClick (RequestPermission "send") ] [ text "Allow sending from Relay" ]

          else
            button [ class "link-btn", onClick RequestDefaultSms ] [ text "Make Relay your SMS app to reply here" ]
        ]


{-| Which SIM texts leave from, on a phone with more than one. The pick is kept.
-}
viewSimPicker : Model -> Html Msg
viewSimPicker model =
    if not model.sims.canList then
        div [ class "sim-picker" ]
            [ button [ class "link-btn", onClick (RequestPermission "phoneState") ] [ text "Choose which SIM sends texts" ] ]

    else if List.length model.sims.list < 2 then
        text ""

    else
        div [ class "sim-picker" ]
            (span [ class "sim-picker-label" ] [ text "Send from" ]
                :: List.map
                    (\sim ->
                        button
                            [ type_ "button"
                            , class
                                (if model.sims.selected == Just sim.id then
                                    "chip active"

                                 else
                                    "chip"
                                )
                            , onClick (PickSim sim.id)
                            ]
                            [ text sim.label ]
                    )
                    model.sims.list
            )


composerRows : String -> Int
composerRows draft =
    clamp 1 5 (List.length (String.lines draft))


{-| Items for the thread, newest first: the scroll container uses
`flex-direction: column-reverse`, so it opens pinned to the latest message and
keeps its position when older pages are prepended.
-}
viewThreadItems : Model -> String -> SmsThread -> Bool -> List ( String, Html Msg )
viewThreadItems model threadTitle thread multiNumber =
    if List.isEmpty thread.messages then
        [ ( "empty"
          , div [ class "thread-empty" ]
                [ text
                    (if thread.loading then
                        "Loading messages…"

                     else
                        "No text messages with " ++ threadTitle ++ " yet."
                    )
                ]
          )
        ]

    else
        threadBody model.nowLocal multiNumber thread.messages
            ++ [ if thread.hasMore then
                    ( "older"
                    , button
                        [ class "btn-secondary thread-older"
                        , disabled thread.loadingOlder
                        , onClick LoadOlderSms
                        ]
                        [ text
                            (if thread.loadingOlder then
                                "Loading…"

                             else
                                "Load earlier messages"
                            )
                        ]
                    )

                 else
                    ( "start"
                    , div [ class "thread-start" ]
                        [ text
                            (case thread.target of
                                ChatThread channel _ ->
                                    "Relay has what " ++ channelName channel ++ "'s notifications showed from here"

                                _ ->
                                    "Beginning of conversation"
                            )
                        ]
                    )
               ]


threadBody : Int -> Bool -> List SmsMessage -> List ( String, Html Msg )
threadBody nowLocal multiNumber messages =
    let
        groupGapMs =
            5 * 60 * 1000

        separator m =
            [ ( "d" ++ String.fromInt (localDay m.atLocal), viewDaySeparator nowLocal m.atLocal ) ]

        step prev remaining acc =
            case remaining of
                [] ->
                    acc

                m :: rest ->
                    let
                        day =
                            localDay m.atLocal

                        newDay =
                            case prev of
                                Just p ->
                                    localDay p.atLocal /= day

                                Nothing ->
                                    True

                        endsGroup =
                            case rest of
                                n :: _ ->
                                    (n.direction /= m.direction)
                                        || (n.address /= m.address)
                                        || (n.atLocal - m.atLocal > groupGapMs)
                                        || (localDay n.atLocal /= day)

                                [] ->
                                    True
                    in
                    step (Just m)
                        rest
                        (( "m" ++ String.fromInt m.id, viewSmsBubble multiNumber endsGroup m )
                            :: (if newDay then
                                    separator m

                                else
                                    []
                               )
                            ++ acc
                        )
    in
    step Nothing messages []


viewSmsBubble : Bool -> Bool -> SmsMessage -> Html Msg
viewSmsBubble multiNumber endsGroup m =
    let
        statusLabel =
            case m.status of
                "failed" ->
                    Just "Not sent"

                "sending" ->
                    Just "Sending…"

                _ ->
                    Nothing

        meta =
            String.join " · "
                (List.filterMap identity
                    [ Just (clockTime m.atLocal)
                    , statusLabel
                    , if multiNumber && not (String.isEmpty m.address) then
                        Just m.address

                      else
                        Nothing
                    ]
                )
    in
    div
        [ class
            (String.join " "
                (List.filter (not << String.isEmpty)
                    [ "thread-msg bubble-wrap"
                    , if m.direction == "outgoing" then
                        "outgoing"

                      else
                        "incoming"
                    , if endsGroup then
                        "group-end"

                      else
                        ""
                    , if m.status == "failed" then
                        "failed"

                      else
                        ""
                    ]
                )
            )
        ]
        [ if List.isEmpty m.images then
            text ""

          else
            div [ class "bubble-images" ]
                (List.map
                    (\url -> img [ class "bubble-image", src url, alt "Picture", onClick (ViewImage url) ] [])
                    m.images
                )
        , if String.isEmpty m.body && not (List.isEmpty m.images) then
            text ""

          else
            div [ class "bubble" ] [ text m.body ]
        , if endsGroup || statusLabel /= Nothing then
            span [ class "bubble-meta mono" ] [ text meta ]

          else
            text ""
        ]


viewDaySeparator : Int -> Int -> Html Msg
viewDaySeparator nowLocal atLocal =
    div [ class "thread-day mono" ] [ text (dayLabel nowLocal atLocal) ]



-- CALENDAR (all on wall-clock "local" milliseconds, read with Time.utc)


dayMs : Int
dayMs =
    24 * 60 * 60 * 1000


{-| Calendar day number of a local timestamp.
-}
localDay : Int -> Int
localDay atLocal =
    floor (toFloat atLocal / toFloat dayMs)


{-| Calendar days between two local timestamps: a text at 23:50 yesterday is 1 day ago
at 00:10 today, however few hours have passed.
-}
calendarDaysAgo : Int -> Int -> Int
calendarDaysAgo nowLocal atLocal =
    Basics.max 0 (localDay nowLocal - localDay atLocal)


daysSinceTouch : Model -> Person -> Maybe Int
daysSinceTouch model person =
    Maybe.map (calendarDaysAgo model.nowLocal) person.lastTouchLocal


{-| Due once the cadence has passed in calendar days, or straight away if never in touch.
-}
isCheckinDue : Model -> Person -> Bool
isCheckinDue model person =
    case person.checkinDays of
        Just cadence ->
            cadence
                > 0
                && (case daysSinceTouch model person of
                        Just days ->
                            days >= cadence

                        Nothing ->
                            True
                   )

        Nothing ->
            False


decodeNowLocal : Encode.Value -> Int -> Int
decodeNowLocal value fallback =
    Decode.decodeValue (Decode.field "now_local" Decode.int) value
        |> Result.withDefault fallback


dayLabel : Int -> Int -> String
dayLabel nowLocal atLocal =
    let
        posix =
            Time.millisToPosix atLocal

        days =
            calendarDaysAgo nowLocal atLocal
    in
    if days == 0 then
        "Today"

    else if days == 1 then
        "Yesterday"

    else if days < 7 then
        weekdayName (Time.toWeekday Time.utc posix)

    else
        String.left 3 (weekdayName (Time.toWeekday Time.utc posix))
            ++ " "
            ++ String.fromInt (Time.toDay Time.utc posix)
            ++ " "
            ++ monthShort (Time.toMonth Time.utc posix)
            ++ (if Time.toYear Time.utc posix /= Time.toYear Time.utc (Time.millisToPosix nowLocal) then
                    " " ++ String.fromInt (Time.toYear Time.utc posix)

                else
                    ""
               )


clockTime : Int -> String
clockTime atLocal =
    let
        posix =
            Time.millisToPosix atLocal
    in
    String.padLeft 2 '0' (String.fromInt (Time.toHour Time.utc posix))
        ++ ":"
        ++ String.padLeft 2 '0' (String.fromInt (Time.toMinute Time.utc posix))


weekdayName : Time.Weekday -> String
weekdayName wd =
    case wd of
        Time.Mon ->
            "Monday"

        Time.Tue ->
            "Tuesday"

        Time.Wed ->
            "Wednesday"

        Time.Thu ->
            "Thursday"

        Time.Fri ->
            "Friday"

        Time.Sat ->
            "Saturday"

        Time.Sun ->
            "Sunday"


monthShort : Time.Month -> String
monthShort month =
    case month of
        Time.Jan ->
            "Jan"

        Time.Feb ->
            "Feb"

        Time.Mar ->
            "Mar"

        Time.Apr ->
            "Apr"

        Time.May ->
            "May"

        Time.Jun ->
            "Jun"

        Time.Jul ->
            "Jul"

        Time.Aug ->
            "Aug"

        Time.Sep ->
            "Sep"

        Time.Oct ->
            "Oct"

        Time.Nov ->
            "Nov"

        Time.Dec ->
            "Dec"


-- REACHING A PERSON


{-| One way to reach someone from their page: what it does, or why it can't.
-}
type alias Action =
    { label : String
    , icon : String
    , iconClass : String
    , result : Result Unavailable Msg
    }


{-| Why an action doesn't work, and a way to fix it where Relay has one.
-}
type alias Unavailable =
    { reason : String
    , fix : Maybe ( String, Msg )
    }


cannot : String -> Result Unavailable Msg
cannot reason =
    Err { reason = reason, fix = Nothing }


personActions : Model -> Person -> List Action
personActions model person =
    let
        perms =
            model.snapshot.permissions

        withPhone noPhone toMsg =
            case List.head person.phones of
                Just phone ->
                    Ok (toMsg phone)

                Nothing ->
                    cannot noPhone

        chatWith channel =
            personChat model channel person

        whatsapp =
            case chatWith "whatsapp" of
                Just convo ->
                    Ok (OpenConversation convo)

                Nothing ->
                    if not perms.whatsapp then
                        cannot "WhatsApp isn't installed on this phone."

                    else
                        withPhone "No phone number for them in Contacts, so WhatsApp can't find them." (OpenChatWithNumber "whatsapp")

        messenger =
            case chatWith "messenger" of
                Just convo ->
                    Ok (OpenConversation convo)

                Nothing ->
                    if model.messenger.state /= "off" && model.messenger.state /= "error" then
                        cannot "No Messenger chat with them in your inbox. Relay matches chats to people by their name as in Contacts."

                    else if not perms.messenger then
                        Err { reason = "Messenger isn't installed, and Relay isn't logged in to it.", fix = Just ( "Set up", OpenSettingsAt MessengerPage ) }

                    else if not perms.chats then
                        Err
                            { reason = "Relay finds Messenger chats in Messenger's notifications, and isn't allowed to read them. Or log Relay in to Messenger in Settings."
                            , fix = Just ( "Allow", OpenChatAccess )
                            }

                    else
                        Err
                            { reason = "No Messenger chat with them yet. Relay learns chats from Messenger's notifications, or from your whole inbox once logged in."
                            , fix = Just ( "Set up", OpenSettingsAt MessengerPage )
                            }

        signal =
            case person.signalThread of
                Just key ->
                    Ok (OpenSignalChat key)

                Nothing ->
                    if model.signal.state /= "linked" then
                        Err { reason = "Signal isn't linked to Relay.", fix = Just ( "Set up", OpenSettingsAt SignalPage ) }

                    else if List.isEmpty person.phones then
                        cannot "No phone number for them in Contacts to look up on Signal."

                    else
                        cannot "Not on Signal, as far as Relay can tell."

        email =
            case List.head person.emails of
                Just address ->
                    Ok (OpenNativeEmail address)

                Nothing ->
                    cannot "No email address for them in Contacts."

        noNumber =
            "No phone number for them in Contacts."
    in
    [ { label = "Text", icon = "💬", iconClass = "", result = withPhone noNumber (\_ -> OpenSmsThread person.lookupKey) }
    , { label = "Call", icon = "☎", iconClass = "", result = withPhone noNumber OpenNativeDialer }
    , { label = "WhatsApp", icon = "✆", iconClass = "whatsapp-icon", result = whatsapp }
    , { label = "Signal", icon = "◉", iconClass = "signal-icon", result = signal }
    , { label = "Messenger", icon = "ϟ", iconClass = "messenger-icon", result = messenger }
    , { label = "Email", icon = "✉", iconClass = "", result = email }
    ]


{-| The ways to reach them that work, then Log, then "…" for the rest and why.
-}
viewActions : Model -> Person -> Html Msg
viewActions model person =
    let
        actions =
            personActions model person

        tile label icon iconClass msg =
            button [ class "action-tile", onClick msg ]
                [ span [ class ("action-tile-icon " ++ iconClass) ] [ text icon ]
                , span [] [ text label ]
                ]

        ready =
            List.filterMap
                (\a ->
                    case a.result of
                        Ok msg ->
                            Just (tile a.label a.icon a.iconClass msg)

                        Err _ ->
                            Nothing
                )
                actions

        unavailable =
            List.filterMap
                (\a ->
                    case a.result of
                        Ok _ ->
                            Nothing

                        Err why ->
                            Just ( a, why )
                )
                actions

        more =
            if List.isEmpty unavailable then
                []

            else
                [ button
                    [ class
                        (if model.showUnavailable then
                            "action-tile active"

                         else
                            "action-tile"
                        )
                    , onClick ToggleUnavailable
                    , title "Why the others don't work"
                    ]
                    [ span [ class "action-tile-icon" ] [ text "…" ]
                    , span [] [ text "More" ]
                    ]
                ]

        tiles =
            ready ++ (tile "Log" "+" "" ToggleLogForm :: more)

        -- One row up to five; beyond that, two even rows.
        count =
            List.length tiles

        columns =
            if count <= 5 then
                count

            else
                (count + 1) // 2
    in
    div [ class "section" ]
        [ div
            [ class "action-grid"
            , style "grid-template-columns" ("repeat(" ++ String.fromInt columns ++ ", minmax(0, 1fr))")
            ]
            tiles
        , if model.showUnavailable && not (List.isEmpty unavailable) then
            div [ class "card unavailable-list" ] (List.map viewUnavailable unavailable)

          else
            text ""
        ]


viewUnavailable : ( Action, Unavailable ) -> Html Msg
viewUnavailable ( action, why ) =
    div [ class "unavailable-row" ]
        [ span [ class ("action-tile-icon " ++ action.iconClass) ] [ text action.icon ]
        , div [ class "person-info" ]
            [ div [ class "person-name" ] [ text action.label ]
            , p [ class "person-sub wrap" ] [ text why.reason ]
            ]
        , case why.fix of
            Just ( fixLabel, fixMsg ) ->
                button [ class "btn-secondary btn-small", onClick fixMsg ] [ text fixLabel ]

            Nothing ->
                text ""
        ]



-- MASS TEXT PAGE


{-| Pick tags, say what the message should do and the channel; the operator's model
writes one for each person. Each is read, edited if need be, and sent by hand.
-}
viewMassText : Model -> MassText -> Html Msg
viewMassText model mass =
    let
        recipients =
            massRecipients model mass

        reachable =
            massReachable model mass

        -- No channel can reach them.
        unreachable =
            recipients
                |> List.filter (\p -> List.isEmpty (reachableChannels model p))
                |> List.map
                    (\p ->
                        ( p
                        , if List.isEmpty p.phones && List.isEmpty p.emails then
                            "No phone number or email in Contacts."

                          else
                            "No channel Relay can send on reaches them."
                        )
                    )

        written =
            not (List.isEmpty mass.drafts)

        countState test =
            mass.drafts |> List.filter (.state >> test) |> List.length

        writing =
            countState ((==) DraftWriting)

        sent =
            countState
                (\st ->
                    case st of
                        DraftSent _ ->
                            True

                        _ ->
                            False
                )

        canWrite =
            not (List.isEmpty reachable) && not (String.isEmpty (String.trim mass.purpose))

        plural n word =
            String.fromInt n
                ++ " "
                ++ word
                ++ (if n == 1 then
                        ""

                    else
                        "s"
                   )

        names people =
            case List.map .displayName people of
                [] ->
                    "No one yet."

                list ->
                    if List.length list <= 4 then
                        String.join ", " list

                    else
                        String.join ", " (List.take 3 list) ++ " and " ++ String.fromInt (List.length list - 3) ++ " more"

        tagChip tag =
            filterChip
                (tag ++ " " ++ String.fromInt (List.length (List.filter (.tags >> List.member tag) model.snapshot.people)))
                (List.member tag mass.tags)
                (ToggleMassTag tag)

        setupCard =
            div [ class "card section" ]
                [ div [ class "section-header" ]
                    [ span [ class "section-label" ] [ text "To everyone tagged" ]
                    , span [ class "section-count" ]
                        [ text
                            (if List.length recipients == 1 then
                                "1 person"

                             else
                                String.fromInt (List.length recipients) ++ " people"
                            )
                        ]
                    ]
                , if List.isEmpty model.snapshot.tags then
                    p [ class "person-sub wrap" ] [ text "No tags yet. Tag people on their page, then message everyone with a tag here." ]

                  else
                    div [ class "chip-row chip-row-wrap" ] (List.map tagChip model.snapshot.tags)
                , if List.isEmpty mass.tags then
                    text ""

                  else
                    p [ class "person-sub wrap" ] [ text (names recipients) ]
                , if List.isEmpty unreachable then
                    text ""

                  else
                    node "details"
                        [ class "mass-unreachable" ]
                        [ node "summary"
                            []
                            [ text (String.fromInt (List.length unreachable) ++ " of " ++ String.fromInt (List.length recipients) ++ " can't be reached") ]
                        , div [ class "mass-unreachable-list" ]
                            (List.map
                                (\( person, why ) ->
                                    p [ class "person-sub wrap" ] [ strong [] [ text person.displayName ], text (" · " ++ why) ]
                                )
                                unreachable
                            )
                        ]
                , label [ class "field" ]
                    [ text "What should the message do?"
                    , textarea
                        [ class "textarea"
                        , placeholder "Wish them a merry Christmas and a happy new year"
                        , value mass.purpose
                        , onInput SetMassPurpose
                        , attribute "autocapitalize" "sentences"
                        , spellcheck True
                        ]
                        []
                    ]
                ]

        summaryCard =
            div [ class "card mass-summary" ]
                [ div [ class "person-info" ]
                    [ div [ class "person-name" ] [ text (String.join ", " mass.tags) ]
                    , p [ class "person-sub wrap" ] [ text mass.purpose ]
                    ]
                , button [ class "btn-secondary btn-small", onClick ToggleMassSetup ] [ text "Change" ]
                ]

        howItSends =
            "Each message goes on its own channel, at first the one you last wrote with them on (marked “last”). "
                ++ (if model.snapshot.permissions.canSend then
                        "SMS: Relay sends it. "

                    else
                        "SMS: opens in your SMS app, written. "
                   )
                ++ "WhatsApp: opens the chat with the message written; tap send there. Signal and Messenger can't take a written message from another app: Relay copies it and opens the chat, and you paste it. Email: opens in your mail app, subject and all."

        writeButton =
            if not written || mass.showSetup then
                div [ class "mass-write" ]
                    [ button
                        [ class
                            (if written then
                                "btn-secondary"

                             else
                                "btn-primary"
                            )
                        , onClick WriteMassTexts
                        , disabled (not canWrite || writing > 0)
                        ]
                        [ text
                            ((if written then
                                "Write again: "

                              else
                                "Write "
                             )
                                ++ plural (List.length reachable) "message"
                            )
                        ]
                    , if written then
                        p [ class "person-sub wrap" ] [ text "Replaces the messages below, edits included." ]

                      else
                        p [ class "person-sub wrap" ] [ text "The operator's model writes one for each person. Nothing is sent until you send it." ]
                    ]

            else
                text ""

        progress =
            div [ class "section-header" ]
                [ span [ class "section-label" ]
                    [ text
                        (if writing > 0 then
                            "Writing… " ++ String.fromInt (List.length mass.drafts - writing) ++ " of " ++ String.fromInt (List.length mass.drafts) ++ " done"

                         else
                            plural (List.length mass.drafts) "message"
                        )
                    ]
                , div [ class "header-actions" ]
                    [ span [ class "section-count" ] [ text (String.fromInt sent ++ " sent") ]
                    , infoTip howItSends
                    ]
                ]
    in
    div [ class "shell" ]
        [ header [ class "topbar" ]
            [ div [ class "topbar-row" ]
                [ button [ class "btn-secondary", onClick (NavigateBack 1) ] [ text "← Back" ]
                , h1 [ class "page-title" ] [ text "Mass text" ]
                , div [ class "topbar-actions" ]
                    [ if written then
                        button [ class "link-btn", onClick DiscardMassTexts ] [ text "Discard" ]

                      else
                        text ""
                    ]
                ]
            ]
        , viewError model.error
        , main_ [ class "scroll-body", scrollKey "mass-text" ]
            (if not model.operatorConfigured then
                [ div [ class "card operator-setup" ]
                    [ div [ class "name-with-info" ]
                        [ p [ class "banner-warn-title" ] [ text "Set up the operator" ]
                        , infoTip "The operator's model writes a mass text's messages, one for each person. It needs an OpenRouter API key."
                        ]
                    , button [ class "btn-primary", onClick (OpenSettingsAt OperatorPage) ] [ text "Set up" ]
                    ]
                ]

             else
                [ if mass.showSetup || not written then
                    setupCard

                  else
                    summaryCard
                , writeButton
                , if written then
                    div [ class "section" ]
                        (progress :: List.filterMap (viewMassDraft model mass) mass.drafts)

                  else
                    text ""
                ]
            )
        ]


viewMassDraft : Model -> MassText -> MassDraft -> Maybe (Html Msg)
viewMassDraft model _ draft =
    findPerson draft.lookupKey model.snapshot.people
        |> Maybe.map
            (\person ->
                let
                    route =
                        massRoute model draft.channel person

                    lastChannel =
                        lastWrittenChannel model person

                    channelChip channel =
                        button
                            [ classList [ ( "chip", True ), ( "active", channel == draft.channel ) ]
                            , onClick (SetDraftChannel draft.lookupKey channel)
                            , title
                                (if lastChannel == Just channel then
                                    "You last wrote with them on " ++ massChannelName channel

                                 else
                                    massChannelName channel
                                )
                            ]
                            (text (massChannelName channel)
                                :: (if lastChannel == Just channel then
                                        [ span [ class "chip-last" ] [ text "last" ] ]

                                    else
                                        []
                                   )
                            )

                    -- Written for another channel: an email has a subject, a text is short.
                    rewriteHint =
                        if draft.writtenFor /= draft.channel && draft.state /= DraftWriting && not draft.editing then
                            p [ class "person-sub wrap mass-rewrite" ]
                                [ text ("Written for " ++ massChannelName draft.writtenFor ++ ". ")
                                , button [ class "link-btn", onClick (RewriteMassDraft draft.lookupKey) ]
                                    [ text ("Write for " ++ massChannelName draft.channel) ]
                                ]

                        else
                            text ""

                    sendButton labelText =
                        case route of
                            Ok r ->
                                button [ class "btn-primary btn-small", onClick (SendMassDraft draft.lookupKey) ]
                                    [ text
                                        (if labelText == "" then
                                            Tuple.first (routeLabels r)

                                         else
                                            labelText
                                        )
                                    ]

                            Err _ ->
                                text ""

                    editButton =
                        button [ class "btn-secondary btn-small", onClick (ToggleMassEdit draft.lookupKey) ] [ text "Edit" ]

                    status =
                        case draft.state of
                            DraftSent done ->
                                span [ class "pill mass-sent" ] [ text ("✓ " ++ done) ]

                            DraftSending _ ->
                                span [ class "pill" ] [ text "Sending…" ]

                            _ ->
                                text ""

                    body =
                        if draft.editing then
                            textarea
                                [ class "textarea mass-draft-input"
                                , value draft.text
                                , onInput (SetMassDraftText draft.lookupKey)
                                , rows (Basics.max 3 (composerRows draft.text))
                                , attribute "autocapitalize" "sentences"
                                , spellcheck True
                                ]
                                []

                        else
                            case draft.state of
                                DraftWriting ->
                                    p [ class "mass-draft-text waiting" ] [ text "Writing…" ]

                                DraftFailed problem ->
                                    p [ class "mass-draft-text failed" ] [ text problem ]

                                _ ->
                                    p [ class "mass-draft-text" ] [ text draft.text ]

                    actions =
                        if draft.editing then
                            [ button [ class "link-btn", onClick (RewriteMassDraft draft.lookupKey) ] [ text "Write again" ]
                            , button [ class "btn-secondary btn-small", onClick (ToggleMassEdit draft.lookupKey) ] [ text "Done" ]
                            , sendButton ""
                            ]

                        else
                            case draft.state of
                                DraftWriting ->
                                    []

                                DraftFailed _ ->
                                    [ button [ class "btn-secondary btn-small", onClick (RewriteMassDraft draft.lookupKey) ] [ text "Try again" ] ]

                                DraftWritten ->
                                    [ editButton, sendButton "" ]

                                DraftSending _ ->
                                    [ editButton, button [ class "btn-primary btn-small", disabled True ] [ text "Sending…" ] ]

                                DraftSent _ ->
                                    [ editButton
                                    , case route of
                                        Ok _ ->
                                            button [ class "btn-secondary btn-small", onClick (SendMassDraft draft.lookupKey) ] [ text "Send again" ]

                                        Err _ ->
                                            text ""
                                    ]
                in
                article
                    [ classList
                        [ ( "card mass-draft", True )
                        , ( "done", (case draft.state of
                                        DraftSent _ ->
                                            True

                                        _ ->
                                            False
                                    ) && not draft.editing
                          )
                        ]
                    ]
                    [ div [ class "mass-draft-head" ]
                        [ button [ class "mass-draft-name", onClick (OpenPerson person.lookupKey) ] [ text person.displayName ]
                        , case route of
                            Ok r ->
                                span [ class "mass-draft-to mono" ] [ text (routeTarget r) ]

                            Err _ ->
                                text ""
                        , status
                        ]
                    , div [ class "chip-row chip-row-wrap mass-channels" ] (List.map channelChip (reachableChannels model person))
                    , body
                    , rewriteHint
                    , case route of
                        Err why ->
                            p [ class "person-sub wrap" ] [ text why ]

                        Ok _ ->
                            text ""
                    , if List.isEmpty actions then
                        text ""

                      else
                        div [ class "mass-draft-actions" ] actions
                    ]
            )


-- WAITING ON YOU


{-| Conversations where they wrote last and the wait is up, longest waiting first.
-}
waitingOnYou : Model -> List Conversation
waitingOnYou model =
    model.conversations
        |> List.filter
            (\c ->
                case c.replyDueLocal of
                    Just due ->
                        due <= model.nowLocal

                    Nothing ->
                        False
            )
        |> List.sortBy .atLocal


viewWaitingRow : Model -> Conversation -> Html Msg
viewWaitingRow model convo =
    article [ class "card card-interactive convo-row", onClick (OpenConversation convo) ]
        [ div [ class "person-main" ]
            [ div [ class "person-info" ]
                [ div [ class "convo-top" ]
                    [ span [ class "person-name" ] [ text (conversationName model convo) ]
                    , span [ class "convo-meta" ]
                        [ span [ class ("channel-tag channel-" ++ convo.channel) ] [ text (channelName convo.channel) ]
                        , span [ class "convo-time mono" ] [ text (formatRelativeLocal model.nowLocal convo.atLocal) ]
                        ]
                    ]
                , div [ class "convo-bottom" ]
                    [ span [ class "convo-snippet" ] [ text (String.replace "\n" " " convo.snippet) ]
                    , button
                        [ class "btn-secondary btn-small"
                        , Html.Events.stopPropagationOn "click" (Decode.succeed ( ConversationOver [ convo.categoryKey ], True ))
                        , title "No reply needed: hide it until they write again"
                        ]
                        [ text "Conversation over" ]
                    ]
                ]
            ]
        ]


{-| Waiting conversations for the to-do notification, each from when it falls due.
-}
syncReplyAgenda : Model -> Cmd Msg
syncReplyAgenda model =
    model.conversations
        |> List.filterMap
            (\c ->
                Maybe.map (\due -> { title = "Reply to " ++ conversationName model c, dueAt = due }) c.replyDueAt
            )
        |> Ports.setReplyAgenda



-- REMINDERS


viewReminderRow : Model -> Bool -> Reminder -> Html Msg
viewReminderRow model linkToPerson r =
    let
        ( dueText, dueClass ) =
            reminderDueLabel model r
    in
    div [ class "card card-interactive reminder-row", onClick (OpenReminder r.id) ]
        [ button
            [ class
                (if r.completed then
                    "check-circle done"

                 else
                    "check-circle"
                )
            , Html.Events.stopPropagationOn "click" (Decode.succeed ( ToggleReminder r.id, True ))
            , title
                (if r.completed then
                    "Mark not done"

                 else
                    "Mark done"
                )
            ]
            [ text
                (if r.completed then
                    "✓"

                 else
                    ""
                )
            ]
        , div [ class "person-info" ]
            [ div
                [ class
                    (if r.completed then
                        "reminder-title done"

                     else
                        "reminder-title"
                    )
                ]
                [ text r.title ]
            , div [ class "reminder-sub" ]
                [ if linkToPerson && not (String.isEmpty r.personName) then
                    text (r.personName ++ " · ")

                  else
                    text ""
                , span [ class dueClass ] [ text dueText ]
                ]
            ]
        ]


{-| A reminder's own page, opened from any reminder row: change what it says and
when it's due, tick it off, or delete it.
-}
viewReminderPage : Model -> Reminder -> ReminderDraft -> Html Msg
viewReminderPage model r draft =
    let
        ( dueText, dueClass ) =
            reminderDueLabel model r

        person =
            r.lookupKey |> Maybe.andThen (\k -> findPerson k model.snapshot.people)

        changed =
            String.trim draft.title /= r.title || String.trim draft.due /= r.dueAt

        -- An overdue reminder can keep its day; otherwise, today or later.
        earliest =
            if isIsoDate r.dueAt && r.dueAt < todayIso model then
                r.dueAt

            else
                todayIso model
    in
    div [ class "shell" ]
        [ header [ class "topbar" ]
            [ div [ class "topbar-row" ]
                [ button [ class "btn-secondary", onClick (NavigateBack 1) ] [ text "← Back" ]
                , div [ class "topbar-actions" ]
                    [ button
                        [ class "btn-primary"
                        , onClick SaveReminder
                        , disabled (not changed || not (canSaveReminder draft))
                        ]
                        [ text "Save" ]
                    ]
                ]
            ]
        , viewError model.error
        , main_ [ class "scroll-body", scrollKey ("reminder:" ++ String.fromInt r.id) ]
            [ Html.form [ class "card section reminder-form", onSubmit SaveReminder ]
                [ div [ class "section-header" ]
                    [ span [ class "section-label" ] [ text "Reminder" ]
                    , if r.completed then
                        span [ class "reminder-due" ] [ text "Done" ]

                      else
                        span [ class dueClass ] [ text dueText ]
                    ]
                , label [ class "field" ]
                    [ text "What"
                    , input
                        [ type_ "text"
                        , class "input"
                        , placeholder "Follow up on…"
                        , value draft.title
                        , onInput SetDraftReminderTitle
                        ]
                        []
                    ]
                , label [ class "field" ]
                    [ text "Due"
                    , input
                        [ type_ "date"
                        , class "input reminder-date"
                        , value draft.due
                        , Html.Attributes.min earliest
                        , required True
                        , onInput SetDraftReminderDue
                        ]
                        []
                    ]
                ]
            , case person of
                Just someone ->
                    div [ class "section" ]
                        [ div [ class "section-header" ]
                            [ span [ class "section-label" ] [ text "About" ] ]
                        , viewPersonRow model someone
                        ]

                Nothing ->
                    text ""
            , if draft.confirmDelete then
                div [ class "card section" ]
                    [ p [ class "person-sub wrap" ] [ text "Delete this reminder? This can't be undone." ]
                    , div [ class "topbar-row" ]
                        [ button [ class "link-btn", onClick (SetConfirmDeleteReminder False) ] [ text "Keep" ]
                        , button [ class "btn-primary", onClick DeleteReminder ] [ text "Delete" ]
                        ]
                    ]

              else
                div [ class "topbar-row" ]
                    [ button [ class "btn-secondary", onClick (ToggleReminder r.id) ]
                        [ text
                            (if r.completed then
                                "Mark not done"

                             else
                                "✓ Mark done"
                            )
                        ]
                    , button [ class "link-btn", onClick (SetConfirmDeleteReminder True) ] [ text "Delete reminder" ]
                    ]
            ]
        ]


findReminder : Int -> List Reminder -> Maybe Reminder
findReminder id reminders =
    List.head (List.filter (\r -> r.id == id) reminders)


draftFor : Reminder -> ReminderDraft
draftFor r =
    { id = r.id
    , title = r.title
    , due =
        if isIsoDate r.dueAt then
            r.dueAt

        else
            ""
    , confirmDelete = False
    }


{-| A reminder needs words and a day.
-}
canSaveReminder : ReminderDraft -> Bool
canSaveReminder draft =
    not (String.isEmpty (String.trim draft.title)) && isIsoDate (String.trim draft.due)


{-| Dated reminders first, soonest first; undated ones (from before dates were required) last.
-}
reminderOrder : Reminder -> ( Int, String )
reminderOrder r =
    if isIsoDate r.dueAt then
        ( 0, r.dueAt ++ r.dueTime )

    else
        ( 1, "" )


boolOrder : Bool -> Int
boolOrder b =
    if b then
        1

    else
        0


reminderDueLabel : Model -> Reminder -> ( String, String )
reminderDueLabel model r =
    let
        today =
            todayIso model

        -- A reminder with a time says it: "Today · 15:00".
        timed label =
            if String.isEmpty r.dueTime then
                label

            else
                label ++ " · " ++ r.dueTime
    in
    if not (isIsoDate r.dueAt) then
        ( "No date", "reminder-due" )

    else if r.completed then
        ( timed (shortDate r.dueAt), "reminder-due" )

    else if r.dueAt < today then
        ( "Overdue · " ++ shortDate r.dueAt, "reminder-due overdue" )

    else if r.dueAt == today then
        ( timed "Today", "reminder-due today" )

    else if r.dueAt == isoDate (localDay model.nowLocal + 1) then
        ( timed "Tomorrow", "reminder-due" )

    else
        ( timed (shortDate r.dueAt), "reminder-due" )


{-| The date in the reminder form: what was picked, else tomorrow.
-}
reminderDueDraft : Model -> String
reminderDueDraft model =
    if String.isEmpty (String.trim model.reminderDue) then
        isoDate (localDay model.nowLocal + 1)

    else
        String.trim model.reminderDue


{-| The logged touch's date and time as the form shows them: now, until changed.
-}
logDateDraft : Model -> String
logDateDraft model =
    if String.isEmpty model.logDate then
        todayIso model

    else
        model.logDate


logTimeDraft : Model -> String
logTimeDraft model =
    if String.isEmpty model.logTime then
        clockTime model.nowLocal

    else
        model.logTime


todayIso : Model -> String
todayIso model =
    isoDate (localDay model.nowLocal)


isIsoDate : String -> Bool
isIsoDate s =
    case String.split "-" s |> List.map String.toInt of
        [ Just y, Just m, Just d ] ->
            String.length s == 10 && y > 0 && m >= 1 && m <= 12 && d >= 1 && d <= 31

        _ ->
            False


{-| `YYYY-MM-DD` for a count of days since 1970-01-01 (Howard Hinnant's civil_from_days).
-}
isoDate : Int -> String
isoDate days =
    let
        z =
            days + 719468

        era =
            (if z >= 0 then
                z

             else
                z - 146096
            )
                // 146097

        doe =
            z - era * 146097

        yoe =
            (doe - doe // 1460 + doe // 36524 - doe // 146096) // 365

        doy =
            doe - (365 * yoe + yoe // 4 - yoe // 100)

        mp =
            (5 * doy + 2) // 153

        d =
            doy - (153 * mp + 2) // 5 + 1

        m =
            if mp < 10 then
                mp + 3

            else
                mp - 9

        y =
            yoe
                + era
                * 400
                + (if m <= 2 then
                    1

                   else
                    0
                  )

        pad n =
            String.padLeft 2 '0' (String.fromInt n)
    in
    String.fromInt y ++ "-" ++ pad m ++ "-" ++ pad d


{-| "8 Dec" for "2026-12-08".
-}
shortDate : String -> String
shortDate iso =
    case String.split "-" iso |> List.map String.toInt of
        [ Just _, Just m, Just d ] ->
            String.fromInt d
                ++ " "
                ++ (List.drop (m - 1) [ "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec" ]
                        |> List.head
                        |> Maybe.withDefault ""
                   )

        _ ->
            iso


viewDock : Model -> Html Msg
viewDock model =
    let
        unread =
            model.conversations |> List.filter (\c -> c.category == "people") |> List.map .unread |> List.sum

        tabButton tab icon label badge =
            button
                [ class
                    (if model.tab == tab then
                        "dock-btn active"

                     else
                        "dock-btn"
                    )
                , onClick (SelectTab tab)
                , attribute "aria-label" label
                ]
                [ span [ class ("dock-icon dock-icon-" ++ icon), attribute "aria-hidden" "true" ] []
                , span [ class "dock-label" ] [ text label ]
                , if badge > 0 then
                    span [ class "dock-badge mono" ]
                        [ text
                            (if badge > 99 then
                                "99+"

                             else
                                String.fromInt badge
                            )
                        ]

                  else
                    text ""
                ]
    in
    nav [ class "dock" ]
        [ div [ class "dock-inner" ]
            [ tabButton MonitorTab "monitor" "Monitor" 0
            , tabButton MessagesTab "messages" "Messages" unread
            , tabButton PeopleTab "people" "People" 0
            , tabButton OperatorTab "operator" "Operator" 0
            ]
        ]



-- MESSAGES TAB


viewMessages : Model -> Html Msg
viewMessages model =
    let
        perms =
            model.snapshot.permissions

        permissionBanner titleText sub buttonText msg =
            div [ class "banner-warn" ]
                [ div [ class "name-with-info" ]
                    [ p [ class "banner-warn-title" ] [ text titleText ]
                    , infoTip sub
                    ]
                , button [ class "btn-primary", onClick msg ] [ text buttonText ]
                ]
        showSms =
            model.channelFilter == "all" || model.channelFilter == "sms"

        shown =
            model.conversations
                |> List.filter (inChannel model.channelFilter)
                |> List.filter (\c -> c.category == model.messageBox)
    in
    div [ class "section" ]
        [ if perms.defaultSms || not showSms then
            text ""

          else
            div [ class "card section default-sms-card" ]
                [ div [ class "name-with-info" ]
                    [ p [ class "banner-warn-title" ] [ text "Make Relay your SMS app" ]
                    , infoTip
                        ("Receive, read and reply to texts here, with notifications. Picture messages (MMS) work too; chat features (RCS) aren't supported."
                            ++ (if String.isEmpty perms.defaultSmsApp then
                                    ""

                                else
                                    " Android's SMS app now: " ++ perms.defaultSmsApp ++ "."
                               )
                        )
                    ]
                , div [ class "topbar-row" ]
                    [ button [ class "link-btn", onClick OpenDefaultAppsSettings ] [ text "Default apps settings" ]
                    , button [ class "btn-primary", onClick RequestDefaultSms ] [ text "Make default" ]
                    ]
                ]
        , if not perms.sms && showSms then
            permissionBanner "Connect text messages" "Allow SMS access to see your conversations." "Allow" (RequestPermission "sms")

          else
            text ""
        , if perms.defaultSms && not perms.canSend && showSms then
            permissionBanner "Allow sending" "Let Relay send and receive texts." "Allow" (RequestPermission "send")

          else
            text ""
        , if perms.defaultSms && not perms.notifications && showSms then
            permissionBanner "Turn on notifications" "So new texts alert you." "Allow" (RequestPermission "notifications")

          else
            text ""
        , viewNewMessage model
        , viewMessageBoxes model
        , if not model.conversationsLoaded then
            div [ class "empty-card" ] [ p [] [ text "Loading conversations…" ] ]

          else if model.channelFilter == "signal" && model.signal.state /= "linked" then
            div [ class "empty-card" ]
                [ p [] [ text "Signal isn't linked yet." ]
                , button [ class "btn-primary", onClick (OpenSettingsAt SignalPage) ] [ text "Link Signal" ]
                ]

          else if isChatChannel model.channelFilter && not (chatChannelOn model model.channelFilter) && List.isEmpty shown then
            div [ class "empty-card" ]
                [ p []
                    [ text (channelName model.channelFilter ++ " isn't on.")
                    , infoTip ("Relay reads " ++ channelName model.channelFilter ++ " from its notifications, or links to it in Settings. Turn on notification access to try it.")
                    ]
                , button [ class "btn-primary", onClick (OpenSettingsAt NotificationsPage) ] [ text "Set up" ]
                ]

          else if List.isEmpty shown then
            div [ class "empty-card" ]
                [ p []
                    [ text
                        (case ( model.messageBox, model.channelFilter ) of
                            ( "other", _ ) ->
                                "Nothing here. One-time codes, shops and deliveries land here."

                            ( _, "signal" ) ->
                                "No Signal messages since Relay was linked."

                            ( _, "sms" ) ->
                                "No text messages yet."

                            ( _, "whatsapp" ) ->
                                if model.whatsapp.state == "linked" then
                                    "No WhatsApp messages yet. History arrives in batches after linking, and new messages as they come."

                                else
                                    "No WhatsApp messages yet. They show up here as they arrive."

                            ( _, "messenger" ) ->
                                if messengerOn model then
                                    "No Messenger messages yet. Your chats show up here once Relay has loaded them from Facebook."

                                else
                                    "No Messenger messages yet. They show up here as they arrive."

                            _ ->
                                "No messages yet."
                        )
                    ]
                ]

          else
            div [ class "card-list" ] (List.map (viewConversationRow model) shown)
        ]


{-| The channels the Messages tab can show, with their names.
-}
messageChannels : List ( String, String )
messageChannels =
    [ ( "all", "All" ), ( "sms", "SMS" ), ( "signal", "Signal" ), ( "whatsapp", "WhatsApp" ), ( "messenger", "Messenger" ) ]


channelName : String -> String
channelName key =
    messageChannels
        |> List.filter (\( k, _ ) -> k == key)
        |> List.head
        |> Maybe.map Tuple.second
        |> Maybe.withDefault key


inChannel : String -> Conversation -> Bool
inChannel channel convo =
    channel == "all" || convo.channel == channel


findConversation : Model -> String -> Maybe Conversation
findConversation model key =
    model.conversations |> List.filter (\c -> c.threadKey == key) |> List.head


{-| A menu on the right of the Messages header that unrolls into the channels,
each with its unread count.
-}
viewChannelMenu : Model -> Html Msg
viewChannelMenu model =
    let
        unreadIn channel =
            model.conversations
                |> List.filter (\c -> c.category == model.messageBox)
                |> List.filter (inChannel channel)
                |> List.map .unread
                |> List.sum

        countBadge n =
            if n > 0 then
                span [ class "convo-badge mono" ]
                    [ text
                        (if n > 99 then
                            "99+"

                         else
                            String.fromInt n
                        )
                    ]

            else
                text ""

        perms =
            model.snapshot.permissions

        -- WhatsApp and Messenger are listed when installed, or once they have chats.
        listed ( key, _ ) =
            case key of
                "whatsapp" ->
                    perms.whatsapp || List.any (\c -> c.channel == key) model.conversations

                "messenger" ->
                    perms.messenger || List.any (\c -> c.channel == key) model.conversations

                _ ->
                    True

        option ( key, label ) =
            let
                notLinked =
                    (key == "signal" && model.signal.state /= "linked")
                        || (isChatChannel key && not (chatChannelOn model key))
            in
            button
                [ class
                    (if key == model.channelFilter then
                        "channel-option active"

                     else
                        "channel-option"
                    )
                , onClick
                    (if notLinked then
                        OpenSettingsAt
                            (if key == "signal" then
                                SignalPage

                             else
                                NotificationsPage
                            )

                     else
                        SetChannelFilter key
                    )
                ]
                [ span [ class ("channel-dot channel-" ++ key) ] []
                , span [ class "channel-option-label" ] [ text label ]
                , if notLinked then
                    span [ class "person-sub" ]
                        [ text
                            (if key == "signal" then
                                "Link →"

                             else
                                "Set up →"
                            )
                        ]

                  else
                    countBadge (unreadIn key)
                ]
    in
    div [ class "channel-menu-wrap" ]
        [ button
            [ class
                (if model.channelMenuOpen then
                    "btn-secondary channel-menu-btn open"

                 else
                    "btn-secondary channel-menu-btn"
                )
            , onClick ToggleChannelMenu
            , attribute "aria-expanded"
                (if model.channelMenuOpen then
                    "true"

                 else
                    "false"
                )
            ]
            [ span [ class ("channel-dot channel-" ++ model.channelFilter) ] []
            , text (channelName model.channelFilter)
            , span [ class "channel-caret" ] [ text "▾" ]
            ]
        , if model.channelMenuOpen then
            div []
                [ div [ class "menu-backdrop", onClick ToggleChannelMenu ] []
                , div [ class "channel-menu" ] (List.map option (List.filter listed messageChannels))
                ]

          else
            text ""
        ]


{-| People (contacts, Signal, numbers you've written to) and Other (one-time codes,
shops, deliveries), each with its unread count. See `categories.rs`.
-}
viewMessageBoxes : Model -> Html Msg
viewMessageBoxes model =
    let
        box key label =
            let
                unread =
                    model.conversations
                        |> List.filter (\c -> c.category == key && inChannel model.channelFilter c)
                        |> List.map .unread
                        |> List.sum
            in
            button
                [ class
                    (if model.messageBox == key then
                        "box-tab active"

                     else
                        "box-tab"
                    )
                , onClick (SetMessageBox key)
                ]
                [ text label
                , if unread > 0 then
                    span [ class "box-count mono" ]
                        [ text
                            (if unread > 99 then
                                "99+"

                             else
                                String.fromInt unread
                            )
                        ]

                  else
                    text ""
                ]
    in
    div [ class "box-tabs" ] [ box "people" "People", box "other" "Other" ]


{-| The conversation an open thread is (for moving it between People and Other).
-}
threadConversation : Model -> ThreadTarget -> Maybe Conversation
threadConversation model target =
    case target of
        ConversationThread threadId address ->
            model.conversations
                |> List.filter (\c -> c.channel == "sms" && (c.threadId == threadId || (threadId <= 0 && c.address == address)))
                |> List.head

        ChatThread channel key ->
            findChat model channel key

        PersonThread _ ->
            Nothing


viewMoveConversation : Model -> ThreadTarget -> Html Msg
viewMoveConversation model target =
    case threadConversation model target of
        Just convo ->
            if String.isEmpty convo.categoryKey then
                text ""

            else if convo.category == "other" then
                button [ class "btn-secondary btn-small", onClick (MoveConversation convo.categoryKey "people") ] [ text "Move to People" ]

            else
                button [ class "btn-secondary btn-small", onClick (MoveConversation convo.categoryKey "other") ] [ text "Move to Other" ]

        Nothing ->
            text ""


viewNewMessage : Model -> Html Msg
viewNewMessage model =
    case model.newMessageTo of
        Nothing ->
            div [ class "section-header" ]
                [ span [ class "section-label" ]
                    [ text
                        (if model.channelFilter == "all" then
                            "Conversations"

                         else
                            channelName model.channelFilter
                        )
                    ]
                , div [ class "header-actions" ]
                    [ viewChannelMenu model
                    , button [ class "btn-secondary", onClick StartNewMessage, title "New message" ] [ text "+ New" ]
                    ]
                ]

        Just query ->
            let
                q =
                    String.toLower (String.trim query)

                sharing =
                    model.shareDraft |> Maybe.map .attachments |> Maybe.withDefault []

                -- Files go as picture messages, which Signal chats here can't send.
                signalMode =
                    model.channelFilter == "signal" && List.isEmpty sharing

                matches =
                    if String.isEmpty q then
                        []

                    else
                        model.snapshot.people
                            |> List.filter
                                (\p ->
                                    (if signalMode then
                                        p.signalThread /= Nothing

                                     else
                                        not (List.isEmpty p.phones)
                                    )
                                        && (String.contains q (String.toLower p.displayName)
                                                || List.any (\ph -> String.contains (String.filter Char.isDigit q) (String.filter Char.isDigit ph) && String.length (String.filter Char.isDigit q) >= 3) p.phones
                                           )
                                )
                            |> List.take 6

                typedNumber =
                    let
                        cleaned =
                            String.trim query
                    in
                    if String.length (String.filter Char.isDigit cleaned) >= 3 && String.all (\c -> Char.isDigit c || String.contains (String.fromChar c) "+ -()") cleaned then
                        Just cleaned

                    else
                        Nothing
            in
            div [ class "card section" ]
                [ div [ class "section-header" ]
                    [ span [ class "section-label" ]
                        [ text
                            (if signalMode then
                                "New Signal message"

                             else
                                "New message"
                            )
                        ]
                    , button [ class "link-btn", onClick CancelNewMessage ] [ text "Cancel" ]
                    ]
                , case model.shareDraft of
                    Just share ->
                        div [ class "share-draft" ]
                            [ p [ class "composer-note" ]
                                [ text
                                    (case List.length share.attachments of
                                        0 ->
                                            "Who should get this?"

                                        1 ->
                                            "Send 1 file to:"

                                        n ->
                                            "Send " ++ String.fromInt n ++ " files to:"
                                    )
                                ]
                            , viewAttachments False share.attachments
                            , if String.isEmpty (String.trim share.body) then
                                text ""

                              else
                                p [ class "share-text" ] [ text share.body ]
                            ]

                    Nothing ->
                        text ""
                , input
                    [ type_ "text"
                    , class "input"
                    , id "new-message-to"
                    , placeholder "Name or number"
                    , value query
                    , onInput SetNewMessageTo
                    , autocomplete False
                    , autofocus True
                    ]
                    []
                , div [ class "card-list" ]
                    ((case ( typedNumber, signalMode ) of
                        ( Just number, False ) ->
                            [ button
                                [ class "suggest-row"
                                , onClick (StartThreadWith (targetForAddress model.snapshot.people 0 number))
                                ]
                                [ text ("Text " ++ number) ]
                            ]

                        _ ->
                            []
                     )
                        ++ List.map
                            (\p ->
                                button
                                    [ class "suggest-row"
                                    , onClick
                                        (case ( signalMode, p.signalThread ) of
                                            ( True, Just key ) ->
                                                OpenSignalChat key

                                            _ ->
                                                StartThreadWith (PersonThread p.lookupKey)
                                        )
                                    ]
                                    [ span [ class "person-name" ] [ text p.displayName ]
                                    , span [ class "person-sub mono" ] [ text (String.join " · " p.phones) ]
                                    ]
                            )
                            matches
                    )
                ]


{-| Who a conversation is with: the person in contacts, else the chat's own name or number.
-}
conversationName : Model -> Conversation -> String
conversationName model convo =
    let
        person =
            if convo.channel == "signal" then
                signalPerson model convo.threadKey

            else if isChatChannel convo.channel then
                chatPerson model convo

            else
                personForAddress model.snapshot.people convo.address
    in
    Maybe.map .displayName person
        |> Maybe.withDefault
            (if convo.channel /= "sms" then
                convo.title

             else
                convo.address
            )


viewConversationRow : Model -> Conversation -> Html Msg
viewConversationRow model convo =
    let
        name =
            conversationName model convo

        prefix =
            if convo.status == "failed" then
                "Not sent: "

            else if convo.direction == "outgoing" then
                "You: "

            else
                ""
    in
    article
        [ class
            (if convo.unread > 0 then
                "card card-interactive convo-row unread"

             else
                "card card-interactive convo-row"
            )
        , onClick (OpenConversation convo)
        ]
        [ div [ class "person-main" ]
            [ div [ class "person-info" ]
                [ div [ class "convo-top" ]
                    [ span [ class "person-name" ] [ text name ]
                    , span [ class "convo-meta" ]
                        [ if convo.channel /= "sms" && model.channelFilter == "all" then
                            span [ class ("channel-tag channel-" ++ convo.channel) ] [ text (channelName convo.channel) ]

                          else
                            text ""
                        , span [ class "convo-time mono" ] [ text (conversationTime model.nowLocal convo.atLocal) ]
                        ]
                    ]
                , div [ class "convo-bottom" ]
                    [ span [ class "convo-snippet" ] [ text (prefix ++ String.replace "\n" " " convo.snippet) ]
                    , if convo.unread > 0 then
                        span [ class "convo-badge mono" ] [ text (String.fromInt convo.unread) ]

                      else
                        text ""
                    ]
                ]
            ]
        ]


{-| Clock time today, then Yesterday, weekday within the week, else the date.
-}
conversationTime : Int -> Int -> String
conversationTime nowLocal atLocal =
    let
        days =
            calendarDaysAgo nowLocal atLocal
    in
    if days == 0 then
        clockTime atLocal

    else if days == 1 then
        "Yesterday"

    else if days < 7 then
        String.left 3 (dayLabel nowLocal atLocal)

    else
        let
            posix =
                Time.millisToPosix atLocal
        in
        String.fromInt (Time.toDay Time.utc posix)
            ++ " "
            ++ monthShort (Time.toMonth Time.utc posix)
            ++ (if Time.toYear Time.utc posix /= Time.toYear Time.utc (Time.millisToPosix nowLocal) then
                    " " ++ String.fromInt (Time.toYear Time.utc posix)

                else
                    ""
               )


viewSettingsSheet : Model -> Html Msg
viewSettingsSheet model =
    let
        ( titleText, key, body ) =
            case model.settingsPages of
                [] ->
                    ( "Settings", "menu", viewSettingsMenu model )

                page :: _ ->
                    ( settingsPageTitle page, settingsPageTitle page, viewSettingsPage model page )
    in
    div [ class "sheet-backdrop", onClick ToggleSettings ]
        [ div
            [ class "sheet settings-sheet"
            , Html.Events.stopPropagationOn "click" (Decode.succeed ( DismissError, True ))
            ]
            [ div [ class "sheet-handle" ] []
            , div [ class "topbar-row settings-top" ]
                [ if List.isEmpty model.settingsPages then
                    text ""

                  else
                    button [ class "icon-btn settings-back", onClick SettingsBack, attribute "aria-label" "Back" ] [ text "‹" ]
                , h2 [ class "brand-title settings-title" ] [ text titleText ]
                , button [ class "btn-secondary", onClick ToggleSettings ] [ text "Done" ]
                ]

            -- Keyed by page, so nothing (an open info tip, a half-typed field) carries over.
            , Keyed.node "div" [ class "settings-body" ] [ ( key, div [ class "settings-body" ] body ) ]
            ]
        ]


settingsPageTitle : SettingsPage -> String
settingsPageTitle page =
    case page of
        AppearancePage ->
            "Appearance"

        PresetsPage ->
            "Check-in presets"

        PhonePage ->
            "Phone"

        SignalPage ->
            "Signal"

        WhatsAppPage ->
            "WhatsApp"

        MessengerPage ->
            "Messenger"

        NotificationsPage ->
            "From notifications"

        OperatorPage ->
            "Operator"

        ModelPickerPage ->
            "Model"

        UsagePage ->
            "Usage"


{-| Settings' first level: one row per page, each with where it stands.
-}
viewSettingsMenu : Model -> List (Html Msg)
viewSettingsMenu model =
    let
        perms =
            model.snapshot.permissions

        row page label value =
            button [ type_ "button", class "settings-row", onClick (OpenSettingsPage page) ]
                [ span [ class "settings-row-label" ] [ text label ]
                , span [ class "settings-row-value" ] [ text value ]
                , span [ class "settings-chevron" ] [ text "›" ]
                ]

        group label rows =
            div [ class "section" ]
                [ span [ class "section-label" ] [ text label ]
                , div [ class "settings-group" ] rows
                ]

        linkState state =
            case state of
                "linked" ->
                    "Linked"

                "linking" ->
                    "Linking…"

                "starting" ->
                    "Starting…"

                "error" ->
                    "Needs attention"

                _ ->
                    "Off"

        messengerState =
            case model.messenger.state of
                "off" ->
                    "Off"

                "error" ->
                    "Needs attention"

                "logging_in" ->
                    "Logging in…"

                "connecting" ->
                    "Connecting…"

                "starting" ->
                    "Starting…"

                _ ->
                    "On"

        phoneOn =
            List.length (List.filter identity [ perms.contacts, perms.sms, perms.calls ])

        onOff on =
            if on then
                "On"

            else
                "Off"
    in
    [ group "General"
        [ row AppearancePage
            "Appearance"
            (case model.themePref of
                "dark" ->
                    "Dark"

                "light" ->
                    "Light"

                _ ->
                    "System"
            )
        , row PresetsPage "Check-in presets" (String.fromInt (List.length model.snapshot.cadencePresets))
        ]
    , group "Channels"
        [ row PhonePage
            "Phone"
            (if phoneOn == 3 then
                "Connected"

             else
                String.fromInt phoneOn ++ " of 3"
            )
        , row SignalPage "Signal" (linkState model.signal.state)
        , row WhatsAppPage "WhatsApp" (linkState model.whatsapp.state)
        , row MessengerPage "Messenger" messengerState
        , row NotificationsPage "From notifications" (onOff perms.chats)
        ]
    , group "Operator"
        [ row OperatorPage
            "Model & key"
            (if model.operatorConfigured then
                modelShortName model model.operatorModel

             else
                "Not set up"
            )
        , row UsagePage "Usage" (formatUsd model.operatorUsage.totalCost)
        ]
    ]


viewSettingsPage : Model -> SettingsPage -> List (Html Msg)
viewSettingsPage model page =
    let
        perms =
            model.snapshot.permissions
    in
    case page of
        AppearancePage ->
            [ div [ class "chip-row" ]
                [ filterChip "System" (model.themePref == "system") (SetTheme "system")
                , filterChip "Dark" (model.themePref == "dark") (SetTheme "dark")
                , filterChip "Light" (model.themePref == "light") (SetTheme "light")
                ]
            ]

        PresetsPage ->
            [ labelWithInfo "Presets" "The cadence choices offered on each person. Removing one keeps it for people already using it."
            , if List.isEmpty model.snapshot.cadencePresets then
                text ""

              else
                div [ class "chip-row chip-row-wrap" ]
                    (List.map
                        (\days ->
                            button [ class "pill", onClick (RemovePreset days), title "Remove preset" ]
                                [ text (formatCadence days ++ " ×") ]
                        )
                        model.snapshot.cadencePresets
                    )
            , Html.form [ class "inline-form", onSubmit SubmitPreset ]
                [ input
                    [ type_ "text"
                    , class "input"
                    , placeholder "21, 3w, 6m, 1y…"
                    , value model.presetDraft
                    , onInput SetPresetDraft
                    , attribute "inputmode" "text"
                    ]
                    []
                , button
                    [ type_ "submit"
                    , class "btn-secondary"
                    , disabled (parseCadence model.presetDraft == Nothing)
                    ]
                    [ text
                        (case parseCadence model.presetDraft of
                            Just days ->
                                "Add " ++ formatCadence days

                            Nothing ->
                                "Add"
                        )
                    ]
                ]
            ]

        PhonePage ->
            [ viewPermRow "Contact book" "Reads people directly from Android Contacts. Nothing is imported or copied off the phone." perms.contacts "contacts"
            , viewPermRow "Text messages" "Reads SMS conversations, to show them and to know when you were last in touch." perms.sms "sms"
            , viewPermRow "Call log" "Reads call history and durations, to know when you were last in touch." perms.calls "calls"
            ]

        SignalPage ->
            [ viewSignalSettings model ]

        WhatsAppPage ->
            [ viewWhatsAppSettings model ]

        MessengerPage ->
            [ viewMessengerSettings model ]

        NotificationsPage ->
            [ viewChatSettings perms ]

        OperatorPage ->
            viewOperatorSettings model

        ModelPickerPage ->
            viewModelPicker model

        UsagePage ->
            viewUsage model


{-| A small "i" that shows `body` when tapped; tapping anywhere else hides it. main.js
shows the text in a bubble placed on screen (`details.info-tip`).
-}
infoTip : String -> Html msg
infoTip body =
    Html.node "details"
        [ class "info-tip" ]
        [ Html.node "summary" [ class "info-icon", attribute "aria-label" "More info" ] [ text "i" ]
        , div [ class "info-bubble" ] [ text body ]
        ]


labelWithInfo : String -> String -> Html msg
labelWithInfo label body =
    div [ class "label-with-info" ] [ span [ class "section-label" ] [ text label ], infoTip body ]


{-| A settings card: a title with its info tip, a short status line, and an action.
-}
settingsCard : String -> String -> String -> Html Msg -> Html Msg
settingsCard titleText sub info action =
    div [ class "card person-row" ]
        [ div [ class "person-info" ]
            [ div [ class "name-with-info" ]
                [ span [ class "person-name" ] [ text titleText ]
                , if String.isEmpty info then
                    text ""

                  else
                    infoTip info
                ]
            , if String.isEmpty sub then
                text ""

              else
                div [ class "person-sub wrap" ] [ text sub ]
            ]
        , action
        ]


{-| The operator's model: an OpenRouter API key (kept on the phone, never shown again),
which model to ask, and what it has cost.
-}
viewOperatorSettings : Model -> List (Html Msg)
viewOperatorSettings model =
    let
        current =
            findModel model model.operatorModel
    in
    [ labelWithInfo "Model"
        "The operator (its own tab) logs, looks up and reminds from what you write. It asks a model through OpenRouter with your own API key. What you write to it and what it looks up (names, tags, dates, counts, your logged notes) is sent there; the text of your messages is not."
    , button [ type_ "button", class "card settings-pick", onClick (OpenSettingsPage ModelPickerPage) ]
        [ div [ class "person-info" ]
            [ div [ class "person-name" ] [ text (modelShortName model model.operatorModel) ]
            , div [ class "person-sub mono" ] [ text model.operatorModel ]
            , case current of
                Just info ->
                    div [ class "model-price" ] [ text (priceLine info) ]

                Nothing ->
                    text ""
            ]
        , span [ class "settings-chevron" ] [ text "›" ]
        ]
    , labelWithInfo "OpenRouter API key" "Create one at openrouter.ai/keys. It's kept in Relay's database on this phone and never shown again."
    , Html.form [ class "operator-settings", onSubmit SaveOperatorSettings ]
        [ input
            [ type_ "password"
            , class "input"
            , placeholder
                (if model.operatorConfigured then
                    "Saved · paste a new one to replace it"

                 else
                    "sk-or-…"
                )
            , value model.operatorKeyDraft
            , onInput SetOperatorKeyDraft
            , attribute "autocomplete" "off"
            ]
            []
        , div [ class "chip-row" ]
            [ button [ type_ "submit", class "btn-primary", disabled (String.isEmpty (String.trim model.operatorKeyDraft)) ] [ text "Save key" ]
            , if model.operatorConfigured then
                button [ type_ "button", class "btn-secondary", onClick RemoveOperatorKey ] [ text "Remove key" ]

              else
                text ""
            ]
        ]
    , button [ type_ "button", class "settings-row settings-row-single", onClick (OpenSettingsPage UsagePage) ]
        [ span [ class "settings-row-label" ] [ text "Spent so far" ]
        , span [ class "settings-row-value mono" ] [ text (formatUsd model.operatorUsage.totalCost) ]
        , span [ class "settings-chevron" ] [ text "›" ]
        ]
    ]


{-| OpenRouter's models that can use tools, with their prices; tapping one picks it.
-}
viewModelPicker : Model -> List (Html Msg)
viewModelPicker model =
    let
        query =
            String.toLower (String.trim model.modelSearch)

        matches info =
            String.isEmpty query
                || String.contains query (String.toLower info.id)
                || String.contains query (String.toLower info.name)

        modelRow info =
            button
                [ type_ "button"
                , classList [ ( "model-row", True ), ( "current", info.id == model.operatorModel ) ]
                , onClick (PickOperatorModel info.id)
                ]
                [ div [ class "person-info" ]
                    [ div [ class "person-name" ] [ text (displayName info) ]
                    , div [ class "person-sub mono" ] [ text info.id ]
                    ]
                , div [ class "model-row-price" ]
                    [ span [ class "mono" ] [ text (pricePair info) ]
                    , if info.id == model.operatorModel then
                        span [ class "pill pill-ok" ] [ text "In use" ]

                      else
                        text ""
                    ]
                ]

        grouped list =
            List.foldl
                (\info ( acc, last ) ->
                    let
                        provider =
                            providerOf info.id
                    in
                    if Just provider == last then
                        ( modelRow info :: acc, last )

                    else
                        ( modelRow info :: div [ class "model-provider" ] [ text provider ] :: acc, Just provider )
                )
                ( [], Nothing )
                list
                |> Tuple.first
                |> List.reverse

        custom =
            String.trim model.modelSearch

        useCustom known =
            if String.contains "/" custom && not (List.any (\m -> m.id == custom) known) then
                button [ type_ "button", class "btn-secondary", onClick (PickOperatorModel custom) ]
                    [ text ("Use “" ++ custom ++ "”") ]

            else
                text ""
    in
    [ labelWithInfo "Price in / out per million tokens"
        "OpenRouter's prices in US dollars: in is what Relay sends (your line, the conversation so far and what the tools found), out is what the model writes. One question usually takes a few steps of a few thousand tokens each. Only models that can use tools are listed: the operator needs them."
    , input
        [ type_ "search"
        , class "input"
        , placeholder "Search models or type an id (provider/model)"
        , value model.modelSearch
        , onInput SetModelSearch
        , attribute "autocapitalize" "off"
        , attribute "autocomplete" "off"
        , attribute "spellcheck" "false"
        ]
        []
    ]
        ++ (case model.operatorModels of
                ModelsLoaded list ->
                    let
                        shown =
                            List.filter matches list
                    in
                    [ useCustom list
                    , if List.isEmpty shown then
                        div [ class "empty-card" ] [ p [] [ text "No model matches." ] ]

                      else
                        div [ class "model-list" ] (grouped shown)
                    ]

                ModelsFailed message ->
                    [ p [ class "search-note wrap" ] [ text message ]
                    , div [ class "chip-row" ]
                        [ button [ type_ "button", class "btn-secondary", onClick LoadOperatorModels ] [ text "Try again" ]
                        , useCustom []
                        ]
                    ]

                _ ->
                    [ div [ class "empty-card" ] [ p [] [ text "Loading OpenRouter's models…" ] ] ]
           )


{-| What the operator has cost, from what OpenRouter reported for each request.
-}
viewUsage : Model -> List (Html Msg)
viewUsage model =
    let
        usage =
            model.operatorUsage

        stat label value =
            div [ class "usage-stat" ]
                [ span [ class "usage-stat-value mono" ] [ text value ]
                , span [ class "usage-stat-label" ] [ text label ]
                ]
    in
    [ div [ class "card usage-hero" ]
        [ span [ class "usage-total mono" ] [ text (formatUsd usage.totalCost) ]
        , div [ class "name-with-info" ]
            [ span [ class "person-sub" ]
                [ text
                    (case usage.since of
                        Just since ->
                            "Spent on the operator since " ++ longDate (isoDate (since // dayMs))

                        Nothing ->
                            "Spent on the operator"
                    )
                ]
            , infoTip "The cost of every request the operator made, as OpenRouter reported it, in US dollars. Your OpenRouter account lists the same charges under Activity."
            ]
        ]
    , div [ class "usage-grid" ]
        [ stat "Last 30 days" (formatUsd usage.recentCost)
        , stat "Requests" (String.fromInt usage.requests)
        , stat "Tokens in" (formatTokens usage.promptTokens)
        , stat "Tokens out" (formatTokens usage.completionTokens)
        ]
    , if List.isEmpty usage.byModel then
        text ""

      else
        div [ class "section" ]
            [ span [ class "section-label" ] [ text "By model" ]
            , div [ class "settings-group" ]
                (List.map
                    (\m ->
                        div [ class "settings-row static" ]
                            [ span [ class "settings-row-label" ]
                                [ text (modelShortName model m.model)
                                , span [ class "usage-requests" ] [ text (" · " ++ String.fromInt m.requests) ]
                                ]
                            , span [ class "settings-row-value mono" ] [ text (formatUsd m.cost) ]
                            ]
                    )
                    usage.byModel
                )
            ]
    , if usage.requests == 0 then
        text ""

      else if model.confirmUsageReset then
        div [ class "card section" ]
            [ p [ class "person-sub wrap" ] [ text "Start counting from zero? OpenRouter keeps its own record." ]
            , div [ class "topbar-row" ]
                [ button [ class "link-btn", onClick (SetConfirmUsageReset False) ] [ text "Keep" ]
                , button [ class "btn-primary", onClick ResetUsage ] [ text "Reset" ]
                ]
            ]

      else
        button [ class "link-btn", onClick (SetConfirmUsageReset True) ] [ text "Reset count" ]
    ]


findModel : Model -> String -> Maybe ModelInfo
findModel model id =
    case model.operatorModels of
        ModelsLoaded list ->
            List.filter (\m -> m.id == id) list |> List.head

        _ ->
            Nothing


{-| "Claude Opus 5.5" for anthropic/claude-opus-5.5: OpenRouter's name without the
provider, or the id's last part while the list isn't loaded.
-}
modelShortName : Model -> String -> String
modelShortName model id =
    case findModel model id of
        Just info ->
            displayName info

        Nothing ->
            String.split "/" id |> List.reverse |> List.head |> Maybe.withDefault id


displayName : ModelInfo -> String
displayName info =
    case String.indexes ": " info.name of
        i :: _ ->
            String.dropLeft (i + 2) info.name

        [] ->
            info.name


providerOf : String -> String
providerOf id =
    String.split "/" id |> List.head |> Maybe.withDefault id


{-| "$3 in · $15 out per M tokens"
-}
priceLine : ModelInfo -> String
priceLine info =
    if info.inputPrice == 0 && info.outputPrice == 0 then
        "Free"

    else
        formatPrice info.inputPrice ++ " in · " ++ formatPrice info.outputPrice ++ " out per M tokens"


{-| "$3 / $15": in and out per million tokens.
-}
pricePair : ModelInfo -> String
pricePair info =
    if info.inputPrice == 0 && info.outputPrice == 0 then
        "Free"

    else
        formatPrice info.inputPrice ++ " / " ++ formatPrice info.outputPrice


{-| "$5", "$2.50", "$0.30", "$0.075".
-}
formatPrice : Float -> String
formatPrice p =
    let
        cents =
            fixed 2 p
    in
    if String.endsWith ".00" cents && p >= 1 then
        "$" ++ String.dropRight 3 cents

    else if abs (toFloat (round (p * 100)) / 100 - p) > 1.0e-9 then
        -- Finer than a cent.
        "$" ++ trimZeros (fixed 4 p)

    else
        "$" ++ cents


{-| Dollars: cents, or a fraction of a cent while it's that small.
-}
formatUsd : Float -> String
formatUsd x =
    if x > 0 && x < 0.01 then
        "$" ++ fixed 4 x

    else
        "$" ++ fixed 2 x


formatTokens : Int -> String
formatTokens n =
    if n < 1000 then
        String.fromInt n

    else if n < 1000000 then
        trimZeros (fixed 1 (toFloat n / 1000)) ++ "k"

    else
        trimZeros (fixed 2 (toFloat n / 1000000)) ++ "M"


{-| `x` with `decimals` digits after the point.
-}
fixed : Int -> Float -> String
fixed decimals x =
    let
        scale =
            10 ^ decimals

        scaled =
            round (abs x * toFloat scale)

        whole =
            String.fromInt (scaled // scale)

        frac =
            String.padLeft decimals '0' (String.fromInt (modBy scale scaled))
    in
    (if x < 0 && scaled > 0 then
        "-"

     else
        ""
    )
        ++ (if decimals == 0 then
                whole

            else
                whole ++ "." ++ frac
           )


trimZeros : String -> String
trimZeros s =
    if String.contains "." s then
        let
            trimmed =
                dropTrailing '0' s
        in
        if String.endsWith "." trimmed then
            String.dropRight 1 trimmed

        else
            trimmed

    else
        s


dropTrailing : Char -> String -> String
dropTrailing c s =
    if String.endsWith (String.fromChar c) s then
        dropTrailing c (String.dropRight 1 s)

    else
        s


{-| "14 Dec 2026" for "2026-12-14".
-}
longDate : String -> String
longDate iso =
    shortDate iso ++ " " ++ String.left 4 iso



{-| How a person was last in touch, as a name: "SMS", "WhatsApp", "call"…
-}
touchChannelLabel : String -> String
touchChannelLabel channel =
    case channel of
        "sms" ->
            "SMS"

        "signal" ->
            "Signal"

        "whatsapp" ->
            "WhatsApp"

        "messenger" ->
            "Messenger"

        -- Logged by hand: the note says how.
        "logged" ->
            ""

        "note" ->
            ""

        other ->
            other


{-| WhatsApp and Messenger, read from their notifications (an experiment): what Relay
sees, and Android's notification access to turn it on.
-}
viewChatSettings : Permissions -> Html Msg
viewChatSettings perms =
    div [ class "section", id "chat-settings" ]
        [ settingsCard "WhatsApp & Messenger"
            (if perms.chats then
                "On · new messages show in Messages"

             else
                "Off"
            )
            "Relay can read WhatsApp and Messenger messages from their notifications: only those two apps, and only what their notifications show. Only messages that arrive from now on, while their notifications are on and not muted. Your own messages, and chats read in the app before the notification shows, are missed. Pictures show as \"Photo\". You can answer from Relay while a chat's notification is showing. For all of WhatsApp, both sides and history, link WhatsApp instead."
            (if perms.chats then
                span [ class "pill pill-ok" ] [ text "On" ]

             else
                button [ class "btn-primary", onClick OpenChatAccess ] [ text "Turn on" ]
            )
        , if perms.chats then
            button [ class "link-btn", onClick OpenChatAccess ] [ text "Notification access settings" ]

          else
            div [ class "topbar-row" ]
                [ div [ class "name-with-info" ]
                    [ span [ class "person-sub" ] [ text "Greyed out by Android?" ]
                    , infoTip "If Android greys out Relay and says it's a restricted setting: open Relay's App info, tap ⋮ (top right) → Allow restricted settings, then come back and turn it on."
                    ]
                , button [ class "link-btn", onClick OpenAppInfo ] [ text "Open App info" ]
                ]
        ]


{-| WhatsApp as a linked device: Relay logs every message, yours and theirs, and its
history. Linked by a pairing code typed into WhatsApp on this phone.
-}
viewWhatsAppSettings : Model -> Html Msg
viewWhatsAppSettings model =
    let
        status =
            model.whatsapp

        errorNote =
            case status.error of
                Just message ->
                    p [ class "search-note wrap" ] [ text message ]

                Nothing ->
                    text ""

        history =
            if status.historyChats > 0 then
                " · history: " ++ String.fromInt status.historyChats ++ " chats"

            else
                ""
    in
    div [ class "section", id "whatsapp-settings" ]
        [ case status.state of
            "linked" ->
                div [ class "section signal-card" ]
                    [ settingsCard "WhatsApp"
                        ("Linked to "
                            ++ Maybe.withDefault "your account" status.phone
                            ++ (if status.connected && status.synced then
                                    " · up to date"

                                else if status.connected then
                                    " · catching up…"

                                else
                                    " · offline, retrying"
                               )
                            ++ history
                        )
                        "Relay logs every WhatsApp message, yours and theirs, while it runs, and catches up when you open it. It only reads: answer in WhatsApp."
                        (span [ class "pill pill-ok" ] [ text "Linked" ])
                    , errorNote
                    , if model.confirmWhatsAppUnlink then
                        div [ class "card section" ]
                            [ p [ class "person-sub wrap" ]
                                [ text "Unlink Relay from WhatsApp? Relay removes itself from your linked devices and forgets the WhatsApp messages it logged. Your phone keeps everything." ]
                            , div [ class "topbar-row" ]
                                [ button [ class "link-btn", onClick (SetConfirmWhatsAppUnlink False) ] [ text "Keep" ]
                                , button [ class "btn-primary", onClick WhatsAppUnlink ] [ text "Unlink" ]
                                ]
                            ]

                      else
                        button [ class "link-btn", onClick (SetConfirmWhatsAppUnlink True) ] [ text "Unlink WhatsApp" ]
                    ]

            "linking" ->
                div [ class "card section signal-card" ]
                    (case status.pairCode of
                        Just code ->
                            [ div [ class "name-with-info" ]
                                [ p [ class "banner-warn-title" ] [ text "Enter this code in WhatsApp" ]
                                , infoTip "In WhatsApp: ⋮ (or Settings) → Linked devices → Link a device → Link with phone number instead, then type this code. WhatsApp may also show a notification asking you to enter it. Relay stays awake while you do (see the notification). Once linked, WhatsApp sends your history in batches: keep Relay open for a few minutes."
                                ]
                            , p [ class "whatsapp-code" ] [ text (formatPairCode code) ]
                            , div [ class "topbar-row" ]
                                [ button [ class "link-btn", onClick WhatsAppCancelLink ] [ text "Cancel" ]
                                , div [ class "chip-row" ]
                                    [ button [ class "btn-secondary", onClick WhatsAppLink ] [ text "New code" ]
                                    , button [ class "btn-primary", onClick CopyWhatsAppCode ] [ text "Copy code" ]
                                    ]
                                ]
                            ]

                        Nothing ->
                            [ p [ class "person-sub" ] [ text "Asking WhatsApp for a code…" ]
                            , button [ class "link-btn", onClick WhatsAppCancelLink ] [ text "Cancel" ]
                            ]
                    )

            "starting" ->
                settingsCard "WhatsApp" "Starting…" "" (text "")

            _ ->
                div [ class "section" ]
                    [ settingsCard "WhatsApp"
                        "Not linked"
                        "Log every WhatsApp message, yours and theirs, with your history, and count chats as touches. Relay links as a device of your phone, like WhatsApp Web, and only reads. It uses an unofficial client library, which WhatsApp's terms don't allow: WhatsApp could block the account from linked devices."
                        (text "")
                    , Html.form [ class "composer", onSubmit WhatsAppLink ]
                        [ input
                            [ class "composer-input"
                            , type_ "tel"
                            , placeholder "Your number, e.g. +45 12 34 56 78"
                            , value model.whatsappPhone
                            , onInput SetWhatsAppPhone
                            ]
                            []
                        , button
                            [ type_ "submit"
                            , class "btn-primary"
                            , disabled (String.length (String.filter Char.isDigit model.whatsappPhone) < 8)
                            ]
                            [ text
                                (if status.state == "error" then
                                    "Try again"

                                 else
                                    "Link"
                                )
                            ]
                        ]
                    , errorNote
                    ]
        ]


{-| Messenger through the user's Facebook session: Relay logs every message, yours and
theirs. Logged in on Facebook's own page (Android) or with pasted cookies (desktop).
-}
viewMessengerSettings : Model -> Html Msg
viewMessengerSettings model =
    let
        status =
            model.messenger

        errorNote =
            case status.error of
                Just message ->
                    p [ class "search-note wrap" ] [ text message ]

                Nothing ->
                    text ""

        copyLog =
            button [ class "link-btn", onClick MessengerCopyLog ] [ text "Copy connection log" ]

        counts =
            if status.messages > 0 then
                " · " ++ String.fromInt status.messages ++ " messages in " ++ String.fromInt status.threads ++ " chats"

            else
                ""

        encrypted =
            case status.encrypted of
                "connected" ->
                    " · encrypted chats on"

                "connecting" ->
                    " · connecting encrypted chats…"

                "error" ->
                    " · encrypted chats failed"

                _ ->
                    ""
    in
    div [ class "section", id "messenger-settings" ]
        [ case status.state of
            "logging_in" ->
                settingsCard "Messenger" "Waiting for you to log in to Facebook…" "" (text "")

            "connecting" ->
                div [ class "section signal-card" ]
                    [ settingsCard "Messenger" "Connecting to Facebook…" "" (text "")
                    , errorNote
                    , copyLog
                    ]

            "starting" ->
                settingsCard "Messenger" "Starting…" "" (text "")

            "off" ->
                viewMessengerLogin model status errorNote

            "error" ->
                div []
                    [ viewMessengerLogin model status errorNote
                    , copyLog
                    ]

            _ ->
                div [ class "section signal-card" ]
                    [ settingsCard "Messenger"
                        ("Logged in"
                            ++ (case status.name of
                                    Just name ->
                                        " as " ++ name

                                    Nothing ->
                                        ""
                               )
                            ++ (if status.connected then
                                    " · live"

                                else
                                    " · offline, retrying"
                               )
                            ++ encrypted
                            ++ counts
                        )
                        "Relay logs every Messenger message, yours and theirs, while it runs. It only reads: answer in Messenger. For encrypted chats Relay joins your account as one more Messenger device (Messenger may say a new device logged in). It gets encrypted messages from then on; earlier ones stay in Messenger. Logging out removes the device."
                        (span [ class "pill pill-ok" ] [ text "On" ])
                    , errorNote
                    , copyLog
                    , if model.confirmMessengerLogout then
                        div [ class "card section" ]
                            [ p [ class "person-sub wrap" ]
                                [ text "Log Relay out of Facebook? Relay ends its session, removes its encrypted-chat device and forgets the Messenger messages it logged. Messenger keeps everything." ]
                            , div [ class "topbar-row" ]
                                [ button [ class "link-btn", onClick (SetConfirmMessengerLogout False) ] [ text "Keep" ]
                                , button [ class "btn-primary", onClick MessengerLogout ] [ text "Log out" ]
                                ]
                            ]

                      else
                        button [ class "link-btn", onClick (SetConfirmMessengerLogout True) ] [ text "Log out of Messenger" ]
                    ]
        ]


viewMessengerLogin : Model -> MessengerStatus -> Html Msg -> Html Msg
viewMessengerLogin model status errorNote =
    div [ class "section" ]
        [ settingsCard "Messenger"
            "Not logged in"
            "Log every Messenger message, yours and theirs, and count chats as touches. You log in on Facebook's own page; Relay keeps the session and reads Messenger with it, like Messenger in a browser, and only reads. It's an unofficial client, which Facebook's terms don't allow: Facebook could ask you to confirm the login, or restrict the account."
            (text "")
        , div [ class "topbar-row" ]
            [ button [ class "link-btn", onClick (SetMessengerPaste (not model.messengerPaste)) ] [ text "Paste cookies instead" ]
            , button [ class "btn-primary", onClick MessengerLogin ]
                [ text
                    (if status.state == "error" then
                        "Log in again"

                     else
                        "Log in with Facebook"
                    )
                ]
            ]
        , if model.messengerPaste then
            Html.form [ class "composer", onSubmit MessengerLoginCookies ]
                [ input
                    [ class "composer-input"
                    , type_ "text"
                    , placeholder "c_user=…; xs=…; datr=… (from facebook.com)"
                    , value model.messengerCookies
                    , onInput SetMessengerCookies
                    ]
                    []
                , button
                    [ type_ "submit"
                    , class "btn-primary"
                    , disabled (not (String.contains "c_user=" model.messengerCookies && String.contains "xs=" model.messengerCookies))
                    ]
                    [ text "Use" ]
                ]

          else
            text ""
        , errorNote
        ]


{-| A pairing code as WhatsApp shows it: "ABCD-EFGH".
-}
formatPairCode : String -> String
formatPairCode code =
    if String.length code == 8 then
        String.left 4 code ++ "-" ++ String.dropLeft 4 code

    else
        code


signalShareText : String
signalShareText =
    "Scan this with Signal on your phone: Settings → Linked devices → Link a new device. It links Relay to your Signal account."


viewSignalSettings : Model -> Html Msg
viewSignalSettings model =
    let
        status =
            model.signal

        errorNote =
            case status.error of
                Just message ->
                    p [ class "search-note wrap" ] [ text message ]

                Nothing ->
                    text ""
    in
    div [ class "section", id "signal-settings" ]
        [ case status.state of
            "linked" ->
                div [ class "section signal-card" ]
                    [ settingsCard "Signal"
                        ("Linked to "
                            ++ Maybe.withDefault "your account" status.phone
                            ++ (if status.connected && status.synced then
                                    " · up to date"

                                else if status.connected then
                                    " · catching up…"

                                else
                                    " · offline, retrying"
                               )
                        )
                        "Your Signal chats show in Messages and count as touches; tapping one opens it in Signal. Relay only receives messages while it runs, and catches up when you open it."
                        (span [ class "pill pill-ok" ] [ text "Linked" ])
                    , errorNote
                    , if model.confirmUnlink then
                        div [ class "card section" ]
                            [ p [ class "person-sub wrap" ]
                                [ text "Unlink Relay from Signal? Relay removes itself from your linked devices and forgets its Signal messages. Your phone keeps everything." ]
                            , div [ class "topbar-row" ]
                                [ button [ class "link-btn", onClick (SetConfirmUnlink False) ] [ text "Keep" ]
                                , button [ class "btn-primary", onClick SignalUnlink ] [ text "Unlink" ]
                                ]
                            ]

                      else
                        button [ class "link-btn", onClick (SetConfirmUnlink True) ] [ text "Unlink Signal" ]
                    ]

            "linking" ->
                div [ class "card section signal-card" ]
                    (case status.linkQr of
                        Just qr ->
                            [ div [ class "name-with-info" ]
                                [ p [ class "banner-warn-title" ] [ text "Scan with Signal on another screen" ]
                                , infoTip "In Signal: Settings → Linked devices → Link a new device. Signal scans with the camera, so show this code on another screen: share it to your computer or a tablet and scan it there. When Signal asks about transferring history, choose not to: Relay can't import it yet, and only sees messages from now on. Relay stays awake while you scan. Each code works for about 90 seconds, then a new one appears here: share it and scan right away."
                                ]
                            , img [ class "signal-qr", src qr, alt "Signal link code" ] []
                            , div [ class "topbar-row" ]
                                [ button [ class "link-btn", onClick SignalCancelLink ] [ text "Cancel" ]
                                , div [ class "chip-row" ]
                                    [ button [ class "btn-secondary", onClick CopySignalLink ] [ text "Copy link" ]
                                    , button [ class "btn-primary", onClick ShareSignalCode ] [ text "Share code" ]
                                    ]
                                ]
                            ]

                        Nothing ->
                            [ p [ class "person-sub" ] [ text "Asking Signal for a link code…" ]
                            , button [ class "link-btn", onClick SignalCancelLink ] [ text "Cancel" ]
                            ]
                    )

            "starting" ->
                settingsCard "Signal" "Starting…" "" (text "")

            _ ->
                div [ class "section" ]
                    [ settingsCard "Signal"
                        "Not linked"
                        "See your Signal chats in Messages and count them as touches; tapping one opens it in Signal. Relay links as a device of your phone, like Signal Desktop, using an unofficial client library."
                        (button [ class "btn-primary", onClick SignalLink ]
                            [ text
                                (if status.state == "error" then
                                    "Try again"

                                 else
                                    "Link"
                                )
                            ]
                        )
                    , errorNote
                    ]
        ]


viewPermRow : String -> String -> Bool -> String -> Html Msg
viewPermRow titleText info granted kind =
    settingsCard titleText
        ""
        info
        (if granted then
            span [ class "pill pill-ok" ] [ text "Connected" ]

         else
            button [ class "btn-primary", onClick (RequestPermission kind) ] [ text "Connect" ]
        )


-- HELPERS


filterChip : String -> Bool -> Msg -> Html Msg
filterChip labelText active msg =
    button
        [ class
            (if active then
                "chip active"

             else
                "chip"
            )
        , onClick msg
        ]
        [ text labelText ]


cadenceChip : String -> Bool -> Msg -> Html Msg
cadenceChip =
    filterChip


{-| Presets plus the person's own cadence when it is no longer a preset, ascending.
-}
cadenceChoices : List Int -> Maybe Int -> List Int
cadenceChoices presets current =
    case current of
        Just days ->
            if List.member days presets then
                presets

            else
                List.sort (days :: presets)

        Nothing ->
            presets


formatCadence : Int -> String
formatCadence days =
    String.fromInt days ++ "d"


{-| Reads a cadence typed as days ("21"), or with a unit: d, w, m (30 days), y (365 days).
-}
parseCadence : String -> Maybe Int
parseCadence raw =
    let
        cleaned =
            String.toLower (String.replace " " "" raw)

        withUnit multiplier numberPart =
            String.toInt numberPart |> Maybe.map ((*) multiplier)

        days =
            if String.endsWith "d" cleaned then
                withUnit 1 (String.dropRight 1 cleaned)

            else if String.endsWith "w" cleaned then
                withUnit 7 (String.dropRight 1 cleaned)

            else if String.endsWith "m" cleaned then
                withUnit 30 (String.dropRight 1 cleaned)

            else if String.endsWith "y" cleaned then
                withUnit 365 (String.dropRight 1 cleaned)

            else
                String.toInt cleaned
    in
    days |> Maybe.andThen (\d -> if d >= 1 && d <= 3650 then Just d else Nothing)


addTagCmd : String -> String -> Cmd msg
addTagCmd key tagName =
    Ports.addTag
        (Encode.object
            [ ( "lookupKey", Encode.string key )
            , ( "tag", Encode.string tagName )
            ]
        )


{-| Existing tags the person doesn't have yet that match what is typed: those starting
with it first, then those containing it. With nothing typed, offers existing tags.
-}
tagSuggestions : String -> List String -> List String -> List String
tagSuggestions typed allTags personTags =
    let
        query =
            String.toLower (String.trim typed)

        available =
            List.filter (\t -> not (List.member t personTags)) allTags

        ( starting, others ) =
            List.partition (\t -> String.startsWith query (String.toLower t)) available
    in
    if String.isEmpty query then
        List.take 8 available

    else
        List.take 8 (starting ++ List.filter (\t -> String.contains query (String.toLower t)) others)


{-| Uses an existing tag's spelling when the typed text matches it ignoring case.
-}
canonicalTag : List String -> String -> String
canonicalTag allTags typed =
    allTags
        |> List.filter (\t -> String.toLower t == String.toLower typed)
        |> List.head
        |> Maybe.withDefault typed


matchesPeopleFilter : PeopleFilter -> Person -> Bool
matchesPeopleFilter filter p =
    case filter of
        FilterAll ->
            True

        FilterCheckins ->
            p.checkinDays /= Nothing

        FilterTag t ->
            List.member t p.tags


findPerson : String -> List Person -> Maybe Person
findPerson key list =
    List.head (List.filter (\p -> p.lookupKey == key) list)


formatDaysAgo : Int -> String
formatDaysAgo days =
    if days <= 0 then
        "today"

    else if days == 1 then
        "yesterday"

    else
        String.fromInt days ++ "d ago"


{-| Minutes or hours ago within today; calendar days before that.
-}
formatRelativeLocal : Int -> Int -> String
formatRelativeLocal nowLocal atLocal =
    let
        diffMin =
            Basics.max 0 ((nowLocal - atLocal) // 60000)
    in
    if calendarDaysAgo nowLocal atLocal > 0 then
        formatDaysAgo (calendarDaysAgo nowLocal atLocal)

    else if diffMin >= 60 then
        String.fromInt (diffMin // 60) ++ "h ago"

    else if diffMin > 0 then
        String.fromInt diffMin ++ "m ago"

    else
        "just now"


formatDuration : Int -> String
formatDuration secs =
    let
        m =
            secs // 60

        s =
            modBy 60 secs
    in
    if m > 0 then
        String.fromInt m ++ "m " ++ String.fromInt s ++ "s"

    else
        String.fromInt s ++ "s"
