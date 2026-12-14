// @generated automatically by Diesel CLI.

diesel::table! {
    conversation_categories (conversation_key) {
        conversation_key -> Text,
        category -> Text,
    }
}

diesel::table! {
    cadence_presets (days) {
        days -> Integer,
    }
}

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

diesel::table! {
    people (lookup_key) {
        lookup_key -> Text,
        display_name -> Text,
        given_name -> Nullable<Text>,
        family_name -> Nullable<Text>,
        company -> Nullable<Text>,
        job_title -> Nullable<Text>,
        phones_json -> Text,
        emails_json -> Text,
        device_note -> Text,
        personal_note -> Text,
        starred -> Integer,
        checkin_days -> Nullable<Integer>,
        last_touch_at -> Nullable<BigInt>,
        last_touch_channel -> Nullable<Text>,
        updated_at -> Text,
    }
}

diesel::table! {
    person_tags (lookup_key, tag_id) {
        lookup_key -> Text,
        tag_id -> Integer,
    }
}

diesel::table! {
    reminders (id) {
        id -> Integer,
        lookup_key -> Nullable<Text>,
        title -> Text,
        due_at -> Text,
        completed -> Integer,
        created_at -> Text,
    }
}

diesel::table! {
    messenger_contacts (user_id) {
        user_id -> Text,
        name -> Text,
    }
}

diesel::table! {
    messenger_messages (id) {
        id -> Integer,
        thread_key -> Text,
        msg_id -> Text,
        sender_id -> Text,
        direction -> Text,
        sent_at -> BigInt,
        body -> Text,
        read -> Integer,
    }
}

diesel::table! {
    messenger_threads (thread_key) {
        thread_key -> Text,
        title -> Text,
        is_group -> Integer,
        other_user_id -> Text,
        encrypted -> Integer,
    }
}

diesel::table! {
    operator_actions (id) {
        id -> Integer,
        conversation_id -> Integer,
        message_id -> Integer,
        label -> Text,
        undo -> Text,
        undone -> Integer,
    }
}

diesel::table! {
    operator_conversations (id) {
        id -> Integer,
        title -> Text,
        created_at -> BigInt,
        updated_at -> BigInt,
    }
}

diesel::table! {
    operator_messages (id) {
        id -> Integer,
        conversation_id -> Integer,
        kind -> Text,
        payload -> Text,
        at -> BigInt,
    }
}

diesel::table! {
    operator_usage (id) {
        id -> Integer,
        at -> BigInt,
        model -> Text,
        prompt_tokens -> BigInt,
        completion_tokens -> BigInt,
        cost -> Double,
    }
}

diesel::table! {
    settings (key) {
        key -> Text,
        value -> Text,
    }
}

diesel::table! {
    signal_contacts (uuid) {
        uuid -> Text,
        name -> Text,
        phone -> Nullable<Text>,
        phone_key -> Nullable<Text>,
    }
}

diesel::table! {
    signal_discovery (phone_key) {
        phone_key -> Text,
        phone -> Text,
        uuid -> Nullable<Text>,
        checked_at -> BigInt,
    }
}

diesel::table! {
    signal_groups (thread_key) {
        thread_key -> Text,
        title -> Text,
    }
}

diesel::table! {
    signal_messages (id) {
        id -> Integer,
        thread_key -> Text,
        sender_uuid -> Text,
        direction -> Text,
        status -> Text,
        sent_at -> BigInt,
        body -> Text,
        read -> Integer,
    }
}

diesel::table! {
    sms_read_marks (address_key) {
        address_key -> Text,
        read_at -> BigInt,
    }
}

diesel::table! {
    tags (id) {
        id -> Integer,
        name -> Text,
    }
}

diesel::table! {
    touchpoints (id) {
        id -> Integer,
        lookup_key -> Text,
        kind -> Text,
        body -> Text,
        at -> BigInt,
        created_at -> Text,
    }
}

diesel::table! {
    reply_dismissals (conversation_key) {
        conversation_key -> Text,
        dismissed_at -> BigInt,
    }
}

diesel::table! {
    whatsapp_chats (chat_key) {
        chat_key -> Text,
        title -> Text,
        phone -> Text,
        is_group -> Integer,
    }
}

diesel::table! {
    whatsapp_lids (lid) {
        lid -> Text,
        phone -> Text,
    }
}

diesel::table! {
    whatsapp_messages (id) {
        id -> Integer,
        chat_key -> Text,
        msg_id -> Text,
        sender_key -> Text,
        sender_name -> Text,
        direction -> Text,
        sent_at -> BigInt,
        body -> Text,
        read -> Integer,
    }
}

diesel::joinable!(contact_handles -> contacts (contact_id));
diesel::joinable!(messages -> channels (channel_id));
diesel::joinable!(messages -> contacts (contact_id));
diesel::joinable!(person_tags -> people (lookup_key));
diesel::joinable!(person_tags -> tags (tag_id));
diesel::joinable!(reminders -> people (lookup_key));
diesel::joinable!(touchpoints -> people (lookup_key));

diesel::allow_tables_to_appear_in_same_query!(
    conversation_categories,
    cadence_presets,
    channels,
    contact_handles,
    contacts,
    messages,
    messenger_contacts,
    messenger_messages,
    messenger_threads,
    operator_actions,
    operator_conversations,
    operator_messages,
    operator_usage,
    people,
    person_tags,
    reminders,
    reply_dismissals,
    settings,
    signal_contacts,
    signal_discovery,
    signal_groups,
    signal_messages,
    sms_read_marks,
    tags,
    touchpoints,
    whatsapp_chats,
    whatsapp_lids,
    whatsapp_messages,
);
