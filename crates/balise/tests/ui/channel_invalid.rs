use balise::prelude::*;

#[derive(Output)]
struct Event {
    id: u32,
}

#[derive(Input)]
struct Filter {
    id: u32,
}

#[channel("/live")]
async fn returns_an_output() -> Result<Event> {
    Ok(Event { id: 1 })
}

#[channel("/filtered")]
async fn reads_a_query(_filter: Query<Filter>) -> Result<Channel<Event>> {
    Ok(Channel::open())
}

#[channel("/_channels/x")]
async fn takes_balise_path() -> Result<Channel<Event>> {
    Ok(Channel::open())
}

fn main() {}
