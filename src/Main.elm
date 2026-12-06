module Main exposing (main)

import Browser
import Html exposing (..)
import Html.Attributes exposing (..)
import Html.Events exposing (onClick, onInput, onSubmit)
import Json.Decode as Decode exposing (Decoder)
import Json.Encode as Encode
import Ports


main : Program Flags Model Msg
main =
    Browser.element
        { init = init
        , update = update
        , subscriptions = subscriptions
        , view = view
        }



-- TYPES


type alias Flags =
    { themePref : String
    , nowMs : Int
    }


type Tab
    = MonitorTab
    | PeopleTab


type PeopleFilter
    = FilterAll
    | FilterCheckins
    | FilterStarred
    | FilterTag String


type alias Permissions =
    { contacts : Bool
    , sms : Bool
    , calls : Bool
    }


type alias Person =
    { lookupKey : String
    , displayName : String
    , company : String
    , jobTitle : String
    , phones : List String
    , emails : List String
    , deviceNote : String
    , personalNote : String
    , starred : Bool
    , checkinDays : Maybe Int
    , lastTouchAt : Maybe Int
    , lastTouchChannel : String
    , daysSinceTouch : Maybe Int
    , checkinDue : Bool
    , tags : List String
    }


type alias Reminder =
    { id : Int
    , lookupKey : Maybe String
    , personName : String
    , title : String
    , dueAt : String
    , completed : Bool
    }


type alias Snapshot =
    { permissions : Permissions
    , people : List Person
    , tags : List String
    , reminders : List Reminder
    }


type alias TimelineEvent =
    { id : String
    , channel : String
    , kind : String
    , direction : String
    , at : Int
    , body : String
    , durationSeconds : Int
    }


type alias Model =
    { tab : Tab
    , selectedPersonKey : Maybe String
    , peopleFilter : PeopleFilter
    , search : String
    , themePref : String
    , nowMs : Int
    , showSettings : Bool
    , loading : Bool
    , error : Maybe String
    , snapshot : Snapshot
    , timeline : List TimelineEvent
    , timelineLoading : Bool
    , noteDraft : String
    , noteDirty : Bool
    , newTag : String
    , showLogForm : Bool
    , logKind : String
    , logBody : String
    , reminderTitle : String
    , reminderDue : String
    }


emptySnapshot : Snapshot
emptySnapshot =
    { permissions = { contacts = False, sms = False, calls = False }
    , people = []
    , tags = []
    , reminders = []
    }


init : Flags -> ( Model, Cmd Msg )
init flags =
    ( { tab = MonitorTab
      , selectedPersonKey = Nothing
      , peopleFilter = FilterAll
      , search = ""
      , themePref = flags.themePref
      , nowMs = flags.nowMs
      , showSettings = False
      , loading = True
      , error = Nothing
      , snapshot = emptySnapshot
      , timeline = []
      , timelineLoading = False
      , noteDraft = ""
      , noteDirty = False
      , newTag = ""
      , showLogForm = False
      , logKind = "meeting"
      , logBody = ""
      , reminderTitle = ""
      , reminderDue = ""
      }
    , Ports.syncAndLoad ()
    )



-- DECODERS


permissionsDecoder : Decoder Permissions
permissionsDecoder =
    Decode.map3 Permissions
        (Decode.field "contacts" Decode.bool)
        (Decode.field "sms" Decode.bool)
        (Decode.field "calls" Decode.bool)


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
        |> andMap (Decode.field "personal_note" Decode.string)
        |> andMap (Decode.field "starred" Decode.bool)
        |> andMap (Decode.field "checkin_days" (Decode.nullable Decode.int))
        |> andMap (Decode.field "last_touch_at" (Decode.nullable Decode.int))
        |> andMap (Decode.field "last_touch_channel" Decode.string)
        |> andMap (Decode.field "days_since_touch" (Decode.nullable Decode.int))
        |> andMap (Decode.field "checkin_due" Decode.bool)
        |> andMap (Decode.field "tags" (Decode.list Decode.string))


reminderDecoder : Decoder Reminder
reminderDecoder =
    Decode.map6 Reminder
        (Decode.field "id" Decode.int)
        (Decode.field "lookup_key" (Decode.nullable Decode.string))
        (Decode.field "person_name" Decode.string)
        (Decode.field "title" Decode.string)
        (Decode.field "due_at" Decode.string)
        (Decode.field "completed" Decode.bool)


snapshotDecoder : Decoder Snapshot
snapshotDecoder =
    Decode.map4 Snapshot
        (Decode.field "permissions" permissionsDecoder)
        (Decode.field "people" (Decode.list personDecoder))
        (Decode.field "tags" (Decode.list Decode.string))
        (Decode.field "reminders" (Decode.list reminderDecoder))


timelineEventDecoder : Decoder TimelineEvent
timelineEventDecoder =
    Decode.map7 TimelineEvent
        (Decode.field "id" Decode.string)
        (Decode.field "channel" Decode.string)
        (Decode.field "kind" Decode.string)
        (Decode.field "direction" Decode.string)
        (Decode.field "at" Decode.int)
        (Decode.field "body" Decode.string)
        (Decode.field "duration_seconds" Decode.int)


timelinePayloadDecoder : Decoder ( String, List TimelineEvent )
timelinePayloadDecoder =
    Decode.map2 Tuple.pair
        (Decode.field "lookupKey" Decode.string)
        (Decode.field "events" (Decode.list timelineEventDecoder))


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
    | ToggleSettings
    | SetTheme String
    | SyncNow
    | RequestPermission String
    | ReceivedSnapshot Encode.Value
    | ReceivedTimeline Encode.Value
    | ReceivedError String
    | DismissError
    | ToggleStar String
    | SetCheckin String (Maybe Int)
    | SetNoteDraft String
    | SaveNote String
    | SetNewTag String
    | SubmitTag String
    | RemoveTag String String
    | ToggleLogForm
    | SetLogKind String
    | SetLogBody String
    | SubmitLog String
    | SetReminderTitle String
    | SetReminderDue String
    | SubmitReminder (Maybe String)
    | ToggleReminder Int
    | OpenNativeContact String
    | OpenNativeSms String
    | OpenNativeDialer String
    | OpenNativeEmail String


update : Msg -> Model -> ( Model, Cmd Msg )
update msg model =
    case msg of
        SelectTab tab ->
            ( { model | tab = tab, selectedPersonKey = Nothing }, Cmd.none )

        SetPeopleFilter f ->
            ( { model | peopleFilter = f }, Cmd.none )

        SetSearch q ->
            ( { model | search = q }, Cmd.none )

        OpenPerson key ->
            let
                note =
                    findPerson key model.snapshot.people
                        |> Maybe.map .personalNote
                        |> Maybe.withDefault ""
            in
            ( { model
                | selectedPersonKey = Just key
                , timeline = []
                , timelineLoading = True
                , noteDraft = note
                , noteDirty = False
                , showLogForm = False
                , logBody = ""
                , newTag = ""
                , reminderTitle = ""
                , reminderDue = ""
              }
            , Ports.loadTimeline key
            )

        ClosePerson ->
            ( { model | selectedPersonKey = Nothing, timeline = [], timelineLoading = False }, Cmd.none )

        ToggleSettings ->
            ( { model | showSettings = not model.showSettings }, Cmd.none )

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
                        updatedNote =
                            if model.noteDirty then
                                model.noteDraft

                            else
                                case model.selectedPersonKey of
                                    Just key ->
                                        findPerson key snap.people
                                            |> Maybe.map .personalNote
                                            |> Maybe.withDefault model.noteDraft

                                    Nothing ->
                                        model.noteDraft

                        reloadTimelineCmd =
                            case model.selectedPersonKey of
                                Just key ->
                                    Ports.loadTimeline key

                                Nothing ->
                                    Cmd.none
                    in
                    ( { model
                        | snapshot = snap
                        , loading = False
                        , error = Nothing
                        , noteDraft = updatedNote
                      }
                    , reloadTimelineCmd
                    )

                Err err ->
                    ( { model | loading = False, error = Just (Decode.errorToString err) }, Cmd.none )

        ReceivedTimeline value ->
            case Decode.decodeValue timelinePayloadDecoder value of
                Ok ( key, events ) ->
                    if model.selectedPersonKey == Just key then
                        ( { model | timeline = events, timelineLoading = False }, Cmd.none )

                    else
                        ( model, Cmd.none )

                Err err ->
                    ( { model | timelineLoading = False, error = Just (Decode.errorToString err) }, Cmd.none )

        ReceivedError err ->
            ( { model | loading = False, timelineLoading = False, error = Just err }, Cmd.none )

        DismissError ->
            ( { model | error = Nothing }, Cmd.none )

        ToggleStar key ->
            ( model, Ports.toggleStar key )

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

        SetNoteDraft txt ->
            ( { model | noteDraft = txt, noteDirty = True }, Cmd.none )

        SaveNote key ->
            let
                payload =
                    Encode.object
                        [ ( "lookupKey", Encode.string key )
                        , ( "note", Encode.string model.noteDraft )
                        ]
            in
            ( { model | noteDirty = False }, Ports.saveNote payload )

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
                , Ports.addTag
                    (Encode.object
                        [ ( "lookupKey", Encode.string key )
                        , ( "tag", Encode.string cleaned )
                        ]
                    )
                )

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
            ( { model | showLogForm = not model.showLogForm }, Cmd.none )

        SetLogKind k ->
            ( { model | logKind = k }, Cmd.none )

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
                ( { model | showLogForm = False, logBody = "" }
                , Ports.logTouchpoint
                    (Encode.object
                        [ ( "lookup_key", Encode.string key )
                        , ( "kind", Encode.string model.logKind )
                        , ( "body", Encode.string cleaned )
                        ]
                    )
                )

        SetReminderTitle t ->
            ( { model | reminderTitle = t }, Cmd.none )

        SetReminderDue d ->
            ( { model | reminderDue = d }, Cmd.none )

        SubmitReminder maybeKey ->
            let
                cleaned =
                    String.trim model.reminderTitle
            in
            if String.isEmpty cleaned then
                ( model, Cmd.none )

            else
                ( { model | reminderTitle = "", reminderDue = "" }
                , Ports.createReminder
                    (Encode.object
                        [ ( "lookup_key"
                          , case maybeKey of
                                Just k ->
                                    Encode.string k

                                Nothing ->
                                    Encode.null
                          )
                        , ( "title", Encode.string cleaned )
                        , ( "due_at", Encode.string (String.trim model.reminderDue) )
                        ]
                    )
                )

        ToggleReminder id ->
            ( model, Ports.toggleReminder id )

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

        OpenNativeEmail email ->
            ( model, Ports.openEmail email )



-- SUBSCRIPTIONS


subscriptions : Model -> Sub Msg
subscriptions _ =
    Sub.batch
        [ Ports.onSnapshot ReceivedSnapshot
        , Ports.onTimeline ReceivedTimeline
        , Ports.onError ReceivedError
        ]



-- VIEW


view : Model -> Html Msg
view model =
    div [ class "shell" ]
        [ case model.selectedPersonKey |> Maybe.andThen (\k -> findPerson k model.snapshot.people) of
            Just person ->
                viewPersonPage model person

            Nothing ->
                viewMainShell model
        , if model.showSettings then
            viewSettingsSheet model

          else
            text ""
        ]


viewMainShell : Model -> Html Msg
viewMainShell model =
    let
        dueCount =
            model.snapshot.people |> List.filter .checkinDue |> List.length

        openRemindersCount =
            model.snapshot.reminders |> List.filter (not << .completed) |> List.length
    in
    div [ class "shell" ]
        [ header [ class "topbar" ]
            [ div [ class "topbar-row" ]
                [ div [ class "brand" ]
                    [ span [ class "brand-mark" ] [ text "R" ]
                    , div []
                        [ h1 [ class "brand-title" ] [ text "Relay" ]
                        , p [ class "brand-sub" ]
                            [ text
                                (if dueCount > 0 || openRemindersCount > 0 then
                                    String.fromInt dueCount
                                        ++ " check-ins due · "
                                        ++ String.fromInt openRemindersCount
                                        ++ " reminders"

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
                input
                    [ type_ "search"
                    , class "search-input"
                    , placeholder "Search people, companies, numbers, tags…"
                    , value model.search
                    , onInput SetSearch
                    ]
                    []

              else
                text ""
            ]
        , viewError model.error
        , main_ [ class "scroll-body" ]
            [ case model.tab of
                MonitorTab ->
                    viewMonitor model

                PeopleTab ->
                    viewPeople model
            ]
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


viewMonitor : Model -> Html Msg
viewMonitor model =
    let
        perms =
            model.snapshot.permissions

        duePeople =
            model.snapshot.people |> List.filter .checkinDue

        openReminders =
            model.snapshot.reminders |> List.filter (not << .completed)

        recentPeople =
            model.snapshot.people
                |> List.filter (\p -> p.lastTouchAt /= Nothing)
                |> List.sortBy (\p -> -(Maybe.withDefault 0 p.lastTouchAt))
                |> List.take 6
    in
    div [ class "section" ]
        [ if not perms.contacts then
            div [ class "banner-warn" ]
                [ div []
                    [ p [ class "banner-warn-title" ] [ text "Connect your contact book" ]
                    , p [ class "banner-warn-sub" ] [ text "Relay reads your phone's contacts directly — nothing to import." ]
                    ]
                , button [ class "btn-primary", onClick (RequestPermission "contacts") ] [ text "Allow" ]
                ]

          else
            text ""
        , if perms.contacts && (not perms.sms || not perms.calls) then
            div [ class "banner-warn" ]
                [ div []
                    [ p [ class "banner-warn-title" ] [ text "Connect phone channels" ]
                    , p [ class "banner-warn-sub" ] [ text "Grant SMS & Call Log access to build each person's history." ]
                    ]
                , button [ class "btn-primary", onClick ToggleSettings ] [ text "Setup" ]
                ]

          else
            text ""
        , div [ class "section" ]
            [ div [ class "section-header" ]
                [ span [ class "section-label" ] [ text "Check-ins Due" ]
                , span [ class "section-count mono" ] [ text (String.fromInt (List.length duePeople)) ]
                ]
            , if List.isEmpty duePeople then
                div [ class "empty-card" ]
                    [ p [] [ text "All caught up. Set a check-in cadence on anyone in People to keep them warm." ] ]

              else
                div [ class "card-list" ] (List.map viewPersonRow duePeople)
            ]
        , div [ class "section" ]
            [ div [ class "section-header" ]
                [ span [ class "section-label" ] [ text "Reminders" ]
                , span [ class "section-count mono" ] [ text (String.fromInt (List.length openReminders)) ]
                ]
            , Html.form [ class "inline-form", onSubmit (SubmitReminder Nothing) ]
                [ input
                    [ type_ "text"
                    , class "input"
                    , placeholder "Add a follow-up reminder…"
                    , value model.reminderTitle
                    , onInput SetReminderTitle
                    ]
                    []
                , button [ type_ "submit", class "btn-secondary" ] [ text "Add" ]
                ]
            , if List.isEmpty openReminders then
                text ""

              else
                div [ class "card-list" ] (List.map viewReminderRow openReminders)
            ]
        , div [ class "section" ]
            [ div [ class "section-header" ]
                [ span [ class "section-label" ] [ text "Recent Activity" ]
                , span [ class "section-count mono" ] [ text (String.fromInt (List.length recentPeople)) ]
                ]
            , if List.isEmpty recentPeople then
                div [ class "empty-card" ]
                    [ p [] [ text "Recent SMS, calls, and logged check-ins will appear here." ] ]

              else
                div [ class "card-list" ] (List.map viewPersonRow recentPeople)
            ]
        , div [ class "section" ]
            [ div [ class "section-header" ]
                [ span [ class "section-label" ] [ text "Channels" ]
                ]
            , div [ class "card" ]
                [ div [ class "chip-row" ]
                    [ channelPill "Contacts" perms.contacts
                    , channelPill "SMS" perms.sms
                    , channelPill "Call Log" perms.calls
                    ]
                ]
            ]
        ]


viewPeople : Model -> Html Msg
viewPeople model =
    let
        query =
            String.toLower (String.trim model.search)

        filtered =
            model.snapshot.people
                |> List.filter
                    (\p ->
                        let
                            matchesFilter =
                                case model.peopleFilter of
                                    FilterAll ->
                                        True

                                    FilterCheckins ->
                                        p.checkinDays /= Nothing

                                    FilterStarred ->
                                        p.starred

                                    FilterTag t ->
                                        List.member t p.tags

                            matchesQuery =
                                String.isEmpty query
                                    || String.contains query (String.toLower p.displayName)
                                    || String.contains query (String.toLower p.company)
                                    || String.contains query (String.toLower p.jobTitle)
                                    || String.contains query (String.toLower p.personalNote)
                                    || List.any (\ph -> String.contains query (String.toLower ph)) p.phones
                                    || List.any (\em -> String.contains query (String.toLower em)) p.emails
                                    || List.any (\tg -> String.contains query (String.toLower tg)) p.tags
                        in
                        matchesFilter && matchesQuery
                    )
    in
    div [ class "section" ]
        [ div [ class "chip-row" ]
            (filterChip "All" (model.peopleFilter == FilterAll) (SetPeopleFilter FilterAll)
                :: filterChip "Check-ins" (model.peopleFilter == FilterCheckins) (SetPeopleFilter FilterCheckins)
                :: filterChip "Starred" (model.peopleFilter == FilterStarred) (SetPeopleFilter FilterStarred)
                :: List.map
                    (\t ->
                        filterChip t (model.peopleFilter == FilterTag t) (SetPeopleFilter (FilterTag t))
                    )
                    model.snapshot.tags
            )
        , if model.loading && List.isEmpty model.snapshot.people then
            div [ class "empty-card" ] [ p [] [ text "Syncing contacts…" ] ]

          else if List.isEmpty filtered then
            div [ class "empty-card" ] [ p [] [ text "No matching people found." ] ]

          else
            div [ class "card-list" ] (List.map viewPersonRow filtered)
        ]


viewPersonRow : Person -> Html Msg
viewPersonRow person =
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
                [ span [ class "avatar" ] [ text (initials person.displayName) ]
                , div [ class "person-info" ]
                    [ div [ class "person-name" ]
                        [ text
                            (if person.starred then
                                "★ " ++ person.displayName

                             else
                                person.displayName
                            )
                        ]
                    , if String.isEmpty subtitle then
                        text ""

                      else
                        div [ class "person-sub" ] [ text subtitle ]
                    ]
                ]
            , div [ class "person-meta" ]
                [ if person.checkinDue then
                    span [ class "pill pill-due mono" ] [ text "Due" ]

                  else
                    case person.daysSinceTouch of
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


viewPersonPage : Model -> Person -> Html Msg
viewPersonPage model person =
    let
        primaryPhone =
            List.head person.phones

        primaryEmail =
            List.head person.emails

        personReminders =
            model.snapshot.reminders
                |> List.filter (\r -> r.lookupKey == Just person.lookupKey)
    in
    div [ class "shell" ]
        [ header [ class "topbar" ]
            [ div [ class "topbar-row" ]
                [ button [ class "btn-secondary", onClick ClosePerson ] [ text "← Back" ]
                , div [ class "topbar-actions" ]
                    [ button
                        [ class
                            (if person.starred then
                                "icon-btn starred"

                             else
                                "icon-btn"
                            )
                        , onClick (ToggleStar person.lookupKey)
                        , title "Star person"
                        ]
                        [ text
                            (if person.starred then
                                "★"

                             else
                                "☆"
                            )
                        ]
                    , button
                        [ class "btn-secondary"
                        , onClick (OpenNativeContact person.lookupKey)
                        ]
                        [ text "Contacts ↗" ]
                    ]
                ]
            ]
        , viewError model.error
        , main_ [ class "scroll-body" ]
            [ div [ class "card" ]
                [ div [ class "person-main" ]
                    [ span [ class "avatar avatar-lg" ] [ text (initials person.displayName) ]
                    , div [ class "person-info" ]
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
                        , case person.daysSinceTouch of
                            Just d ->
                                p [ class "person-sub mono" ]
                                    [ text
                                        ("Last in touch "
                                            ++ formatDaysAgo d
                                            ++ (if String.isEmpty person.lastTouchChannel then
                                                    ""

                                                else
                                                    " via " ++ person.lastTouchChannel
                                               )
                                        )
                                    ]

                            Nothing ->
                                p [ class "person-sub" ] [ text "No recorded activity yet" ]
                        ]
                    ]
                ]
            , div [ class "action-grid" ]
                [ button
                    [ class "action-tile"
                    , disabled (primaryPhone == Nothing)
                    , onClick (OpenNativeSms (Maybe.withDefault "" primaryPhone))
                    ]
                    [ span [ class "action-tile-icon" ] [ text "💬" ]
                    , span [] [ text "Text" ]
                    ]
                , button
                    [ class "action-tile"
                    , disabled (primaryPhone == Nothing)
                    , onClick (OpenNativeDialer (Maybe.withDefault "" primaryPhone))
                    ]
                    [ span [ class "action-tile-icon" ] [ text "☎" ]
                    , span [] [ text "Call" ]
                    ]
                , button
                    [ class "action-tile"
                    , disabled (primaryEmail == Nothing)
                    , onClick (OpenNativeEmail (Maybe.withDefault "" primaryEmail))
                    ]
                    [ span [ class "action-tile-icon" ] [ text "✉" ]
                    , span [] [ text "Email" ]
                    ]
                , button [ class "action-tile", onClick ToggleLogForm ]
                    [ span [ class "action-tile-icon" ] [ text "+" ]
                    , span [] [ text "Log" ]
                    ]
                ]
            , if model.showLogForm then
                Html.form [ class "card section", onSubmit (SubmitLog person.lookupKey) ]
                    [ div [ class "section-header" ]
                        [ span [ class "section-label" ] [ text "Log Touchpoint" ] ]
                    , select [ class "select", value model.logKind, onInput SetLogKind ]
                        [ option [ value "meeting" ] [ text "Meeting / Coffee" ]
                        , option [ value "call" ] [ text "Phone / Video Call" ]
                        , option [ value "email" ] [ text "Email" ]
                        , option [ value "note" ] [ text "Other Check-in" ]
                        ]
                    , textarea
                        [ class "textarea"
                        , placeholder "What did you talk about?"
                        , value model.logBody
                        , onInput SetLogBody
                        ]
                        []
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
                    , if person.checkinDue then
                        span [ class "pill pill-due" ] [ text "Due now" ]

                      else
                        text ""
                    ]
                , div [ class "chip-row" ]
                    [ cadenceChip "Off" (person.checkinDays == Nothing) (SetCheckin person.lookupKey Nothing)
                    , cadenceChip "7d" (person.checkinDays == Just 7) (SetCheckin person.lookupKey (Just 7))
                    , cadenceChip "14d" (person.checkinDays == Just 14) (SetCheckin person.lookupKey (Just 14))
                    , cadenceChip "30d" (person.checkinDays == Just 30) (SetCheckin person.lookupKey (Just 30))
                    , cadenceChip "90d" (person.checkinDays == Just 90) (SetCheckin person.lookupKey (Just 90))
                    ]
                ]
            , div [ class "card section" ]
                [ div [ class "section-header" ]
                    [ span [ class "section-label" ] [ text "Tags" ] ]
                , if List.isEmpty person.tags then
                    text ""

                  else
                    div [ class "chip-row" ]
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
                        ]
                        []
                    , button [ type_ "submit", class "btn-secondary" ] [ text "+ Tag" ]
                    ]
                ]
            , div [ class "card section" ]
                [ div [ class "section-header" ]
                    [ span [ class "section-label" ] [ text "Notes" ]
                    , if model.noteDirty then
                        button [ class "btn-primary", onClick (SaveNote person.lookupKey) ] [ text "Save" ]

                      else
                        text ""
                    ]
                , textarea
                    [ class "textarea"
                    , placeholder "Context, preferences, things to remember…"
                    , value model.noteDraft
                    , onInput SetNoteDraft
                    ]
                    []
                ]
            , div [ class "card section" ]
                [ div [ class "section-header" ]
                    [ span [ class "section-label" ] [ text "Reminders" ] ]
                , Html.form [ class "inline-form", onSubmit (SubmitReminder (Just person.lookupKey)) ]
                    [ input
                        [ type_ "text"
                        , class "input"
                        , placeholder "Follow up on…"
                        , value model.reminderTitle
                        , onInput SetReminderTitle
                        ]
                        []
                    , button [ type_ "submit", class "btn-secondary" ] [ text "Add" ]
                    ]
                , if List.isEmpty personReminders then
                    text ""

                  else
                    div [ class "card-list" ] (List.map viewReminderRow personReminders)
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
                    div [ class "timeline" ] (List.map (viewTimelineEvent model.nowMs) model.timeline)
                ]
            ]
        ]


viewTimelineEvent : Int -> TimelineEvent -> Html Msg
viewTimelineEvent nowMs ev =
    let
        ageLabel =
            formatRelativeMs nowMs ev.at
    in
    if ev.kind == "text" then
        div
            [ class
                (if ev.direction == "outgoing" then
                    "bubble-wrap outgoing"

                 else
                    "bubble-wrap incoming"
                )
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


viewReminderRow : Reminder -> Html Msg
viewReminderRow r =
    div [ class "card reminder-row" ]
        [ button
            [ class
                (if r.completed then
                    "check-circle done"

                 else
                    "check-circle"
                )
            , onClick (ToggleReminder r.id)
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
            , if not (String.isEmpty r.personName) || not (String.isEmpty r.dueAt) then
                div [ class "reminder-sub" ]
                    [ text
                        (String.join " · "
                            (List.filter (not << String.isEmpty) [ r.personName, r.dueAt ])
                        )
                    ]

              else
                text ""
            ]
        ]


viewDock : Model -> Html Msg
viewDock model =
    nav [ class "dock" ]
        [ div [ class "dock-inner" ]
            [ button
                [ class
                    (if model.tab == MonitorTab then
                        "dock-btn active"

                     else
                        "dock-btn"
                    )
                , onClick (SelectTab MonitorTab)
                ]
                [ text "Monitor" ]
            , button
                [ class
                    (if model.tab == PeopleTab then
                        "dock-btn active"

                     else
                        "dock-btn"
                    )
                , onClick (SelectTab PeopleTab)
                ]
                [ text ("People (" ++ String.fromInt (List.length model.snapshot.people) ++ ")") ]
            ]
        ]


viewSettingsSheet : Model -> Html Msg
viewSettingsSheet model =
    let
        perms =
            model.snapshot.permissions
    in
    div [ class "sheet-backdrop", onClick ToggleSettings ]
        [ div
            [ class "sheet"
            , Html.Events.stopPropagationOn "click" (Decode.succeed ( DismissError, True ))
            ]
            [ div [ class "sheet-handle" ] []
            , div [ class "topbar-row" ]
                [ h2 [ class "brand-title" ] [ text "Settings & Channels" ]
                , button [ class "btn-secondary", onClick ToggleSettings ] [ text "Done" ]
                ]
            , div [ class "section" ]
                [ span [ class "section-label" ] [ text "Appearance" ]
                , div [ class "chip-row" ]
                    [ filterChip "System" (model.themePref == "system") (SetTheme "system")
                    , filterChip "Dark" (model.themePref == "dark") (SetTheme "dark")
                    , filterChip "Light" (model.themePref == "light") (SetTheme "light")
                    ]
                ]
            , div [ class "section" ]
                [ span [ class "section-label" ] [ text "Phone Channels" ]
                , viewPermRow "Contact Book" "Read people directly from Android Contacts" perms.contacts "contacts"
                , viewPermRow "Text Messages (SMS)" "Read SMS conversation history & recency" perms.sms "sms"
                , viewPermRow "Call Log" "Read call history & durations" perms.calls "calls"
                ]
            ]
        ]


viewPermRow : String -> String -> Bool -> String -> Html Msg
viewPermRow titleText desc granted kind =
    div [ class "card person-row" ]
        [ div [ class "person-info" ]
            [ div [ class "person-name" ] [ text titleText ]
            , div [ class "person-sub" ] [ text desc ]
            ]
        , if granted then
            span [ class "pill pill-ok" ] [ text "Connected" ]

          else
            button [ class "btn-primary", onClick (RequestPermission kind) ] [ text "Connect" ]
        ]



-- HELPERS


channelPill : String -> Bool -> Html Msg
channelPill labelText connected =
    span
        [ class
            (if connected then
                "pill pill-ok"

             else
                "pill"
            )
        ]
        [ text
            (if connected then
                "● " ++ labelText

             else
                "○ " ++ labelText
            )
        ]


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


findPerson : String -> List Person -> Maybe Person
findPerson key list =
    List.head (List.filter (\p -> p.lookupKey == key) list)


initials : String -> String
initials name =
    name
        |> String.words
        |> List.take 2
        |> List.filterMap (String.uncons >> Maybe.map Tuple.first)
        |> String.fromList
        |> String.toUpper


formatDaysAgo : Int -> String
formatDaysAgo days =
    if days <= 0 then
        "today"

    else if days == 1 then
        "1d ago"

    else
        String.fromInt days ++ "d ago"


formatRelativeMs : Int -> Int -> String
formatRelativeMs nowMs atMs =
    let
        diffSec =
            Basics.max 0 ((nowMs - atMs) // 1000)

        diffMin =
            diffSec // 60

        diffHr =
            diffMin // 60

        diffDay =
            diffHr // 24
    in
    if diffDay > 0 then
        String.fromInt diffDay ++ "d ago"

    else if diffHr > 0 then
        String.fromInt diffHr ++ "h ago"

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
