//! Two models whose ids would read alike: the app does not start. In a test binary of its
//! own, since the models of a binary are all registered together.

use balise::prelude::*;

pub mod billing {
    use balise::prelude::*;

    #[derive(Model)]
    pub struct Invoice {
        pub id: InvoiceId,
    }
}

#[derive(Model)]
#[model(prefix = "invoice", table = "old_invoices")]
pub struct LegacyInvoice {
    pub id: LegacyInvoiceId,
}

#[test]
fn two_models_with_one_prefix_stop_the_startup() {
    let event = balise_orm::check().unwrap_err();
    assert_eq!(event.code.map(|c| c.code()), Some("RUN0009"));
    assert_eq!(
        event.message,
        "`Invoice` and `LegacyInvoice` have the same id prefix: `invoice`"
    );
}
