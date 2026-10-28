mod without_password {
    use balise::prelude::*;

    #[auth::user]
    #[derive(Model)]
    #[model(public)]
    pub struct User {
        pub id: UserId,
        #[field(unique, email)]
        pub email: String,
        pub confirmed_at: Option<DateTime>,
    }
}

mod not_unique {
    use balise::prelude::*;

    #[auth::user]
    #[derive(Model)]
    #[model(public)]
    pub struct User {
        pub id: UserId,
        pub username: String,
        pub password_hash: String,
    }
}

mod email_unconfirmed {
    use balise::prelude::*;

    #[auth::user]
    #[derive(Model)]
    #[model(public)]
    pub struct User {
        pub id: UserId,
        #[field(unique)]
        pub email: String,
        pub password_hash: String,
    }
}

fn main() {}
