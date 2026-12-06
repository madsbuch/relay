port module Ports exposing
    ( addCadencePreset
    , addTag
    , createReminder
    , loadSmsThread
    , loadTimeline
    , logTouchpoint
    , onError
    , onSmsThread
    , onSnapshot
    , onTimeline
    , openContact
    , openDialer
    , openEmail
    , openSms
    , removeCadencePreset
    , removeTag
    , requestPermission
    , saveNote
    , setCheckin
    , setTheme
    , syncAndLoad
    , toggleReminder
    , toggleStar
    )

import Json.Encode as Encode


port syncAndLoad : () -> Cmd msg


port requestPermission : String -> Cmd msg


port loadTimeline : String -> Cmd msg


port loadSmsThread : Encode.Value -> Cmd msg


port toggleStar : String -> Cmd msg


port setCheckin : Encode.Value -> Cmd msg


port addCadencePreset : Int -> Cmd msg


port removeCadencePreset : Int -> Cmd msg


port saveNote : Encode.Value -> Cmd msg


port addTag : Encode.Value -> Cmd msg


port removeTag : Encode.Value -> Cmd msg


port logTouchpoint : Encode.Value -> Cmd msg


port createReminder : Encode.Value -> Cmd msg


port toggleReminder : Int -> Cmd msg


port openContact : String -> Cmd msg


port openSms : Encode.Value -> Cmd msg


port openDialer : String -> Cmd msg


port openEmail : String -> Cmd msg


port setTheme : String -> Cmd msg


port onSnapshot : (Encode.Value -> msg) -> Sub msg


port onTimeline : (Encode.Value -> msg) -> Sub msg


port onSmsThread : (Encode.Value -> msg) -> Sub msg


port onError : (String -> msg) -> Sub msg
