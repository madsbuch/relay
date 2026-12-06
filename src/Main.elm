module Main exposing (main)

import Browser
import Html exposing (..)
import Html.Attributes exposing (..)
import Html.Events exposing (onClick, onInput, onSubmit)
import Json.Decode as Decode exposing (Decoder)
import Json.Encode as Encode
import Ports


main : Program () Model Msg
main =
    Browser.element
        { init = init
        , update = update
        , subscriptions = subscriptions
        , view = view
        }



-- MODEL


type Tab
    = InboxTab
    | ContactsTab
    | ChannelsTab


type alias Channel =
    { id : Int
    , kind : String
    , label : String
    , accountHandle : String
    , status : String
    }


type alias ContactHandle =
    { id : Int
    , channelKind : String
    , handle : String
    , isPrimary : Bool
    }


type alias Contact =
    { id : Int
    , displayName : String
    , notes : String
    , starred : Bool
    , handles : List ContactHandle
    }


type alias MessageItem =
    { id : Int
    , channelId : Int
    , channelKind : String
    , channelLabel : String
    , contactId : Maybe Int
    , contactName : String
    , direction : String
    , body : String
    , read : Bool
    , sentAt : String
    }


type alias Overview =
    { channels : List Channel
    , contacts : List Contact
    , messages : List MessageItem
    }


type alias Model =
    { tab : Tab
    , search : String
    , channelFilter : Maybe String
    , overview : Overview
    , loading : Bool
    , error : Maybe String
    , showContactForm : Bool
    , newContactName : String
    , newContactKind : String
    , newContactHandle : String
    , newContactNotes : String
    , showChannelForm : Bool
    , newChannelKind : String
    , newChannelLabel : String
    , newChannelHandle : String
    }


emptyOverview : Overview
emptyOverview =
    { channels = []
    , contacts = []
    , messages = []
    }


init : () -> ( Model, Cmd Msg )
init _ =
    ( { tab = InboxTab
      , search = ""
      , channelFilter = Nothing
      , overview = emptyOverview
      , loading = True
      , error = Nothing
      , showContactForm = False
      , newContactName = ""
      , newContactKind = "sms"
      , newContactHandle = ""
      , newContactNotes = ""
      , showChannelForm = False
      , newChannelKind = "email"
      , newChannelLabel = ""
      , newChannelHandle = ""
      }
    , Ports.requestOverview ()
    )



-- DECODERS


channelDecoder : Decoder Channel
channelDecoder =
    Decode.map5 Channel
        (Decode.field "id" Decode.int)
        (Decode.field "kind" Decode.string)
        (Decode.field "label" Decode.string)
        (Decode.field "account_handle" Decode.string)
        (Decode.field "status" Decode.string)


contactHandleDecoder : Decoder ContactHandle
contactHandleDecoder =
    Decode.map4 ContactHandle
        (Decode.field "id" Decode.int)
        (Decode.field "channel_kind" Decode.string)
        (Decode.field "handle" Decode.string)
        (Decode.field "is_primary" Decode.bool)


contactDecoder : Decoder Contact
contactDecoder =
    Decode.map5 Contact
        (Decode.field "id" Decode.int)
        (Decode.field "display_name" Decode.string)
        (Decode.field "notes" Decode.string)
        (Decode.field "starred" Decode.bool)
        (Decode.field "handles" (Decode.list contactHandleDecoder))


messageDecoder : Decoder MessageItem
messageDecoder =
    Decode.map8
        (\id channelId channelKind channelLabel contactId contactName direction body ->
            \read sentAt ->
                { id = id
                , channelId = channelId
                , channelKind = channelKind
                , channelLabel = channelLabel
                , contactId = contactId
                , contactName = contactName
                , direction = direction
                , body = body
                , read = read
                , sentAt = sentAt
                }
        )
        (Decode.field "id" Decode.int)
        (Decode.field "channel_id" Decode.int)
        (Decode.field "channel_kind" Decode.string)
        (Decode.field "channel_label" Decode.string)
        (Decode.field "contact_id" (Decode.nullable Decode.int))
        (Decode.field "contact_name" Decode.string)
        (Decode.field "direction" Decode.string)
        (Decode.field "body" Decode.string)
        |> Decode.andThen
            (\partial ->
                Decode.map2 partial
                    (Decode.field "read" Decode.bool)
                    (Decode.field "sent_at" Decode.string)
            )


overviewDecoder : Decoder Overview
overviewDecoder =
    Decode.map3 Overview
        (Decode.field "channels" (Decode.list channelDecoder))
        (Decode.field "contacts" (Decode.list contactDecoder))
        (Decode.field "messages" (Decode.list messageDecoder))



-- UPDATE


type Msg
    = SelectTab Tab
    | SetSearch String
    | SetChannelFilter (Maybe String)
    | ReceivedOverview Encode.Value
    | ReceivedError String
    | DismissError
    | ToggleContactForm
    | SetNewContactName String
    | SetNewContactKind String
    | SetNewContactHandle String
    | SetNewContactNotes String
    | SubmitContact
    | ToggleStar Int
    | ToggleChannelForm
    | SetNewChannelKind String
    | SetNewChannelLabel String
    | SetNewChannelHandle String
    | SubmitChannel
    | MarkRead Int


update : Msg -> Model -> ( Model, Cmd Msg )
update msg model =
    case msg of
        SelectTab tab ->
            ( { model | tab = tab }, Cmd.none )

        SetSearch query ->
            ( { model | search = query }, Cmd.none )

        SetChannelFilter maybeKind ->
            ( { model | channelFilter = maybeKind }, Cmd.none )

        ReceivedOverview value ->
            case Decode.decodeValue overviewDecoder value of
                Ok overview ->
                    ( { model | overview = overview, loading = False, error = Nothing }
                    , Cmd.none
                    )

                Err err ->
                    ( { model | loading = False, error = Just (Decode.errorToString err) }
                    , Cmd.none
                    )

        ReceivedError err ->
            ( { model | loading = False, error = Just err }, Cmd.none )

        DismissError ->
            ( { model | error = Nothing }, Cmd.none )

        ToggleContactForm ->
            ( { model | showContactForm = not model.showContactForm }, Cmd.none )

        SetNewContactName val ->
            ( { model | newContactName = val }, Cmd.none )

        SetNewContactKind val ->
            ( { model | newContactKind = val }, Cmd.none )

        SetNewContactHandle val ->
            ( { model | newContactHandle = val }, Cmd.none )

        SetNewContactNotes val ->
            ( { model | newContactNotes = val }, Cmd.none )

        SubmitContact ->
            let
                trimmedName =
                    String.trim model.newContactName
            in
            if String.isEmpty trimmedName then
                ( { model | error = Just "Contact name is required." }, Cmd.none )

            else
                let
                    payload =
                        Encode.object
                            [ ( "display_name", Encode.string trimmedName )
                            , ( "notes", Encode.string (String.trim model.newContactNotes) )
                            , ( "channel_kind", Encode.string model.newContactKind )
                            , ( "handle", Encode.string (String.trim model.newContactHandle) )
                            ]
                in
                ( { model
                    | showContactForm = False
                    , newContactName = ""
                    , newContactHandle = ""
                    , newContactNotes = ""
                  }
                , Ports.createContact payload
                )

        ToggleStar contactId ->
            ( model, Ports.toggleContactStar contactId )

        ToggleChannelForm ->
            ( { model | showChannelForm = not model.showChannelForm }, Cmd.none )

        SetNewChannelKind val ->
            ( { model | newChannelKind = val }, Cmd.none )

        SetNewChannelLabel val ->
            ( { model | newChannelLabel = val }, Cmd.none )

        SetNewChannelHandle val ->
            ( { model | newChannelHandle = val }, Cmd.none )

        SubmitChannel ->
            let
                trimmedLabel =
                    String.trim model.newChannelLabel

                trimmedHandle =
                    String.trim model.newChannelHandle
            in
            if String.isEmpty trimmedLabel || String.isEmpty trimmedHandle then
                ( { model | error = Just "Channel label and account handle are required." }
                , Cmd.none
                )

            else
                let
                    payload =
                        Encode.object
                            [ ( "kind", Encode.string model.newChannelKind )
                            , ( "label", Encode.string trimmedLabel )
                            , ( "account_handle", Encode.string trimmedHandle )
                            ]
                in
                ( { model
                    | showChannelForm = False
                    , newChannelLabel = ""
                    , newChannelHandle = ""
                  }
                , Ports.createChannel payload
                )

        MarkRead messageId ->
            ( model, Ports.markMessageRead messageId )



-- SUBSCRIPTIONS


subscriptions : Model -> Sub Msg
subscriptions _ =
    Sub.batch
        [ Ports.onOverview ReceivedOverview
        , Ports.onError ReceivedError
        ]



-- VIEW


view : Model -> Html Msg
view model =
    div [ class "app-shell" ]
        [ viewHeader model
        , viewErrorBanner model.error
        , main_ [ class "content" ]
            [ case model.tab of
                InboxTab ->
                    viewInbox model

                ContactsTab ->
                    viewContacts model

                ChannelsTab ->
                    viewChannels model
            ]
        , viewBottomNav model
        ]


viewHeader : Model -> Html Msg
viewHeader model =
    let
        unreadCount =
            model.overview.messages
                |> List.filter (\m -> not m.read)
                |> List.length
    in
    header [ class "topbar" ]
        [ div [ class "topbar-row" ]
            [ div [ class "brand" ]
                [ span [ class "brand-mark" ] [ text "R" ]
                , div []
                    [ h1 [ class "brand-title" ] [ text "Relay" ]
                    , p [ class "brand-sub" ]
                        [ text
                            (if unreadCount > 0 then
                                String.fromInt unreadCount ++ " unread across channels"

                             else
                                "Quiet switchboard"
                            )
                        ]
                    ]
                ]
            , case model.tab of
                ContactsTab ->
                    button [ class "btn-primary", onClick ToggleContactForm ]
                        [ text
                            (if model.showContactForm then
                                "Close"

                             else
                                "+ Contact"
                            )
                        ]

                ChannelsTab ->
                    button [ class "btn-primary", onClick ToggleChannelForm ]
                        [ text
                            (if model.showChannelForm then
                                "Close"

                             else
                                "+ Channel"
                            )
                        ]

                InboxTab ->
                    span [ class "pill-count mono" ]
                        [ text (String.fromInt (List.length model.overview.channels) ++ " ch") ]
            ]
        , if model.tab /= ChannelsTab then
            div [ class "search-wrap" ]
                [ input
                    [ type_ "search"
                    , class "search-input"
                    , placeholder
                        (if model.tab == InboxTab then
                            "Search messages or people…"

                         else
                            "Search contacts or handles…"
                        )
                    , value model.search
                    , onInput SetSearch
                    ]
                    []
                ]

          else
            text ""
        ]


viewErrorBanner : Maybe String -> Html Msg
viewErrorBanner maybeErr =
    case maybeErr of
        Nothing ->
            text ""

        Just err ->
            div [ class "error-banner" ]
                [ span [] [ text err ]
                , button [ class "btn-ghost", onClick DismissError ] [ text "Dismiss" ]
                ]


viewInbox : Model -> Html Msg
viewInbox model =
    let
        query =
            String.toLower (String.trim model.search)

        filtered =
            model.overview.messages
                |> List.filter
                    (\m ->
                        let
                            matchesKind =
                                case model.channelFilter of
                                    Nothing ->
                                        True

                                    Just k ->
                                        m.channelKind == k

                            matchesQuery =
                                String.isEmpty query
                                    || String.contains query (String.toLower m.contactName)
                                    || String.contains query (String.toLower m.body)
                                    || String.contains query (String.toLower m.channelLabel)
                        in
                        matchesKind && matchesQuery
                    )

        channelKinds =
            model.overview.channels
                |> List.map .kind
                |> uniqueStrings
    in
    div [ class "section" ]
        [ if List.isEmpty channelKinds then
            text ""

          else
            div [ class "filter-row" ]
                (filterChip "All" (model.channelFilter == Nothing) (SetChannelFilter Nothing)
                    :: List.map
                        (\kind ->
                            filterChip (formatKind kind)
                                (model.channelFilter == Just kind)
                                (SetChannelFilter (Just kind))
                        )
                        channelKinds
                )
        , if model.loading then
            p [ class "empty-state" ] [ text "Loading messages…" ]

          else if List.isEmpty filtered then
            div [ class "empty-card" ]
                [ h2 [] [ text "All quiet" ]
                , p [] [ text "Connect a channel in the Channels tab or add contacts to start routing conversations into Relay." ]
                ]

          else
            div [ class "card-list" ] (List.map viewMessageCard filtered)
        ]


viewMessageCard : MessageItem -> Html Msg
viewMessageCard msgItem =
    article
        [ class
            (if msgItem.read then
                "card message-card"

             else
                "card message-card unread"
            )
        , onClick (MarkRead msgItem.id)
        ]
        [ div [ class "card-head" ]
            [ div [ class "card-title-row" ]
                [ if not msgItem.read then
                    span [ class "unread-dot" ] []

                  else
                    text ""
                , strong [] [ text msgItem.contactName ]
                , span [ class ("badge badge-" ++ msgItem.channelKind) ]
                    [ text (formatKind msgItem.channelKind) ]
                ]
            , span [ class "timestamp mono" ] [ text msgItem.sentAt ]
            ]
        , p [ class "message-body" ] [ text msgItem.body ]
        ]


viewContacts : Model -> Html Msg
viewContacts model =
    let
        query =
            String.toLower (String.trim model.search)

        filtered =
            model.overview.contacts
                |> List.filter
                    (\c ->
                        String.isEmpty query
                            || String.contains query (String.toLower c.displayName)
                            || String.contains query (String.toLower c.notes)
                            || List.any (\h -> String.contains query (String.toLower h.handle)) c.handles
                    )
    in
    div [ class "section" ]
        [ if model.showContactForm then
            viewNewContactForm model

          else
            text ""
        , if model.loading then
            p [ class "empty-state" ] [ text "Loading contacts…" ]

          else if List.isEmpty filtered then
            div [ class "empty-card" ]
                [ h2 [] [ text "No contacts yet" ]
                , p [] [ text "Add people and link their SMS, email, Matrix, or Signal handles in one place." ]
                ]

          else
            div [ class "card-list" ] (List.map viewContactCard filtered)
        ]


viewNewContactForm : Model -> Html Msg
viewNewContactForm model =
    Html.form [ class "card form-card", onSubmit SubmitContact ]
        [ h2 [ class "form-title" ] [ text "New Contact" ]
        , label [ class "field" ]
            [ span [] [ text "Name" ]
            , input
                [ type_ "text"
                , placeholder "Ada Lovelace"
                , value model.newContactName
                , onInput SetNewContactName
                ]
                []
            ]
        , div [ class "field-row" ]
            [ label [ class "field" ]
                [ span [] [ text "Channel" ]
                , select [ value model.newContactKind, onInput SetNewContactKind ]
                    [ option [ value "sms" ] [ text "SMS" ]
                    , option [ value "email" ] [ text "Email" ]
                    , option [ value "matrix" ] [ text "Matrix" ]
                    , option [ value "signal" ] [ text "Signal" ]
                    , option [ value "phone" ] [ text "Phone" ]
                    ]
                ]
            , label [ class "field field-grow" ]
                [ span [] [ text "Handle / Address" ]
                , input
                    [ type_ "text"
                    , placeholder "+45 12 34 56 78"
                    , value model.newContactHandle
                    , onInput SetNewContactHandle
                    ]
                    []
                ]
            ]
        , label [ class "field" ]
            [ span [] [ text "Notes" ]
            , input
                [ type_ "text"
                , placeholder "Optional context"
                , value model.newContactNotes
                , onInput SetNewContactNotes
                ]
                []
            ]
        , div [ class "form-actions" ]
            [ button [ type_ "button", class "btn-ghost", onClick ToggleContactForm ] [ text "Cancel" ]
            , button [ type_ "submit", class "btn-primary" ] [ text "Save Contact" ]
            ]
        ]


viewContactCard : Contact -> Html Msg
viewContactCard contact =
    article [ class "card contact-card" ]
        [ div [ class "card-head" ]
            [ div [ class "card-title-row" ]
                [ span [ class "avatar" ] [ text (initials contact.displayName) ]
                , div []
                    [ strong [] [ text contact.displayName ]
                    , if String.isEmpty contact.notes then
                        text ""

                      else
                        p [ class "contact-notes" ] [ text contact.notes ]
                    ]
                ]
            , button
                [ class
                    (if contact.starred then
                        "star-btn starred"

                     else
                        "star-btn"
                    )
                , onClick (ToggleStar contact.id)
                , title "Star contact"
                ]
                [ text
                    (if contact.starred then
                        "★"

                     else
                        "☆"
                    )
                ]
            ]
        , if List.isEmpty contact.handles then
            text ""

          else
            div [ class "handle-list" ]
                (List.map
                    (\h ->
                        div [ class "handle-row" ]
                            [ span [ class ("badge badge-" ++ h.channelKind) ]
                                [ text (formatKind h.channelKind) ]
                            , span [ class "mono handle-value" ] [ text h.handle ]
                            ]
                    )
                    contact.handles
                )
        ]


viewChannels : Model -> Html Msg
viewChannels model =
    div [ class "section" ]
        [ if model.showChannelForm then
            viewNewChannelForm model

          else
            text ""
        , if model.loading then
            p [ class "empty-state" ] [ text "Loading channels…" ]

          else if List.isEmpty model.overview.channels then
            div [ class "empty-card" ]
                [ h2 [] [ text "No channels connected" ]
                , p [] [ text "Register your email, SMS, Matrix, or Signal accounts to bring them into Relay." ]
                ]

          else
            div [ class "card-list" ] (List.map viewChannelCard model.overview.channels)
        ]


viewNewChannelForm : Model -> Html Msg
viewNewChannelForm model =
    Html.form [ class "card form-card", onSubmit SubmitChannel ]
        [ h2 [ class "form-title" ] [ text "Add Channel" ]
        , label [ class "field" ]
            [ span [] [ text "Kind" ]
            , select [ value model.newChannelKind, onInput SetNewChannelKind ]
                [ option [ value "email" ] [ text "Email" ]
                , option [ value "sms" ] [ text "SMS" ]
                , option [ value "matrix" ] [ text "Matrix" ]
                , option [ value "signal" ] [ text "Signal" ]
                , option [ value "phone" ] [ text "Phone" ]
                ]
            ]
        , label [ class "field" ]
            [ span [] [ text "Label" ]
            , input
                [ type_ "text"
                , placeholder "Personal Mail"
                , value model.newChannelLabel
                , onInput SetNewChannelLabel
                ]
                []
            ]
        , label [ class "field" ]
            [ span [] [ text "Account Handle" ]
            , input
                [ type_ "text"
                , placeholder "mads@example.dk"
                , value model.newChannelHandle
                , onInput SetNewChannelHandle
                ]
                []
            ]
        , div [ class "form-actions" ]
            [ button [ type_ "button", class "btn-ghost", onClick ToggleChannelForm ] [ text "Cancel" ]
            , button [ type_ "submit", class "btn-primary" ] [ text "Add Channel" ]
            ]
        ]


viewChannelCard : Channel -> Html Msg
viewChannelCard channel =
    article [ class "card channel-card" ]
        [ div [ class "card-head" ]
            [ div [ class "card-title-row" ]
                [ span [ class ("badge badge-" ++ channel.kind) ] [ text (formatKind channel.kind) ]
                , strong [] [ text channel.label ]
                ]
            , span [ class "status-pill mono" ] [ text channel.status ]
            ]
        , p [ class "mono channel-handle" ] [ text channel.accountHandle ]
        ]


viewBottomNav : Model -> Html Msg
viewBottomNav model =
    nav [ class "bottom-nav" ]
        [ navButton "Inbox" (model.tab == InboxTab) (SelectTab InboxTab)
        , navButton "Contacts" (model.tab == ContactsTab) (SelectTab ContactsTab)
        , navButton "Channels" (model.tab == ChannelsTab) (SelectTab ChannelsTab)
        ]


navButton : String -> Bool -> Msg -> Html Msg
navButton labelText active msg =
    button
        [ class
            (if active then
                "nav-btn active"

             else
                "nav-btn"
            )
        , onClick msg
        ]
        [ text labelText ]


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


formatKind : String -> String
formatKind kind =
    case kind of
        "sms" ->
            "SMS"

        "email" ->
            "Email"

        "matrix" ->
            "Matrix"

        "signal" ->
            "Signal"

        "phone" ->
            "Phone"

        other ->
            other


initials : String -> String
initials name =
    name
        |> String.words
        |> List.take 2
        |> List.filterMap (String.uncons >> Maybe.map Tuple.first)
        |> String.fromList
        |> String.toUpper


uniqueStrings : List String -> List String
uniqueStrings list =
    List.foldr
        (\item acc ->
            if List.member item acc then
                acc

            else
                item :: acc
        )
        []
        list
