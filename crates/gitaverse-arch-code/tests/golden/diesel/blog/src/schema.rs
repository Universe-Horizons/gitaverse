// @generated automatically by Diesel CLI.

diesel::table! {
    comments (id) {
        id -> Int4,
        post_id -> Int4,
        author_id -> Nullable<Int4>,
        body -> Text,
    }
}

diesel::table! {
    use diesel::sql_types::*;

    posts (id) {
        id -> Int4,
        user_id -> Int4,
        title -> Varchar,
        published_at -> Nullable<Timestamptz>,
    }
}

diesel::table! {
    users (id) {
        id -> Int4,
        #[max_length = 255]
        email -> Varchar,
    }
}

diesel::joinable!(comments -> posts (post_id));
diesel::joinable!(posts -> users (user_id));

diesel::allow_tables_to_appear_in_same_query!(comments, posts, users,);
