//! A renamed field of an input linked to a model still checks its rules against the model's
//! field of the same Rust name, stopping startup with `RUN0011` when it loosens one.

use balise::prelude::*;

#[derive(Model, Debug)]
#[model(public)]
pub struct Ticket {
    pub id: TicketId,
    #[field(min = 1, max = 50)]
    pub seat_count: u32,
}

#[derive(Input, Debug)]
#[input(model = Ticket)]
pub struct CreateTicket {
    #[input(rename = "seatCount", max = 100)]
    pub seat_count: u32,
}

#[test]
fn a_renamed_field_cannot_loosen_its_models_rule() {
    let event = balise_core::registry::check_linked_inputs().unwrap_err();
    assert_eq!(event.code, Some(balise_core::error_codes::RUN0011));
    assert!(
        event.message.contains("seat_count"),
        "expected model field name in message: {}",
        event.message
    );
}
