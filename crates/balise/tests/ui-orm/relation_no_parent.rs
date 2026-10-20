use balise::prelude::*;

#[derive(Model)]
#[model(public)]
pub struct User {
    pub id: UserId,
    pub posts: HasMany<Post>,
    pub notes: HasMany<Note>,
}

#[derive(Model)]
#[model(public)]
pub struct Post {
    pub id: PostId,
    pub author: BelongsTo<User>,
    pub reviewer: BelongsTo<User>,
}

#[derive(Model)]
#[model(public)]
pub struct Note {
    pub id: NoteId,
    pub text: String,
}

fn main() {}
