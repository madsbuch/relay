port module Ports exposing
    ( createChannel
    , createContact
    , markMessageRead
    , onError
    , onOverview
    , requestOverview
    , toggleContactStar
    )

import Json.Encode as Encode


port requestOverview : () -> Cmd msg


port createContact : Encode.Value -> Cmd msg


port toggleContactStar : Int -> Cmd msg


port createChannel : Encode.Value -> Cmd msg


port markMessageRead : Int -> Cmd msg


port onOverview : (Encode.Value -> msg) -> Sub msg


port onError : (String -> msg) -> Sub msg
