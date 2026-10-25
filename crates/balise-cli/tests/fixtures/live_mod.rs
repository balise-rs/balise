//! Notes posted to a room, live to those who subscribed to it.

use balise::prelude::*;

#[cfg(test)]
mod tests;

#[derive(Output)]
pub struct Note {
    pub text: String,
}

#[derive(Input)]
pub struct NewNote {
    pub text: String,
}

#[derive(AppError)]
pub enum RoomError {
    #[error(
        status = 403,
        code = "ROOM0001",
        message = "This room is private",
        fix = "Subscribe to another room."
    )]
    Private,
}

/// The notes of a room, as they are posted.
#[channel("/rooms/{room}/notes")]
async fn room_notes(room: Path<String>) -> Result<Channel<Note>> {
    if room == "private" {
        return Err(RoomError::Private.into());
    }
    Ok(Channel::open())
}

#[post("/rooms/{room}/notes")]
async fn post_note(room: Path<String>, input: Body<NewNote>, channels: Channels) -> Result<NoContent> {
    channels.publish(room_notes(room), Note { text: input.text });
    Ok(NoContent)
}

/// Posts a note from a task, after the response.
#[post("/rooms/{room}/later")]
async fn post_later(room: Path<String>) -> Result<NoContent> {
    balise::spawn(async move |channels: Channels| {
        channels.publish(room_notes(room), Note { text: "later".into() });
        Ok(())
    });
    Ok(NoContent)
}
