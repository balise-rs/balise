use balise::prelude::*;

#[derive(Model)]
#[model(public)]
pub struct Lead {
    pub id: LeadId,
    #[field(refuse(ends_with("@gmail.com"), message = "must be a work address"), fake = "ana@GMAIL.com")]
    pub contact: String,
}

fn main() {}
