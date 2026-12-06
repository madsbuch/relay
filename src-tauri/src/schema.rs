// @generated automatically by Diesel CLI.

diesel::table! {
    channels (id) {
        id -> Integer,
        kind -> Text,
        label -> Text,
        account_handle -> Text,
        status -> Text,
        created_at -> Text,
    }
}

diesel::table! {
    contact_handles (id) {
        id -> Integer,
        contact_id -> Integer,
        channel_kind -> Text,
        handle -> Text,
        is_primary -> Integer,
        created_at -> Text,
    }
}

diesel::table! {
    contacts (id) {
        id -> Integer,
        display_name -> Text,
        notes -> Text,
        starred -> Integer,
        created_at -> Text,
        updated_at -> Text,
    }
}

diesel::table! {
    messages (id) {
        id -> Integer,
        channel_id -> Integer,
        contact_id -> Nullable<Integer>,
        direction -> Text,
        body -> Text,
        read -> Integer,
        sent_at -> Text,
        created_at -> Text,
    }
}

diesel::joinable!(contact_handles -> contacts (contact_id));
diesel::joinable!(messages -> channels (channel_id));
diesel::joinable!(messages -> contacts (contact_id));

diesel::allow_tables_to_appear_in_same_query!(
    channels,
    contact_handles,
    contacts,
    messages,
);
